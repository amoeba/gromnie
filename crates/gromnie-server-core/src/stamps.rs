//! Quest stamps: which quests a character did, how often, and when they last did.
//!
//! This is how ACE keeps them, with quests by the name that its data has for them.
//! A quest says how long someone has to wait until they can do it again. In
//! `quest_definitions` in the world database are the quests, and in
//! `character_stamps` in the shard database is what each character did.
//!
//! What gives someone a stamp so far is taking an item that the world has for a
//! quest: see `items::placements`.
//!
//! TODO: undecided: a limit to how often someone can ever do a quest, which ACE's
//! data has as `max_solves`, and other things that gave stamps or needed them, such
//! as doors, portals and killing monsters.

use serde::Deserialize;

use crate::items::store::{change_items, has_all, remove_gone};
use crate::npcs::{ANY, Column, table, table_name};

/// What a character did about a quest. If they never did it, there's none.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Stamp {
    pub times: u32,
    /// When they last did, in seconds since 1970.
    pub stamped_at: f64,
}

/// A character gets a stamp, as part of a `Move`.
#[derive(Clone, Debug, PartialEq)]
pub struct StampChange {
    pub quest: String,
    pub before: Option<Stamp>,
    pub after: Stamp,
}

impl StampChange {
    /// Another stamp for someone who had `before`.
    pub fn new(quest: &str, before: Option<Stamp>, now: f64) -> Self {
        Self {
            quest: quest.into(),
            before,
            after: Stamp {
                times: before.map_or(1, |stamp| stamp.times.saturating_add(1)),
                stamped_at: now,
            },
        }
    }
}

/// How many seconds are left of a `wait` that started at `since`. `None` if it's
/// over.
pub(crate) fn time_left(since: f64, wait: u32, now: f64) -> Option<u32> {
    // The clock can have been set back since, or be broken.
    let passed = (now - since).max(0.0);
    let left = (f64::from(wait) - passed).ceil();
    (left > 0.0).then_some(left as u32)
}

/// As retail wrote it: "19h 57m 48s", or "20h 0s".
pub(crate) fn duration(seconds: u32) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    let (hours, minutes) = (minutes / 60, minutes % 60);
    let (days, hours) = (hours / 24, hours % 24);
    let mut parts = Vec::new();
    for (amount, unit) in [(days, "d"), (hours, "h"), (minutes, "m")] {
        if amount > 0 {
            parts.push(format!("{amount}{unit}"));
        }
    }
    parts.push(format!("{seconds}s"));
    parts.join(" ")
}

/// A quest: its name, and how many seconds someone has to wait.
///
/// TODO: These are temporary, until there's data for all quests. The names are
/// ACE's. Both waits are what players were told in retail captures.
const TEMPORARY: [(&str, u32); 2] = [(AXE_QUEST, 20 * 60 * 60), (LETTER_QUEST, 20 * 60 * 60)];
pub(crate) const AXE_QUEST: &str = "AxeBrogordQuest";
pub(crate) const LETTER_QUEST: &str = "HoltburgNoteBrogord1204";

/// The wait of a temporary quest.
pub(crate) fn temporary_wait(quest: &str) -> Option<u32> {
    let quest = TEMPORARY.iter().find(|(name, _)| *name == quest);
    quest.map(|(_, wait)| *wait)
}

/// The columns of `quest_definitions`, apart from `temporary`.
const QUESTS: [(&str, Column); 2] = [("name", Column::Name), ("min_delta", ANY)];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn world_schema(prefix: Option<&str>) -> String {
    let rows = TEMPORARY.map(|(name, wait)| format!("'{name}', {wait}"));
    table(&table_name(prefix, "quest_definitions"), &QUESTS, 1, &rows)
}

fn stamps(prefix: Option<&str>) -> String {
    table_name(prefix, "character_stamps")
}

pub(crate) fn shard_schema(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    let max = u32::MAX;
    format!(
        "CREATE TABLE IF NOT EXISTS {stamps} (character_id INTEGER NOT NULL, quest TEXT NOT NULL, times INTEGER NOT NULL CHECK (typeof(times) = 'integer' AND times BETWEEN 1 AND {max}), stamped_at REAL NOT NULL CHECK (typeof(stamped_at) = 'real'), PRIMARY KEY (character_id, quest));"
    )
}

/// Parameters: the character's ID and the quest. Selects the fields of `Stamp`,
/// in their order.
pub fn find(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    format!("SELECT times, stamped_at FROM {stamps} WHERE character_id = ?1 AND quest = ?2")
}

/// Statements that have to run in one transaction, in this order, for a move that
/// comes with a stamp. The first stamps the character, if everything is still as
/// it was before. The others are those of `items::store::move_items`, which only do
/// something after that.
///
/// Parameters of the first two, starting with `?1`:
///
/// 1. The character's ID, the quest, how often and when in the new stamp, the same
///    two of the old stamp or two nulls, and the first two of `move_parameters`.
/// 2. The same first four, without the old stamp, and all three of
///    `move_parameters`.
///
/// The last has none.
pub fn move_items(prefix: Option<&str>) -> [String; 3] {
    let stamps = stamps(prefix);
    let had_all = has_all(prefix, "?7", "?8");
    let is_stamped = format!(
        "EXISTS (SELECT 1 FROM {stamps} WHERE character_id = ?1 AND quest = ?2 AND times = ?3 AND stamped_at = ?4)"
    );
    [
        format!(
            "INSERT INTO {stamps} (character_id, quest, times, stamped_at) SELECT ?1, ?2, ?3, ?4 WHERE (SELECT COUNT(*) FROM {stamps} WHERE character_id = ?1 AND quest = ?2) = (?5 IS NOT NULL) AND (?5 IS NULL OR EXISTS (SELECT 1 FROM {stamps} WHERE character_id = ?1 AND quest = ?2 AND times = ?5 AND stamped_at = ?6)) AND {had_all} ON CONFLICT (character_id, quest) DO UPDATE SET times = excluded.times, stamped_at = excluded.stamped_at"
        ),
        change_items(prefix, ["?5", "?6", "?7"], &is_stamped),
        remove_gone(prefix),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_over_when_all_of_it_passed() {
        let left = |passed: f64| time_left(1000.0, 7200, 1000.0 + passed);
        assert_eq!(left(0.0), Some(7200));
        assert_eq!(left(0.5), Some(7200));
        assert_eq!(left(7199.5), Some(1));
        assert_eq!(left(7200.0), None);
        // A clock that's set back or broken doesn't help.
        assert_eq!(left(-9999.0), Some(7200));
        assert_eq!(left(f64::NAN), Some(7200));
        assert_eq!(time_left(1000.0, 0, 0.0), None);
    }

    #[test]
    fn times_are_written_as_retail_did() {
        for (seconds, text) in [
            (1, "1s"),
            (71868, "19h 57m 48s"),
            (72000, "20h 0s"),
            (90061, "1d 1h 1m 1s"),
        ] {
            assert_eq!(duration(seconds), text);
        }
    }

    #[test]
    fn stamps_are_counted() {
        let first = StampChange::new("Quest", None, 5.0);
        assert_eq!((first.after.times, first.after.stamped_at), (1, 5.0));
        let second = StampChange::new("Quest", Some(first.after), 9.0);
        assert_eq!(second.before, Some(first.after));
        assert_eq!((second.after.times, second.after.stamped_at), (2, 9.0));
        let most = Stamp {
            times: u32::MAX,
            stamped_at: 9.0,
        };
        let after = StampChange::new("Quest", Some(most), 10.0).after;
        assert_eq!(after.times, u32::MAX);
    }
}
