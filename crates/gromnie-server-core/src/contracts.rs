//! Contracts: the quests that players see on a list of their own, with how far they
//! got. NPCs give them out (see `npc_emotes`), and so do
//! items that are used up for it. Players can abandon them.
//!
//! In `contract_definitions` in the world database is which stamps start and finish
//! the quest of each (see `stamps`). The client has everything else about them. In
//! `character_contracts` in the shard database is which ones each character has. How
//! far they got follows from their stamps, so it isn't stored.
//!
//! One contract has a progress: how many monsters someone killed, which is how often they
//! did a quest that counts them. The client shows it next to how many it wants.
//!
//! TODO: The client's data also has contracts with a time until they can be done again.
//! Picking up an item can also give a stamp, but no contract here follows one of those.

use std::collections::BTreeMap;
use std::sync::Arc;

use asheron_rs::enums::{ContractId, ContractStage};
use serde::Deserialize;

use crate::npcs::{ANY, Column, table, table_name};
use crate::stamps::{BARTENDER_QUEST, LIFESTONE_QUEST, PATHWARDEN_QUEST, SLUDGE_LORD_TOTAL, Stamp};

/// How many contracts someone can have. In retail's captures, six tables have exactly
/// this many, and none has more. ACE has the same limit.
pub const MAX_CONTRACTS: usize = 100;

/// The stage of a contract that counts something and is at 0. Each one more is another
/// stage: in the captures, 378 kills changed one like that. It's `ProgressCounter` in ACE's
/// `ContractTracker.cs`, and asheron-rs has no name for it.
const COUNTING: u32 = 4;

/// A contract as it's stored: a row of `contract_definitions`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ContractRecord {
    /// `ContractId`
    pub id: u32,
    /// The quest whose stamp says that they're working on it, or empty.
    pub started: String,
    /// The quest whose stamp says that they're done, or empty.
    pub finished: String,
    /// The quest whose stamp says how far they are, or empty.
    pub progress: String,
}

/// A contract that clients know.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Contract {
    pub(crate) id: ContractId,
    started: String,
    finished: String,
    progress: String,
}

/// By their numbers.
pub(crate) type Contracts = BTreeMap<u32, Arc<Contract>>;

impl ContractRecord {
    /// `None` if clients don't know it.
    pub(crate) fn contract(self) -> Option<Contract> {
        Some(Contract {
            id: ContractId::try_from(self.id).ok()?,
            started: self.started,
            finished: self.finished,
            progress: self.progress,
        })
    }
}

impl Contract {
    pub(crate) fn number(&self) -> u32 {
        self.id.clone() as u32
    }
}

/// What a character has, as it's stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracked {
    /// The numbers of their contracts.
    pub contracts: Vec<u32>,
    /// All quests that they have a stamp for.
    pub quests: Vec<(String, Stamp)>,
}

/// A row of `tracked`: one or the other.
#[derive(Debug, Deserialize)]
pub struct TrackedRow {
    pub contract: Option<u32>,
    pub quest: Option<String>,
    /// How often they did that quest, and when they last did: see `Stamp`.
    pub times: Option<u32>,
    pub stamped_at: Option<f64>,
}

impl FromIterator<TrackedRow> for Tracked {
    fn from_iter<I: IntoIterator<Item = TrackedRow>>(rows: I) -> Self {
        let mut tracked = Self::default();
        for row in rows {
            tracked.contracts.extend(row.contract);
            let stamp = row.times.zip(row.stamped_at);
            let stamp = stamp.map(|(times, stamped_at)| Stamp { times, stamped_at });
            tracked.quests.extend(row.quest.zip(stamp));
        }
        tracked
    }
}

/// What the client was told. While an NPC still talks, more can be stored already.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    contracts: Contracts,
    /// How often the character did each.
    quests: BTreeMap<String, u32>,
}

impl Tracker {
    /// Contracts that there's no definition for are left out.
    pub(crate) fn new(tracked: &Tracked, all: &Contracts) -> Self {
        let contracts = tracked.contracts.iter();
        let contracts = contracts.filter_map(|id| Some((*id, all.get(id)?.clone())));
        let quests = tracked.quests.iter();
        Self {
            contracts: contracts.collect(),
            quests: quests
                .map(|(it, stamp)| (it.clone(), stamp.times))
                .collect(),
        }
    }

    pub(crate) fn contracts(&self) -> impl Iterator<Item = (&Arc<Contract>, u32)> {
        let contracts = self.contracts.values();
        contracts.map(|contract| (contract, self.stage(contract)))
    }

    /// `ContractStage`, or `COUNTING` and what it counted.
    fn stage(&self, contract: &Contract) -> u32 {
        let times = |quest: &String| match quest.is_empty() {
            true => None,
            false => self.quests.get(quest),
        };
        if times(&contract.finished).is_some() {
            ContractStage::DoneOrPendingRepeat as u32
        } else if let Some(times) = times(&contract.progress) {
            COUNTING.saturating_add(*times)
        } else if times(&contract.started).is_some() {
            ContractStage::InProgress as u32
        } else {
            ContractStage::New as u32
        }
    }

    /// The client hears about this contract. Returns its stage, or `None` if the client
    /// has it already.
    pub(crate) fn add(&mut self, contract: Arc<Contract>) -> Option<u32> {
        let stage = self.stage(&contract);
        let before = self.contracts.insert(contract.number(), contract);
        before.is_none().then_some(stage)
    }

    /// The client hears about this stamp, with how often they did the quest now. Returns the
    /// contracts that it's for, in the order of their numbers, with their stages.
    pub(crate) fn stamp(&mut self, quest: String, times: u32) -> Vec<(Arc<Contract>, u32)> {
        self.quests.insert(quest.clone(), times);
        self.about(&quest)
    }

    /// The same for one that the character lost.
    pub(crate) fn erase(&mut self, quest: &str) -> Vec<(Arc<Contract>, u32)> {
        self.quests.remove(quest);
        self.about(quest)
    }

    /// The contracts that this quest is for, with their stages.
    fn about(&self, quest: &str) -> Vec<(Arc<Contract>, u32)> {
        let contracts = self.contracts.values();
        let about = contracts.filter(|it| {
            [&it.started, &it.finished, &it.progress]
                .into_iter()
                .any(|it| it == quest)
        });
        let about = about.cloned();
        let with_stage = |contract: Arc<Contract>| {
            let stage = self.stage(&contract);
            (contract, stage)
        };
        about.map(with_stage).collect()
    }

    /// Whether the client has it.
    pub(crate) fn has(&self, number: u32) -> bool {
        self.contracts.contains_key(&number)
    }

    /// Returns the contract and its stage, if the client had it.
    pub(crate) fn remove(&mut self, number: u32) -> Option<(Arc<Contract>, u32)> {
        let contract = self.contracts.remove(&number)?;
        let stage = self.stage(&contract);
        Some((contract, stage))
    }
}

/// TODO: These are temporary, until there's data for all contracts. The names of the
/// quests are those in the client's own list of contracts.
///
/// The one for the Mud Golem Sludge Lords is the example of one that counts kills.
pub(crate) fn temporary() -> [ContractRecord; 6] {
    let contract = |id: ContractId, started: &str, finished: &str| ContractRecord {
        id: id as u32,
        started: started.into(),
        finished: finished.into(),
        progress: String::new(),
    };
    [
        contract(
            ContractId::Contract185FindTheBarkeeper,
            LIFESTONE_QUEST,
            BARTENDER_QUEST,
        ),
        contract(
            ContractId::Contract189FindThePathwarden,
            BARTENDER_QUEST,
            PATHWARDEN_QUEST,
        ),
        // Nobody can do these quests yet. The first two can also be done again after a
        // time: their stamps for that are DrudgeHideoutCompleted_1111 and
        // HoltburgRedoubtCompleted_1111.
        contract(
            ContractId::Contract191DrudgeHideout,
            "HoltburgAfrinDrudge1204",
            "",
        ),
        contract(
            ContractId::Contract192HoltburgRedoubt,
            "AntiquePlatterQuest",
            "",
        ),
        contract(
            ContractId::Contract199FacilityHub,
            "",
            "FaciltyHubFound_1111",
        ),
        ContractRecord {
            progress: SLUDGE_LORD_TOTAL.into(),
            ..contract(
                ContractId::Contract279GolemHuntersMudGolemSludgeLord,
                "",
                "",
            )
        },
    ]
}

/// The columns of `contract_definitions`, apart from `temporary`.
const COLUMNS: [(&str, Column); 4] = [
    ("id", ANY),
    ("started", Column::Text),
    ("finished", Column::Text),
    ("progress", Column::Text),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn world_schema(prefix: Option<&str>) -> String {
    let rows = temporary().map(|contract| {
        let quests = [contract.started, contract.finished, contract.progress];
        let [started, finished, progress] = quests.map(|quest| quest.replace('\'', "''"));
        format!("{}, '{started}', '{finished}', '{progress}'", contract.id)
    });
    table(
        &table_name(prefix, "contract_definitions"),
        &COLUMNS,
        1,
        &rows,
    )
}

/// Selects `contract`: a `ContractRecord` as JSON.
pub fn list(prefix: Option<&str>) -> String {
    let definitions = table_name(prefix, "contract_definitions");
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.join(", ");
    format!("SELECT json_object({fields}) AS contract FROM {definitions} ORDER BY id")
}

fn contracts(prefix: Option<&str>) -> String {
    table_name(prefix, "character_contracts")
}

pub(crate) fn shard_schema(prefix: Option<&str>) -> String {
    let contracts = contracts(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {contracts} (character_id INTEGER NOT NULL, contract INTEGER NOT NULL, PRIMARY KEY (character_id, contract));"
    )
}

/// Selects the `TrackedRow`s of a character. Parameter: their ID.
pub fn tracked(prefix: Option<&str>) -> String {
    let contracts = contracts(prefix);
    let stamps = table_name(prefix, "character_stamps");
    format!(
        "SELECT contract, NULL AS quest, NULL AS times, NULL AS stamped_at FROM {contracts} WHERE character_id = ?1 UNION ALL SELECT NULL, quest, times, stamped_at FROM {stamps} WHERE character_id = ?1 ORDER BY contract, quest"
    )
}

/// Gives the character ?1 a contract, if `condition` is met. `contract` is a parameter,
/// or null for none.
pub(crate) fn give(prefix: Option<&str>, contract: &str, condition: &str) -> String {
    let contracts = contracts(prefix);
    format!(
        "INSERT INTO {contracts} (character_id, contract) SELECT ?1, {contract} WHERE {contract} IS NOT NULL AND {condition} ON CONFLICT DO NOTHING"
    )
}

/// Parameters: the character's ID and the contract.
pub fn abandon(prefix: Option<&str>) -> String {
    let contracts = contracts(prefix);
    format!("DELETE FROM {contracts} WHERE character_id = ?1 AND contract = ?2")
}

/// The temporary contracts, by their numbers.
#[cfg(test)]
pub(crate) fn known() -> Contracts {
    let contracts = temporary().map(|record| (record.id, record.contract().unwrap().into()));
    contracts.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BARKEEPER: u32 = ContractId::Contract185FindTheBarkeeper as u32;
    const ONCE: Stamp = Stamp {
        times: 1,
        stamped_at: 0.0,
    };
    const PATHWARDEN: u32 = ContractId::Contract189FindThePathwarden as u32;
    use ContractStage::{DoneOrPendingRepeat as Done, InProgress, New};

    fn numbers(changed: Vec<(Arc<Contract>, u32)>) -> Vec<(u32, u32)> {
        let changed = changed.into_iter();
        changed.map(|(it, stage)| (it.number(), stage)).collect()
    }

    #[test]
    fn a_contract_is_as_far_as_the_stamps_that_the_client_heard_of() {
        let all = known();
        let mut tracker = Tracker::default();
        assert_eq!(numbers(tracker.stamp("Other".into(), 1)), []);
        let add = |tracker: &mut Tracker, id| tracker.add(all[&id].clone());
        assert_eq!(add(&mut tracker, BARKEEPER), Some(New as u32));
        assert_eq!(add(&mut tracker, BARKEEPER), None);
        let begun = [(BARKEEPER, InProgress as u32)];
        assert_eq!(numbers(tracker.stamp(LIFESTONE_QUEST.into(), 1)), begun);
        assert_eq!(add(&mut tracker, PATHWARDEN), Some(New as u32));
        let both = [(BARKEEPER, Done as u32), (PATHWARDEN, InProgress as u32)];
        assert_eq!(numbers(tracker.stamp(BARTENDER_QUEST.into(), 1)), both);
        let done = [(PATHWARDEN, Done as u32)];
        assert_eq!(numbers(tracker.stamp(PATHWARDEN_QUEST.into(), 1)), done);
        let undone = [(PATHWARDEN, InProgress as u32)];
        assert_eq!(numbers(tracker.erase(PATHWARDEN_QUEST)), undone);
        assert_eq!(numbers(tracker.erase("Other")), []);
        // The stamp for being done counts, whatever else someone did.
        let mut late = Tracker::default();
        late.stamp(BARTENDER_QUEST.into(), 1);
        assert_eq!(add(&mut late, BARKEEPER), Some(Done as u32));
    }

    #[test]
    fn a_contract_can_have_no_quest_that_starts_or_finishes_it() {
        let quests = ["", "HoltburgAfrinDrudge1204"]
            .map(|it| (it.into(), ONCE))
            .into();
        let contracts = vec![
            ContractId::Contract191DrudgeHideout as u32,
            ContractId::Contract199FacilityHub as u32,
        ];
        let tracker = Tracker::new(&Tracked { contracts, quests }, &known());
        let stages = tracker.contracts().map(|(_, stage)| stage);
        assert_eq!(stages.collect::<Vec<_>>(), [InProgress as u32, New as u32]);
    }

    /// Retail sent these stages, also the one for 0.
    #[test]
    fn a_contract_can_say_how_far_it_is() {
        let hunt = ContractId::Contract279GolemHuntersMudGolemSludgeLord as u32;
        let mut tracker = Tracker::default();
        let first = tracker.add(known()[&hunt].clone());
        assert_eq!(first, Some(New as u32));
        for (times, stage) in [(0, 4), (1, 5), (10, 14)] {
            let changed = tracker.stamp(SLUDGE_LORD_TOTAL.into(), times);
            assert_eq!(numbers(changed), [(hunt, stage)]);
        }
        let gone = [(hunt, New as u32)];
        assert_eq!(numbers(tracker.erase(SLUDGE_LORD_TOTAL)), gone);
    }

    #[test]
    fn contracts_that_nobody_knows_are_left_out() {
        let tracked = Tracked {
            contracts: vec![BARKEEPER, 1, u32::MAX],
            quests: vec![(LIFESTONE_QUEST.into(), ONCE)],
        };
        let mut tracker = Tracker::new(&tracked, &known());
        assert_eq!(tracker.contracts().count(), 1);
        assert!(tracker.has(BARKEEPER) && !tracker.has(1));
        let removed = tracker.remove(BARKEEPER).into_iter().collect();
        assert_eq!(numbers(removed), [(BARKEEPER, InProgress as u32)]);
        assert!(tracker.remove(BARKEEPER).is_none() && !tracker.has(BARKEEPER));

        let unknown = ContractRecord {
            id: u32::MAX,
            ..temporary()[0].clone()
        };
        assert_eq!(unknown.contract(), None);
    }
}
