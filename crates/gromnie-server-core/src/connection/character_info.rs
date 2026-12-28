//! What players can ask about their character: how long they've played it, and
//! when they created it.

use asheron_rs::gameevents::CharacterQueryAgeResponse;

use super::Connection;
use crate::protocol::{self, GAME_ACTION_QUERY_AGE};
use crate::store::Played;
use crate::time_played::{format_age, format_birth};
use crate::world::Presence;

const EVENT_CHARACTER_QUERY_AGE_RESPONSE: u32 = 0x01C3;

impl Connection {
    /// Count the time until now as played. Returns whether it's time to store
    /// it.
    pub(super) fn count_time(&self) -> bool {
        let now = (self.now_fn)();
        self.presence.as_ref().is_some_and(|p| p.count_time(now))
    }

    /// Take what changed since the last time, in order to store it. Returns `None`
    /// if this connection doesn't play a character.
    pub(super) fn take_played(&self) -> Option<Played> {
        self.presence.as_ref()?.take_played()
    }

    /// Store what `take_played` returned for the character `id`. Returns what's
    /// stored now, or `None` if the store fails. Then it's stored later.
    pub(super) async fn save_played(&self, id: u32, progress: Option<Played>) -> Option<Played> {
        let progress = progress?;
        match self.store.save_played(id, progress).await {
            Ok(stored) => {
                let now = (self.now_fn)();
                match &self.presence {
                    Some(presence) => presence.set_age(now, stored.seconds),
                    None => self.world.keep_age(id, now, stored.seconds),
                }
                Some(stored)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR save_played({id}): {err}"));
                self.world.return_played(id, progress);
                None
            }
        }
    }

    /// Answer `/age` or `/birth`. Returns what the client is told.
    pub(super) async fn handle_character_query(
        &mut self,
        opcode: u32,
        action_data: &[u8],
    ) -> Vec<Vec<u8>> {
        let Some(target) = protocol::parse_character_query(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_CHARACTER_QUERY opcode=0x{opcode:04x} size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if !self.presence.as_ref().is_some_and(Presence::is_current) {
            return Vec::new();
        }
        if !self.flow.queries.allow((self.now_fn)(), "") {
            return self.build_textbox_string("You're asking too often. Try again in a moment.");
        }
        let (id, _) = self.actor_identity();
        // The retail client only sends another ID for customer service. Say the
        // same about everyone else, whether or not they exist.
        if target != 0 && target != id {
            return self.build_textbox_string("You can only ask about your own character.");
        }
        if opcode != GAME_ACTION_QUERY_AGE {
            let text = match format_birth(self.flow.created_at) {
                Some(birth) => format!("You were born on {birth}."),
                None => "Nobody remembers when you were born.".to_string(),
            };
            return self.build_textbox_string(&text);
        }
        let Some(stored) = self.save_played(id, self.take_played()).await else {
            return self.build_textbox_string("Couldn't look that up. Try again later.");
        };
        let payload = protocol::encode_message(&CharacterQueryAgeResponse {
            target_name: String::new(), // The player's own character
            age: format_age(stored.seconds),
        });
        self.build_ordered_game_event(id, EVENT_CHARACTER_QUERY_AGE_RESPONSE, &payload)
    }
}
