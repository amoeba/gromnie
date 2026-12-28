//! Titles: what the client is told about them, and choosing one to show.

use asheron_rs::gameevents::{SocialAddOrSetCharacterTitle, SocialCharacterTitleTable};
use asheron_rs::types::PackableList;

use super::Connection;
use crate::protocol;
use crate::titles::Titles;
use crate::world::Presence;

const EVENT_SOCIAL_CHARACTER_TITLE_TABLE: u32 = 0x0029;
const EVENT_SOCIAL_ADD_OR_SET_CHARACTER_TITLE: u32 = 0x002B;

fn encode_title_table(titles: &Titles) -> Vec<u8> {
    let list: Vec<u32> = titles.earned().iter().copied().collect();
    protocol::encode_message(&SocialCharacterTitleTable {
        version: 1, // In every retail capture, and in ACE
        display_title: titles.shown(),
        titles: PackableList {
            count: list.len() as u32,
            list,
        },
    })
}

impl Connection {
    pub(super) fn build_character_title_table(&mut self, id: u32, titles: &Titles) -> Vec<Vec<u8>> {
        let payload = encode_title_table(titles);
        self.build_ordered_game_event(id, EVENT_SOCIAL_CHARACTER_TITLE_TABLE, &payload)
    }

    fn build_title(&mut self, title: u32, is_shown: bool) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&SocialAddOrSetCharacterTitle {
            new_title: title,
            set_as_display_title: is_shown,
        });
        self.build_ordered_game_event(id, EVENT_SOCIAL_ADD_OR_SET_CHARACTER_TITLE, &payload)
    }

    /// Tell the client that the character got this title, which is stored already,
    /// as retail did.
    pub(super) fn build_new_title(&mut self, title: u32) -> Vec<Vec<u8>> {
        let mut outputs = self.build_title(title, false);
        outputs.extend(self.build_status("You have been granted a new title."));
        outputs
    }

    /// Whether this connection still plays its character.
    pub(super) fn has_character(&self) -> bool {
        self.presence.as_ref().is_some_and(Presence::is_current)
    }

    /// Show another title that the character has earned. Returns what the client
    /// is told.
    pub(super) async fn handle_set_title(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(title) = protocol::parse_set_display_title(action_data) else {
            self.log(&format!("UNPARSEABLE_TITLE size={}", action_data.len()));
            return Vec::new();
        };
        if !self.has_character() {
            return Vec::new();
        }
        if !self.flow.title_changes.allow((self.now_fn)(), "") {
            return self.build_textbox_string(
                "You're changing your title too often. Try again in a moment.",
            );
        }
        let (id, name) = self.actor_identity();
        // `train` doesn't change anything for someone who's replaced meanwhile.
        let shown = self.train(id, |stats| stats.titles.show(title)).await;
        self.log(&format!(
            "Title of {name} ({id}): {title} {shown:?}",
            shown = shown.as_ref().map(|(_, result)| result)
        ));
        match shown {
            Some((_, Ok(()))) => self.build_title(title, true),
            Some((_, Err(_))) => self.build_textbox_string("You haven't earned that title."),
            None if self.has_character() => {
                self.build_textbox_string("Couldn't change your title. Try again later.")
            }
            None => Vec::new(),
        }
    }
}
