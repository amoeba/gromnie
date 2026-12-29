//! Integration tests for fellowships and all kinds of chat: several `Connection`s, driven with
//! datagrams, that share one world.

use std::collections::HashMap;
use std::future::Future;
use std::io::Cursor;
use std::pin::pin;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

use asheron_rs::enums::{Channel, CharacterOptions1, FellowUpdateType, GameAction};
use asheron_rs::gameevents::{
    CommunicationChannelBroadcast, FellowshipFullUpdate, FellowshipUpdateFellow,
    LoginPlayerDescription,
};
use asheron_rs::readers::{ACDataType, read_string, read_u32, read_wstring};
use asheron_rs::types::{Fellowship, ObjectId};
use asheron_rs::writers::write_wstring;
use gromnie_server_core::Connection;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_core::world::World;

const CREATE: u32 = 0xA2;
const QUIT: u32 = 0xA3;
const DISMISS: u32 = 0xA4;
const RECRUIT: u32 = 0xA5;
const UPDATE_REQUEST: u32 = 0xA6;
const ASSIGN_NEW_LEADER: u32 = 0x290;
const CHANGE_OPENNESS: u32 = 0x291;
const CONFIRMATION_RESPONSE: u32 = 0x275;
const CHANNEL_BROADCAST: u32 = 0x147;

const TALK: u32 = 0x15;
const TELL: u32 = 0x5D;
const TELL_BY_ID: u32 = 0x32;
const TURBINE_CHAT: u32 = 0xF7DE;
const EMOTE: u32 = 0x1DF;
const SOUL_EMOTE: u32 = 0x1E1;
const SET_OPTION: u32 = 0x5;
const SET_OPTIONS: u32 = 0x1A1;
const LOGIN_COMPLETE: u32 = 0xA1;
const SET_AFK_MODE: u32 = 0xF;
const SET_AFK_MESSAGE: u32 = 0x10;
const SQUELCH_CHARACTER: u32 = 0x58;
const SQUELCH_ACCOUNT: u32 = 0x59;
const FILTER: u32 = 0x5B;
const RECALL: u32 = GameAction::CharacterTeleToLifestone as u32;
const DIE: u32 = GameAction::CharacterSuicide as u32;
const LOG_OFF: u32 = 0xF653;

const FELLOW_CHANNEL: u32 = 0x800;

const FELLOWSHIP_CONFIRMATION: u32 = 4;

/// `YoureTooBusy`
const TOO_BUSY: u32 = 0x1D;
const MUST_BE_LEADER: u32 = 0x41D;
const FULL: u32 = 0x41E;
const NAME_NOT_PERMITTED: u32 = 0x41F;
const TIMED_OUT: u32 = 0x4DC;
const NOW_OPEN: u32 = 0x50B;
const NOW_CLOSED: u32 = 0x50C;
const NOW_LEADER: u32 = 0x50D;
const PASSED_LEADERSHIP: u32 = 0x50E;
const NOT_IN_A_FELLOWSHIP: u32 = 0x50F;
const CHARACTER_NOT_AVAILABLE: u32 = 0x52B;
const MESSAGE_BLOCKED: u32 = 0x51F;
const AFK: u32 = 0x55E;
const JOINED_CHANNEL: u32 = 0x51B;
const LEFT_CHANNEL: u32 = 0x51C;

// Chat channels, and the option to listen to the first one.
const GENERAL: u32 = 2;
const TRADE: u32 = 3;
const LISTEN_TO_GENERAL: u32 = 0x23;
/// `IgnoreFellowshipRequests` in ACE's CharacterOption
const IGNORE_INVITATIONS: u32 = 0x02;
/// `AutomaticallyAcceptFellowshipRequests` there
const ACCEPT_INVITATIONS: u32 = 0x12;

/// `ShareFellowshipLoot` there, and its bit among all options
const SHARE_LOOT: u32 = 0x11;
const SHARE_LOOT_FLAG: u32 = CharacterOptions1::FELLOWSHIP_SHARE_LOOT.bits();

// Kinds of messages that can be squelched.
const ALL_MESSAGES: u32 = 1;
const SPEECH: u32 = 2;
const TELLS: u32 = 3;
const FELLOWSHIP_CHAT: u32 = 19;

// ---------- datagram constructors ----------

fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = (s.len() as i16).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = 2u32.to_le_bytes().to_vec(); // sequence
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&[0; 8]); // checksum, id, time
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

fn login_request(account: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    for value in [100u32, 2, 0, 0] {
        body.extend_from_slice(&value.to_le_bytes()); // length, auth type, flags, sequence
    }
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&0u32.to_le_bytes()); // account to log in as
    body.extend_from_slice(&3u32.to_le_bytes());
    body.extend_from_slice(b"\x02pw\0"); // packed length + password + padding
    packet(0x0001_0000, &body)
}

fn message(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let data = [&opcode.to_le_bytes(), payload].concat();
    let fragments = data.chunks(448); // The most that the server accepts
    let count = fragments.len() as u16;
    let mut body = Vec::new();
    for (index, data) in fragments.enumerate() {
        body.extend_from_slice(&1u32.to_le_bytes()); // fragment sequence
        body.extend_from_slice(&0u32.to_le_bytes()); // id
        body.extend_from_slice(&count.to_le_bytes());
        body.extend_from_slice(&((16 + data.len()) as u16).to_le_bytes());
        body.extend_from_slice(&(index as u16).to_le_bytes());
        body.extend_from_slice(&0xAu16.to_le_bytes()); // group
        body.extend_from_slice(data);
    }
    packet(4, &body)
}

fn game_action(opcode: u32, data: &[u8]) -> Vec<u8> {
    let mut payload = 0u32.to_le_bytes().to_vec(); // sequence
    payload.extend_from_slice(&opcode.to_le_bytes());
    payload.extend_from_slice(data);
    message(0xF7B1, &payload)
}

/// A line for a chat channel, as the retail client sends it.
fn channel_chat(channel: u32, context: u32, text: &str, claimed_speaker: u32) -> Vec<u8> {
    let mut body = Vec::new();
    for value in [context, 2, 2, channel] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    let mut wide = Cursor::new(Vec::new());
    write_wstring(&mut wide, text).unwrap();
    body.extend_from_slice(&wide.into_inner());
    // Channels that everyone can join have the number of their type.
    let kind = if channel <= 10 { channel } else { 0 };
    for value in [12, claimed_speaker, 0, kind] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    let size = body.len() as u32;
    // Request, by room ID, and what the client's networking adds
    let mut payload = Vec::new();
    for value in [size + 32, 3, 2, 1, 0, 1, 0, 0, size] {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    message(TURBINE_CHAT, &[payload, body].concat())
}

// ---------- harness ----------

/// What a client is told about fellowships, and what it hears.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Full(Box<Fellowship>),
    Fellow(Box<FellowshipUpdateFellow>),
    UpdateDone,
    Quit(u32),
    Dismiss(u32),
    Disband,
    Invite(u32, String),
    InviteDone(u32),
    /// Fellowship chat: who said it, and what.
    Chat(String, String),
    /// Local chat: the ID and name of who said it, and what.
    Speech(u32, String, String),
    Emote(u32, String, String),
    SoulEmote(u32, String, String),
    /// A tell: the ID and name of who sent it, the ID of who it's for, and
    /// what it says.
    Tell(u32, String, u32, String),
    /// A line in a chat channel: which one, the ID and name of who said it,
    /// and what.
    Channel(u32, u32, String, String),
    /// The answer to a line that this player sent: its context.
    ChannelDone(u32),
    /// What the client shows for a tell that this player sent.
    Told(String),
    /// Everyone that this player squelched, and the kinds of messages that
    /// they don't want from anyone.
    Squelches(Vec<Squelched>, u32),
    /// The options at login, which include one bit for each chat channel.
    Options(u32),
    /// Whether this player is away from the keyboard.
    Afk(bool),
    Error(u32),
    ErrorAbout(u32, String),
    Text(String),
    /// Text of another kind than the usual one, which gives it another color.
    ColoredText(u32, String),
}

#[derive(Clone, Debug, PartialEq)]
struct Squelched {
    id: u32,
    name: String,
    /// One bit for each kind of message.
    kinds: u32,
    account: bool,
}

/// Reads the game events out of a client's datagrams.
#[derive(Default)]
struct Inbox {
    partial: HashMap<u32, Vec<u8>>,
}

impl Inbox {
    fn read(&mut self, datagrams: Vec<Vec<u8>>) -> Vec<Seen> {
        let mut seen = Vec::new();
        for datagram in datagrams {
            let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
            let mut rest = if flags & 4 == 0 { &[] } else { &datagram[20..] };
            while !rest.is_empty() {
                let u16_at = |at: usize| u16::from_le_bytes([rest[at], rest[at + 1]]);
                let sequence = u32::from_le_bytes(rest[..4].try_into().unwrap());
                let (count, size, index) = (u16_at(8), u16_at(10) as usize, u16_at(12));
                let data = self.partial.entry(sequence).or_default();
                data.extend_from_slice(&rest[16..size]); // The server sends them in order
                if index + 1 == count {
                    let data = self.partial.remove(&sequence).unwrap();
                    seen.extend(Self::event(&data));
                }
                rest = &rest[size..];
            }
        }
        seen
    }

    fn event(message: &[u8]) -> Option<Seen> {
        let mut reader = Cursor::new(message);
        match read_u32(&mut reader).unwrap() {
            0xF7B0 => {}
            0xF7E0 => {
                let text = read_string(&mut reader).unwrap();
                return Some(match read_u32(&mut reader).unwrap() {
                    0 => Seen::Text(text),
                    4 => Seen::Told(text),
                    kind => Seen::ColoredText(kind, text),
                });
            }
            TURBINE_CHAT => {
                let mut u32s = |count| -> Vec<u32> {
                    let mut next = || read_u32(&mut reader).unwrap();
                    (0..count).map(|_| next()).collect()
                };
                let header = u32s(9);
                let rest = message.len() as u32 - 40;
                assert_eq!((header[0], header[8]), (rest + 32, rest), "sizes");
                assert_eq!(header[2], 1, "dispatch type");
                let seen = match header[1] {
                    1 => {
                        let channel = u32s(1)[0];
                        let name = read_wstring(&mut reader).unwrap();
                        let text = read_wstring(&mut reader).unwrap();
                        let [size, id, result, kind] =
                            std::array::from_fn(|_| read_u32(&mut reader).unwrap());
                        assert_eq!((size, result, kind), (12, 0, channel));
                        Seen::Channel(channel, id, name, text)
                    }
                    5 => {
                        let answer = u32s(4);
                        assert_eq!(answer[1..], [2, 2, 0]);
                        Seen::ChannelDone(answer[0])
                    }
                    other => panic!("unexpected blob type {other}"),
                };
                assert_eq!(reader.position(), message.len() as u64, "{seen:?}");
                return Some(seen);
            }
            0x2D1 => {
                reader.set_position(5); // opcode, sequence
                assert_eq!(read_u32(&mut reader).unwrap(), 110, "property");
                let value = read_u32(&mut reader).unwrap();
                assert_eq!(reader.position(), message.len() as u64);
                return Some(Seen::Afk(value == 1));
            }
            0x2BB => {
                let text = read_string(&mut reader).unwrap();
                let name = read_string(&mut reader).unwrap();
                let id = read_u32(&mut reader).unwrap();
                assert_eq!(read_u32(&mut reader).unwrap(), 2, "speech");
                return Some(Seen::Speech(id, name, text));
            }
            opcode @ (0x1E0 | 0x1E2) => {
                let id = read_u32(&mut reader).unwrap();
                let name = read_string(&mut reader).unwrap();
                let text = read_string(&mut reader).unwrap();
                return Some(match opcode {
                    0x1E0 => Seen::Emote(id, name, text),
                    _ => Seen::SoulEmote(id, name, text),
                });
            }
            _ => return None,
        }
        reader.set_position(12); // recipient, sequence
        let opcode = read_u32(&mut reader).unwrap();
        let seen = match opcode {
            0x13 => {
                let description = &message[16..];
                let mut reader = Cursor::new(description);
                let login = LoginPlayerDescription::read(&mut reader).unwrap();
                assert_eq!(reader.position(), description.len() as u64);
                return Some(Seen::Options(login.player_module.option_flags.unwrap()));
            }
            0x2BE => Seen::Full(Box::new(
                FellowshipFullUpdate::read(&mut reader).unwrap().fellowship,
            )),
            0x2C0 => Seen::Fellow(Box::new(FellowshipUpdateFellow::read(&mut reader).unwrap())),
            0x1C9 => Seen::UpdateDone,
            0xA3 => Seen::Quit(read_u32(&mut reader).unwrap()),
            0xA4 => Seen::Dismiss(read_u32(&mut reader).unwrap()),
            0x2BF => Seen::Disband,
            0x274 | 0x276 => {
                assert_eq!(read_u32(&mut reader).unwrap(), FELLOWSHIP_CONFIRMATION);
                let context = read_u32(&mut reader).unwrap();
                match opcode {
                    0x274 => Seen::Invite(context, read_string(&mut reader).unwrap()),
                    _ => Seen::InviteDone(context),
                }
            }
            CHANNEL_BROADCAST => {
                let chat = CommunicationChannelBroadcast::read(&mut reader).unwrap();
                assert_eq!(chat.channel, Channel::FELLOW);
                Seen::Chat(chat.sender_name, chat.message)
            }
            0x2BD => {
                let text = read_string(&mut reader).unwrap();
                let name = read_string(&mut reader).unwrap();
                let [from, to, kind, secret_flags] =
                    std::array::from_fn(|_| read_u32(&mut reader).unwrap());
                assert_eq!((kind, secret_flags), (3, 0));
                Seen::Tell(from, name, to, text)
            }
            0x1F4 => {
                assert_eq!(read_u32(&mut reader).unwrap(), 0, "squelched accounts");
                let header = read_u32(&mut reader).unwrap();
                assert_eq!(header >> 16, 32, "buckets");
                let squelched = (0..header & 0xFFFF).map(|_| {
                    let mut next = || read_u32(&mut reader).unwrap();
                    let (id, count, kinds) = (next(), next(), next());
                    assert_eq!((count, [next(), next(), next()]), (4, [kinds; 3]));
                    Squelched {
                        id,
                        name: read_string(&mut reader).unwrap(),
                        kinds,
                        account: read_u32(&mut reader).unwrap() == 1,
                    }
                });
                let squelched = squelched.collect();
                let mut next = || read_u32(&mut reader).unwrap();
                let filter = match next() {
                    0 => 0,
                    count => {
                        assert_eq!(count, 1, "filters");
                        next()
                    }
                };
                assert_eq!([next(), next()], [0; 2], "no name or account");
                Seen::Squelches(squelched, filter)
            }
            0x28A => Seen::Error(read_u32(&mut reader).unwrap()),
            0x28B => {
                let code = read_u32(&mut reader).unwrap();
                Seen::ErrorAbout(code, read_string(&mut reader).unwrap())
            }
            _ => return None,
        };
        assert_eq!(reader.position(), message.len() as u64, "{seen:?}");
        Some(seen)
    }
}

/// A server that several players can connect to.
struct Server {
    store: Arc<dyn Store>,
    now: Arc<AtomicU64>,
    world: Arc<World>,
}

impl Server {
    fn new() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
            now: Arc::new(AtomicU64::new(1_700_000_000)),
            world: Arc::new(World::new()),
        }
    }

    fn wait(&self, seconds: u64) {
        self.now.fetch_add(seconds, Ordering::Relaxed);
    }

    fn now(&self) -> f64 {
        self.now.load(Ordering::Relaxed) as f64
    }

    fn connect(&self) -> Connection {
        let now = self.now.clone();
        Connection::new(
            move || now.load(Ordering::Relaxed) as f64,
            |_| {},
            self.store.clone(),
        )
        .with_world(self.world.clone())
    }

    /// Log in and enter the world as the account's first character, whom others can invite.
    async fn enter(&self, account: &str) -> Player {
        let mut player = self.log_in(account).await;
        player.enter(account).await;
        assert_eq!(player.set_option(IGNORE_INVITATIONS, false).await, []);
        player
    }

    /// Enter the world as another character of an account that has one.
    async fn enter_as(&self, account: &str, name: &str) -> Player {
        let mut player = self.log_in(account).await;
        let setup = CharacterSetup::default();
        let added = self.store.add_character(account, name, setup, 0.0).await;
        let Ok(AddCharacter::Added(id)) = added else {
            panic!("{added:?}");
        };
        player.id = id;
        player.name = name.to_string();
        player.enter(account).await;
        player
    }

    /// Log in without entering the world.
    async fn log_in(&self, account: &str) -> Player {
        let mut player = Player {
            conn: self.connect(),
            sealer: PacketSealer::default(),
            id: 0,
            name: account.to_string(),
            inbox: Inbox::default(),
        };
        player.send(login_request(account)).await;
        if self
            .store
            .list_characters(account)
            .await
            .unwrap()
            .is_empty()
        {
            // It has the same name as the account.
            let setup = CharacterSetup::default();
            let added = self.store.add_character(account, account, setup, 0.0);
            assert!(matches!(added.await, Ok(AddCharacter::Added(_))));
        }
        player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
        player.send(message(0xF7E6, &[])).await;
        player.send(message(0xF7C8, &[])).await;
        player.id = self.store.list_characters(account).await.unwrap()[0].id;
        player
    }
}

struct Player {
    conn: Connection,
    sealer: PacketSealer,
    id: u32,
    name: String,
    inbox: Inbox,
}

impl Player {
    async fn send(&mut self, datagram: Vec<u8>) -> Vec<Seen> {
        let mut datagrams = vec![datagram];
        if datagrams[0].len() > 1024 {
            // More than fits in a packet. Send each fragment in its own.
            let fragments = datagrams[0][20..].chunks(16 + 448);
            datagrams = fragments.map(|fragment| packet(4, fragment)).collect();
        }
        let mut replies = Vec::new();
        for datagram in datagrams {
            let datagram = self.sealer.seal(&datagram);
            replies.extend(self.conn.handle_datagram(&datagram).await);
        }
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        self.inbox.read(replies)
    }

    /// Enter the world, once logged in.
    async fn enter(&mut self, account: &str) -> Vec<Seen> {
        let data = [&self.id.to_le_bytes()[..], &string_bytes(account)].concat();
        self.send(message(0xF657, &data)).await
    }

    /// Squelch one kind of message from a character, or stop doing so.
    async fn squelch(&mut self, add: bool, id: u32, name: &str, kind: u32) -> Vec<Seen> {
        let mut data = [u32::from(add), id].map(u32::to_le_bytes).concat();
        data.extend_from_slice(&string_bytes(name));
        data.extend_from_slice(&kind.to_le_bytes());
        self.send(game_action(SQUELCH_CHARACTER, &data)).await
    }

    async fn set_option(&mut self, option: u32, on: bool) -> Vec<Seen> {
        let data = [option, on.into()].map(u32::to_le_bytes).concat();
        self.send(game_action(SET_OPTION, &data)).await
    }

    /// Send all options, with these in the second set.
    async fn set_options(&mut self, options: u32) -> Vec<Seen> {
        self.set_all_options(0, options).await
    }

    async fn set_all_options(&mut self, first: u32, options: u32) -> Vec<Seen> {
        let mut data = vec![0x40 | 0x20 | 0x400, first]; // What's there, and the first set
        data.extend([0; 8]); // Spell tabs
        data.extend([0x3FFF, options]); // Spellbook filters
        let data: Vec<u8> = data.into_iter().flat_map(u32::to_le_bytes).collect();
        self.send(game_action(SET_OPTIONS, &data)).await
    }

    /// Whether this player gets what `speaker` says in a chat channel.
    async fn hears(&mut self, speaker: &mut Player, channel: u32) -> bool {
        self.pushed();
        let id = speaker.id;
        speaker.send(channel_chat(channel, 1, "Hi", id)).await;
        !self.pushed().is_empty()
    }

    async fn set_afk_message(&mut self, text: &str) -> Vec<Seen> {
        self.send(game_action(SET_AFK_MESSAGE, &string_bytes(text)))
            .await
    }

    /// Squelch one kind of message from everyone, or stop doing so.
    async fn filter(&mut self, add: bool, kind: u32) -> Vec<Seen> {
        let data = [add.into(), kind].map(u32::to_le_bytes).concat();
        self.send(game_action(FILTER, &data)).await
    }

    async fn squelch_account(&mut self, add: bool, name: &str) -> Vec<Seen> {
        let data = [&u32::from(add).to_le_bytes()[..], &string_bytes(name)].concat();
        self.send(game_action(SQUELCH_ACCOUNT, &data)).await
    }

    /// What the server sends without being asked. Polls once and gives up.
    fn pushed(&mut self) -> Vec<Seen> {
        let next = pin!(self.conn.next_push());
        match next.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(datagrams) => self.inbox.read(datagrams),
            Poll::Pending => Vec::new(),
        }
    }

    /// Put experience into a vital.
    async fn train(&mut self, vital: u32, amount: u32) -> Vec<Seen> {
        let data = [vital, amount].map(u32::to_le_bytes).concat();
        self.send(game_action(0x44, &data)).await
    }

    /// A game action whose data is one number.
    async fn act(&mut self, opcode: u32, value: u32) -> Vec<Seen> {
        self.send(game_action(opcode, &value.to_le_bytes())).await
    }

    async fn recruit(&mut self, target: u32) -> Vec<Seen> {
        self.act(RECRUIT, target).await
    }

    async fn confirm(&mut self, kind: u32, context: u32, accept: bool) -> Vec<Seen> {
        let data = [kind, context, accept.into()]
            .map(u32::to_le_bytes)
            .concat();
        self.send(game_action(CONFIRMATION_RESPONSE, &data)).await
    }

    async fn answer(&mut self, context: u32, accept: bool) -> Vec<Seen> {
        self.confirm(FELLOWSHIP_CONFIRMATION, context, accept).await
    }

    /// Get this player into `inviter`'s fellowship.
    async fn join(&mut self, inviter: &mut Player) {
        let context = self.invited_by(inviter).await;
        only_update(&self.answer(context, true).await);
        assert_eq!(joined(&inviter.pushed()), self.id);
    }

    async fn invited_by(&mut self, inviter: &mut Player) -> u32 {
        assert_eq!(inviter.recruit(self.id).await, []);
        match &self.pushed()[..] {
            [Seen::Invite(context, name)] if *name == inviter.name => *context,
            other => panic!("expected an invitation: {other:?}"),
        }
    }

    async fn say(&mut self, channel: u32, text: &str) -> Vec<Seen> {
        let mut data = channel.to_le_bytes().to_vec();
        data.extend_from_slice(&string_bytes(text));
        self.send(game_action(CHANNEL_BROADCAST, &data)).await
    }

    async fn tell(&mut self, target: &str, text: &str) -> Vec<Seen> {
        let data = [string_bytes(text), string_bytes(target)].concat();
        self.send(game_action(TELL, &data)).await
    }

    async fn tell_id(&mut self, target: u32, text: &str) -> Vec<Seen> {
        let data = [&string_bytes(text)[..], &target.to_le_bytes()].concat();
        self.send(game_action(TELL_BY_ID, &data)).await
    }

    async fn create(&mut self, name: &str) -> Vec<Seen> {
        let mut data = string_bytes(name);
        data.extend_from_slice(&1u32.to_le_bytes()); // share XP
        self.send(game_action(CREATE, &data)).await
    }
}

/// A fellowship of three, whose leader is the first one.
async fn fellowship_of_three(server: &Server) -> [Player; 3] {
    let mut leader = server.enter("leader").await;
    let mut second = server.enter("second").await;
    let mut third = server.enter("third").await;
    leader.create("Roadhouse").await;
    second.join(&mut leader).await;
    third.join(&mut leader).await;
    assert_eq!(joined(&second.pushed()), third.id);
    [leader, second, third]
}

/// The ID of the player who joined, which is all that `seen` is about.
fn joined(seen: &[Seen]) -> u32 {
    match seen {
        [Seen::Fellow(update)] if update.update_type == FellowUpdateType::FullUpdate => {
            update.object_id.0
        }
        other => panic!("expected that someone joined: {other:?}"),
    }
}

/// The updates about vitals in `seen`, which has nothing else: whose they are,
/// and their maximums.
fn vitals(seen: &[Seen]) -> Vec<(u32, [u32; 3])> {
    let updates = seen.iter().map(|seen| match seen {
        Seen::Fellow(update) if update.update_type == FellowUpdateType::UpdateVitals => {
            let fellow = &update.fellow;
            let maximums = [fellow.max_health, fellow.max_stamina, fellow.max_mana];
            (update.object_id.0, maximums)
        }
        other => panic!("expected vitals: {other:?}"),
    });
    updates.collect()
}

fn member_ids(fellowship: &Fellowship) -> Vec<u32> {
    let mut ids: Vec<u32> = fellowship.members.table.keys().map(|id| id.0).collect();
    ids.sort();
    ids
}

fn only_update(seen: &[Seen]) -> &Fellowship {
    let mut updates = seen.iter().filter_map(|seen| match seen {
        Seen::Full(fellowship) => Some(fellowship),
        _ => None,
    });
    let update = updates
        .next()
        .unwrap_or_else(|| panic!("no update: {seen:?}"));
    assert!(updates.next().is_none(), "several updates: {seen:?}");
    update
}

// ---------- tests ----------

#[tokio::test]
async fn creating_a_fellowship_makes_you_its_leader() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;

    let seen = leader.create(" Roadhouse ").await;
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[1], Seen::UpdateDone);
    let fellowship = only_update(&seen);
    assert_eq!(fellowship.name, "Roadhouse");
    assert_eq!(fellowship.leader_id, ObjectId(leader.id));
    assert!(fellowship.share_xp);
    assert!(!fellowship.open);
    assert!(!fellowship.locked);
    assert_eq!(fellowship.members.table.len(), 1);
    let fellow = &fellowship.members.table[&ObjectId(leader.id)];
    assert_eq!(fellow.name, "leader");
    assert_eq!(fellow.level, 2, "after the welcome experience");
    assert_eq!((fellow.current_health, fellow.max_health), (50, 55));
    assert_eq!((fellow.current_mana, fellow.max_mana), (50, 60));
}

#[tokio::test]
async fn hostile_names_are_refused() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    for name in ["", "   ", "tab\there", &"x".repeat(33)] {
        assert_eq!(
            player.create(name).await,
            [Seen::Error(NAME_NOT_PERMITTED)],
            "{name:?}"
        );
    }

    // Lengths that don't match the data, and truncated actions.
    let long_form = [&(-1i16).to_le_bytes()[..], &i32::MAX.to_le_bytes()].concat();
    let lying = [&i16::MAX.to_le_bytes()[..], b"ab"].concat();
    let no_flag = string_bytes("Fine");
    for data in [&[][..], &[5], &long_form, &lying, &no_flag] {
        assert_eq!(player.send(game_action(CREATE, data)).await, []);
    }
    assert_eq!(only_update(&player.create("Fine").await).name, "Fine");
}

#[tokio::test]
async fn players_join_by_accepting_an_invitation() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    leader.create("Roadhouse").await;

    let context = friend.invited_by(&mut leader).await;
    assert_eq!(leader.pushed(), [], "nothing happens without consent");
    // Answers to other questions aren't answers to this one.
    assert_eq!(friend.confirm(1, context, true).await, []);

    let seen = friend.answer(context, true).await;
    assert_eq!(member_ids(only_update(&seen)), [leader.id, friend.id]);
    assert_eq!(only_update(&seen).leader_id, ObjectId(leader.id));
    assert_eq!(joined(&leader.pushed()), friend.id);

    // An invitation works once.
    assert_eq!(friend.answer(context, true).await, [Seen::Error(TIMED_OUT)]);
    assert_eq!(leader.pushed(), []);
}

#[tokio::test]
async fn declining_tells_the_inviter() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    leader.create("Roadhouse").await;

    let context = friend.invited_by(&mut leader).await;
    assert_eq!(friend.answer(context, false).await, []);
    let declined = "friend has declined your offer of fellowship.";
    assert_eq!(leader.pushed(), [text(declined)]);

    // They can be asked again right away, as in retail.
    friend.join(&mut leader).await;
}

#[tokio::test]
async fn invitations_expire() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    leader.create("Roadhouse").await;
    let late = text("You waited too long to confirm the fellowship offered by leader.");
    let silence = [text("friend did not respond to your offer of fellowship.")];

    let context = friend.invited_by(&mut leader).await;
    server.wait(14);
    server.world.expire(server.now());
    assert_eq!((friend.pushed(), leader.pushed()), (vec![], vec![]));
    server.wait(1);
    let done = Seen::InviteDone(context);
    assert_eq!(
        friend.answer(context, true).await,
        [late.clone(), done, Seen::Error(TIMED_OUT)]
    );
    assert_eq!(leader.pushed(), silence);
    // The host can also expire them without anyone doing anything.
    let context = friend.invited_by(&mut leader).await;
    server.wait(15);
    server.world.expire(server.now());
    assert_eq!(friend.pushed(), [late, Seen::InviteDone(context)]);
    assert_eq!(leader.pushed(), silence);
}

#[tokio::test]
async fn an_inviter_asks_one_player_at_a_time() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    let mut other = server.enter("other").await;
    leader.create("Roadhouse").await;

    let context = friend.invited_by(&mut leader).await;
    for id in [friend.id, other.id] {
        assert_eq!(leader.recruit(id).await, [Seen::Error(TOO_BUSY)]);
    }
    assert_eq!((friend.pushed(), other.pushed()), (vec![], vec![]));
    friend.answer(context, true).await;
    leader.pushed();
    other.join(&mut leader).await;
}

#[tokio::test]
async fn whoever_accepts_all_invitations_is_not_asked() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut friend = server.enter("friend").await;
    friend.set_option(ACCEPT_INVITATIONS, true).await;
    leader.pushed();

    let seen = leader.recruit(friend.id).await;
    assert_eq!(joined(&seen), friend.id);
    let seen = friend.pushed();
    assert_eq!(member_ids(only_update(&seen)), [leader.id, friend.id]);
    assert!(!seen.iter().any(|it| matches!(it, Seen::Invite(..))));

    // They still do when they come back.
    drop(friend);
    let mut friend = server.log_in("friend").await;
    friend.enter("friend").await;
    leader.pushed();
    assert_eq!(joined(&leader.recruit(friend.id).await), friend.id);

    // Ignoring all of them comes first.
    friend.act(QUIT, 0).await;
    friend.set_option(IGNORE_INVITATIONS, true).await;
    leader.pushed();
    let refusal = [text("friend is not accepting Fellowship requests.")];
    assert_eq!(leader.recruit(friend.id).await, refusal);

    // They're asked again once they turn it off.
    friend.set_option(IGNORE_INVITATIONS, false).await;
    friend.set_option(ACCEPT_INVITATIONS, false).await;
    friend.pushed();
    friend.invited_by(&mut leader).await;
}

#[tokio::test]
async fn all_options_at_once_cover_invitations() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut friend = server.enter("friend").await;
    leader.pushed();
    friend.act(LOGIN_COMPLETE, 0).await;
    let accept = CharacterOptions1::AUTO_ACCEPT_FELLOW_REQUEST;
    friend.set_all_options(accept.bits(), 0).await;
    assert_eq!(joined(&leader.recruit(friend.id).await), friend.id);
}

#[tokio::test]
async fn whoever_is_doing_something_cannot_be_invited() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut friend = server.enter("friend").await;
    friend.set_option(ACCEPT_INVITATIONS, true).await;
    friend.act(LOGIN_COMPLETE, 0).await;
    leader.pushed();

    // It takes them a while to recall to the lifestone.
    friend.send(game_action(RECALL, &[])).await;
    leader.pushed();
    assert_eq!(leader.recruit(friend.id).await, [text("friend is busy.")]);
    assert_eq!(leader.recruit(friend.id).await, [text("friend is busy.")]);

    server.wait(16);
    friend.conn.wake().await;
    assert_eq!(joined(&leader.recruit(friend.id).await), friend.id);
}

#[tokio::test]
async fn whoever_is_dying_or_leaving_cannot_be_invited() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut friend = server.enter("friend").await;
    friend.set_option(ACCEPT_INVITATIONS, true).await;
    friend.act(LOGIN_COMPLETE, 0).await;
    let busy = [text("friend is busy.")];

    // They say five lines, 3 seconds apart, then die, and are back a moment later.
    friend.send(game_action(DIE, &[])).await;
    for second in 0..=15 {
        leader.pushed();
        assert_eq!(leader.recruit(friend.id).await, busy, "{second}");
        server.wait(1);
        server.world.expire(server.now());
        friend.pushed();
    }
    server.wait(5);
    server.world.expire(server.now());
    friend.pushed();
    leader.pushed();
    assert_eq!(joined(&leader.recruit(friend.id).await), friend.id);
    friend.act(QUIT, 0).await;
    leader.pushed();

    friend.send(message(LOG_OFF, &[])).await;
    leader.pushed();
    assert_eq!(leader.recruit(friend.id).await, busy);
}

#[tokio::test]
async fn recruiting_has_rules() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    let mut other = server.enter("other").await;
    assert_eq!(
        leader.recruit(friend.id).await,
        [Seen::Error(NOT_IN_A_FELLOWSHIP)]
    );
    leader.create("Roadhouse").await;
    other.create("Rivals").await;

    let unavailable = [Seen::Text("That player isn't available.".into())];
    assert_eq!(leader.recruit(0xDEAD).await, unavailable);
    assert_eq!(
        leader.recruit(other.id).await,
        [Seen::Text(
            "other is already a member of a Fellowship.".into()
        )]
    );
    assert_eq!(leader.recruit(leader.id).await.len(), 1);

    let context = friend.invited_by(&mut leader).await;
    assert_eq!(other.recruit(friend.id).await, [text("friend is busy.")]);
    // Someone else's invitation is no use.
    let mut thief = server.enter("thief").await;
    assert_eq!(thief.answer(context, true).await, [Seen::Error(TIMED_OUT)]);
    only_update(&friend.answer(context, true).await);
    leader.pushed();
    assert_eq!(
        leader.recruit(friend.id).await,
        [Seen::Text("friend is already in your fellowship.".into())]
    );
    assert_eq!(friend.pushed(), []);

    // The fellowship is closed, so only its leader can recruit.
    assert_eq!(
        friend.recruit(thief.id).await,
        [Seen::Error(MUST_BE_LEADER)]
    );
    assert_eq!(thief.pushed(), []);
}

#[tokio::test]
async fn new_characters_ignore_invitations() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut friend = server.log_in("friend").await;
    friend.enter("friend").await;
    leader.pushed();
    let refusal = [Seen::Text(
        "friend is not accepting Fellowship requests.".into(),
    )];
    assert_eq!(leader.recruit(friend.id).await, refusal);
    assert_eq!(friend.pushed(), []);

    // They can be invited once they want that, also after they come back.
    friend.set_option(IGNORE_INVITATIONS, false).await;
    let context = friend.invited_by(&mut leader).await;
    friend.answer(context, false).await;
    drop(friend);
    let mut friend = server.log_in("friend").await;
    friend.enter("friend").await;
    leader.pushed();
    let context = friend.invited_by(&mut leader).await;
    only_update(&friend.answer(context, true).await);

    // Whoever ignores them doesn't tell whether they're in a fellowship.
    friend.set_option(IGNORE_INVITATIONS, true).await;
    leader.pushed();
    assert_eq!(leader.recruit(friend.id).await, refusal);
}

#[tokio::test]
async fn two_players_cannot_both_take_the_last_place() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    leader.create("Roadhouse").await;
    let mut members = Vec::new();
    for i in 0..7 {
        let mut member = server.enter(&format!("member-{i}")).await;
        member.join(&mut leader).await;
        members.push(member);
    }
    let mut first = server.enter("first").await;
    let mut second = server.enter("second").await;
    // Each inviter waits for an answer, but any member can invite others.
    leader.act(CHANGE_OPENNESS, 1).await;
    leader.pushed();
    members[0].pushed();
    let first_context = first.invited_by(&mut leader).await;
    let second_context = second.invited_by(&mut members[0]).await;

    let seen = first.answer(first_context, true).await;
    assert_eq!(only_update(&seen).members.table.len(), 9);
    assert_eq!(
        second.answer(second_context, true).await,
        [Seen::Error(FULL)]
    );
    assert_eq!(joined(&leader.pushed()), first.id);
    assert_eq!(leader.recruit(second.id).await, [Seen::Error(FULL)]);
}

#[tokio::test]
async fn the_longest_standing_member_succeeds_a_leader_who_quits() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;

    assert_eq!(leader.act(QUIT, 0).await[0], Seen::Quit(leader.id));
    let seen = second.pushed();
    assert_eq!(third.pushed(), seen);
    assert_eq!(
        seen[..2],
        [
            Seen::Quit(leader.id),
            Seen::ErrorAbout(NOW_LEADER, "second".into())
        ]
    );
    let left = only_update(&seen);
    assert_eq!(left.leader_id, ObjectId(second.id));
    assert_eq!(member_ids(left), [second.id, third.id]);

    // Nobody else takes over when an ordinary member leaves.
    third.act(QUIT, 0).await;
    let seen = second.pushed();
    assert_eq!(seen[0], Seen::Quit(third.id));
    assert_eq!(seen.len(), 2);
    assert_eq!(second.act(QUIT, 0).await[0], Seen::Quit(second.id));
    assert_eq!(
        second.act(QUIT, 0).await,
        [Seen::Error(NOT_IN_A_FELLOWSHIP)]
    );
    // They can all start over.
    leader.create("Again").await;
    second.join(&mut leader).await;
}

#[tokio::test]
async fn only_the_leader_can_disband() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;

    assert_eq!(second.act(QUIT, 1).await, [Seen::Error(MUST_BE_LEADER)]);
    let ended = [
        Seen::Disband,
        text("You no longer have permission to loot anyone else's kills."),
    ];
    assert_eq!(leader.act(QUIT, 1).await, ended);
    assert_eq!(second.pushed(), ended);
    assert_eq!(third.pushed(), ended);
    assert_eq!(
        leader.act(QUIT, 1).await,
        [Seen::Error(NOT_IN_A_FELLOWSHIP)]
    );
}

#[tokio::test]
async fn only_the_leader_can_dismiss_and_only_members() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    let mut rival = server.enter("rival").await;
    rival.create("Rivals").await;

    assert_eq!(
        second.act(DISMISS, third.id).await,
        [Seen::Error(MUST_BE_LEADER)]
    );
    assert_eq!(
        rival.act(DISMISS, third.id).await,
        [Seen::Text("That player isn't in your fellowship.".into())]
    );
    for target in [rival.id, leader.id, 0xDEAD] {
        let seen = leader.act(DISMISS, target).await;
        assert!(matches!(seen[..], [Seen::Text(_)]), "{seen:?}");
    }

    let seen = leader.act(DISMISS, third.id).await;
    assert_eq!(seen[0], Seen::Dismiss(third.id));
    assert_eq!(member_ids(only_update(&seen)), [leader.id, second.id]);
    assert_eq!(second.pushed(), seen);
    assert_eq!(third.pushed()[0], Seen::Dismiss(third.id));
    assert_eq!(rival.pushed(), []);
}

#[tokio::test]
async fn any_member_of_an_open_fellowship_can_recruit() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    let mut fourth = server.enter("fourth").await;

    assert_eq!(
        second.act(CHANGE_OPENNESS, 1).await,
        [Seen::Error(MUST_BE_LEADER)]
    );
    let seen = leader.act(CHANGE_OPENNESS, 1).await;
    assert_eq!(seen[0], Seen::ErrorAbout(NOW_OPEN, "Roadhouse".into()));
    assert!(only_update(&seen).open);
    assert_eq!(second.pushed(), seen);
    assert_eq!(third.pushed(), seen);

    fourth.join(&mut second).await;
    assert_eq!(leader.pushed().len(), 1);

    // Closing it also stops an invitation that's still pending.
    let mut fifth = server.enter("fifth").await;
    let context = fifth.invited_by(&mut fourth).await;
    let seen = leader.act(CHANGE_OPENNESS, 0).await;
    assert_eq!(seen[0], Seen::ErrorAbout(NOW_CLOSED, "Roadhouse".into()));
    assert_eq!(fifth.answer(context, true).await, [Seen::Error(TIMED_OUT)]);
}

#[tokio::test]
async fn a_leader_can_pass_leadership_on() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;

    assert_eq!(
        second.act(ASSIGN_NEW_LEADER, second.id).await,
        [Seen::Error(MUST_BE_LEADER)]
    );
    let seen = leader.act(ASSIGN_NEW_LEADER, third.id).await;
    assert_eq!(seen[0], Seen::ErrorAbout(PASSED_LEADERSHIP, "third".into()));
    assert_eq!(only_update(&seen).leader_id, ObjectId(third.id));
    for member in [&mut second, &mut third] {
        let told = member.pushed();
        assert_eq!(told[0], Seen::ErrorAbout(NOW_LEADER, "third".into()));
        assert_eq!(told[1..], seen[1..]);
    }
    assert_eq!(leader.act(QUIT, 1).await, [Seen::Error(MUST_BE_LEADER)]);
}

#[tokio::test]
async fn members_can_ask_for_an_update() {
    let server = Server::new();
    let [mut leader, mut second, _third] = fellowship_of_three(&server).await;
    let mut outsider = server.enter("outsider").await;

    let seen = second.act(UPDATE_REQUEST, 1).await;
    assert_eq!(only_update(&seen).members.table.len(), 3);
    assert_eq!(second.act(UPDATE_REQUEST, 0).await, []);
    assert_eq!(leader.pushed(), []);
    assert_eq!(outsider.act(UPDATE_REQUEST, 1).await, []);
}

#[tokio::test]
async fn an_invitation_is_only_for_the_fellowship_it_was_sent_for() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    leader.create("Bait").await;
    let context = friend.invited_by(&mut leader).await;
    leader.act(QUIT, 1).await;
    leader.create("Switch").await;

    assert_eq!(friend.pushed(), [Seen::InviteDone(context)]);
    assert_eq!(friend.answer(context, true).await, [Seen::Error(TIMED_OUT)]);
    assert_eq!(leader.pushed(), []);
}

#[tokio::test]
async fn a_dismissed_member_cannot_bring_anyone_in() {
    let server = Server::new();
    let [mut leader, mut second, _third] = fellowship_of_three(&server).await;
    let mut friend = server.enter("friend").await;
    leader.act(CHANGE_OPENNESS, 1).await;
    second.pushed();
    let context = friend.invited_by(&mut second).await;
    leader.act(DISMISS, second.id).await;

    assert_eq!(friend.pushed(), [Seen::InviteDone(context)]);
    assert_eq!(friend.answer(context, true).await, [Seen::Error(TIMED_OUT)]);
}

#[tokio::test]
async fn disconnecting_leaves_the_fellowship() {
    let server = Server::new();
    let [mut leader, mut second, third] = fellowship_of_three(&server).await;
    let mut friend = server.enter("friend").await;
    let context = friend.invited_by(&mut leader).await;

    assert_eq!(leader.send(packet(0x8000, &[])).await, []);
    server.wait(5);
    server.world.expire(server.now());
    let seen = second.pushed();
    assert_eq!(seen[0], Seen::Quit(leader.id));
    assert_eq!(only_update(&seen).leader_id, ObjectId(second.id));
    assert_eq!(friend.pushed(), [Seen::InviteDone(context)]);
    assert_eq!(
        second.recruit(leader.id).await,
        [Seen::Text("That player isn't available.".into())]
    );
    // Nothing that still arrives afterwards counts.
    assert_eq!(leader.create("Ghosts").await, []);
    assert_eq!(leader.pushed(), []);

    // Losing the connection some other way has the same result.
    let id = third.id;
    drop(third);
    assert_eq!(second.pushed()[0], Seen::Quit(id));
}

/// Clients acknowledge the server's last packet in the same datagram.
#[tokio::test]
async fn disconnecting_can_come_with_an_ack() {
    let server = Server::new();
    let [mut leader, mut second, _third] = fellowship_of_three(&server).await;
    leader.send(packet(0x8000 | 0x4000, &[0; 4])).await;
    server.wait(5);
    server.world.expire(server.now());
    assert_eq!(second.pushed().first(), Some(&Seen::Quit(leader.id)));
}

#[tokio::test]
async fn entering_again_replaces_the_old_session() {
    let server = Server::new();
    let [mut old, mut second, _third] = fellowship_of_three(&server).await;

    let mut new = server.enter("leader").await;
    assert_eq!(new.id, old.id);
    assert_eq!(
        new.pushed(),
        [],
        "it isn't told what happened to the old one"
    );
    assert_eq!(second.pushed()[0], Seen::Quit(old.id));
    new.join(&mut second).await;

    // The old session can't do anything in the new one's name.
    let seen = old.act(QUIT, 0).await;
    assert!(matches!(seen[..], [Seen::Text(_)]), "{seen:?}");
    assert_eq!(old.act(QUIT, 0).await, []);
    drop(old);
    assert_eq!(second.pushed(), []);
    assert_eq!(
        only_update(&new.act(UPDATE_REQUEST, 1).await).name,
        "Roadhouse"
    );
}

#[tokio::test]
async fn a_replaced_session_is_told() {
    let server = Server::new();
    let mut old = server.enter("player").await;
    let _new = server.enter("player").await;
    let seen = old.pushed();
    assert!(matches!(seen[..], [Seen::Text(_)]), "{seen:?}");
    assert_eq!(old.pushed(), []);
}

#[tokio::test]
async fn a_client_that_falls_behind_still_ends_up_with_the_latest_state() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    for i in 0..201 {
        leader.act(CHANGE_OPENNESS, (i + 1) % 2).await;
    }
    let mut latest = only_update(&leader.act(UPDATE_REQUEST, 1).await).clone();
    assert!(latest.open);

    let seen = second.pushed();
    assert!(seen.len() < 100, "{} events were kept", seen.len());
    assert_eq!(seen.last(), Some(&Seen::Full(Box::new(latest.clone()))));
    assert_eq!(second.pushed(), []);

    // The same goes for having been thrown out in the meantime.
    leader.act(DISMISS, third.id).await;
    assert_eq!(third.pushed().last(), Some(&Seen::Disband));
    latest.members.table.remove(&ObjectId(third.id));
    latest.members.count = 2;
    assert_eq!(only_update(&second.pushed()), &latest);
}

#[tokio::test]
async fn an_invitation_survives_falling_behind() {
    let server = Server::new();
    let [mut leader, mut second, third] = fellowship_of_three(&server).await;
    let mut inviter = server.enter("inviter").await;
    inviter.create("Rivals").await;
    for i in 0..200 {
        leader.act(CHANGE_OPENNESS, (i + 1) % 2).await;
    }
    leader.act(DISMISS, second.id).await;
    assert_eq!(inviter.recruit(second.id).await, []);

    let seen = second.pushed();
    let [.., Seen::Disband, Seen::Invite(context, _)] = seen[..] else {
        panic!("{:?}", seen.last());
    };
    assert_eq!(
        only_update(&second.answer(context, true).await).name,
        "Rivals"
    );
    drop(third);
}

#[tokio::test]
async fn updates_have_current_vitals() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    player.create("Solo").await;
    let train_health = [1u32, 100].map(u32::to_le_bytes).concat();
    player.send(game_action(0x44, &train_health)).await;
    let seen = player.act(UPDATE_REQUEST, 1).await;
    let fellow = &only_update(&seen).members.table[&ObjectId(player.id)];
    assert_eq!((fellow.current_health, fellow.max_health), (50, 56));

    // Endurance is part of it, too.
    let train_endurance = [2u32, 110].map(u32::to_le_bytes).concat();
    player.send(game_action(0x45, &train_endurance)).await;
    let seen = player.act(UPDATE_REQUEST, 1).await;
    let fellow = &only_update(&seen).members.table[&ObjectId(player.id)];
    assert_eq!((fellow.max_health, fellow.max_stamina), (57, 61));
}

/// Whoever joins gets all of the fellowship, and the others only get the new
/// member.
#[tokio::test]
async fn fellows_are_told_who_joined() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut second = server.enter("second").await;
    let mut third = server.enter("third").await;
    third.train(HEALTH, 100).await;
    leader.create("Roadhouse").await;
    second.join(&mut leader).await;

    let context = third.invited_by(&mut leader).await;
    let seen = third.answer(context, true).await;
    let [Seen::Full(fellowship)] = &seen[..] else {
        panic!("{seen:?}");
    };
    let ids = [leader.id, second.id, third.id];
    assert_eq!(member_ids(fellowship), ids);

    let seen = leader.pushed();
    assert_eq!(second.pushed(), seen);
    let [Seen::Fellow(update)] = &seen[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(update.object_id, ObjectId(third.id));
    assert_eq!(update.update_type, FellowUpdateType::FullUpdate);
    assert_eq!(update.fellow, fellowship.members.table[&update.object_id]);
    assert_eq!(update.fellow.max_health, 56);
}

const HEALTH: u32 = 1;

/// The texts are those in the captures.
#[tokio::test]
async fn fellows_read_whose_kills_they_can_loot() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut second = server.enter("second").await;
    let mut third = server.enter("third").await;
    leader.set_option(SHARE_LOOT, true).await;
    second.act(LOGIN_COMPLETE, 0).await;
    second.set_all_options(SHARE_LOOT_FLAG, 0).await;
    leader.create("Roadhouse").await;
    third.join(&mut leader).await;
    leader.pushed();

    let context = second.invited_by(&mut leader).await;
    let seen = second.answer(context, true).await;
    let flags = only_update(&seen).members.table.iter();
    let sharing = flags.filter(|(_, it)| it.share_loot).map(|(id, _)| id.0);
    let mut sharing: Vec<u32> = sharing.collect();
    sharing.sort();
    assert_eq!(sharing, [leader.id, second.id]);
    let shared = |name| {
        [
            text(&format!(
                "{name} has given you permission to loot his or her kills."
            )),
            text(&format!("{name} may now loot your kills.")),
        ]
    };
    assert_eq!(seen[1..], shared("leader"));
    let seen = leader.pushed();
    assert_eq!(joined(&seen[..1]), second.id);
    assert_eq!(seen[1..], shared("second"));
    assert_eq!(joined(&third.pushed()), second.id);

    let none = text("You no longer have permission to loot anyone else's kills.");
    let expected = [
        Seen::Quit(second.id),
        none.clone(),
        text("leader may no longer loot your kills."),
        text("third does not have permission to loot your kills."),
    ];
    assert_eq!(second.act(QUIT, 0).await, expected);
    let lost = text("You have lost permission to loot the kills of second.");
    assert_eq!(leader.pushed()[..2], [Seen::Quit(second.id), lost]);
    assert!(!third.pushed().iter().any(|it| matches!(it, Seen::Text(_))));

    // It's stored.
    drop(second);
    let mut second = server.log_in("second").await;
    second.enter("second").await;
    let context = second.invited_by(&mut leader).await;
    assert_eq!(second.answer(context, true).await[1..], shared("leader"));
    leader.pushed();
    let seen = leader.act(DISMISS, second.id).await;
    let ended = text("You no longer have permission to loot the kills of second.");
    assert_eq!(seen[..2], [Seen::Dismiss(second.id), ended]);
    third.pushed();
    leader.act(QUIT, 1).await;
    assert_eq!(third.pushed(), [Seen::Disband, none]);
}

/// Only clients that show the fellowship panel need vitals.
#[tokio::test]
async fn open_panels_show_vitals_that_were_raised() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    let mut outsider = server.enter("outsider").await;
    for player in [&mut second, &mut third, &mut outsider] {
        player.act(UPDATE_REQUEST, 1).await;
    }
    third.act(UPDATE_REQUEST, 0).await;

    // The player can be watching, too.
    second.train(HEALTH, 100).await;
    let raised = [(second.id, [56, 60, 60])];
    assert_eq!(vitals(&second.pushed()), raised);
    for player in [&mut leader, &mut third, &mut outsider] {
        assert_eq!(player.pushed(), []);
    }

    // Endurance is part of two of them.
    let train_endurance = [2u32, 110].map(u32::to_le_bytes).concat();
    leader.send(game_action(0x45, &train_endurance)).await;
    assert_eq!(vitals(&second.pushed()), [(leader.id, [56, 61, 60])]);
    // Strength isn't part of any.
    server.wait(60);
    let train_strength = [1u32, 110].map(u32::to_le_bytes).concat();
    leader.send(game_action(0x45, &train_strength)).await;
    assert_eq!(second.pushed(), []);

    // Someone who left doesn't watch anymore, and isn't watched.
    second.act(QUIT, 0).await;
    second.pushed();
    leader.act(UPDATE_REQUEST, 1).await;
    leader.pushed();
    leader.train(HEALTH, 100).await;
    second.train(HEALTH, 100).await;
    assert_eq!(second.pushed(), []);
    assert_eq!(vitals(&leader.pushed()).len(), 1);
}

/// Otherwise, a client could make the server send eight others an update for
/// each of its messages.
#[tokio::test]
async fn raising_vitals_again_and_again_sends_few_updates() {
    let server = Server::new();
    let [mut leader, mut second, _third] = fellowship_of_three(&server).await;
    leader.act(UPDATE_REQUEST, 1).await;
    for _ in 0..10 {
        second.train(HEALTH, 100).await;
    }
    let first = vitals(&leader.pushed());
    assert_eq!(first, [(second.id, [56, 60, 60])]);

    // The rest comes a little later, all at once.
    server.wait(4);
    server.world.expire(server.now());
    assert_eq!(leader.pushed(), []);
    server.wait(1);
    server.world.expire(server.now());
    // By now, others got some stamina back.
    let mut last = vitals(&leader.pushed());
    last.retain(|(id, _)| *id == second.id);
    let seen = leader.act(UPDATE_REQUEST, 1).await;
    let health = only_update(&seen).members.table[&ObjectId(second.id)].max_health;
    assert_eq!(last, [(second.id, [health, 60, 60])]);
    assert!(health > 56);
    // Then they only hear that all of them got some health, stamina and mana back.
    server.wait(60);
    server.world.expire(server.now());
    assert_eq!(vitals(&leader.pushed()).len(), 3);
}

#[tokio::test]
async fn nothing_works_before_entering_the_world() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut early = server.log_in("early").await;
    assert_eq!(early.create("Too soon").await, []);
    assert_eq!(early.pushed(), []);
    leader.create("Roadhouse").await;
    assert_eq!(
        leader.recruit(early.id).await,
        [Seen::Text("That player isn't available.".into())]
    );
}

#[tokio::test]
async fn only_fellows_get_fellowship_chat() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    let mut outsider = server.enter("outsider").await;
    let chat = |sender: &str| [Seen::Chat(sender.into(), "Hello".into())];

    assert_eq!(second.say(FELLOW_CHANNEL, "Hello").await, chat(""));
    assert_eq!(leader.pushed(), chat("second"));
    assert_eq!(third.pushed(), chat("second"));
    assert_eq!(outsider.pushed(), []);

    // Neither an outsider nor someone who left can talk or listen.
    third.act(QUIT, 0).await;
    leader.pushed();
    second.pushed();
    for player in [&mut outsider, &mut third] {
        let refused = [Seen::Error(NOT_IN_A_FELLOWSHIP)];
        assert_eq!(player.say(FELLOW_CHANNEL, "Hello").await, refused);
    }
    leader.say(FELLOW_CHANNEL, "Hello").await;
    assert_eq!(second.pushed(), chat("leader"));
    assert_eq!(third.pushed(), []);

    // Other channels aren't the fellowship's.
    assert_eq!(leader.say(0x0400_0000, "Hello").await, []);
    assert_eq!(second.pushed(), []);
}

#[tokio::test]
async fn everyone_in_the_world_hears_local_chat() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let mut early = server.log_in("early").await;
    type Heard = fn(u32, String, String) -> Seen;
    let seen: [(u32, Heard); 3] = [
        (TALK, Seen::Speech),
        (EMOTE, Seen::Emote),
        (SOUL_EMOTE, Seen::SoulEmote),
    ];
    for (opcode, seen) in seen {
        let expected = [seen(speaker.id, "speaker".into(), "Hello".into())];
        let hello = game_action(opcode, &string_bytes("Hello"));
        assert_eq!(speaker.send(hello.clone()).await, expected);
        assert_eq!(listener.pushed(), expected);
        assert_eq!(early.pushed(), []);

        // Someone who isn't in the world can't talk either.
        assert_eq!(early.send(hello).await, []);
        assert_eq!(listener.pushed(), []);
    }
}

#[tokio::test]
async fn local_chat_has_to_say_something_and_be_short() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let long = "a".repeat(1001);
    let refused = [Seen::Text("That message is too long.".into())];
    for opcode in [TALK, EMOTE, SOUL_EMOTE] {
        let mut say = async |text| speaker.send(game_action(opcode, &string_bytes(text))).await;
        assert_eq!(say(" ").await, []);
        assert_eq!(say(&long).await, refused);
        assert_eq!(listener.pushed(), []);
    }
}

#[tokio::test]
async fn a_replaced_session_cannot_talk() {
    let server = Server::new();
    let mut old = server.enter("twice").await;
    let mut listener = server.enter("listener").await;
    let _new = server.enter("twice").await;
    old.send(game_action(TALK, &string_bytes("Boo"))).await;
    assert_eq!(listener.pushed(), []);
}

#[tokio::test]
async fn only_the_recipient_gets_a_tell() {
    let server = Server::new();
    let mut sender = server.enter("sender").await;
    let mut friend = server.enter("friend").await;
    let mut bystander = server.enter("bystander").await;
    // The retail client can leave spaces around the name.
    for target in ["friend", " FRIEND "] {
        assert_eq!(
            sender.tell(target, "Psst").await,
            [Seen::Told("You tell friend, \"Psst\"".into())]
        );
        assert_eq!(
            friend.pushed(),
            [Seen::Tell(
                sender.id,
                "sender".into(),
                friend.id,
                "Psst".into()
            )]
        );
        assert_eq!(bystander.pushed(), []);
    }

    // To oneself, it's only shown once.
    assert_eq!(
        sender.tell("sender", "Note").await,
        [Seen::Tell(
            sender.id,
            "sender".into(),
            sender.id,
            "Note".into()
        )]
    );
}

#[tokio::test]
async fn a_tell_can_be_for_a_player_with_an_id() {
    let server = Server::new();
    let mut sender = server.enter("sender").await;
    let mut friend = server.enter("friend").await;
    let mut bystander = server.enter("bystander").await;
    sender.pushed();
    assert_eq!(
        sender.tell_id(friend.id, "Psst").await,
        [Seen::Told("You tell friend, \"Psst\"".into())]
    );
    let told = |from: &Player, to: u32, text: &str| {
        Seen::Tell(from.id, from.name.clone(), to, text.into())
    };
    assert_eq!(friend.pushed(), [told(&sender, friend.id, "Psst")]);
    assert_eq!(bystander.pushed(), []);

    // To oneself, it's only shown once.
    let note = told(&sender, sender.id, "Note");
    assert_eq!(sender.tell_id(sender.id, "Note").await, [note]);
}

#[tokio::test]
async fn tells_by_id_do_not_say_who_exists() {
    let server = Server::new();
    let mut sender = server.enter("sender").await;
    let gone = server.enter("gone").await;
    let offline = gone.id;
    drop(gone);
    sender.pushed();
    for target in [offline, 0, 999, 0x5000_0999, u32::MAX] {
        assert_eq!(
            sender.tell_id(target, "Psst").await,
            [Seen::Error(CHARACTER_NOT_AVAILABLE)],
            "{target}"
        );
    }
}

#[tokio::test]
async fn tells_by_id_have_the_same_rules_as_those_by_name() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    player.act(SET_AFK_MODE, 1).await;
    let told = Seen::Told("You tell player, \"Hi\"".into());
    let [away] = is_away(DEFAULT_AFK_MESSAGE);
    assert_eq!(pest.tell_id(player.id, "Hi").await, [told.clone(), away]);
    player.pushed();

    assert_eq!(pest.tell_id(player.id, " ").await, []);
    assert_eq!(
        pest.tell_id(player.id, &"a".repeat(1001)).await,
        [text("That message is too long.")]
    );
    let whole = [&string_bytes("Hi")[..], &player.id.to_le_bytes()].concat();
    for length in 0..whole.len() {
        let truncated = game_action(TELL_BY_ID, &whole[..length]);
        assert_eq!(pest.send(truncated).await, [], "{length}");
    }

    player.squelch(true, pest.id, "", TELLS).await;
    let blocked = Seen::ErrorAbout(MESSAGE_BLOCKED, "player has you squelched.".into());
    assert_eq!(pest.tell_id(player.id, "Hi").await, [told, blocked]);

    let mut new = server.enter("pest").await;
    pest.tell_id(new.id, "Boo").await;
    assert!(
        !new.pushed()
            .iter()
            .any(|seen| matches!(seen, Seen::Tell(..)))
    );
    assert_eq!(
        player
            .pushed()
            .iter()
            .filter(|seen| matches!(seen, Seen::Tell(..)))
            .count(),
        0
    );
}

#[tokio::test]
async fn a_tell_to_someone_who_is_not_here_is_refused() {
    let server = Server::new();
    let mut sender = server.enter("sender").await;
    let mut early = server.log_in("early").await;
    let gone = server.enter("gone").await;
    drop(gone);
    sender.pushed();
    for target in ["early", "gone", "nobody", ""] {
        assert_eq!(
            sender.tell(target, "Psst").await,
            [Seen::Error(CHARACTER_NOT_AVAILABLE)],
            "{target:?}"
        );
    }

    // Someone who isn't in the world can't send one either.
    assert_eq!(early.tell("sender", "Psst").await, []);
    assert_eq!(sender.pushed(), []);
}

#[tokio::test]
async fn a_tell_has_to_say_something_and_be_short() {
    let server = Server::new();
    let mut sender = server.enter("sender").await;
    let mut friend = server.enter("friend").await;
    assert_eq!(sender.tell("friend", " ").await, []);
    assert_eq!(
        sender.tell("friend", &"a".repeat(1001)).await,
        [Seen::Text("That message is too long.".into())]
    );
    assert_eq!(friend.pushed(), []);
}

#[tokio::test]
async fn a_replaced_session_cannot_send_tells() {
    let server = Server::new();
    let mut old = server.enter("twice").await;
    let mut friend = server.enter("friend").await;
    let mut new = server.enter("twice").await;
    old.tell("friend", "Boo").await;
    assert_eq!(friend.pushed(), []);

    // Nor does it get them.
    friend.tell("twice", "Hi").await;
    let hi = Seen::Tell(friend.id, "friend".into(), new.id, "Hi".into());
    assert_eq!(new.pushed(), slice::from_ref(&hi));
    assert!(!old.pushed().contains(&hi));
}

#[tokio::test]
async fn everyone_in_the_world_gets_channel_chat() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let mut early = server.log_in("early").await;
    let long = "é日".repeat(120); // Takes several fragments
    for (channel, text) in [(2, "Hello"), (3, "WTS"), (4, "LFG"), (5, &long)] {
        // The speaker can't pretend to be someone else.
        let line = channel_chat(channel, 7, text, listener.id);
        let heard = Seen::Channel(channel, speaker.id, "speaker".into(), text.into());
        assert_eq!(
            speaker.send(line.clone()).await,
            [heard.clone(), Seen::ChannelDone(7)]
        );
        assert_eq!(listener.pushed(), [heard]);
        assert_eq!(early.pushed(), []);

        // Someone who isn't in the world can't talk either.
        assert_eq!(early.send(line).await, []);
        assert_eq!(listener.pushed(), []);
    }
}

/// The retail client doesn't show longer ones. It counts UTF-16 units.
#[tokio::test]
async fn long_channel_lines_are_cut_at_255() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let almost = "a".repeat(254);
    for (said, expected) in [
        ("é".repeat(255), "é".repeat(255)),
        ("é".repeat(256), "é".repeat(255)),
        ("日".repeat(1001), "日".repeat(255)),
        // This takes two units, so there's no room for it.
        (format!("{almost}😀"), almost),
        (format!("{}b", " ".repeat(255)), String::new()),
    ] {
        speaker.send(channel_chat(2, 1, &said, 0)).await;
        let line = Seen::Channel(2, speaker.id, "speaker".into(), expected.clone());
        let heard = if expected.is_empty() {
            vec![]
        } else {
            vec![line]
        };
        assert_eq!(
            listener.pushed(),
            heard,
            "{} units",
            said.encode_utf16().count()
        );
    }
}

#[tokio::test]
async fn channel_chat_has_rules() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let text = |text: &str| Seen::Text(text.into());
    let done = Seen::ChannelDone(1);

    let mut say = async |channel, text| speaker.send(channel_chat(channel, 1, text, 0)).await;
    assert_eq!(say(2, " ").await, slice::from_ref(&done));
    // An allegiance's, a society's, the Olthoi's, and none at all.
    for channel in [1, 6, 7, 10, 0, 11, u32::MAX] {
        assert_eq!(
            say(channel, "Hello").await,
            [text("You can't talk in that channel."), done.clone()],
            "{channel}"
        );
    }
    assert_eq!(listener.pushed(), []);

    let _new = server.enter("speaker").await;
    listener.pushed();
    speaker.send(channel_chat(2, 1, "Boo", 0)).await;
    assert_eq!(listener.pushed(), []);
}

#[tokio::test]
async fn malformed_channel_chat_is_ignored() {
    let server = Server::new();
    let mut speaker = server.enter("speaker").await;
    let mut listener = server.enter("listener").await;
    let line = channel_chat(2, 1, "Hello", 0);
    let payload = &line[20 + 16 + 4..]; // After the packet, fragment and opcode
    for length in 0..payload.len() {
        let truncated = message(TURBINE_CHAT, &payload[..length]);
        assert_eq!(speaker.send(truncated).await, [], "{length}");
    }
    // It ends with the type of the channel, and there's no such type.
    let (rest, _) = payload.split_last_chunk::<4>().unwrap();
    let unknown = message(TURBINE_CHAT, &[rest, &11u32.to_le_bytes()].concat());
    assert_eq!(speaker.send(unknown).await, []);
    assert_eq!(listener.pushed(), []);
}

/// How many of these messages reach `listener`: speech, an emote, a line in a
/// chat channel, and a tell.
async fn heard(speaker: &mut Player, listener: &mut Player) -> [usize; 4] {
    listener.pushed();
    let mut heard = [0; 4];
    let tell = [string_bytes("Hi"), string_bytes(&listener.name)].concat();
    let messages = [
        game_action(TALK, &string_bytes("Hi")),
        game_action(EMOTE, &string_bytes("waves")),
        channel_chat(2, 1, "Hi", speaker.id),
        game_action(TELL, &tell),
    ];
    for (heard, message) in heard.iter_mut().zip(messages) {
        assert_ne!(speaker.send(message).await, [], "the speaker gets a copy");
        *heard = listener.pushed().len();
    }
    heard
}

fn text(text: &str) -> Seen {
    Seen::Text(text.into())
}

#[tokio::test]
async fn a_squelched_character_is_not_heard() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    let mut friend = server.enter("friend").await;
    player.pushed();
    assert_eq!(heard(&mut pest, &mut player).await, [1; 4]);

    // Whatever the case of the name. The list has it as it is.
    let entry = Squelched {
        id: pest.id,
        name: "pest".into(),
        kinds: u32::MAX,
        account: false,
    };
    assert_eq!(
        player.squelch(true, 0, "PEST", ALL_MESSAGES).await,
        [
            text("pest has been squelched."),
            Seen::Squelches(vec![entry], 0)
        ]
    );
    assert_eq!(heard(&mut pest, &mut player).await, [0; 4]);
    assert_eq!(
        pest.tell("player", "Hey").await,
        [
            Seen::Told("You tell player, \"Hey\"".into()),
            Seen::ErrorAbout(MESSAGE_BLOCKED, "player has you squelched.".into())
        ]
    );
    // It's only between those two, and in one direction.
    assert_eq!(heard(&mut pest, &mut friend).await, [1; 4]);
    assert_eq!(heard(&mut friend, &mut player).await, [1; 4]);
    assert_eq!(heard(&mut player, &mut pest).await, [1; 4]);

    assert_eq!(
        player.squelch(false, 0, "pest", ALL_MESSAGES).await,
        [
            text("pest has been unsquelched."),
            Seen::Squelches(vec![], 0)
        ]
    );
    assert_eq!(heard(&mut pest, &mut player).await, [1; 4]);
}

#[tokio::test]
async fn one_kind_of_message_can_be_squelched() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    let seen = player.squelch(true, pest.id, "", TELLS).await;
    assert!(
        seen.contains(&text("pest has been squelched on the Tell channel.")),
        "{seen:?}"
    );
    assert_eq!(heard(&mut pest, &mut player).await, [1, 1, 1, 0]);
    player.squelch(true, pest.id, "", SPEECH).await;
    assert_eq!(heard(&mut pest, &mut player).await, [0, 1, 1, 0]);
    player.squelch(false, pest.id, "", TELLS).await;
    assert_eq!(heard(&mut pest, &mut player).await, [0, 1, 1, 1]);
}

/// The bytes on the wire of what a player is told when `leader` talks and leaves
#[tokio::test]
async fn chat_and_departures_are_laid_out_as_in_retail() {
    let server = Server::new();
    let [mut leader, _second, _third] = fellowship_of_three(&server).await;
    let mut said = 0x800u32.to_le_bytes().to_vec();
    said.extend(string_bytes("Hey"));
    let said = game_action(CHANNEL_BROADCAST, &said);
    let said = leader
        .conn
        .handle_datagram(&leader.sealer.seal(&said))
        .await;
    let quit = game_action(QUIT, &0u32.to_le_bytes());
    let quit = leader
        .conn
        .handle_datagram(&leader.sealer.seal(&quit))
        .await;

    let event = |sequence: u32, words: &[u32], text: &[u8]| {
        let header = [0xF7B0, leader.id, sequence];
        let words = header.iter().chain(words).flat_map(|w| w.to_le_bytes());
        words.chain(text.iter().copied()).collect::<Vec<u8>>()
    };
    let sequence = |datagram: &[u8]| u32::from_le_bytes(datagram[44..48].try_into().unwrap());
    let echo = event(
        sequence(&said[0]),
        &[0x147, 0x800],
        b"\0\0\0\0\x03\0Hey\0\0\0",
    );
    assert_eq!(said[0][36..], echo);
    let left = event(sequence(&quit[0]), &[0xA3, leader.id], b"");
    assert_eq!(quit[0][36..], left);
}

#[tokio::test]
async fn a_squelched_fellow_is_not_heard() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    third.squelch(true, second.id, "", ALL_MESSAGES).await;
    second.say(FELLOW_CHANNEL, "Hi").await;
    let hi = Seen::Chat("second".into(), "Hi".into());
    assert_eq!(leader.pushed(), [hi]);
    assert_eq!(third.pushed(), []);

    // The rest of the fellowship still works.
    second.act(QUIT, 0).await;
    assert_ne!(third.pushed(), []);
}

/// As the client's help for the option to ignore invitations says: "you always ignore
/// fellowship requests from players you have squelched, regardless of this setting".
#[tokio::test]
async fn invitations_from_squelched_players_are_ignored() {
    let server = Server::new();
    let mut leader = server.enter("leader").await;
    let mut friend = server.enter("friend").await;
    leader.create("Roadhouse").await;
    friend.set_option(ACCEPT_INVITATIONS, true).await;
    friend.squelch(true, leader.id, "", FELLOWSHIP_CHAT).await;
    leader.pushed();
    let refusal = [text("friend is not accepting Fellowship requests.")];
    assert_eq!(leader.recruit(friend.id).await, refusal);
    assert_eq!(friend.pushed(), []);

    // Someone else can still invite them, also if they don't want to read fellowship chat.
    friend.filter(true, FELLOWSHIP_CHAT).await;
    let mut other = server.enter("other").await;
    other.create("Inn").await;
    other.recruit(friend.id).await;
    only_update(&friend.pushed());
    friend.act(QUIT, 0).await;

    friend.squelch(false, leader.id, "", ALL_MESSAGES).await;
    leader.recruit(friend.id).await;
    let joined = friend.pushed();
    assert!(matches!(&joined[..], [Seen::Full(_)]), "{joined:?}");
}

#[tokio::test]
async fn squelching_an_account_covers_all_of_its_characters() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let pest = server.enter("pest").await;
    let mut friend = server.enter("friend").await;
    player.pushed();
    let entry = Squelched {
        id: pest.id,
        name: "pest".into(),
        kinds: u32::MAX,
        account: true,
    };
    assert_eq!(
        player.squelch_account(true, "pest").await,
        [
            text("pest's account has been squelched."),
            Seen::Squelches(vec![entry], 0)
        ]
    );
    drop(pest);
    let mut other = server.enter_as("pest", "Innocent").await;
    assert_eq!(heard(&mut other, &mut player).await, [0; 4]);
    assert_eq!(heard(&mut friend, &mut player).await, [1; 4]);

    // The one who was squelched doesn't have to be here for this.
    assert_eq!(
        player.squelch_account(false, "pest").await,
        [
            text("pest's account has been unsquelched."),
            Seen::Squelches(vec![], 0)
        ]
    );
    assert_eq!(heard(&mut other, &mut player).await, [1; 4]);
}

#[tokio::test]
async fn squelches_outlast_a_session() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    let seen = player.squelch(true, 0, "pest", ALL_MESSAGES).await;
    let squelches = seen.last().unwrap().clone();
    assert!(matches!(squelches, Seen::Squelches(..)), "{seen:?}");
    drop(player);

    let mut player = server.log_in("player").await;
    let seen = player.enter("player").await;
    assert!(seen.contains(&squelches), "{seen:?}");
    assert_eq!(heard(&mut pest, &mut player).await, [0; 4]);

    // Someone without any isn't told.
    let mut friend = server.log_in("friend").await;
    let seen = friend.enter("friend").await;
    let told = seen.iter().any(|seen| matches!(seen, Seen::Squelches(..)));
    assert!(!told, "{seen:?}");
}

#[tokio::test]
async fn squelching_has_rules() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    player.pushed();
    let refused = |seen: Vec<Seen>, why: &str| assert_eq!(seen, [text(why)]);

    let yourself = "You can't squelch yourself!";
    refused(player.squelch(true, 0, "player", 1).await, yourself);
    refused(player.squelch_account(true, "player").await, yourself);
    refused(
        player.squelch(true, 0, "nobody", 1).await,
        "nobody not found.",
    );
    refused(
        player.squelch(true, 999, "", 1).await,
        "Couldn't find player to squelch.",
    );
    refused(
        player.squelch_account(true, "nobody").await,
        "nobody not found.",
    );
    refused(
        player.squelch(true, 0, "pest", 5).await,
        "That kind of message can't be squelched.",
    );
    refused(
        player.squelch(false, 0, "pest", 1).await,
        "pest is not squelched.",
    );
    refused(
        player.squelch_account(false, "pest").await,
        "pest's account is not squelched.",
    );
    assert_eq!(player.squelch(true, 0, " ", 1).await, []);
    assert_eq!(player.send(game_action(SQUELCH_CHARACTER, &[1])).await, []);
    assert_eq!(player.send(game_action(SQUELCH_ACCOUNT, &[1])).await, []);
    assert_eq!(heard(&mut pest, &mut player).await, [1; 4]);

    player.squelch(true, 0, "pest", 1).await;
    refused(
        player.squelch(true, 0, "pest", 1).await,
        "pest is already squelched.",
    );
}

#[tokio::test]
async fn players_who_are_away_can_be_squelched() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    for by_name in [true, false] {
        let pest = server.enter("pest").await;
        let (id, name) = if by_name {
            (0, " PEST ")
        } else {
            (pest.id, "")
        };
        drop(pest);
        player.pushed();
        let seen = player.squelch(true, id, name, ALL_MESSAGES).await;
        assert_eq!(seen[0], text("pest has been squelched."));
        let mut pest = server.enter("pest").await;
        assert_eq!(heard(&mut pest, &mut player).await, [0; 4]);
        player.squelch(false, id, name, ALL_MESSAGES).await;
        assert_eq!(heard(&mut pest, &mut player).await, [1; 4]);
    }

    let seen = player.squelch_account(true, "Pest").await;
    assert_eq!(seen[0], text("pest's account has been squelched."));
    let mut other = server.enter_as("pest", "Innocent").await;
    assert_eq!(heard(&mut other, &mut player).await, [0; 4]);
    drop(other);
    player.pushed();
    let seen = player.squelch_account(false, "innocent").await;
    assert_eq!(seen[0], text("Innocent's account has been unsquelched."));

    // Another character of the same player.
    drop(server.enter_as("player", "Alt").await);
    player.pushed();
    assert_eq!(
        player.squelch_account(true, "alt").await,
        [text("You can't squelch yourself!")]
    );
}

#[tokio::test]
async fn one_kind_of_message_can_be_filtered() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut friend = server.enter("friend").await;
    player.pushed();
    assert_eq!(
        player.filter(true, TELLS).await,
        [
            text("The Tell channel has been squelched."),
            Seen::Squelches(vec![], 1 << TELLS)
        ]
    );
    assert_eq!(heard(&mut friend, &mut player).await, [1, 1, 1, 0]);
    let seen = player.filter(true, SPEECH).await;
    let filter = Seen::Squelches(vec![], 1 << TELLS | 1 << SPEECH);
    assert_eq!(seen.last(), Some(&filter));
    assert_eq!(heard(&mut friend, &mut player).await, [0, 1, 1, 0]);

    // It outlasts the session.
    drop(player);
    let mut player = server.log_in("player").await;
    let seen = player.enter("player").await;
    assert!(seen.contains(&filter), "{seen:?}");
    assert_eq!(heard(&mut friend, &mut player).await, [0, 1, 1, 0]);

    assert_eq!(
        player.filter(false, TELLS).await,
        [
            text("The Tell channel has been unsquelched."),
            Seen::Squelches(vec![], 1 << SPEECH)
        ]
    );
    assert_eq!(heard(&mut friend, &mut player).await, [0, 1, 1, 1]);
    player.filter(true, ALL_MESSAGES).await;
    assert_eq!(heard(&mut friend, &mut player).await, [0; 4]);
    // Players still see what they say themselves.
    assert_eq!(heard(&mut player, &mut friend).await, [1; 4]);
    player.filter(false, ALL_MESSAGES).await;
    assert_eq!(heard(&mut friend, &mut player).await, [1; 4]);
}

#[tokio::test]
async fn fellowship_chat_can_be_filtered() {
    let server = Server::new();
    let [mut leader, mut second, mut third] = fellowship_of_three(&server).await;
    third.filter(true, FELLOWSHIP_CHAT).await;
    second.say(FELLOW_CHANNEL, "Hi").await;
    assert_eq!(leader.pushed(), [Seen::Chat("second".into(), "Hi".into())]);
    assert_eq!(third.pushed(), []);
}

#[tokio::test]
async fn filtering_has_rules() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    for (add, kind, why) in [
        (true, 5, "That kind of message can't be squelched."),
        (true, u32::MAX, "That kind of message can't be squelched."),
        (false, TELLS, "The Tell channel is already unsquelched."),
    ] {
        assert_eq!(player.filter(add, kind).await, [text(why)]);
    }
    player.filter(true, TELLS).await;
    assert_eq!(
        player.filter(true, TELLS).await,
        [text("The Tell channel is already squelched.")]
    );
    assert_eq!(player.send(game_action(FILTER, &[1])).await, []);
}

/// What someone who sent `target` a tell is told, apart from their own words.
async fn reply_to_tell(sender: &mut Player, target: &str) -> Vec<Seen> {
    let mut seen = sender.tell(target, "Hi").await;
    assert!(matches!(seen.remove(0), Seen::Told(_)));
    seen
}

fn is_away(message: &str) -> [Seen; 1] {
    [Seen::ErrorAbout(AFK, format!("player is away: {message}"))]
}

const DEFAULT_AFK_MESSAGE: &str = "I am currently away from the keyboard.";

#[tokio::test]
async fn a_tell_to_someone_who_is_away_gets_a_reply() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut friend = server.enter("friend").await;
    player.pushed();
    assert_eq!(reply_to_tell(&mut friend, "player").await, []);

    assert_eq!(player.act(SET_AFK_MODE, 1).await, [Seen::Afk(true)]);
    player.pushed();
    let reply = reply_to_tell(&mut friend, "player").await;
    assert_eq!(reply, is_away(DEFAULT_AFK_MESSAGE));
    // The tell still arrives.
    assert!(matches!(player.pushed()[..], [Seen::Tell(..)]));

    assert_eq!(player.set_afk_message("Lunch").await, []);
    let reply = reply_to_tell(&mut friend, "player").await;
    assert_eq!(reply, is_away("Lunch"));
    player.set_afk_message(" ").await;
    let reply = reply_to_tell(&mut friend, "player").await;
    assert_eq!(reply, is_away(DEFAULT_AFK_MESSAGE));

    let seen = player.act(SET_AFK_MODE, 0).await;
    assert_eq!(seen.last(), Some(&Seen::Afk(false)));
    assert_eq!(reply_to_tell(&mut friend, "player").await, []);
}

#[tokio::test]
async fn an_afk_message_outlasts_a_session_but_being_away_does_not() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut friend = server.enter("friend").await;
    player.act(SET_AFK_MODE, 1).await;
    player.set_afk_message("Lunch").await;
    drop(player);
    friend.pushed();

    let mut player = server.enter("player").await;
    friend.pushed();
    assert_eq!(reply_to_tell(&mut friend, "player").await, []);
    player.act(SET_AFK_MODE, 1).await;
    let reply = reply_to_tell(&mut friend, "player").await;
    assert_eq!(reply, is_away("Lunch"));
}

#[tokio::test]
async fn afk_has_rules() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut pest = server.enter("pest").await;
    player.pushed();
    player.act(SET_AFK_MODE, 1).await;
    assert_eq!(
        player.set_afk_message(&"a".repeat(1001)).await,
        [text("That message is too long.")]
    );
    for opcode in [SET_AFK_MODE, SET_AFK_MESSAGE] {
        assert_eq!(player.send(game_action(opcode, &[9])).await, []);
    }
    let reply = reply_to_tell(&mut pest, "player").await;
    assert_eq!(reply, is_away(DEFAULT_AFK_MESSAGE));

    // Someone who's squelched doesn't find out.
    player.squelch(true, pest.id, "", ALL_MESSAGES).await;
    assert_eq!(
        reply_to_tell(&mut pest, "player").await,
        [Seen::ErrorAbout(
            MESSAGE_BLOCKED,
            "player has you squelched.".into()
        )]
    );

    // A session that was replaced can't change anything.
    let mut new = server.enter("player").await;
    player.act(SET_AFK_MODE, 1).await;
    pest.pushed();
    new.squelch(false, pest.id, "", ALL_MESSAGES).await;
    assert_eq!(reply_to_tell(&mut pest, "player").await, []);
}

#[tokio::test]
async fn a_player_can_leave_a_chat_channel() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut friend = server.enter("friend").await;
    assert!(player.hears(&mut friend, GENERAL).await);

    assert_eq!(
        player.set_option(LISTEN_TO_GENERAL, false).await,
        [Seen::ErrorAbout(LEFT_CHANNEL, "General".into())]
    );
    assert!(!player.hears(&mut friend, GENERAL).await);
    assert!(player.hears(&mut friend, TRADE).await);
    // That doesn't stop anyone from hearing them.
    assert!(friend.hears(&mut player, GENERAL).await);

    assert_eq!(
        player.set_option(LISTEN_TO_GENERAL, true).await,
        [Seen::ErrorAbout(JOINED_CHANNEL, "General".into())]
    );
    assert!(player.hears(&mut friend, GENERAL).await);

    // Other options don't do anything yet.
    for option in [LISTEN_TO_GENERAL - 1, LISTEN_TO_GENERAL + 4, 0, u32::MAX] {
        assert_eq!(player.set_option(option, false).await, []);
    }
    for channel in 2..=5 {
        assert!(player.hears(&mut friend, channel).await);
    }
}

#[tokio::test]
async fn chat_channels_outlast_a_session() {
    let server = Server::new();
    let joined = |seen: &[Seen]| -> Vec<String> {
        let joined = seen.iter().filter_map(|seen| match seen {
            Seen::ErrorAbout(JOINED_CHANNEL, channel) => Some(channel.clone()),
            _ => None,
        });
        joined.collect()
    };
    let mut player = server.log_in("player").await;
    let seen = player.enter("player").await;
    assert_eq!(joined(&seen), ["General", "Trade", "LFG", "Roleplay"]);
    assert!(seen.contains(&Seen::Options(0x294_8F00)));
    player.set_option(LISTEN_TO_GENERAL, false).await;
    drop(player);

    let mut player = server.log_in("player").await;
    let seen = player.enter("player").await;
    assert_eq!(joined(&seen), ["Trade", "LFG", "Roleplay"]);
    assert!(seen.contains(&Seen::Options(0x294_8E00)));
    let mut friend = server.enter("friend").await;
    assert!(!player.hears(&mut friend, GENERAL).await);
    assert!(player.hears(&mut friend, TRADE).await);
}

#[tokio::test]
async fn setting_all_options_covers_chat_channels() {
    let server = Server::new();
    let mut player = server.enter("player").await;
    let mut friend = server.enter("friend").await;
    // A client that quits while it's still loading sends its defaults.
    assert_eq!(player.set_options(0).await, []);
    assert!(player.hears(&mut friend, GENERAL).await);

    assert_eq!(player.send(game_action(LOGIN_COMPLETE, &[])).await, []);
    assert_eq!(player.set_options(0x200).await, []); // Only Trade
    assert!(!player.hears(&mut friend, GENERAL).await);
    assert!(player.hears(&mut friend, TRADE).await);
    assert_eq!(player.set_options(0x100).await, []); // Only General
    assert!(player.hears(&mut friend, GENERAL).await);
    assert!(!player.hears(&mut friend, TRADE).await);
    assert_eq!(player.send(game_action(SET_OPTIONS, &[1])).await, []);
    assert!(player.hears(&mut friend, GENERAL).await);
}
