//! What clients are told about spells, and changing the spell bars. Like ACE, the
//! latter never answers the client.

use asheron_rs::gameactions::{
    CharacterAddSpellFavorite, CharacterRemoveSpellFavorite, CharacterSpellbookFilterEvent,
};
use asheron_rs::types::{LayeredSpellId, PackableList, SpellBookPage, SpellId, SpellTab};

use super::Connection;
use super::items::parse;
use super::world_entry::push_u16;
use crate::protocol::encode_message;
use crate::spells::{BARS, Spellbook};

/// What retail sent for the size of the spellbook's hash table, however many
/// spells there were.
const BUCKETS: u16 = 64;

/// Every spell that a character knows had this in the retail captures.
const PAGE: SpellBookPage = SpellBookPage {
    casting_likelihood: 2.0,
    unknown: None,
    casting_likelihood2: None,
};

/// The layer only means something for enchantments.
pub(super) fn layered(id: u16) -> LayeredSpellId {
    LayeredSpellId {
        id: SpellId(id),
        layer: 0,
    }
}

/// The spellbook in Login_PlayerDescription, or `None` if it's empty.
///
/// This is a `PackableHashTable`, but always in the same order.
pub(super) fn to_client(book: &Spellbook) -> Option<Vec<u8>> {
    let known = book.known();
    if known.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    push_u16(&mut out, known.len() as u16); // Spell 0 can't be known
    push_u16(&mut out, BUCKETS);
    for id in known {
        out.extend(encode_message(&layered(*id)));
        out.extend(encode_message(&PAGE));
    }
    Some(out)
}

/// A spell bar in Login_PlayerDescription.
pub(super) fn bar_to_client(bar: &[u16]) -> SpellTab {
    let list: Vec<_> = bar.iter().map(|id| layered(*id)).collect();
    SpellTab {
        spells: PackableList {
            count: list.len() as u32,
            list,
        },
    }
}

/// The number of a bar and the spell, if both can exist.
fn target(bar: u32, spell: &LayeredSpellId) -> Option<(usize, u16)> {
    let bar = usize::try_from(bar).ok().filter(|bar| *bar < BARS)?;
    (spell.layer == 0).then_some((bar, spell.id.0))
}

impl Connection {
    pub(super) async fn handle_add_spell_favorite(&mut self, action_data: &[u8]) {
        let Some(action) = parse::<CharacterAddSpellFavorite>(action_data) else {
            self.log(&format!("UNPARSEABLE_SPELL_BAR size={}", action_data.len()));
            return;
        };
        self.log_spell_change(&action);
        let Some((bar, spell)) = target(action.spell_bar, &action.spell_id) else {
            return;
        };
        let index = usize::try_from(action.index).unwrap_or(usize::MAX);
        self.change_spells(|spells| spells.add_to_bar(bar, index, spell))
            .await;
    }

    pub(super) async fn handle_remove_spell_favorite(&mut self, action_data: &[u8]) {
        let Some(action) = parse::<CharacterRemoveSpellFavorite>(action_data) else {
            self.log(&format!("UNPARSEABLE_SPELL_BAR size={}", action_data.len()));
            return;
        };
        self.log_spell_change(&action);
        let Some((bar, spell)) = target(action.spell_bar, &action.spell_id) else {
            return;
        };
        self.change_spells(|spells| spells.remove_from_bar(bar, spell))
            .await;
    }

    pub(super) async fn handle_spellbook_filter(&mut self, action_data: &[u8]) {
        let Some(action) = parse::<CharacterSpellbookFilterEvent>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_SPELLBOOK_FILTER size={}",
                action_data.len()
            ));
            return;
        };
        self.log_spell_change(&action);
        self.change_spells(|spells| spells.show(action.options))
            .await;
    }

    fn log_spell_change(&self, action: &impl std::fmt::Debug) {
        let (player, name) = self.actor_identity();
        self.log(&format!("Spells of {name} ({player}): {action:?}"));
    }

    /// Store a change, unless the player is replaced while the store is busy, or
    /// changed too much lately. Then the client shows something else than what's
    /// stored, until it enters the world again.
    async fn change_spells(&mut self, change: impl Fn(&mut Spellbook)) {
        if !self.has_character() {
            return;
        }
        if !self.flow.spell_bar_changes.allow((self.now_fn)(), "") {
            self.log("Ignoring a change of spell bars, as there were too many");
            return;
        }
        self.save(|stats| {
            if self.has_character() {
                change(&mut stats.spells);
            }
        })
        .await;
    }
}
