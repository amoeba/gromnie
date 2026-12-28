//! Handing an item to an NPC who wants it, or getting something from one for nothing:
//! see `npc_emotes` for what the NPC does then.
//!
//! Taking the item, stamping the player and giving the reward, which can be a contract,
//! is one change in the store, before the NPC says anything. So whatever happens while it talks, nobody gets
//! a reward twice or loses one. As in retail, there's no limit to how often someone can
//! hand something in, but there can be one to how often they get the item, and to how
//! often they do a quest: see `stamps`.

use crate::contracts;
use crate::experience::CharacterStats;
use crate::items::deals::Deal;
use crate::items::store::{
    self as items, Moved, MovedRow, change_items, has_all, move_parameters, remove_gone,
};
use crate::npcs::table_name;
use crate::stamps::{Stamp, StampChange, erase, has_stamp, record};
use crate::store::StoreError;

/// Everything that changes when an NPC takes an item or gives a reward, for `Store::hand_in`: all of it
/// or nothing, and only if the character has exactly what this was planned with.
#[derive(Clone, Debug, PartialEq)]
pub struct HandIn {
    /// The item that the NPC takes, the ones that it gives, and the stamp.
    pub deal: Deal,
    pub old_stats: CharacterStats,
    pub stats: CharacterStats,
    /// The number of a contract that the NPC gives. Nothing changes about it if the
    /// character has it already.
    pub contract: Option<u32>,
    /// A stamp for another quest than the one in `deal`.
    pub second_stamp: Option<StampChange>,
}

impl HandIn {
    /// The stamps that the character gets or loses.
    pub fn stamps(&self) -> [Option<&StampChange>; 2] {
        [self.deal.change().stamp(), self.second_stamp.as_ref()]
    }

    /// Those that they get, with the quest of each.
    pub fn new_stamps(&self) -> [Option<(&str, Stamp)>; 2] {
        self.stamps()
            .map(|change| change.and_then(|it| Some((it.quest.as_str(), it.after?))))
    }

    /// The quests of those that they lose.
    pub fn erased(&self) -> [Option<&str>; 2] {
        let erased = |change: &StampChange| change.after.is_none();
        self.stamps()
            .map(|change| change.filter(|it| erased(it)).map(|it| it.quest.as_str()))
    }
}

/// The new stats as the first statement of `hand_in` writes them. Nothing else ever
/// stores stats with a space at the end, so the others can tell that it did.
pub fn marked(stats: &str) -> String {
    format!("{stats} ")
}

/// Statements that have to run in one transaction, in this order. The first replaces
/// the stats, if everything is still as it was before. The others only do
/// something after that: stamping the character, erasing stamps, giving a contract, changing the items,
/// which returns a `MovedRow` for each, removing what's gone, and removing the mark from the stats.
///
/// The mark is there because the new stats alone don't prove anything. Someone who
/// hands in two items at once gets the same ones for either.
///
/// Parameters: `?1` is the character's ID in all but the sixth, which has none.
///
/// 1. The text of the old stats, the marked new ones, the first two of
///    `item_parameters`, and for each of both stamps: the quest, and how often and when in
///    the old stamp. Those last two are null if there was none, and all three if there's no
///    such stamp to give. Returns a row if it did something.
/// 2. The marked stats, the quest, and how often and when in the new stamp, or three
///    nulls. This one has to run for each of both stamps.
/// 3. The marked stats, and for each of both stamps: the quest if that stamp is erased, or
///    null.
/// 4. The marked stats, and the contract or null.
/// 5. The marked stats, and all three of `item_parameters`.
/// 7. The marked stats, and the new ones without the mark.
pub fn hand_in(prefix: Option<&str>) -> [String; 7] {
    let stats = table_name(prefix, "character_stats");
    let had_all = has_all(prefix, "?4", "?5");
    let had_stamp = has_stamp(prefix, ["?6", "?7", "?8"]);
    let had_second = has_stamp(prefix, ["?9", "?10", "?11"]);
    let is_marked =
        format!("EXISTS (SELECT 1 FROM {stats} WHERE character_id = ?1 AND stats = ?2)");
    [
        format!(
            "UPDATE {stats} SET stats = ?3 WHERE character_id = ?1 AND stats = ?2 AND {had_all} AND {had_stamp} AND {had_second} RETURNING character_id"
        ),
        record(
            prefix,
            ["?3", "?4", "?5"],
            &format!("?3 IS NOT NULL AND {is_marked}"),
        ),
        erase(prefix, ["?3", "?4"], &is_marked),
        contracts::give(prefix, "?3", &is_marked),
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
/// the fifth did. `None` if something wasn't as it was before.
pub fn handed_in(
    hand_in: &HandIn,
    is_marked: bool,
    rows: &[MovedRow],
) -> Result<Option<Moved>, StoreError> {
    if !is_marked && rows.is_empty() {
        return Ok(None);
    }
    let moved = items::moved(hand_in.deal.change(), rows)?;
    if moved.is_some() != is_marked {
        return Err(StoreError::new("an item was only handed in in part"));
    }
    Ok(moved)
}
