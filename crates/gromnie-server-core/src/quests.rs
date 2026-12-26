//! Quests: an NPC wants an item, and gives something for it.
//!
//! The table `quests` in the world database has them, by the class of the NPC.
//! The server reads them with the NPCs, once. How often a character completed
//! each quest, and when it last did, is in `character_quests` in the shard
//! database, by the number of the quest.
//!
//! A vendor can't have quests. The client sells what a player drops on a vendor, and
//! never asks to give it.
//!
//! Taking the item, giving the reward and recording it is one change in the
//! store: see `Completion`.
//!
//! TODO: undecided: quests with more than one step, or that want more than one
//! item at once, and the client's list of quests. That one only gets numbers, and
//! has the texts of retail's quests for them.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;

use crate::experience::CharacterStats;
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::deals::Deal;
use crate::items::store::{self as items, Moved, MovedRow, move_parameters};
use crate::items::{Definition, Stack};
use crate::npcs::{ANY, CLASS, Column, NpcRecord, is_readable, table, table_name};
use crate::store::StoreError;

/// The shortest time in seconds until a character can complete a quest again, so
/// that nobody can get rewards without end.
pub const MIN_WAIT: u32 = 60 * 60;

/// A quest as it's stored: a row of `quests`, without the NPC that has it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct QuestRecord {
    /// What characters completed is stored with this number, so a new quest needs
    /// a new one.
    pub id: u32,
    /// The class of the item that the NPC wants. It takes one.
    pub wants: u32,
    /// The class of the reward.
    pub gives: u32,
    /// How many of it, at most 65,535. 0 if there's no reward.
    pub amount: u32,
    pub experience: u32,
    /// How many seconds later the same character can complete it again: at least
    /// `MIN_WAIT`, or 0 if that's never.
    pub wait: u32,
    /// What the NPC says when it gets the item.
    pub thanks: String,
    /// What it says to someone who can't complete the quest now, or not again.
    pub again: String,
}

/// A quest that players can complete.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Quest {
    pub(crate) id: u32,
    pub(crate) wants: u32,
    pub(crate) reward: Option<Stack>,
    pub(crate) experience: u32,
    wait: Option<u32>,
    pub(crate) thanks: String,
    pub(crate) again: String,
}

/// What a character did about a quest. If it never completed it, there's none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub times: u32,
    /// In seconds since 1970.
    pub completed_at: f64,
}

/// Whether a character can complete a quest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Availability {
    Now,
    /// In this many seconds.
    Later(u32),
    Never,
}

impl QuestRecord {
    /// `None` if nobody could complete it, or clients couldn't be told about it.
    pub(crate) fn quest(self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Quest> {
        let is_text = |text: &String| {
            text.chars().count() <= MAX_MESSAGE_LENGTH
                && !text.trim().is_empty()
                && is_readable(text)
        };
        let is_possible = (self.wait == 0 || self.wait >= MIN_WAIT)
            && definitions.contains_key(&self.wants)
            && [&self.thanks, &self.again].into_iter().all(is_text);
        if !is_possible {
            return None;
        }
        let reward = match self.amount {
            0 => None,
            amount => Some(Stack {
                definition: definitions.get(&self.gives)?.clone(),
                amount: amount.try_into().ok()?,
            }),
        };
        Some(Quest {
            id: self.id,
            wants: self.wants,
            reward,
            experience: self.experience,
            wait: (self.wait > 0).then_some(self.wait),
            thanks: self.thanks,
            again: self.again,
        })
    }
}

impl Quest {
    pub(crate) fn availability(&self, progress: Option<Progress>, now: f64) -> Availability {
        let Some(progress) = progress else {
            return Availability::Now;
        };
        let Some(wait) = self.wait else {
            return Availability::Never;
        };
        let passed = now - progress.completed_at;
        if passed >= f64::from(wait) {
            return Availability::Now;
        }
        // The clock can have been set back since, or be broken.
        let left = (f64::from(wait) - passed.max(0.0)).ceil();
        Availability::Later((left as u32).clamp(1, wait))
    }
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

/// Everything that changes when a character completes a quest, for
/// `Store::complete_quest`: all of it or nothing, and only if the character has
/// exactly what this was planned with.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub quest: u32,
    pub before: Option<Progress>,
    pub after: Progress,
    /// The item that the NPC takes, and the reward.
    pub deal: Deal,
    pub old_stats: CharacterStats,
    pub stats: CharacterStats,
}

/// TODO: These are temporary, like the NPCs that have them.
pub(crate) fn temporary() -> [QuestRecord; 2] {
    let daily = QuestRecord {
        id: 1,
        wants: 258, // Apple
        gives: 273, // Pyreal
        amount: 25,
        experience: 200,
        // Nearly all quests in the captures that said how long it takes had this.
        wait: 20 * 60 * 60,
        thanks: "An apple! Thank you. Here, buy yourself something nice from Orla.".into(),
        again: "That's kind of you, but one apple a day is enough for me.".into(),
    };
    let once = QuestRecord {
        id: 2,
        wants: 259, // Bread
        gives: 166, // Sack
        amount: 1,
        experience: 500,
        wait: 0,
        thanks: "Fresh bread! Take my old sack. I won't walk that far again.".into(),
        again: "Keep your bread. You've done enough for me already.".into(),
    };
    [daily, once]
}

/// The columns of `quests`, apart from `temporary`.
const QUESTS: [(&str, Column); 9] = [
    ("id", ANY),
    ("npc", CLASS),
    ("wants", ANY),
    ("gives", ANY),
    ("amount", Column::Number(0, u16::MAX as u32)),
    ("experience", ANY),
    ("wait", Column::ZeroOrFrom(MIN_WAIT)),
    ("thanks", Column::Name),
    ("again", Column::Name),
];

/// The table, with the quests of these NPCs as temporary rows.
pub(crate) fn schema(prefix: Option<&str>, npcs: &[NpcRecord]) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let quests = npcs
        .iter()
        .flat_map(|npc| npc.quests.iter().map(|quest| (npc.class, quest)));
    let rows = quests.map(|(npc, quest)| {
        let QuestRecord {
            id,
            wants,
            gives,
            amount,
            experience,
            wait,
            thanks,
            again,
        } = quest;
        let [thanks, again] = [thanks, again].map(|line| text(line));
        format!("{id}, {npc}, {wants}, {gives}, {amount}, {experience}, {wait}, {thanks}, {again}")
    });
    let rows: Vec<String> = rows.collect();
    table(&table_name(prefix, "quests"), &QUESTS, 1, &rows)
}

/// An expression: a JSON array with the `QuestRecord`s of the class that `class`
/// is.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let quests = table_name(prefix, "quests");
    let fields = QUESTS.iter().filter(|(name, _)| *name != "npc");
    let fields = fields.map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.collect::<Vec<_>>().join(", ");
    format!(
        "json((SELECT json_group_array(json(quest)) FROM (SELECT json_object({fields}) AS quest FROM {quests} WHERE npc = {class} ORDER BY id)))"
    )
}

fn progress_table(prefix: Option<&str>) -> String {
    table_name(prefix, "character_quests")
}

pub(crate) fn shard_schema(prefix: Option<&str>) -> String {
    let progress = progress_table(prefix);
    let max = u32::MAX;
    format!(
        "CREATE TABLE IF NOT EXISTS {progress} (character_id INTEGER NOT NULL, quest INTEGER NOT NULL, times INTEGER NOT NULL CHECK (typeof(times) = 'integer' AND times BETWEEN 1 AND {max}), completed_at REAL NOT NULL CHECK (typeof(completed_at) = 'real'), PRIMARY KEY (character_id, quest));"
    )
}

/// Parameters: the character's ID and the quest. Selects the fields of
/// `Progress`, in their order.
pub fn progress(prefix: Option<&str>) -> String {
    let progress = progress_table(prefix);
    format!("SELECT times, completed_at FROM {progress} WHERE character_id = ?1 AND quest = ?2")
}

/// Statements that have to run in one transaction, in this order. The first
/// records that the quest is completed, if everything is still as it was before,
/// and returns a row if it did. The others only do something after that:
/// moving the items, which returns a `MovedRow` for each, removing what's gone,
/// and replacing the stats. `completed` says what came of it.
///
/// If someone else completed the quest since, even at the same time, the
/// character doesn't have the same items anymore. So then nothing happens.
///
/// Parameters: `?1` to `?4` are the character's ID, the quest, and the new
/// progress. After those, the first has the old progress or two nulls, the text of
/// the old stats, and the first two of `move_parameters`. The second has all
/// three of those. The third has no parameters at all. The last has the text of the
/// old stats, and the new one.
pub fn complete(prefix: Option<&str>) -> [String; 4] {
    let progress = progress_table(prefix);
    let stats = table_name(prefix, "character_stats");
    let had_all = items::has_all(prefix, "?8", "?9");
    let is_recorded = format!(
        "EXISTS (SELECT 1 FROM {progress} WHERE character_id = ?1 AND quest = ?2 AND times = ?3 AND completed_at = ?4)"
    );
    [
        format!(
            "INSERT INTO {progress} (character_id, quest, times, completed_at) SELECT ?1, ?2, ?3, ?4 WHERE (SELECT COUNT(*) FROM {progress} WHERE character_id = ?1 AND quest = ?2) = (?5 IS NOT NULL) AND (?5 IS NULL OR EXISTS (SELECT 1 FROM {progress} WHERE character_id = ?1 AND quest = ?2 AND times = ?5 AND completed_at = ?6)) AND EXISTS (SELECT 1 FROM {stats} WHERE character_id = ?1 AND stats = ?7) AND {had_all} ON CONFLICT (character_id, quest) DO UPDATE SET times = excluded.times, completed_at = excluded.completed_at RETURNING times"
        ),
        items::change_items(prefix, ["?5", "?6", "?7"], &is_recorded),
        items::remove_gone(prefix),
        format!(
            "UPDATE {stats} SET stats = ?6 WHERE character_id = ?1 AND stats = ?5 AND {is_recorded}"
        ),
    ]
}

/// The parameters about items: see `complete`.
pub fn item_parameters(character_id: u32, completion: &Completion) -> [String; 3] {
    move_parameters(character_id, completion.deal.change())
}

/// What came of `complete`: whether its first statement returned a row, and what
/// the second did. `None` if something wasn't as it was before.
pub fn completed(
    completion: &Completion,
    is_recorded: bool,
    rows: &[MovedRow],
) -> Result<Option<Moved>, StoreError> {
    let moved = items::moved(completion.deal.change(), rows)?;
    if moved.is_some() != is_recorded {
        return Err(StoreError::new("a quest was only completed in part"));
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{by_class, temporary as definitions};

    fn quest(change: impl FnOnce(&mut QuestRecord)) -> Option<Quest> {
        let [mut record, _] = temporary();
        change(&mut record);
        record.quest(&by_class(definitions().into()))
    }

    fn after(quest: &Quest, seconds: f64) -> Availability {
        let progress = Progress {
            times: 1,
            completed_at: 1000.0,
        };
        quest.availability(Some(progress), 1000.0 + seconds)
    }

    #[test]
    fn a_quest_can_be_completed_again_after_a_while() {
        let quest = quest(|quest| quest.wait = 7200).unwrap();
        assert_eq!(quest.availability(None, 0.0), Availability::Now);
        assert_eq!(after(&quest, 0.0), Availability::Later(7200));
        assert_eq!(after(&quest, 7199.5), Availability::Later(1));
        assert_eq!(after(&quest, 7200.0), Availability::Now);
        // A clock that's set back or broken doesn't help.
        assert_eq!(after(&quest, -9999.0), Availability::Later(7200));
        assert_eq!(after(&quest, f64::NAN), Availability::Later(7200));
    }

    #[test]
    fn a_quest_without_a_wait_can_be_completed_once() {
        let quest = quest(|quest| quest.wait = 0).unwrap();
        assert_eq!(quest.availability(None, 0.0), Availability::Now);
        assert_eq!(after(&quest, 1e12), Availability::Never);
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
    fn quests_that_would_not_work_are_left_out() {
        assert!(quest(|_| {}).is_some());
        assert!(quest(|quest| quest.wait = MIN_WAIT).is_some());
        let without = quest(|quest| (quest.gives, quest.amount) = (0, 0));
        assert_eq!(without.unwrap().reward, None);
        let changes: [fn(&mut QuestRecord); 7] = [
            |quest| quest.amount = 0x1_0000,
            |quest| quest.wait = MIN_WAIT - 1,
            |quest| quest.wants = 1, // Unknown
            |quest| quest.gives = 1,
            |quest| quest.thanks = " ".into(),
            |quest| quest.again = "日本".into(), // Clients can't show it
            |quest| quest.thanks = "a".repeat(MAX_MESSAGE_LENGTH + 1),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            assert_eq!(quest(change), None, "change {i}");
        }
    }
}
