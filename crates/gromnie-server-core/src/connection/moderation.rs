//! What moderators type, what that does to other connections, and abuse reports.

use std::collections::BTreeSet;

use asheron_rs::enums::{CharacterErrorType, GameMessageGroup};
use asheron_rs::messages::s2c::LoginAccountBanned;

use super::Connection;
use super::barber::BARBER;
use super::state::{Mistake, Phase};
use super::world_entry::write_string16l;
use crate::moderation::{AUDIT, ban_notice, suffix};
use crate::moderation::{Action, Command, CommandError, Order, Record, Report, Role, Sanction};
use crate::protocol::{
    OPCODE_LOGIN_ACCOUNT_BANNED, OPCODE_LOGIN_ACCOUNT_BOOTED, encode_message, parse_abuse_report,
    parse_communication_talk,
};
use crate::store::{CharacterKey, StoreError};
use crate::world::SpeechKind;

const NOTHING_DONE: &str = "The server couldn't do that, so nothing changed. Try again.";

/// Why someone can't log in.
pub(super) enum Refusal {
    /// With why, for the log.
    Mistake(Mistake, String),
    Banned(Sanction),
    Unavailable(StoreError),
}

impl From<StoreError> for Refusal {
    fn from(err: StoreError) -> Self {
        Self::Unavailable(err)
    }
}

/// Why there's no telling whom a name is about.
enum LookupError {
    Ambiguous,
    Store,
}

/// A character that a moderator or a report is about.
struct Target {
    name: String,
    account: String,
}

impl Connection {
    /// Whether a moderator or a ban ended this connection, or the client left.
    /// The host should drop it then.
    pub fn is_over(&self) -> bool {
        let has_left = |at| (self.now_fn)() >= at;
        self.flow.phase == Phase::Over || self.flow.leaves_at.is_some_and(has_left)
    }

    pub(super) fn end(&mut self) {
        if let Some(presence) = self.presence.take() {
            presence.leave((self.now_fn)());
        }
        self.log_out();
        self.flow.phase = Phase::Over;
    }

    /// Undo `log_in`.
    pub(super) fn log_out(&mut self) {
        self.login = None;
        self.flow.role = Role::Player;
    }

    /// Log in to `account`, whose password or ticket was right.
    pub(super) async fn log_in(&mut self, account: &str) -> Result<(), Refusal> {
        // Whoever bans the account from here on also ends this connection, and
        // earlier bans are in the store.
        let login = self.world.accounts.log_in(account);
        let sanctions = self.store.get_sanctions(account).await;
        let sanctions = sanctions.map_err(Refusal::Unavailable)?;
        let now = (self.now_fn)();
        if let Some(ban) = sanctions.ban.filter(|ban| ban.is_active(now)) {
            return Err(Refusal::Banned(ban));
        }
        login.set_stored_gag(sanctions.gag);
        self.login = Some(login);
        self.flow.role = self.store.get_role(account).await.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR get_role({account:?}): {err}"));
            Role::Player
        });
        Ok(())
    }

    /// Tell a client that its account is banned, and end the connection.
    pub(super) fn refuse_banned(&mut self, ban: &Sanction) -> Vec<Vec<u8>> {
        let (banned_until, text) = ban_notice(ban, (self.now_fn)());
        let payload = encode_message(&LoginAccountBanned { banned_until, text });
        let opcode = OPCODE_LOGIN_ACCOUNT_BANNED;
        let outputs = self.build_s2c_message_in_group(opcode, &payload, GameMessageGroup::UIQueue);
        self.end();
        outputs
    }

    /// `reason` is the end of "You have been booted from Asheron's Call". The
    /// retail captures and ACE only have this one string. asheron-rs expects
    /// another, which the client doesn't read.
    fn build_account_booted(&mut self, reason: &str) -> Vec<Vec<u8>> {
        let mut payload = Vec::new();
        write_string16l(&mut payload, reason);
        self.build_ui_message(OPCODE_LOGIN_ACCOUNT_BOOTED, &payload)
    }

    /// Tell a client why it can't log in, as ACE does. The texts about tickets
    /// are our own.
    pub(super) fn build_mistake(&mut self, mistake: Mistake) -> Vec<Vec<u8>> {
        match mistake {
            Mistake::WrongPassword => self.build_account_booted(
                " because the password entered for this account was not correct",
            ),
            Mistake::BadTicket => self.build_account_booted(
                " because the login ticket isn't valid, has expired or was used before",
            ),
            Mistake::NoAccount => self.build_account_booted(
                " because this server has no account with that name. Create it with your launcher first",
            ),
            Mistake::NotLinked => self.build_account_booted(
                " because the account name is taken, and isn't linked to your identity",
            ),
            Mistake::PasswordsOff => self.build_account_booted(
                " because this server doesn't take passwords. Start the game with its launcher instead",
            ),
            Mistake::NoPassword => self.build_character_error(CharacterErrorType::AccountInvalid),
        }
    }

    /// Do what moderators decided about this account. Returns what the client
    /// is told.
    pub(crate) fn follow_order(&mut self) -> Vec<Vec<u8>> {
        match self.login.as_ref().and_then(|login| login.take_order()) {
            None => Vec::new(),
            Some(Order::End(text)) => {
                self.log(&format!("BOOTED account={:?}", self.flow.account));
                let outputs = self.build_account_booted(&text);
                self.end();
                outputs
            }
            // Outside of the world, nobody can talk anyway.
            Some(Order::GagChanged) if self.presence.is_none() => Vec::new(),
            Some(Order::GagChanged) => match self.gag_notice() {
                Some(text) => self.build_textbox_string(&text),
                None => self.build_textbox_string("Your chat privileges have been restored."),
            },
        }
    }

    /// What to tell the player if they're gagged.
    pub(super) fn gag_notice(&self) -> Option<String> {
        let now = (self.now_fn)();
        let gag = self.login.as_ref()?.gag(now)?;
        let (lasting, reason) = (gag.describe(now), suffix(&gag.reason));
        Some(format!(
            "Your chat privileges are suspended {lasting}{reason}."
        ))
    }

    /// The answer to a player who's gagged and tries to say something. `None`
    /// if they aren't. Everything that lets players write to others needs this.
    pub(super) fn refuse_gagged(&mut self) -> Option<Vec<Vec<u8>>> {
        let notice = self.gag_notice()?;
        Some(self.build_textbox_string(&notice))
    }

    /// Say something to everyone here, unless it's a command. Returns what the
    /// client is told.
    pub(super) async fn handle_talk(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(text) = parse_communication_talk(action_data) else {
            return Vec::new();
        };
        let Some(command) = Command::find(&text) else {
            return self.say(SpeechKind::Talk, text);
        };
        if self.presence.is_none() {
            return Vec::new();
        }
        if command.trim().eq_ignore_ascii_case(BARBER) {
            return self.handle_barber().await;
        }
        let lines = self.run_command(command).await;
        let lines = lines.unwrap_or_else(|line| vec![line]);
        let outputs = lines
            .iter()
            .flat_map(|line| self.build_textbox_string(line));
        outputs.collect()
    }

    /// Returns the lines to show, or the one that says why it didn't work.
    async fn run_command(&mut self, command: &str) -> Result<Vec<String>, String> {
        let now = (self.now_fn)();
        let unknown = || CommandError::Unknown.to_string();
        let account = self.flow.account.clone().unwrap_or_default();
        // For everyone else, all of this is the same as a typo, and it doesn't
        // use the store.
        if self.flow.role < Role::Moderator {
            return Err(unknown());
        }
        if !self.world.accounts.may_command(now, &account) {
            return Err("You're using too many commands. Wait a few seconds.".into());
        }
        // The operator may have taken the role away since this account logged
        // in. A higher one needs another login, and so the password.
        let role = self.role_of(&account).await?.min(self.flow.role);
        self.flow.role = role;
        if role < Role::Moderator {
            return Err(unknown());
        }
        // The reasons that moderators give reach other players.
        if let Some(notice) = self.gag_notice() {
            return Err(notice);
        }
        match Command::parse(command).map_err(|err| err.to_string())? {
            Command::Reports => self.list_reports(role, now).await,
            Command::Act {
                action,
                name,
                lasting,
                reason,
            } => {
                let target = self.find_target(&name).await.map_err(|err| match err {
                    LookupError::Store => NOTHING_DONE.to_string(),
                    LookupError::Ambiguous => {
                        format!("There's more than one character called {name:?}.")
                    }
                })?;
                let target = target.ok_or(format!("There's no character called {name:?}."))?;
                let (_, moderator) = self.actor_identity();
                let until = match action {
                    Action::Ban | Action::Gag => lasting.end(now),
                    Action::Boot | Action::Unban | Action::Ungag => None,
                };
                let record = Record {
                    at: now,
                    moderator_account: account,
                    moderator,
                    action,
                    account: target.account,
                    character: target.name,
                    until,
                    reason,
                };
                let line = self.moderate(role, &record).await?;
                let mut notice = line.clone();
                if !record.reason.is_empty() {
                    notice.push_str(&format!(" Reason: {}", record.reason));
                }
                self.announce_to_staff(&AUDIT, notice).await;
                Ok(vec![line])
            }
        }
    }

    pub(super) async fn role_of(&self, account: &str) -> Result<Role, String> {
        self.store.get_role(account).await.map_err(|err| {
            self.log(&format!("STORE_ERROR get_role({account:?}): {err}"));
            NOTHING_DONE.to_string()
        })
    }

    async fn find_target(&self, name: &str) -> Result<Option<Target>, LookupError> {
        let here = self.world.find(name);
        let accounts: BTreeSet<&String> = here.iter().map(|(_, account)| account).collect();
        if accounts.len() > 1 {
            return Err(LookupError::Ambiguous);
        }
        if let Some((name, account)) = here.into_iter().next() {
            return Ok(Some(Target { name, account }));
        }
        let found = self.store.find_character(CharacterKey::Name(name)).await;
        let found = found.map_err(|err| {
            self.log(&format!("STORE_ERROR find_character({name:?}): {err}"));
            LookupError::Store
        })?;
        Ok(found.map(|character| Target {
            name: character.name,
            account: character.account,
        }))
    }

    /// Do what a moderator with `role` wants, if they may. Returns what they're
    /// told.
    async fn moderate(&self, role: Role, record: &Record) -> Result<String, String> {
        let Record {
            at: now,
            action,
            account,
            character: name,
            ..
        } = record;
        // This also keeps moderators from lifting their own gag, and everyone
        // from locking out an admin.
        if self.role_of(account).await? >= role {
            self.log(&format!("MODERATION_DENIED {record:?}"));
            return Err(format!("You can't do that to {name}."));
        }
        let sanction = Sanction {
            until: record.until,
            reason: record.reason.clone(),
        };
        let accounts = &self.world.accounts;
        let needed = match action {
            Action::Boot => accounts
                .is_logged_in(account)
                .then_some(())
                .ok_or("logged in"),
            Action::Ban | Action::Gag => Ok(()),
            Action::Unban | Action::Ungag => {
                let sanctions = self.store.get_sanctions(account).await.map_err(|err| {
                    self.log(&format!("STORE_ERROR get_sanctions({account:?}): {err}"));
                    NOTHING_DONE.to_string()
                })?;
                let (sanction, state) = match action {
                    Action::Unban => (sanctions.ban, "banned"),
                    _ => (sanctions.gag, "gagged"),
                };
                let active = sanction.is_some_and(|sanction| sanction.is_active(*now));
                active.then_some(()).ok_or(state)
            }
        };
        if let Err(state) = needed {
            return Err(format!("{name} isn't {state}."));
        }

        // All of this took time. The store checks again whether they may, but
        // it doesn't know about boots.
        if self.is_ended() {
            return Err(CommandError::Unknown.to_string());
        }
        let is_done = self.store.moderate(role, record).await.map_err(|err| {
            self.log(&format!("STORE_ERROR moderate({record:?}): {err}"));
            NOTHING_DONE.to_string()
        })?;
        if !is_done {
            self.log(&format!("MODERATION_DENIED {record:?}"));
            self.check_right(role, &record.moderator_account).await?;
            return Err(format!("You can't do that to {name}."));
        }
        self.log(&format!("MODERATION {record:?}"));
        let (lasting, reason) = (sanction.describe(*now), suffix(&record.reason));
        Ok(match action {
            Action::Boot => {
                let by_default = " because a moderator ended your session";
                let text = if reason.is_empty() {
                    by_default
                } else {
                    &reason
                };
                accounts.boot(account, text);
                format!("Booted {name}.")
            }
            Action::Ban => {
                let text = format!(" because your account is banned {lasting}{reason}");
                accounts.boot(account, &text);
                format!("Banned the account of {name} {lasting}.")
            }
            Action::Unban => format!("{name} isn't banned anymore."),
            Action::Gag => {
                accounts.set_gag(account, Some(sanction));
                format!("Gagged the account of {name} {lasting}.")
            }
            Action::Ungag => {
                accounts.set_gag(account, None);
                format!("{name} can talk again.")
            }
        })
    }

    fn is_ended(&self) -> bool {
        self.login.as_ref().is_none_or(|login| login.is_ended())
    }

    /// Whether `account`, which is this one, can still use commands as `role`.
    /// It may have lost that while a command waited for the store.
    async fn check_right(&self, role: Role, account: &str) -> Result<(), String> {
        let is_demoted = self.role_of(account).await? < role;
        if is_demoted || self.is_ended() {
            return Err(CommandError::Unknown.to_string());
        }
        self.gag_notice().map_or(Ok(()), Err)
    }

    async fn list_reports(&self, role: Role, now: f64) -> Result<Vec<String>, String> {
        let reports = self.store.recent_reports().await.map_err(|err| {
            self.log(&format!("STORE_ERROR recent_reports: {err}"));
            "The server couldn't read the reports. Try again.".to_string()
        })?;
        let account = self.flow.account.as_deref().unwrap_or_default();
        self.check_right(role, account).await?;
        if reports.is_empty() {
            return Err("There are no reports.".into());
        }
        Ok(reports.iter().map(|report| report.describe(now)).collect())
    }

    /// Keep a report about another player. Returns what the client is told.
    pub(super) async fn handle_abuse_report(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some((reported, complaint)) = parse_abuse_report(action_data) else {
            self.log(&format!("UNPARSEABLE_REPORT size={}", action_data.len()));
            return Vec::new();
        };
        if self.presence.is_none() {
            return Vec::new();
        }
        let line = match self.report(&reported, &complaint).await {
            Ok(()) => "Thank you. Moderators can read your report now.",
            Err(line) => line,
        };
        self.build_textbox_string(line)
    }

    /// What this returns doesn't say whether there is such a character.
    async fn report(&self, reported: &str, complaint: &str) -> Result<(), &'static str> {
        const FAILED: &str = "The server couldn't keep your report. Try again later.";
        let now = (self.now_fn)();
        let account = self.flow.account.clone().unwrap_or_default();
        let (_, name) = self.actor_identity();
        let mut report = Report::new(now, (&account, &name), (reported, complaint))
            .ok_or("Please specify character and complaint.")?;
        if !self.world.accounts.may_report(now, &account) {
            return Err("You sent too many reports. Try again in a few minutes.");
        }
        match self.find_target(&report.reported).await {
            Ok(Some(target)) => {
                report.reported = target.name;
                report.reported_account = Some(target.account);
            }
            Ok(None) | Err(LookupError::Ambiguous) => {}
            Err(LookupError::Store) => return Err(FAILED),
        }
        if let Err(err) = self.store.add_report(&report).await {
            self.log(&format!("STORE_ERROR add_report: {err}"));
            return Err(FAILED);
        }
        // The complaint is private, and the store has it.
        self.log(&format!(
            "ABUSE_REPORT by {name} (account {account:?}) about {:?}",
            report.reported
        ));
        Ok(())
    }
}
