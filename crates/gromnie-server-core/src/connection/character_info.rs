//! What players can ask about their character: how long they've played it, and
//! when they created it.

use asheron_rs::gameevents::CharacterQueryAgeResponse;

use super::Connection;
use crate::protocol::{self, GAME_ACTION_QUERY_AGE};
use crate::time_played::{format_age, format_birth};
use crate::world::Presence;

const EVENT_CHARACTER_QUERY_AGE_RESPONSE: u32 = 0x01C3;

impl Connection {
    /// Count the time until now as played, and store it now and then.
    pub(super) async fn count_time(&self) {
        let now = (self.now_fn)();
        if self.presence.as_ref().is_some_and(|p| p.count_time(now)) {
            self.save_time_played().await;
        }
    }

    /// Store what was played since the last time. Returns how many seconds that
    /// is in total, unless the store fails or this connection doesn't play the
    /// character.
    pub(super) async fn save_time_played(&self) -> Option<u32> {
        let seconds = self.presence.as_ref()?.take_time_played()?;
        let (id, _) = self.actor_identity();
        let total = self.add_time_played(id, seconds).await;
        if total.is_none() {
            self.world.return_time_played(id, seconds);
        }
        total
    }

    /// Returns the new total, or `None` if the store fails.
    pub(super) async fn add_time_played(&self, id: u32, seconds: u32) -> Option<u32> {
        let added = self.store.add_time_played(id, seconds).await;
        added
            .inspect_err(|err| self.log(&format!("STORE_ERROR add_time_played({id}): {err}")))
            .ok()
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
        let Some(age) = self.save_time_played().await else {
            return self.build_textbox_string("Couldn't look that up. Try again later.");
        };
        let payload = protocol::encode_message(&CharacterQueryAgeResponse {
            target_name: String::new(), // The player's own character
            age: format_age(age),
        });
        self.build_ordered_game_event(id, EVENT_CHARACTER_QUERY_AGE_RESPONSE, &payload)
    }
}
