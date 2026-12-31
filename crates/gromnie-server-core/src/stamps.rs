//! Quest stamps: which quests a character did, how often, and when they last did.
//!
//! This is how ACE keeps them, with quests by the name that its data has for them.
//! A quest says how long someone has to wait until they can do it again, and how
//! often they ever can. In `quest_definitions` in the world database are the quests,
//! and in `character_stamps` in the shard database is what each character did.
//!
//! Two things give someone a stamp so far: taking an item that the world has for a
//! quest (see `items::placements`), and NPCs (see `npc_emotes`). For a quest that counts
//! kills, an NPC gives a stamp with 0 times, and each kill adds one (see `world::deaths`).
//! The limit of such a quest is how many it asks for. Some begin with the first kill instead.
//!
//! NPCs ask for them, and some portals only open for those who have one (see `portals`).
//!
//! TODO: undecided: other things that gave stamps or needed them, such as doors.

use serde::Deserialize;

use crate::items::store::{change_items, has_all, remove_gone};
use crate::npcs::{ANY, Column, table, table_name};
use crate::store::StoreError;

/// What a character did about a quest. If they never did it, there's none. For one that
/// counts kills, `times` is how many there were, and there's one from when they took it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Stamp {
    pub times: u32,
    /// When they last did, in seconds since 1970.
    pub stamped_at: f64,
}

/// A quest: a row of `quest_definitions`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Quest {
    pub(crate) name: String,
    /// How many seconds someone has to wait until they can do it again.
    pub(crate) wait: u32,
    /// How often someone can ever do it, or 0 if there's no limit.
    pub(crate) max_solves: u32,
}

impl Quest {
    /// Whether someone with this stamp did it too often to do it again.
    pub(crate) fn is_used_up(&self, stamp: Option<Stamp>) -> bool {
        self.max_solves > 0 && stamp.is_some_and(|stamp| stamp.times >= self.max_solves)
    }

    /// Whether someone with this stamp can do it now, as in ACE
    /// (`QuestManager.CanSolve`).
    pub(crate) fn is_open(&self, stamp: Option<Stamp>, now: f64) -> bool {
        let waits = stamp.is_some_and(|it| time_left(it.stamped_at, self.wait, now).is_some());
        !waits && !self.is_used_up(stamp)
    }
}

/// A character gets a stamp, as part of a `Move`, or loses one, as part of a `HandIn`.
#[derive(Clone, Debug, PartialEq)]
pub struct StampChange {
    pub quest: String,
    pub before: Option<Stamp>,
    pub after: Option<Stamp>,
}

impl StampChange {
    /// Another stamp for someone who had `before`.
    pub fn new(quest: &str, before: Option<Stamp>, now: f64) -> Self {
        let times = before.map_or(1, |stamp| stamp.times.saturating_add(1));
        Self::set(quest, before, times, now)
    }

    /// They did it this many times now, whatever was before.
    pub fn set(quest: &str, before: Option<Stamp>, times: u32, now: f64) -> Self {
        Self {
            quest: quest.into(),
            before,
            after: Some(Stamp {
                times,
                stamped_at: now,
            }),
        }
    }

    /// It's as if they had never done it.
    pub fn erase(quest: &str, before: Option<Stamp>) -> Self {
        Self {
            quest: quest.into(),
            before,
            after: None,
        }
    }

    /// The new stamp, for a `Move`, which can't take one away.
    pub fn given(&self) -> Result<Stamp, StoreError> {
        let after = self.after;
        after.ok_or_else(|| StoreError::new("only a hand-in can erase a stamp"))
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

/// The name, wait and limit of each quest.
///
/// TODO: These are temporary, until there's data for all quests. The names are
/// ACE's, and so are the limits. Both waits are what players were told in retail
/// captures. The four after that are what newcomers do in Holtburg. The client's
/// own list of contracts has the names of the first five too.
///
/// The Royal Guard's two quests are ACE's, with their wait and limit: the first is the
/// counter, and the second says when it can be done again. Players were told to wait as
/// long for other quests in the captures.
///
/// Those of Aun Akuarea have ACE's names. The first counts five Mud Golem Sludge Lords, as
/// in the captures, where ACE has a limit of 11. The second is for having that task, and the
/// third counts all of them, for a contract too, whose list in the client says 10.
///
/// The next four are the Holtburg part of Regicide, with ACE World's names, waits and limits. In
/// the captures, players were told to wait as long for the note.
///
/// The last two are for masteries of Summoning. All about them is from ACE World.
const TEMPORARY: [(&str, u32, u32); 17] = [
    (AXE_QUEST, 20 * 60 * 60, 0),
    (LETTER_QUEST, 20 * 60 * 60, 0),
    (LIFESTONE_QUEST, 0, 1),
    (BARTENDER_QUEST, 0, 1),
    (PATHWARDEN_QUEST, 0, 1),
    (TOKEN_QUEST, 0, 1),
    (MUKKIR_COUNTER, 0, 15),
    (MUKKIR_QUEST, 20 * 60 * 60, 0),
    (SLUDGE_LORD_COUNTER, 0, 5),
    (SLUDGE_LORD_QUEST, 0, 1),
    (SLUDGE_LORD_TOTAL, 0, 10),
    (NOTE_QUEST, 20 * 60 * 60, 0),
    (TEMPLE_QUEST, 0, 1),
    (SPHERULE_QUEST, 20 * 60 * 60, 0),
    (HOLTBURG_QUEST, 20 * 60 * 60, 0),
    (FREE_MASTERY_QUEST, 0, 1),
    (MASTERY_QUEST, 27 * 24 * 60 * 60, 0),
];
pub(crate) const AXE_QUEST: &str = "AxeBrogordQuest";
pub(crate) const LETTER_QUEST: &str = "HoltburgNoteBrogord1204";
pub(crate) const LIFESTONE_QUEST: &str = "LifestoneFound1111";
pub(crate) const BARTENDER_QUEST: &str = "BartenderFound1111";
pub(crate) const PATHWARDEN_QUEST: &str = "PathwardenFound1111";
/// Giving him the token.
pub(crate) const TOKEN_QUEST: &str = "PathwardenComplete";
/// How many Small Fledgling Mukkirs someone killed.
pub(crate) const MUKKIR_COUNTER: &str = "KillTaskSmallFledglingMukkir0806";
pub(crate) const MUKKIR_QUEST: &str = "KillTaskSmallFledglingMukkirCompleted0806";
/// How many Mud Golem Sludge Lords someone killed for Aun Akuarea.
pub(crate) const SLUDGE_LORD_COUNTER: &str = "GolemMudSludgeLordSlayerQuest";
pub(crate) const SLUDGE_LORD_QUEST: &str = "OnGolemMudSludgeLordSlayerQuest";
/// How many they killed at all.
pub(crate) const SLUDGE_LORD_TOTAL: &str = "TotalGolemMudSludgeLordDead";

/// Taking A Cryptic Note from the corpse of a Hollow Minion.
pub(crate) const NOTE_QUEST: &str = "NoteRegicideHoltburgPickUp";
/// Giving that to Sir Rylanan, which opens the portal to the Asuger Temple.
pub(crate) const TEMPLE_QUEST: &str = "PortalAsugerTemplePermissionGiven";
/// Taking the Glass Spherule from the chest there.
pub(crate) const SPHERULE_QUEST: &str = "SpheruleRegicidePickUp";
/// Giving that to him, too.
pub(crate) const HOLTBURG_QUEST: &str = "HoltburgComplete";
/// Getting the first mastery from a statue in Arwic.
pub(crate) const FREE_MASTERY_QUEST: &str = "UsedFreeSummoningMasteryReset";
/// Getting any mastery there.
pub(crate) const MASTERY_QUEST: &str = "UsedSummoningMasteryReset";

fn temporary(quest: &str) -> Option<&(&str, u32, u32)> {
    TEMPORARY.iter().find(|(name, ..)| *name == quest)
}

/// The wait of a temporary quest.
pub(crate) fn temporary_wait(quest: &str) -> Option<u32> {
    temporary(quest).map(|(_, wait, _)| *wait)
}

/// How often someone can ever do a temporary quest.
pub(crate) fn temporary_limit(quest: &str) -> Option<u32> {
    temporary(quest).map(|(.., max_solves)| *max_solves)
}

/// The columns of `quest_definitions`, apart from `temporary`.
const QUESTS: [(&str, Column); 3] = [
    ("name", Column::Name),
    ("min_delta", ANY),
    ("max_solves", ANY),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn world_schema(prefix: Option<&str>) -> String {
    let rows = TEMPORARY.map(|(name, wait, max_solves)| format!("'{name}', {wait}, {max_solves}"));
    table(&table_name(prefix, "quest_definitions"), &QUESTS, 1, &rows)
}

fn stamps(prefix: Option<&str>) -> String {
    table_name(prefix, "character_stamps")
}

pub(crate) fn shard_schema(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    let max = u32::MAX;
    format!(
        "CREATE TABLE IF NOT EXISTS {stamps} (character_id INTEGER NOT NULL, quest TEXT NOT NULL, times INTEGER NOT NULL CHECK (typeof(times) = 'integer' AND times BETWEEN 0 AND {max}), stamped_at REAL NOT NULL CHECK (typeof(stamped_at) = 'real'), PRIMARY KEY (character_id, quest));"
    )
}

/// Parameters: the character's ID and the quest. Selects the fields of `Stamp`,
/// in their order.
pub fn find(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    format!("SELECT times, stamped_at FROM {stamps} WHERE character_id = ?1 AND quest = ?2")
}

/// A condition: the character ?1 has exactly this stamp for `quest`, or none if
/// `times` is null. All three are parameters.
pub(crate) fn has_stamp(prefix: Option<&str>, [quest, times, time]: [&str; 3]) -> String {
    let stamps = stamps(prefix);
    format!(
        "(SELECT COUNT(*) FROM {stamps} WHERE character_id = ?1 AND quest = {quest}) = ({times} IS NOT NULL) AND ({times} IS NULL OR EXISTS (SELECT 1 FROM {stamps} WHERE character_id = ?1 AND quest = {quest} AND times = {times} AND stamped_at = {time}))"
    )
}

/// Stamps the character ?1, if `condition` is met. The others are the parameters with
/// the new stamp.
pub(crate) fn record(
    prefix: Option<&str>,
    [quest, times, time]: [&str; 3],
    condition: &str,
) -> String {
    let stamps = stamps(prefix);
    format!(
        "INSERT INTO {stamps} (character_id, quest, times, stamped_at) SELECT ?1, {quest}, {times}, {time} WHERE {condition} ON CONFLICT (character_id, quest) DO UPDATE SET times = excluded.times, stamped_at = excluded.stamped_at"
    )
}

/// One more kill for a quest, if the character has a stamp for it, or if a kill begins it.
/// Returns a row with how many there are now. Parameters: the character's ID, the quest, how
/// many it asks for, which is also the most that it counts, the time, and 1 if a kill begins
/// the quest, or 0.
pub fn count_kill(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    format!(
        "INSERT INTO {stamps} AS s (character_id, quest, times, stamped_at) SELECT ?1, ?2, MIN(1, ?3), ?4 WHERE ?5 = 1 OR EXISTS (SELECT 1 FROM {stamps} WHERE character_id = ?1 AND quest = ?2) ON CONFLICT (character_id, quest) DO UPDATE SET times = MIN(s.times + 1, ?3), stamped_at = ?4 RETURNING times"
    )
}

/// Erases the stamps of the character ?1 for these quests, if `condition` is met. Both are
/// parameters, or null for none.
pub(crate) fn erase(prefix: Option<&str>, [first, second]: [&str; 2], condition: &str) -> String {
    let stamps = stamps(prefix);
    format!(
        "DELETE FROM {stamps} WHERE character_id = ?1 AND quest IN ({first}, {second}) AND {condition}"
    )
}

/// Erases stamps of the character ?1, for the operator: the one for the quest ?2, or all if
/// that's null. Returns the quests.
pub fn reset(prefix: Option<&str>) -> String {
    let stamps = stamps(prefix);
    format!(
        "DELETE FROM {stamps} WHERE character_id = ?1 AND (?2 IS NULL OR quest = ?2) RETURNING quest"
    )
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
    let had_stamp = has_stamp(prefix, ["?2", "?5", "?6"]);
    let is_stamped = format!(
        "EXISTS (SELECT 1 FROM {stamps} WHERE character_id = ?1 AND quest = ?2 AND times = ?3 AND stamped_at = ?4)"
    );
    [
        record(
            prefix,
            ["?2", "?3", "?4"],
            &format!("{had_stamp} AND {had_all}"),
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

    /// ACE's data has quests with a wait, with a limit, and with both.
    #[test]
    fn a_quest_is_open_until_it_is_done_too_often_or_too_early() {
        let did = |times| {
            Some(Stamp {
                times,
                stamped_at: 1000.0,
            })
        };
        for (wait, max_solves, stamp, now, is_open) in [
            (60, 1, None, 0.0, true),
            (0, 0, did(500), 1000.0, true),
            (60, 0, did(1), 1059.0, false),
            (60, 0, did(1), 1060.0, true),
            (0, 1, did(1), 9999.0, false),
            (0, 2, did(1), 1000.0, true),
            (60, 2, did(1), 1059.0, false),
            (60, 2, did(2), 9999.0, false),
        ] {
            let name = "Quest".into();
            let quest = Quest {
                name,
                wait,
                max_solves,
            };
            assert_eq!(quest.is_open(stamp, now), is_open, "{quest:?} {stamp:?}");
        }
    }

    #[test]
    fn stamps_are_counted() {
        let first = StampChange::new("Quest", None, 5.0);
        let stamp = |times, stamped_at| Some(Stamp { times, stamped_at });
        assert_eq!(first.after, stamp(1, 5.0));
        let second = StampChange::new("Quest", first.after, 9.0);
        assert_eq!(second.before, first.after);
        assert_eq!(second.after, stamp(2, 9.0));
        let most = Stamp {
            times: u32::MAX,
            stamped_at: 9.0,
        };
        let after = StampChange::new("Quest", Some(most), 10.0).after;
        assert_eq!(after, stamp(u32::MAX, 10.0));
    }
}
