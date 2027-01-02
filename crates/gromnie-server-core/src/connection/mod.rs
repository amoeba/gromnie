//! The per-connection state machine: one `Connection` per inbound session.
//!
//! The struct, orchestration (`handle_datagram`), account helpers and
//! unhandled-message logging live here. Packet building lives in `builders`,
//! the experience/attribute/vital state machine in `training`, skills in
//! `skills`, and the game-action handlers (teleport/emote/speech/chargen) in
//! `game_actions`.
//!
//! Public surface: [`Connection::new`], [`Connection::handle_datagram`],
//! [`Connection::next_push`], and [`Connection::close`], which a host has to
//! await before it drops a connection.

mod acknowledgments;
mod admission;
mod allegiance;
mod altars;
mod alterations;
mod barber;
mod bolts;
mod books;
mod builders;
mod casting;
mod character_deletion;
mod character_info;
mod charter;
mod chests;
mod cloaks;
mod combat;
mod containers;
mod contracts;
mod corpses;
mod crafting;
mod dyes;
mod effects;
mod enchantments;
mod errands;
mod examine;
mod fellowship;
mod fixtures;
mod friends;
mod game_actions;
mod gems;
mod gifts;
mod guests;
mod hand_ins;
mod healing;
mod hooks;
mod houses;
mod inscriptions;
mod item_spells;
mod items;
mod killers;
mod kills;
mod lifestones;
mod locks;
mod log_off;
mod looks;
mod mana_charges;
mod meals;
mod moderation;
mod monsters;
mod movement;
mod npcs;
mod permits;
mod pets;
mod player_corpses;
mod portals;
mod questions;
mod reaching;
mod recalls;
mod salvage;
mod scrolls;
mod shooting;
mod shortcuts;
mod skills;
mod spells;
mod staff;
mod state;
mod suicides;
mod tailoring;
mod tinkering;
mod titles;
mod trade;
mod training;
mod vendors;
mod vitae;
mod waking;
mod world_entry;

use admission::Admission;
use game_actions::OPEN_CHANNELS;
use items::Load;
use moderation::Refusal;
use state::{Credentials, FlowState, Mistake, Phase};

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::CharacterErrorType;
use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::enums::PropertyInt64;
use asheron_rs::network::packet::PacketHeader;
use asheron_rs::packets::c2s_packet::C2SPacket;
use asheron_rs::readers::ACDataType;

use crate::appearance::Appearance;
use crate::fellowship::Fellow;
use crate::fragments::FragmentAssembler;
use crate::killers::KillerStatus;
use crate::moderation::{Login, is_break};
use crate::movement::Snapshot;
use crate::passwords::Passwords;
use crate::protocol;
use crate::protocol::{ClientPacket, ParsedLoginRequest, ParsedSendEnterWorld, Secret};
use crate::protocol::{
    OPCODE_CHARACTER_DELETE, OPCODE_CHARACTER_RESTORE, OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT,
    OPCODE_COMMUNICATION_TURBINE_CHAT, OPCODE_DDD_RESPONSE_UP_TO_DATE,
    OPCODE_LOGIN_LOG_OFF_CHARACTER, OPCODE_LOGIN_SEND_ENTER_WORLD,
    OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST, OPCODE_OBJECT_SEND_FORCE_OBJDESC,
    OPCODE_ORDERED_GAME_ACTION, OPCODE_SOCIAL_SEND_FRIENDS_COMMAND, hex_preview,
    name_of_c2s_opcode,
};
use crate::received_packets::Held;
use crate::sheets::{self, Sheets};
use crate::store::{CharacterRecord, Store, StoreError};
use crate::tickets::{Logins, MAX_SECONDS, Ticket, TicketChecker};
use crate::world::backlogs::Backlog;
use crate::world::{Avatar, Presence, World};

/// The account that launchers and server lists log in as, without a password,
/// to see if a server is up. Any reply will do, but ACE has its own for this.
const SERVER_CHECK_ACCOUNT: &str = "acservertracker:jj9h26hcsggc";

/// A single inbound connection. Owns all per-connection state; drive it with
/// `handle_datagram`.
pub struct Connection {
    flow: FlowState,
    fragments: FragmentAssembler,
    store: Arc<dyn Store>,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    now_fn: Arc<dyn Fn() -> f64 + Send + Sync>,
    world: Arc<World>,
    passwords: Arc<Passwords>,
    logins: Logins,
    /// Whether anyone wants the sheets of characters.
    sheets: Option<Sheets>,
    sheet_schedule: sheets::Schedule,
    /// The character's place in the world, once it has entered.
    presence: Option<Presence>,
    /// While messages from the client wait for a lost packet.
    backlog: Option<Backlog>,
    /// While the character logs off.
    logging_off: Option<log_off::LoggingOff>,
    /// What the client still has to get to turn the pages of a book.
    waiting: Option<books::Waiting>,
    /// While the character claps, or the player is asked whether to go on.
    crafting: Option<crafting::Crafting>,
    /// The question whether to change a skill or attributes, until it's answered.
    altering: Option<alterations::Altering>,
    /// The character was here when its house was lost, and may not know yet.
    may_have_lost_house: bool,
    /// The scroll that the character reads.
    reading: Option<scrolls::Reading>,
    /// The spell that it casts.
    casting: Option<casting::Casting>,
    /// While one takes it away.
    departing: Option<casting::Departing>,
    /// While the character uses a lifestone.
    attuning: Option<lifestones::Attuning>,
    praying: Option<altars::Praying>,
    /// The client was told that an attack began, but not yet that it's over.
    is_attacking: bool,
    /// What to do once the character has walked there.
    errand: Option<errands::Errand>,
    /// The number of the last dialog about that.
    last_question: u32,
    /// While the character eats or drinks.
    meal: Option<meals::Meal>,
    /// While the character reaches for a hook, or gets into the stance for what it holds next.
    reaching: Option<reaching::Reaching>,
    /// While the character uses a healing kit.
    healing: Option<healing::Healing>,
    watched_mana: Option<item_spells::WatchedMana>,
    /// While the character recalls to its lifestone or house.
    recalling: Option<recalls::Recalling>,
    /// While the character becomes a Player Killer Lite.
    turning: Option<killers::Turning>,
    /// When to try again to store experience from fights, after that failed.
    earning_waits_until: f64,
    /// When to try again to tell the player that their cloak reached a level.
    raising_waits_until: Option<f64>,
    /// When to try again to store the spell that their cloak casts.
    weaving_waits_until: Option<f64>,
    /// What the character wears whose spells couldn't be read when it came back.
    unread: Option<item_spells::Unread>,
    /// The account's place among those that are logged in.
    login: Option<Login>,
    /// Whether the last datagram was from the client for sure.
    trusts_sender: bool,
}

impl Connection {
    /// `now` supplies the server time in seconds; `log` receives every
    /// server-side log line; `store` backs accounts/characters/world info.
    /// All are called per use, never cached across datagrams.
    pub fn new(
        now: impl Fn() -> f64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
        store: Arc<dyn Store>,
    ) -> Self {
        Self {
            flow: FlowState::new(),
            fragments: FragmentAssembler::default(),
            store,
            log_fn: Arc::new(log),
            now_fn: Arc::new(now),
            world: Arc::default(),
            passwords: Arc::new(Passwords::inline()),
            logins: Logins::default(),
            sheets: None,
            sheet_schedule: sheets::Schedule::default(),
            presence: None,
            backlog: None,
            logging_off: None,
            waiting: None,
            crafting: None,
            altering: None,
            may_have_lost_house: false,
            reading: None,
            casting: None,
            departing: None,
            attuning: None,
            praying: None,
            is_attacking: false,
            errand: None,
            last_question: 0,
            meal: None,
            reaching: None,
            healing: None,
            watched_mana: None,
            recalling: None,
            turning: None,
            earning_waits_until: 0.0,
            raising_waits_until: None,
            weaving_waits_until: None,
            unread: None,
            login: None,
            trusts_sender: false,
        }
    }

    /// Use `cookie` for the handshake. A host that has to match a client's
    /// `ConnectResponse` to its connection should give each one its own.
    pub fn with_cookie(mut self, cookie: u64) -> Self {
        self.flow.cookie = cookie;
        self
    }

    /// Don't wait for the client's `ConnectResponse`. Clients send it to the
    /// port after the login port, so a host with only one never gets it.
    pub fn without_world_port(mut self) -> Self {
        self.flow.has_world_port = false;
        self
    }

    /// Share `world` with other connections. Without this, the connection has
    /// a world to itself.
    pub fn with_world(mut self, world: Arc<World>) -> Self {
        self.world = world;
        self
    }

    /// Hash passwords with `passwords`, which all connections should share.
    /// Without this, everything on this thread waits until that's done.
    pub fn with_passwords(mut self, passwords: Arc<Passwords>) -> Self {
        self.passwords = passwords;
        self
    }

    /// Let people log in with these. Without this, that's only passwords.
    pub fn with_logins(mut self, logins: Logins) -> Self {
        self.logins = logins;
        self
    }

    /// Give `sheets` the sheet of each linked character when it leaves the world, and
    /// every 15 minutes before that if it changed, or every 4 hours if not. Without this,
    /// nobody gets them.
    pub fn with_sheets(mut self, sheets: Option<Sheets>) -> Self {
        self.sheets = sheets;
        self
    }

    /// Wait for something that this client didn't ask for, like a fellowship
    /// invitation or another player who enters the world. Returns the datagrams to send to it.
    ///
    /// This can also return nothing, if `wakes_in` changed.
    ///
    /// It's safe to cancel this. Outside of the world, it only finishes if a
    /// moderator does something to the account. Check `is_over` afterwards.
    pub async fn next_push(&mut self) -> Vec<Vec<u8>> {
        let Some(login) = &self.login else {
            return std::future::pending().await;
        };
        let waits = self
            .logging_off
            .as_ref()
            .is_some_and(|it| it.roster.is_none());
        let news = async {
            match &mut self.presence {
                // The character is gone, but the store isn't done with it.
                Some(presence) if waits && presence.is_replaced() => std::future::pending().await,
                Some(presence) => presence.next().await,
                None => std::future::pending().await,
            }
        };
        let stored = async {
            match &mut self.logging_off {
                Some(logging_off) => logging_off.store().await,
                None => std::future::pending().await,
            }
        };
        let answer = async {
            match &mut self.waiting {
                Some(waiting) => waiting.answer().await,
                None => std::future::pending().await,
            }
        };
        let wanted = async {
            match &mut self.backlog {
                Some(backlog) => backlog.wanted().await,
                None => std::future::pending().await,
            }
        };
        let event = tokio::select! {
            () = login.wait() => return self.follow_order(),
            // Handling the messages can't be cancelled, so `wake` does that.
            () = wanted => return Vec::new(),
            event = news => event,
            () = stored => None,
            answer = answer => return self.finish_waiting_work(answer),
        };
        // No more awaiting from here on, or cancelling would lose the event.
        let mut outputs = event.map(|news| self.build_news(news)).unwrap_or_default();
        outputs.extend(self.drain_mailbox());
        self.tell_of_task(); // Their death ends what they were doing.
        outputs
    }

    /// Log the character off, if there is one, and store how long
    /// it was played. A host should call this before it drops a connection, or
    /// up to a few minutes of that are lost.
    pub async fn close(&mut self) {
        // Nobody is there to get the answers.
        self.finish_session().await;
        self.leave_world().await;
    }

    /// Auto-create an account on first login (any credentials accepted).
    /// It starts without characters, as players create and name their own.
    /// Returns whether the password is right.
    async fn ensure_account(&self, name: &str, password: &str) -> Result<bool, StoreError> {
        let mut account = self.store.get_account(name).await?;
        if account.is_none() {
            let hash = self.passwords.hash(password).await?;
            let now = (self.now_fn)();
            if self.store.create_account(name, &hash, now).await? {
                return Ok(true);
            }
            // Another connection just registered the name.
            account = self.store.get_account(name).await?;
        }
        match account {
            Some(account) => self.passwords.verify(password, account.password_hash).await,
            None => Ok(false),
        }
    }

    /// Log in to the account of a ticket, and use the ticket up. If there's no such account and
    /// the ticket is for creating it, this does and links it, with a password that nobody
    /// knows. Returns what the account is called.
    async fn log_in_with_ticket(
        &mut self,
        checker: &TicketChecker,
        ticket: &str,
        account: &str,
    ) -> Result<String, Refusal> {
        let refused = |why: &str| Refusal::Mistake(Mistake::BadTicket, why.into());
        let ticket = checker.check(ticket, account, (self.now_fn)());
        let ticket = ticket.map_err(|bad| refused(bad.as_str()))?;
        let account = ticket.account();
        let mut is_linked = self.is_linked(&ticket).await?;
        if !is_linked && self.store.get_account(account).await?.is_none() {
            if !ticket.creates() {
                let why = format!("no account {account:?}");
                return Err(Refusal::Mistake(Mistake::NoAccount, why));
            }
            let (hash, now) = (self.passwords.hash_unknown().await?, (self.now_fn)());
            let added = self
                .store
                .create_linked_account(account, &hash, now, ticket.did());
            // If not, another connection just registered the name, maybe for the same person.
            is_linked = added.await? || self.is_linked(&ticket).await?;
        }
        if !is_linked {
            let why = format!("not linked to {}", ticket.did());
            return Err(Refusal::Mistake(Mistake::NotLinked, why));
        }
        self.log_in(account).await?;
        // Last, so that the client can send it again if the store failed before.
        let is_new = if self.flow.used_ticket == Some(ticket.id()) {
            Ok(true)
        } else {
            self.use_up_ticket(&ticket).await
        };
        if !matches!(is_new, Ok(true)) {
            self.log_out();
        }
        if is_new? {
            self.log(&format!("TICKET did={} account={account}", ticket.did()));
            Ok(account.to_string())
        } else {
            Err(refused("used before, or expired meanwhile"))
        }
    }

    /// Whether the account of a ticket belongs to whom it's for.
    async fn is_linked(&self, ticket: &Ticket) -> Result<bool, StoreError> {
        let did = self.store.get_did(ticket.account()).await?;
        Ok(did.as_deref() == Some(ticket.did()))
    }

    /// Use a ticket up. Returns whether it was still good.
    async fn use_up_ticket(&self, ticket: &Ticket) -> Result<bool, StoreError> {
        let now = (self.now_fn)();
        if ticket.expires() <= now {
            return Ok(false);
        }
        // Another login with it can still be under way when a ticket expires, so remember it
        // for longer.
        let forget = now - MAX_SECONDS as f64;
        let id = ticket.id();
        self.store.use_ticket(&id, ticket.expires(), forget).await
    }

    /// Log in with a password. Returns what the account is called.
    async fn log_in_with_password(
        &mut self,
        account: &str,
        password: &str,
    ) -> Result<String, Refusal> {
        if !self.ensure_account(account, password).await? {
            let why = "password mismatch".into();
            return Err(Refusal::Mistake(Mistake::WrongPassword, why));
        }
        self.log_in(account).await?;
        Ok(account.to_string())
    }

    /// List the characters of an account (empty if the account is unknown).
    async fn characters_for(&self, name: &str) -> Result<Vec<CharacterRecord>, StoreError> {
        self.store.list_characters(name).await
    }

    /// Find a character record within an account; `None` if unknown.
    async fn character_record_for(
        &self,
        account: &str,
        character_id: u32,
    ) -> Option<CharacterRecord> {
        match self.store.list_characters(account).await {
            Ok(chars) => chars.into_iter().find(|c| c.id == character_id),
            Err(err) => {
                self.log(&format!("STORE_ERROR list_characters({account}): {err}"));
                None
            }
        }
    }

    pub(crate) fn log(&self, message: &str) {
        // Some of it is from clients. It mustn't look like other lines.
        if message.contains(is_break) {
            (self.log_fn)(&message.replace(is_break, "\u{FFFD}"));
        } else {
            (self.log_fn)(message);
        }
    }

    /// Handle one inbound datagram; returns the outbound datagrams to send
    /// back on the same connection. Check `is_over` and `trusts_sender`
    /// afterwards.
    pub async fn handle_datagram(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        // Whoever awaits this has it in their own future, and it's large.
        let outputs = Box::pin(self.answer_datagram(datagram)).await;
        self.tell_of_task();
        outputs
    }

    /// End the session, so that the player can log in again.
    async fn start_over(&mut self) {
        self.log("the player logs in again");
        self.finish_session().await;
        self.leave_world().await;
        self.login = None;
        self.flow = FlowState {
            cookie: self.flow.cookie,
            has_world_port: self.flow.has_world_port,
            ..FlowState::new()
        };
    }

    async fn answer_datagram(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        self.trusts_sender = false;
        // This comes first, so that nobody can do anything once they're booted.
        let mut outputs = self.follow_order();
        if self.is_over() {
            return outputs;
        }

        let packet = match self.admit(datagram) {
            Admission::Accepted(packet) => packet,
            Admission::Again(packet) => {
                self.start_over().await;
                packet
            }
            Admission::AgainWithTicket(packet, ticket) => {
                let is_good = match self.is_linked(&ticket).await {
                    Ok(true) => self.use_up_ticket(&ticket).await,
                    other => other,
                };
                match is_good {
                    Ok(true) => {}
                    Ok(false) => return outputs,
                    Err(err) => {
                        self.log(&format!("STORE_ERROR use_ticket: {err}"));
                        return outputs;
                    }
                }
                self.start_over().await;
                self.flow.used_ticket = Some(ticket.id());
                packet
            }
            Admission::Answered(answer) => {
                outputs.extend(answer);
                return outputs;
            }
        };
        self.trusts_sender = true;
        self.flow.last_heard = (self.now_fn)();
        outputs.extend(self.finish_started_page().await);

        self.log(&format!(
            "INBOUND phase={} len={}",
            self.flow.phase.as_str(),
            datagram.len()
        ));

        let contents = protocol::read_c2s_packet(datagram);
        if let Some(contents) = &contents {
            outputs.extend(self.hear_of_deliveries(contents));
        }

        if self.flow.phase == Phase::Refused {
            self.log("the client knows that it can't log in");
            self.end();
            return outputs;
        }

        // The client is leaving the session, and so the world. This comes first
        // because clients can also ACK in the same datagram. Retail clients
        // sent the second kind when they switched to another server.
        let leaving = PacketHeaderFlags::DISCONNECT | PacketHeaderFlags::NET_ERROR_DISCONNECT;
        if packet.header.flags.intersects(leaving) {
            self.log("DISCONNECT received");
            outputs.extend(self.finish_session().await);
            self.flow.leaves_at = Some((self.now_fn)());
            self.leave_world().await;
            return outputs;
        }

        self.count_time();
        outputs.extend(self.handle_packet(datagram, packet, contents).await);
        // This comes last, so that logging off doesn't wait for the store.
        if self.count_time() {
            let (id, _) = self.actor_identity();
            self.save_played(id, self.take_played()).await;
        }
        self.hand_out_changed_sheet().await;
        outputs
    }

    /// See which of our packets the client has, and send those again that it misses.
    /// That can come together with anything else.
    fn hear_of_deliveries(&mut self, contents: &C2SPacket) -> Vec<Vec<u8>> {
        if let Some(sequence) = contents.ack_sequence {
            self.flow.sent.acknowledge(sequence);
        }
        // Retail clients do this if a packet has nothing left to say.
        if let Some(rejected) = &contents.reject_sequences {
            self.flow.received.give_up(&rejected.list);
        }
        match &contents.retransmit_sequences {
            Some(missing) => self.resend(&missing.list, true),
            None => Vec::new(),
        }
    }

    /// Handle a packet from the client that doesn't end the session.
    async fn handle_packet(
        &mut self,
        datagram: &[u8],
        packet: ClientPacket,
        contents: Option<C2SPacket>,
    ) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        // The client can ask for an echo in any packet of an open session.
        if let Some(client_time) = contents.and_then(|contents| contents.echo_time) {
            outputs.push(self.build_echo_response(client_time));
        }

        let has_messages = packet.fragments.is_some();
        // Those of the handshake don't have a number of their own.
        let is_numbered = PacketHeaderFlags::ENCRYPTED_CHECKSUM;
        if packet.header.flags.contains(is_numbered) {
            let held = packet.fragments.map(|fragments| Held {
                datagram: datagram.to_vec(),
                fragments,
            });
            let now = (self.now_fn)();
            let in_time = self.flow.received.add(now, packet.header.sequence, held);
            if !in_time && has_messages {
                self.log("DROPPED messages that came after the server gave them up");
            }
        }
        if !has_messages {
            outputs.extend(self.handle_empty(datagram, packet.header.flags).await);
        }
        outputs.extend(self.handle_held().await);
        outputs
    }

    /// Handle a packet without messages. They don't have to wait for earlier ones.
    async fn handle_empty(&mut self, datagram: &[u8], flags: PacketHeaderFlags) -> Vec<Vec<u8>> {
        // Pings: the client sends these in every phase. Nor is there more to do about
        // lost packets.
        let done = PacketHeaderFlags::TIME_SYNC
            | PacketHeaderFlags::ECHO_REQUEST
            | PacketHeaderFlags::REQUEST_RETRANSMIT
            | PacketHeaderFlags::REJECT_RETRANSMIT;
        if flags.intersects(done) {
            return Vec::new();
        }
        if flags.contains(PacketHeaderFlags::ACK_SEQUENCE) {
            self.log("ACK received (client keep-alive)");
            return Vec::new();
        }
        if protocol::is_only_flow(datagram) {
            return Vec::new();
        }
        self.handle_message(datagram, None).await
    }

    /// Handle what arrived but waits for a lost packet, as that won't come anymore. This
    /// has to come before the character leaves the world.
    async fn finish_session(&mut self) -> Vec<Vec<u8>> {
        self.flow.received.give_up_all();
        let mut outputs = self.finish_started_page().await;
        outputs.extend(self.handle_waiting(true).await);
        outputs
    }

    /// Handle the messages that don't wait for a lost packet, or not anymore.
    async fn handle_held(&mut self) -> Vec<Vec<u8>> {
        // Another connection is about to take the character over.
        if self.backlog.as_ref().is_some_and(Backlog::is_wanted) {
            return self.finish_session().await;
        }
        let is_gone = self.is_silent();
        self.handle_waiting(is_gone).await
    }

    /// The same. If the player `is_gone`, their character doesn't enter the world anymore:
    /// they can already play it with another connection, which that would end.
    async fn handle_waiting(&mut self, is_gone: bool) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        // Not `is_over`, as clients say these things before they leave.
        while self.flow.phase != Phase::Over
            && let Some(held) = self.flow.received.next((self.now_fn)())
        {
            let now = (self.now_fn)();
            if self.backlog.as_ref().is_some_and(|it| it.is_too_late(now)) {
                self.log("DROPPED messages that kept another connection waiting for too long");
                self.flow.received.drop_held();
                break;
            }
            // There can be many packets, and a moderator can boot the player meanwhile.
            outputs.extend(self.follow_order());
            if self.flow.phase == Phase::Over {
                break;
            }
            let mut fragments = held.fragments;
            // Clients number their messages, but often don't put them in a packet in
            // that order. In the retail captures, one that moves a shortcut can say
            // where it is now before it says that the slot is empty.
            fragments.sort_by_key(|fragment| (fragment.sequence, fragment.index));
            for fragment in fragments {
                let id = fragment.id;
                if let Some(message) = self.fragments.add(fragment) {
                    let parsed = protocol::split_opcode(&message)
                        .map(|(opcode, payload)| (id, opcode, payload.to_vec()));
                    let enters = matches!(parsed, Some((_, OPCODE_LOGIN_SEND_ENTER_WORLD, _)));
                    if is_gone && enters {
                        self.log("DROPPED LOGIN_SEND_ENTER_WORLD, as the client is gone");
                        continue;
                    }
                    outputs.extend(self.handle_message(&held.datagram, parsed).await);
                }
            }
        }
        self.note_backlog();
        outputs
    }

    /// Have whoever takes the character over wait for this connection, as long as it has
    /// messages to handle.
    fn note_backlog(&mut self) {
        let is_over = self.flow.phase == Phase::Over;
        if is_over || !self.flow.received.holds_any() {
            self.backlog = None;
        } else if self.backlog.is_none() {
            self.backlog = self.presence.as_ref().and_then(Presence::begin_backlog);
        }
    }

    /// Refuse a login that came without a password, as ACE does. Some have a
    /// ticket from retail's login server, which nobody can check anymore.
    fn refuse_without_password(&mut self, login: ParsedLoginRequest) -> Vec<Vec<u8>> {
        self.log(&format!("LOGIN_FAILED {} (no password)", login.account));
        if login.account != SERVER_CHECK_ACCOUNT {
            return self.refuse(login, Mistake::NoPassword);
        }
        // This isn't a client that goes on with the handshake.
        let mut outputs = Vec::new();
        outputs.extend(self.build_connect_request((self.now_fn)()));
        outputs.extend(self.build_character_error(CharacterErrorType::ServerCrash));
        outputs
    }

    /// Handle one whole message, or a datagram without any (`None`).
    /// `datagram` is the one that completed the message.
    async fn handle_message(
        &mut self,
        datagram: &[u8],
        parsed: Option<(u32, u32, Vec<u8>)>,
    ) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();

        if self.logging_off.is_some() {
            return self.handle_while_logging_off(parsed);
        }

        // Character creation can arrive in any phase (user may create a
        // character on the character-select screen before entering the world).
        if let Some((_id, opcode, payload)) = &parsed
            && *opcode == OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT
        {
            self.handle_char_gen_result(payload, &mut outputs).await;
            return outputs;
        }

        // So can these, but only on that screen.
        if let Some((_id, opcode, payload)) = &parsed
            && let Phase::AwaitEnterWorldRequest | Phase::AwaitEnterWorld = self.flow.phase
        {
            match *opcode {
                OPCODE_CHARACTER_DELETE => return self.handle_character_delete(payload).await,
                OPCODE_CHARACTER_RESTORE => return self.handle_character_restore(payload).await,
                _ => {}
            }
        }

        let phase_name = self.flow.phase;

        match self.flow.phase {
            Phase::AwaitLogin => {
                if let Some(req) = ParsedLoginRequest::parse(datagram) {
                    let logins = self.logins.clone();
                    let logged_in = match (&req.secret, logins.tickets) {
                        (Some(Secret::Password(_)), _) if !logins.passwords => {
                            let why = "passwords are off".into();
                            Err(Refusal::Mistake(Mistake::PasswordsOff, why))
                        }
                        (Some(Secret::Password(password)), _) => {
                            self.log_in_with_password(&req.account, password).await
                        }
                        (Some(Secret::Ticket(ticket)), Some(checker)) => {
                            self.log_in_with_ticket(&checker, ticket, &req.account)
                                .await
                        }
                        _ => return self.refuse_without_password(req),
                    };
                    let account = match logged_in {
                        Ok(account) => account,
                        Err(Refusal::Mistake(mistake, why)) => {
                            self.log(&format!("LOGIN_FAILED {} ({why})", req.account));
                            return self.refuse(req, mistake);
                        }
                        Err(Refusal::Banned(ban)) => {
                            self.log(&format!("LOGIN_FAILED {} (banned)", req.account));
                            // The client can only read the reason with the seed
                            // in here.
                            outputs.extend(self.build_connect_request((self.now_fn)()));
                            outputs.extend(self.refuse_banned(&ban));
                            return outputs;
                        }
                        Err(Refusal::Unavailable(err)) => {
                            self.log(&format!("STORE_ERROR log_in({}): {err}", req.account));
                            return outputs;
                        }
                    };
                    self.log(&format!(
                        "LOGIN_REQUEST account={account} client_version={} len={}",
                        req.client_version, req.length
                    ));
                    let Some(request) = self.build_connect_request((self.now_fn)()) else {
                        return outputs;
                    };
                    self.flow.account = Some(account);
                    outputs.extend(self.connect(req, request));
                } else {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        parsed
                            .as_ref()
                            .map(|(id, opcode, payload)| (*id, *opcode, payload.as_slice())),
                    );
                }
            }
            Phase::AwaitConnectResponse => {
                // It had the right cookie, or it wouldn't have got here.
                self.log("CONNECT_RESPONSE received");
                self.forget_first_reply();
                self.start_session(&mut outputs);
            }
            Phase::AwaitDDDResponse => match &parsed {
                Some((_id, opcode, _payload)) if *opcode == OPCODE_DDD_RESPONSE_UP_TO_DATE => {
                    self.log("DDD_RESPONSE_UP_TO_DATE received");
                    // Acknowledge the DDD response so the client knows the
                    // handshake is done and can move on to the world login.
                    let client_sequence = PacketHeader::read(&mut Cursor::new(datagram))
                        .map(|h| h.sequence)
                        .unwrap_or(0);
                    outputs.push(self.build_ack(client_sequence));
                    self.log(&format!(
                        "sent ACK for DDD response (seq={client_sequence})"
                    ));
                    // Then send the roster + world info in one packet, matching
                    // retail login.pcap pkt08 (CharacterList and ServerName are
                    // both UIQueue and packed together by ACE's SendBundle).
                    if let Some(account) = self.flow.account.clone() {
                        match self
                            .build_login_character_set_and_world_info(&account)
                            .await
                        {
                            Ok(pkts) => {
                                outputs.extend(pkts);
                                self.flow.world_info_sent = true;
                                self.log("sent LoginLoginCharacterSet + LoginWorldInfo");
                            }
                            Err(err) => {
                                self.log(&format!(
                                    "STORE_ERROR login_character_set_and_world_info({account}): {err}"
                                ));
                                return outputs;
                            }
                        }
                    }
                    // Retail login captures put DDD_EndDDD immediately after
                    // the roster; this marker completes the patching screen.
                    outputs.extend(self.build_ddd_end_ddd());
                    self.log("sent DDDOnEndDDD");
                    self.flow.phase = Phase::AwaitEnterWorldRequest;
                }
                // Some clients send the enter-world request before the DDD
                // response; tolerate either order (the world login does not
                // depend on the DDD handshake completing).
                Some((_id, opcode, _payload))
                    if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST =>
                {
                    self.handle_enter_world_request(&mut outputs);
                }
                Some((_id, opcode, payload)) => {
                    self.log(&format!(
                        "UNEXPECTED_IN_PHASE phase={} opcode=0x{:04x} ({})",
                        phase_name.as_str(),
                        opcode,
                        name_of_c2s_opcode(*opcode),
                    ));
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::AwaitEnterWorldRequest => match &parsed {
                Some((_id, opcode, _payload)) if *opcode == protocol::OPCODE_DDD_ON_END_DDD => {
                    let client_sequence = PacketHeader::read(&mut Cursor::new(datagram))
                        .map(|h| h.sequence)
                        .unwrap_or(0);
                    outputs.push(self.build_ack(client_sequence));
                    self.log("DDD_OnEndDDD received; sent ACK");
                }
                Some((_id, opcode, _payload))
                    if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST =>
                {
                    self.handle_enter_world_request(&mut outputs);
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::AwaitEnterWorld => match &parsed {
                Some((_id, opcode, payload)) if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD => {
                    if let Some(parsed_enter) = ParsedSendEnterWorld::parse(payload) {
                        self.log(&format!(
                            "LOGIN_SEND_ENTER_WORLD received account={} character_id={}",
                            parsed_enter.account, parsed_enter.character_id
                        ));
                        // Use the account that logged in, not the one that the
                        // client names here.
                        let account = self.flow.account.clone().unwrap_or_default();
                        if !self.world.admit((self.now_fn)(), &account) {
                            self.log(&format!(
                                "ENTER_WORLD_REJECTED account={account}: too often"
                            ));
                            outputs.extend(self.build_character_error(
                                CharacterErrorType::EnterGameCouldntPlaceCharacter,
                            ));
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        }
                        // Until this is dropped, no character of the account can
                        // be deleted.
                        let Some(hold) = self.world.hold(&account, (self.now_fn)()) else {
                            self.log(&format!("ENTER_WORLD_REJECTED account={account}: busy"));
                            outputs.extend(self.build_character_error(
                                CharacterErrorType::EnterGameCharacterInWorld,
                            ));
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        };
                        let id = parsed_enter.character_id;
                        let now = (self.now_fn)();
                        self.world.finish_backlog(&account, id, now).await;
                        let Some(character) = self
                            .character_record_for(&account, parsed_enter.character_id)
                            .await
                            .filter(|character| character.delete_at.is_none())
                        else {
                            self.log(&format!(
                                "ENTER_WORLD_REJECTED account={account} has no character {} that isn't deleted",
                                parsed_enter.character_id
                            ));
                            outputs.extend(self.build_character_error(
                                CharacterErrorType::EnterGameCharacterNotOwned,
                            ));
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        };
                        self.flow.character_id = Some(parsed_enter.character_id);
                        self.flow.character_setup = character.setup();
                        self.flow.created_at = character.created_at;
                        self.flow.character_name = Some(character.name);

                        if !self.flow.world_info_sent {
                            outputs.extend(self.build_world_info().await);
                            self.flow.world_info_sent = true;
                            self.log("sent deferred LoginWorldInfo (roster bundle was skipped)");
                        }

                        // Experience gaining: welcome grant on the first world entry
                        // (before building PlayerDescription so it reflects it).
                        let id = parsed_enter.character_id;
                        let clock = &*self.now_fn;
                        let _lock = self.world.lock_characters(&[id], clock).await;
                        if self.world.keeps_out((self.now_fn)(), id) {
                            self.log(&format!(
                                "ENTER_WORLD_REJECTED account={account}: still there after a fight"
                            ));
                            outputs.extend(self.build_character_error(
                                CharacterErrorType::EnterGameCharacterInWorld,
                            ));
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        }
                        let friends = self.load_friends(id).await;
                        let items = self.load_items(id).await;
                        let tracker = self.load_tracker(id).await;
                        // Another session can have played the character until
                        // now.
                        let unsaved = self.world.take_played(id, (self.now_fn)());
                        let progress = self.save_played(id, Some(unsaved)).await;
                        let heritage = self.flow.character_setup.heritage_group;
                        let age = progress.map_or(0, |progress| progress.seconds);
                        let gained = match (&friends, &items, &progress, &tracker) {
                            (Some(_), Some(items), Some(_), Some(_)) => {
                                self.update_stats(id, |stats| {
                                    stats.titles.fill_in(heritage);
                                    stats.settle_ranks();
                                    stats.enchantments.expire(age);
                                    let is_stored = |item| item == id || items.is_stored(item);
                                    stats.shortcuts.retain(is_stored);
                                    stats.welcome()
                                })
                                .await
                            }
                            _ => None,
                        };
                        let (
                            Some((mut stats, leveled)),
                            Some(friends),
                            Some(items),
                            Some(progress),
                            Some((tracker, stamps)),
                        ) = (gained, friends, items, progress, tracker)
                        else {
                            outputs.extend(
                                self.build_character_error(CharacterErrorType::EnterGameGeneric),
                            );
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        };
                        let earned = stats.item_experience;
                        let (working, unread) = self.working_items(&items, age, earned).await;
                        // Those of an older session, which can still be in the world.
                        stats.enchantments.set_worn(Vec::new());
                        for (_, spells) in &working {
                            for spell in &spells.on_wearer {
                                stats.enchantments.wear(spell.clone());
                            }
                        }
                        if let Some(vitals) = progress.vitals {
                            stats.set_vitals(vitals);
                        }
                        let Ok(look) = self.load_look(&stats, items.items()).await else {
                            outputs.extend(
                                self.build_character_error(CharacterErrorType::EnterGameGeneric),
                            );
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        };
                        self.flow.load = Load::new(items.items());
                        self.flow.tracker = tracker;
                        // The client isn't told about the other items, but they
                        // can come back.
                        stats.shortcuts.retain(|item| item == id || items.has(item));
                        if leveled {
                            self.log(&format!(
                                "LEVEL_UP {} level={} total={}",
                                parsed_enter.character_id, stats.level, stats.total_experience
                            ));
                        }
                        self.log(&format!(
                            "WELCOME_EXPERIENCE id={} total={} available={} level={}",
                            parsed_enter.character_id,
                            stats.total_experience,
                            stats.available_experience,
                            stats.level
                        ));

                        let (_, name) = self.actor_identity();
                        let setup = self.flow.character_setup;
                        // If this changes before the player is in the world,
                        // the first standing says so.
                        let knows_oaths = self.load_oaths().await;
                        self.load_ground().await;
                        self.load_npcs().await;
                        self.load_monsters().await;
                        self.load_portals().await;
                        self.load_fixtures().await;
                        self.load_item_looks().await;
                        self.world.add_resident(&account, parsed_enter.character_id);
                        self.settle_rents().await;
                        self.flow.last_house_purchase = self.last_house_purchase(&account).await;
                        // From here on, this doesn't wait for anything until the
                        // character is in the world.
                        if !hold.is_current() {
                            self.log(&format!("ENTER_WORLD_REJECTED account={account}: too late"));
                            outputs.extend(self.build_character_error(
                                CharacterErrorType::EnterGameCharacterInWorld,
                            ));
                            self.flow.phase = Phase::AwaitEnterWorldRequest;
                            return outputs;
                        }
                        // Another player can have killed them until now, if the character was
                        // still in the world. `collect_experience` stores that later.
                        let respite = self.world.unstored_respite(id);
                        stats.respite_until = respite.or(stats.respite_until);
                        self.flow.allegiance_rank = self.world.rank_of(parsed_enter.character_id);
                        outputs.extend(self.build_character_description(
                            parsed_enter.character_id,
                            &name,
                            &stats,
                            age,
                            setup,
                            &items,
                        ));
                        outputs.extend(
                            self.build_character_title_table(
                                parsed_enter.character_id,
                                &stats.titles,
                            ),
                        );
                        outputs.extend(self.build_contracts());
                        // Enter the world here, so that the client gets news about
                        // its friends from when this list was made.
                        let fellow = Fellow::new(parsed_enter.character_id, &name, &stats);
                        let account = self.flow.account.clone().unwrap_or_default();
                        let avatar = Avatar {
                            id: parsed_enter.character_id,
                            name: name.clone(),
                            appearance: Appearance { setup, look },
                            killer_status: KillerStatus::of(&stats, age),
                        };
                        let appearance = avatar.appearance.clone();
                        let now = (self.now_fn)();
                        let world = &self.world;
                        let presence =
                            world.enter(now, fellow, appearance, account, stats.clone(), progress);
                        presence.set_age(now, progress.seconds);
                        let town = stats.starting_town.position();
                        let place = presence.position().unwrap_or(town);
                        let friends = presence.meet_friends(now, friends);
                        presence.serve_as(self.flow.role);
                        presence.set_created_at(self.flow.created_at);
                        presence.hold(items.items());
                        for (id, spells) in working {
                            presence.begin_item_spells(id, spells);
                        }
                        presence.set_quests(stamps);
                        self.presence = Some(presence);
                        self.unread = unread;
                        self.count_time();
                        outputs.extend(self.build_friends(&friends));
                        outputs.extend(self.build_turbine_chat_enabled(parsed_enter.character_id));
                        let muted = &stats.muted_channels;
                        for (_, channel) in
                            OPEN_CHANNELS.iter().filter(|(id, _)| !muted.contains(id))
                        {
                            outputs.extend(
                                self.build_joined_chat_channel(parsed_enter.character_id, channel),
                            );
                            outputs.extend(self.build_chat_room_tracker(parsed_enter.character_id));
                        }
                        outputs.extend(self.build_textbox_string("Welcome to gromnie."));
                        outputs.extend(self.build_age_update(progress.seconds));
                        outputs.extend(self.build_login_create_player(parsed_enter.character_id));
                        let still = Snapshot::at(place);
                        let hidden = Snapshot {
                            hidden: true,
                            ..still
                        };
                        outputs.extend(self.build_player_create_object(&avatar, &hidden));
                        outputs.extend(self.build_position(parsed_enter.character_id, &still));
                        outputs.extend(self.build_items(parsed_enter.character_id, &items));
                        self.log("sent PlayerDescription + chat channels + CreatePlayer/Object + PositionEvent");

                        outputs.extend(self.build_private_update_int64(
                            PropertyInt64::TotalExperience,
                            stats.total_experience as i64,
                        ));
                        outputs.extend(self.build_private_update_int64(
                            PropertyInt64::AvailableExperience,
                            stats.available_experience as i64,
                        ));

                        if !(stats.squelches.is_empty() && stats.filter.is_empty()) {
                            outputs.extend(self.build_squelches(&stats.squelches, stats.filter));
                        }
                        self.flow.login_complete = false;
                        self.flow.awaits_motd = true;
                        outputs.extend(self.collect_waiting().await);
                        if knows_oaths {
                            outputs.extend(self.build_first_standing());
                        }
                        self.load_rooms().await;
                        outputs.extend(self.build_sightings());
                        // Not before the character is in the world for sure
                        let lost_house = self.forget_loss(parsed_enter.character_id).await;
                        outputs.extend(self.build_house_reminder(lost_house));
                        if let Some(notice) = self.gag_notice() {
                            outputs.extend(self.build_textbox_string(&notice));
                        }
                        self.flow.phase = Phase::Ready;
                    } else {
                        self.log_unhandled(
                            phase_name,
                            datagram,
                            Some((*_id, *opcode, payload.as_slice())),
                        );
                    }
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::Ready => match &parsed {
                Some((_id, opcode, _payload)) if *opcode == OPCODE_LOGIN_LOG_OFF_CHARACTER => {
                    outputs.extend(self.handle_log_off().await);
                }
                // This tells the client if another one plays its character now.
                Some(_) if !self.is_in_world() => outputs.extend(self.drain_mailbox()),
                Some((_id, opcode, payload)) if *opcode == OPCODE_ORDERED_GAME_ACTION => {
                    self.handle_ordered_game_action(payload, &mut outputs).await;
                }
                Some((_id, opcode, _payload)) if *opcode == OPCODE_SOCIAL_SEND_FRIENDS_COMMAND => {
                    outputs.extend(self.handle_friends_command());
                }
                Some((_id, opcode, payload)) if *opcode == OPCODE_OBJECT_SEND_FORCE_OBJDESC => {
                    outputs.extend(self.handle_item_question(payload).await);
                }
                Some((_id, opcode, payload)) if *opcode == OPCODE_COMMUNICATION_TURBINE_CHAT => {
                    outputs.extend(self.handle_channel_chat(payload));
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::Refused | Phase::Over => {}
        }

        outputs
    }

    /// Answer a login with `request`, a `ConnectRequest`. Whatever comes next
    /// waits until the client shows that it's really at its address, if it can.
    fn connect(&mut self, login: ParsedLoginRequest, request: Vec<u8>) -> Vec<Vec<u8>> {
        let mut reply = vec![request];
        self.log("sent ConnectRequest");
        if self.flow.has_world_port {
            self.flow.phase = Phase::AwaitConnectResponse;
        } else {
            self.start_session(&mut reply);
        }
        self.flow.credentials = Some(Credentials {
            account: login.account,
            secret: login.secret,
            reply: reply.clone(),
        });
        reply
    }

    /// Tell a client that it can't log in, and end the connection. It can only
    /// read the message with the seed in the `ConnectRequest`.
    ///
    /// Clients repeat their login until they get that. It gets the same answer
    /// then, as checking the password again would take a lot of CPU time.
    fn refuse(&mut self, login: ParsedLoginRequest, mistake: Mistake) -> Vec<Vec<u8>> {
        let Some(request) = self.build_connect_request((self.now_fn)()) else {
            return Vec::new();
        };
        self.flow.mistake = Some(mistake);
        self.connect(login, request)
    }

    /// Start the session once the client has connected.
    fn start_session(&mut self, outputs: &mut Vec<Vec<u8>>) {
        if let Some(mistake) = self.flow.mistake {
            outputs.extend(self.build_mistake(mistake));
            if self.flow.has_world_port {
                self.end();
            } else {
                self.flow.phase = Phase::Refused;
            }
            return;
        }
        // ACE begins the authenticated session with a TimeSync
        // packet at server sequence 2. Retail ACKs this packet;
        // the first game message (DDD) follows at sequence 3.
        let server_time = (self.now_fn)();
        outputs.push(self.build_time_sync(server_time));
        self.flow.acknowledgments.start(server_time);
        self.log("sent initial TimeSync");
        // The real flow sends the DDD interrogation first; the
        // client answers with a DDD response, and only then does the
        // server send the roster (login.pcap, pkt05-07).
        outputs.extend(self.build_ddd_interrogation());
        self.log("sent DDDInterrogation");
        self.flow.phase = Phase::AwaitDDDResponse;
    }

    /// Handle a LoginSendEnterWorldRequest datagram (0xF7C8).
    /// Returns the outbound packets (LoginEnterGameServerReady) and logs.
    fn handle_enter_world_request(&mut self, outputs: &mut Vec<Vec<u8>>) {
        self.log("LOGIN_SEND_ENTER_WORLD_REQUEST received");
        outputs.extend(self.build_login_enter_game_server_ready());
        self.log("sent LoginEnterGameServerReady");
        self.flow.phase = Phase::AwaitEnterWorld;
    }

    fn log_unhandled(&self, phase: Phase, datagram: &[u8], parsed: Option<(u32, u32, &[u8])>) {
        let flags = if datagram.len() >= 8 {
            u32::from_le_bytes(datagram[4..8].try_into().unwrap_or([0, 0, 0, 0]))
        } else {
            0
        };
        match parsed {
            Some((id, opcode, payload)) => {
                self.log(&format!(
                    "UNHANDLED_MESSAGE phase={} frag_id={} flags=0x{:08x} opcode=0x{:04x} ({}) size={} payload={}",
                    phase.as_str(),
                    id,
                    flags,
                    opcode,
                    name_of_c2s_opcode(opcode),
                    payload.len(),
                    hex_preview(payload),
                ));
            }
            None => {
                // Do not log the datagram's payload in full here: an
                // unparseable login-request datagram may carry credentials.
                let preview = hex_preview(datagram);
                self.log(&format!(
                    "UNHANDLED_MESSAGE phase={} flags=0x{:08x} size={} (unparseable datagram) payload={}",
                    phase.as_str(),
                    flags,
                    datagram.len(),
                    preview,
                ));
            }
        }
    }
}
