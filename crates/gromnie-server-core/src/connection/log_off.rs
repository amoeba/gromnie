//! Logging off to character select, without ending the session.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};

use asheron_rs::enums::{CharacterErrorType, ChatFragmentType, GameMessageGroup};
use asheron_rs::messages::s2c::LoginLogOffCharacter;

use super::Connection;
use super::state::Phase;
use crate::fragments::FragmentAssembler;
use crate::moderation::Command;
use crate::protocol::{
    GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION, GAME_ACTION_COMMUNICATION_TALK,
    OPCODE_LOGIN_LOG_OFF_CHARACTER, OPCODE_ORDERED_GAME_ACTION, ParsedOrderedGameAction,
    encode_message, parse_communication_talk,
};
use crate::sheets;
use crate::store::Played;
use crate::world::character_locks::CharacterLocks;
use crate::world::waits::LogOff;
use crate::world::{Presence, SpeechKind};

/// What retail told those who logged off soon after a fight with another player.
const DELAYED: &str = "Beginning delayed player killer logoff...";

/// The payloads of the character list and the world info, unless the store
/// failed.
type Payloads = Result<[Vec<u8>; 2], ()>;

/// What the client gets once its character is gone.
pub(super) struct Roster {
    payloads: Payloads,
    /// The same as `FlowState::roster`.
    listed: Vec<(u32, String)>,
}

/// What a connection does while its character logs off. The animation doesn't
/// wait for the store.
pub(super) struct LoggingOff {
    /// Stores how long the character was played, and gets the roster. The mutex
    /// is only there because connections have to be `Sync`.
    work: Option<Mutex<Pin<Box<dyn Future<Output = Roster> + Send>>>>,
    pub(super) roster: Option<Roster>,
}

impl LoggingOff {
    /// Whether the store is done with this.
    pub(super) fn is_stored(&self) -> bool {
        self.work.is_none()
    }

    /// Finish once the store is done with this, but only once. It's safe to
    /// cancel this and call it again.
    pub(super) async fn store(&mut self) {
        let Some(work) = &mut self.work else {
            return std::future::pending().await;
        };
        let work = work.get_mut().unwrap_or_else(PoisonError::into_inner);
        self.roster = Some(work.await);
        self.work = None;
    }
}

impl Connection {
    /// Whether this connection plays a character that's in the world. If not,
    /// it must not do anything as that character.
    pub(super) fn is_in_world(&self) -> bool {
        self.presence.as_ref().is_some_and(Presence::is_current)
    }

    /// Wait until nothing else changes what this character has, or what `other` has if
    /// that changes too. Hold on to this while storing the change. Returns nothing if
    /// another connection plays the character by then.
    pub(super) async fn lock_items(&self, other: Option<u32>) -> Option<CharacterLocks> {
        let (id, _) = self.actor_identity();
        let characters = [id, other.unwrap_or(id)];
        let locks = self.world.lock_characters(&characters, &*self.now_fn);
        let locks = locks.await;
        self.is_in_world().then_some(locks)
    }

    /// Log the character off without waiting for it, and store how long it was
    /// played and where it is. Others still see it for a moment. This connection can't act for
    /// it anymore, not even with a message that had only arrived in part.
    pub(super) async fn leave_world(&mut self) {
        let now = (self.now_fn)();
        self.count_time();
        let played = self.take_played();
        let (id, _) = self.actor_identity();
        // This comes before saving, since others should see it at once even if
        // the store is slow.
        if let Some(presence) = self.presence.take() {
            presence.log_off(now);
        }
        // The client is gone. The next one here doesn't know about an attack.
        self.is_attacking = false;
        let logging_off = self.logging_off.take();
        self.forget_character();
        self.save_played(id, played).await;
        let hands_out_sheet = logging_off.is_none(); // Or else that did.
        if let Some(mut logging_off) = logging_off.filter(|it| it.work.is_some()) {
            logging_off.store().await;
        }
        // This comes last, as the work before it can hold the character's lock.
        self.save_earned(id).await;
        self.leave_corpse_behind(id).await;
        if hands_out_sheet {
            let account = self.flow.account.clone().unwrap_or_default();
            self.hand_out_sheet(&account, id).await;
        }
    }

    /// Give the sheet of a character that left to whoever wants it.
    async fn hand_out_sheet(&self, account: &str, id: u32) {
        let Some(sheets) = &self.sheets else {
            return;
        };
        match sheets::load(&*self.store, account, id).await {
            Ok(Some(owned)) => sheets(owned),
            Ok(None) => {}
            Err(err) => self.log(&format!("STORE_ERROR sheet of {id}: {err}")),
        }
    }

    /// The same for a character that stays, if it's time and something changed.
    pub(super) async fn hand_out_changed_sheet(&mut self) {
        let Some(sheets) = self.sheets.clone().filter(|_| self.is_in_world()) else {
            return;
        };
        // They hand out the last one soon.
        if self.logging_off.is_some() {
            return;
        }
        let now = (self.now_fn)();
        if !self.sheet_schedule.is_due(now) {
            return;
        }
        let account = self.flow.account.clone().unwrap_or_default();
        let (id, _) = self.actor_identity();
        match sheets::load(&*self.store, &account, id).await {
            Ok(Some(owned)) if self.sheet_schedule.is_wanted(now, &owned.sheet) => sheets(owned),
            Ok(_) => {}
            Err(err) => self.log(&format!("STORE_ERROR sheet of {id}: {err}")),
        }
    }

    fn forget_character(&mut self) {
        self.sheet_schedule = sheets::Schedule::default();
        self.logging_off = None;
        self.backlog = None;
        self.waiting = None;
        self.crafting = None;
        self.altering = None;
        self.meal = None;
        self.healing = None;
        self.reaching = None;
        self.reading = None;
        self.casting = None;
        self.departing = None;
        self.attuning = None;
        self.praying = None;
        self.errand = None;
        self.recalling = None;
        self.turning = None;
        self.watched_mana = None;
        self.raising_waits_until = None;
        self.weaving_waits_until = None;
        self.unread = None;
        self.fragments = FragmentAssembler::default();
        self.flow.forget_character();
        if self.flow.phase == Phase::Ready {
            self.flow.phase = Phase::AwaitEnterWorldRequest;
        }
    }

    /// Start to go back to character select. Returns what the client is told.
    /// The rest follows once the character is gone.
    pub(super) async fn handle_log_off(&mut self) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        self.log(&format!("LOG_OFF {name} ({id})"));
        self.waiting = None;
        self.keep_hands();
        // Nothing has been used up yet.
        self.crafting = None;
        self.altering = None;
        self.meal = None;
        self.healing = None;
        self.reaching = None;
        self.reading = None;
        self.casting = None;
        self.departing = None;
        self.attuning = None;
        self.praying = None;
        self.errand = None;
        self.recalling = None;
        self.turning = None;
        self.watched_mana = None;
        self.count_time();
        let played = self.take_played();
        let now = (self.now_fn)();
        let started = self.presence.as_ref().and_then(|it| it.log_off(now));
        let work = self.store_log_off(id, played);
        let Some(started) = started else {
            // Another connection plays the character now.
            let roster = work.await;
            return self.finish_log_off(roster);
        };
        self.logging_off = Some(LoggingOff {
            work: Some(Mutex::new(Box::pin(work))),
            roster: None,
        });
        self.build_log_off(&started)
    }

    /// Show the client how its own character logs off.
    pub(super) fn build_log_off(&mut self, log_off: &LogOff) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let LogOff { shown, state, .. } = log_off;
        let mut outputs = Vec::new();
        if log_off.is_delayed {
            outputs.extend(self.build_typed_textbox_string(DELAYED, ChatFragmentType::Default));
            outputs.extend(self.build_own_motion(state, &state.motion));
        }
        if let Some(shown) = shown {
            outputs.extend(self.build_visibility(id, *shown));
        }
        if !log_off.is_delayed {
            outputs.extend(self.build_own_log_out(id, state));
        }
        outputs
    }

    /// Another connection without a client, for work that this one doesn't wait for.
    pub(super) fn helper(&self) -> Self {
        let (now, log) = (self.now_fn.clone(), self.log_fn.clone());
        Self::new(move || now(), move |line| log(line), self.store.clone())
            .with_world(self.world.clone())
            .with_sheets(self.sheets.clone())
    }

    /// Store how long the character `id` was played and where, and get the roster. This
    /// doesn't borrow the connection, which can go on in the meantime.
    fn store_log_off(
        &self,
        id: u32,
        played: Option<Played>,
    ) -> impl Future<Output = Roster> + Send + 'static {
        let mut helper = self.helper();
        let account = self.flow.account.clone().unwrap_or_default();
        async move {
            helper.save_played(id, played).await;
            helper.save_earned(id).await;
            helper.leave_corpse_behind(id).await;
            helper.hand_out_sheet(&account, id).await;
            let payloads = helper.encode_roster(&account).await.map_err(|err| {
                helper.log(&format!("STORE_ERROR list_characters({account}): {err}"));
            });
            let listed = std::mem::take(&mut helper.flow.roster);
            Roster { payloads, listed }
        }
    }

    /// Handle a message from someone whose character is logging off. In the
    /// captures, others still heard what they said. Everything else is ignored, except
    /// that the client has loaded, which it also says after coming back from a death.
    ///
    /// TODO: find out if retail servers allowed anything else, such as emotes
    /// and tells. The captures don't show it.
    pub(super) fn handle_while_logging_off(
        &mut self,
        message: Option<(u32, u32, Vec<u8>)>,
    ) -> Vec<Vec<u8>> {
        let action = match message {
            Some((_, OPCODE_ORDERED_GAME_ACTION, payload)) => {
                ParsedOrderedGameAction::parse(&payload)
            }
            _ => None,
        };
        let mut outputs = Vec::new();
        let is_loaded = |it: &ParsedOrderedGameAction| {
            it.action_opcode == GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION
        };
        if action.as_ref().is_some_and(is_loaded) {
            outputs.extend(self.handle_loaded());
        }
        let said = action
            .filter(|it| it.action_opcode == GAME_ACTION_COMMUNICATION_TALK)
            .and_then(|it| parse_communication_talk(&it.action_data))
            .filter(|text| Command::find(text).is_none());
        if let Some(text) = said.filter(|_| self.is_in_world()) {
            outputs.extend(self.say(SpeechKind::Talk, text));
        }
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// Go back to character select, now that the character is gone. Returns
    /// what the client is told.
    pub(super) fn finish_log_off(&mut self, roster: Roster) -> Vec<Vec<u8>> {
        self.presence = None;
        self.forget_character();
        let mut outputs = self.end_lost_attack();
        let payload = encode_message(&LoginLogOffCharacter {});
        outputs.extend(self.build_s2c_message_in_group(
            OPCODE_LOGIN_LOG_OFF_CHARACTER,
            &payload,
            GameMessageGroup::UIQueue,
        ));
        match roster.payloads {
            Ok(payloads) => {
                self.flow.roster = roster.listed;
                outputs.extend(self.build_roster(&payloads));
                self.flow.world_info_sent = true;
            }
            // The client still has the list from before.
            Err(()) => {
                outputs.extend(self.build_character_error(CharacterErrorType::AccountLogin));
            }
        }
        outputs
    }
}
