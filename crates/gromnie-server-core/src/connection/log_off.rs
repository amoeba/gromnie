//! Logging off to character select, without ending the session.

use asheron_rs::enums::{CharacterErrorType, GameMessageGroup};
use asheron_rs::messages::s2c::LoginLogOffCharacter;

use super::Connection;
use super::state::Phase;
use crate::fragments::FragmentAssembler;
use crate::moderation::Command;
use crate::protocol::{
    GAME_ACTION_COMMUNICATION_TALK, OPCODE_LOGIN_LOG_OFF_CHARACTER, OPCODE_ORDERED_GAME_ACTION,
    ParsedOrderedGameAction, encode_message, parse_communication_talk,
};
use crate::world::{Presence, SpeechKind};

/// The payloads of the character list and the world info, unless the store
/// failed.
pub(super) type Roster = Result<[Vec<u8>; 2], ()>;

impl Connection {
    /// Whether this connection plays a character that's in the world. If not,
    /// it must not do anything as that character.
    pub(super) fn is_in_world(&self) -> bool {
        self.presence.as_ref().is_some_and(Presence::is_current)
    }

    /// Log the character off without waiting for it, and store how long it was
    /// played. Others still see it for a moment. This connection can't act for
    /// it anymore, not even with a message that had only arrived in part.
    pub(super) async fn leave_world(&mut self) {
        let now = (self.now_fn)();
        self.count_time();
        let played = self.take_time_played();
        let (id, _) = self.actor_identity();
        // This comes before saving, since others should see it at once even if
        // the store is slow.
        if let Some(presence) = self.presence.take() {
            presence.log_off(now);
        }
        self.forget_character();
        self.save_time_played(id, played).await;
    }

    fn forget_character(&mut self) {
        self.awaits_log_off = None;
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
        self.count_time();
        let played = self.take_time_played();
        let now = (self.now_fn)();
        let started = self.presence.as_ref().and_then(|it| it.log_off(now));
        self.save_time_played(id, played).await;
        // `next_push` can be cancelled at any time, so it can't wait for the
        // store at the end.
        let account = self.flow.account.clone().unwrap_or_default();
        let roster = self.encode_roster(&account).await;
        let roster = roster.map_err(|err| {
            self.log(&format!("STORE_ERROR list_characters({account}): {err}"));
        });
        let Some((shown, state)) = started else {
            // Another connection plays the character now.
            return self.finish_log_off(roster);
        };
        self.awaits_log_off = Some(roster);
        let mut outputs = Vec::new();
        if let Some(shown) = shown {
            outputs.extend(self.build_visibility(id, shown));
        }
        outputs.extend(self.build_own_log_out(id, &state));
        outputs
    }

    /// Handle a message from someone whose character is logging off. In the
    /// captures, others still heard what they said. Everything else is ignored.
    ///
    /// TODO: find out if retail servers allowed anything else, such as emotes
    /// and tells. The captures don't show it.
    pub(super) fn handle_while_logging_off(
        &mut self,
        message: Option<(u32, u32, Vec<u8>)>,
    ) -> Vec<Vec<u8>> {
        let said = match message {
            Some((_, OPCODE_ORDERED_GAME_ACTION, payload)) => {
                ParsedOrderedGameAction::parse(&payload)
                    .filter(|it| it.action_opcode == GAME_ACTION_COMMUNICATION_TALK)
                    .and_then(|it| parse_communication_talk(&it.action_data))
                    .filter(|text| Command::find(text).is_none())
            }
            _ => None,
        };
        let mut outputs = Vec::new();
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
        let payload = encode_message(&LoginLogOffCharacter {});
        let mut outputs = self.build_s2c_message_in_group(
            OPCODE_LOGIN_LOG_OFF_CHARACTER,
            &payload,
            GameMessageGroup::UIQueue,
        );
        match roster {
            Ok(roster) => {
                outputs.extend(self.build_roster(&roster));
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
