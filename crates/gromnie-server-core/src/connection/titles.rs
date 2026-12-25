//! Titles: what the client is told about them, and choosing one to show.

use asheron_rs::gameevents::SocialAddOrSetCharacterTitle;

use super::Connection;
use super::world_entry::write_u32s;
use crate::experience::CharacterStats;
use crate::protocol;
use crate::titles::Titles;
use crate::world::Presence;

const EVENT_SOCIAL_CHARACTER_TITLE_TABLE: u32 = 0x0029;
const EVENT_SOCIAL_ADD_OR_SET_CHARACTER_TITLE: u32 = 0x002B;

/// The payload of Social_CharacterTitleTable. asheron-rs doesn't know about the
/// version in front, which retail captures and ACE have.
fn encode_title_table(titles: &Titles) -> Vec<u8> {
    let earned = titles.earned();
    let mut out = Vec::new();
    write_u32s(&mut out, &[1, titles.shown(), earned.len() as u32]);
    for title in earned {
        write_u32s(&mut out, &[*title]);
    }
    out
}

impl Connection {
    /// Give a character that was just created the title for its template.
    /// If this fails, it gets the default one when it enters the world.
    pub(super) async fn store_starting_title(&self, id: u32, heritage: u32, template: u32) {
        let stats = CharacterStats {
            titles: Titles::starting(heritage, template),
            ..CharacterStats::new()
        };
        // Another connection of this account can already have entered with it.
        match self.store.replace_stats(id, None, &stats).await {
            Ok(true) => {}
            Ok(false) => self.log(&format!("NO_STARTING_TITLE {id} has stats already")),
            Err(err) => self.log(&format!("STORE_ERROR replace_stats({id}): {err}")),
        }
    }

    pub(super) fn build_character_title_table(&mut self, id: u32, titles: &Titles) -> Vec<Vec<u8>> {
        let payload = encode_title_table(titles);
        self.build_ordered_game_event(id, EVENT_SOCIAL_CHARACTER_TITLE_TABLE, &payload)
    }

    /// Whether this connection still plays its character.
    fn has_character(&self) -> bool {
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
            Some((_, Ok(()))) => {
                let payload = protocol::encode_message(&SocialAddOrSetCharacterTitle {
                    new_title: title,
                    set_as_display_title: true,
                });
                self.build_ordered_game_event(id, EVENT_SOCIAL_ADD_OR_SET_CHARACTER_TITLE, &payload)
            }
            Some((_, Err(_))) => self.build_textbox_string("You haven't earned that title."),
            None if self.has_character() => {
                self.build_textbox_string("Couldn't change your title. Try again later.")
            }
            None => Vec::new(),
        }
    }
}
