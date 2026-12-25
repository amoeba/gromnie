//! Logging off to character select, without ending the session.

use asheron_rs::enums::{CharacterErrorType, GameMessageGroup};
use asheron_rs::messages::s2c::LoginLogOffCharacter;

use super::Connection;
use super::state::Phase;
use crate::fragments::FragmentAssembler;
use crate::protocol::{OPCODE_LOGIN_LOG_OFF_CHARACTER, encode_message};
use crate::world::Presence;

impl Connection {
    /// Whether this connection plays a character that's in the world. If not,
    /// it must not do anything as that character.
    pub(super) fn is_in_world(&self) -> bool {
        self.presence.as_ref().is_some_and(Presence::is_current)
    }

    /// Take the character out of the world, and store how long it was played.
    /// This connection can't act for it anymore, not even with a message that
    /// had only arrived in part.
    pub(super) async fn leave_world(&mut self) {
        self.count_time();
        let played = self.take_time_played();
        let (id, _) = self.actor_identity();
        // This comes before saving, since others shouldn't see the character
        // any longer if the store is slow.
        if self.presence.take().is_some() {
            self.world.expire((self.now_fn)()); // Tells friends
        }
        self.fragments = FragmentAssembler::default();
        self.flow.forget_character();
        if self.flow.phase == Phase::Ready {
            self.flow.phase = Phase::AwaitEnterWorldRequest;
        }
        self.save_time_played(id, played).await;
    }

    /// Go back to character select. Returns what the client is told.
    pub(super) async fn handle_log_off(&mut self) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        self.log(&format!("LOG_OFF {name} ({id})"));
        self.leave_world().await;

        let payload = encode_message(&LoginLogOffCharacter {});
        let mut outputs = self.build_s2c_message_in_group(
            OPCODE_LOGIN_LOG_OFF_CHARACTER,
            &payload,
            GameMessageGroup::UIQueue,
        );
        let account = self.flow.account.clone().unwrap_or_default();
        match self
            .build_login_character_set_and_world_info(&account)
            .await
        {
            Ok(roster) => {
                outputs.extend(roster);
                self.flow.world_info_sent = true;
            }
            Err(err) => {
                // The client still has the list from before.
                self.log(&format!("STORE_ERROR list_characters({account}): {err}"));
                outputs.extend(self.build_character_error(CharacterErrorType::AccountLogin));
            }
        }
        outputs
    }
}
