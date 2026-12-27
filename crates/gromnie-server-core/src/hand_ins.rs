//! Handing an item to an NPC who wants it: see `npc_emotes` for what the NPC does
//! then.
//!
//! Taking the item and giving the experience is one change in the store, before the
//! NPC says anything. So whatever happens while it talks, nobody gets a reward twice
//! or loses one. As in retail, there's no limit to how often someone can do it, but
//! there can be one to how often they get the item: see `stamps`.

use crate::experience::CharacterStats;
use crate::items::deals::Deal;
use crate::items::store::{
    self as items, Moved, MovedRow, change_items, has_all, move_parameters, remove_gone,
};
use crate::npcs::table_name;
use crate::store::StoreError;

/// Everything that changes when an NPC takes an item, for `Store::hand_in`: all of it
/// or nothing, and only if the character has exactly what this was planned with.
#[derive(Clone, Debug, PartialEq)]
pub struct HandIn {
    /// The item that the NPC takes.
    pub deal: Deal,
    pub old_stats: CharacterStats,
    pub stats: CharacterStats,
}

/// The new stats as the first statement of `hand_in` writes them. Nothing else ever
/// stores stats with a space at the end, so the others can tell that it did.
pub fn marked(stats: &str) -> String {
    format!("{stats} ")
}

/// Statements that have to run in one transaction, in this order. The first replaces
/// the stats, if everything is still as it was before. The others only do
/// something after that: changing the items, which returns a `MovedRow` for each,
/// removing what's gone, and removing the mark from the stats.
///
/// The mark is there because the new stats alone don't prove anything. Someone who
/// hands in two items at once gets the same ones for either.
///
/// Parameters: `?1` is the character's ID in all but the third, which has none.
///
/// 1. The text of the old stats, the marked new ones, and the first two of
///    `item_parameters`. Returns a row if it did something.
/// 2. The marked stats, and all three of `item_parameters`.
/// 4. The marked stats, and the new ones without the mark.
pub fn hand_in(prefix: Option<&str>) -> [String; 4] {
    let stats = table_name(prefix, "character_stats");
    let had_all = has_all(prefix, "?4", "?5");
    let is_marked =
        format!("EXISTS (SELECT 1 FROM {stats} WHERE character_id = ?1 AND stats = ?2)");
    [
        format!(
            "UPDATE {stats} SET stats = ?3 WHERE character_id = ?1 AND stats = ?2 AND {had_all} RETURNING character_id"
        ),
        change_items(prefix, ["?3", "?4", "?5"], &is_marked),
        remove_gone(prefix),
        format!("UPDATE {stats} SET stats = ?3 WHERE character_id = ?1 AND stats = ?2"),
    ]
}

/// The parameters about items: see `hand_in`.
pub fn item_parameters(character_id: u32, hand_in: &HandIn) -> [String; 3] {
    move_parameters(character_id, hand_in.deal.change())
}

/// What came of `hand_in`: whether its first statement returned a row, and what
/// the second did. `None` if something wasn't as it was before.
pub fn handed_in(
    hand_in: &HandIn,
    is_marked: bool,
    rows: &[MovedRow],
) -> Result<Option<Moved>, StoreError> {
    let moved = items::moved(hand_in.deal.change(), rows)?;
    if moved.is_some() != is_marked {
        return Err(StoreError::new("an item was only handed in in part"));
    }
    Ok(moved)
}
