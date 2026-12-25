//! Experience, attributes and vitals for a character.
//!
//! This is the character's game state: how much experience it has earned and
//! can spend, how many ranks it has raised in each attribute (strength,
//! endurance, quickness, coordination, focus, self) and each vital
//! (health, stamina, mana), and the derived character level.
//!
//! Level formula (documented; levels are a derived value, not stored by the
//! retail game): reaching level N+1 costs N * 1000 total experience,
//! cumulatively, up to 100. Level 1 costs nothing, level 2 costs 1000,
//! level 3 costs 2000 more, and so on.
//!
//! Training semantics: a client training action carries an *amount* of
//! experience to spend. The server spends as much as it can from the
//! available pool, one rank at a time, where rank `r` costs `100 * (r + 1)`
//! experience. Ranks gained and experience spent are reported to the client.
//!
//! This module is the game-domain brain of leveling and training: all level
//! derivation, rank costs, and spend logic lives here. It is deliberately
//! kept **protocol-free** — no wire/packet types, only plain data structures
//! — so the core's flow state machine and the hosts can use it without
//! dragging in protocol concerns. Its serialization format (the
//! `Serialize`/`Deserialize` representation of `CharacterStats`) is the one
//! contract the persistence layer relies on: the SQLite and D1 adapters
//! serialize and deserialize it as JSON, while `MemoryStore` holds typed
//! values in memory and never round-trips through JSON. All adapters
//! interpret only the JSON/contract shape — the store never applies game
//! rules.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::allegiance;
use crate::skills::Skills;
use crate::squelch::{Kinds, Squelches};
use crate::titles::Titles;

pub const ATTRIBUTES_COUNT: usize = 6;
pub const VITALS_COUNT: usize = 3;
pub const MAX_LEVEL: u32 = 100;

/// Innate starting values: every attribute starts at 10, every vital at 50.
pub const INNATE_ATTRIBUTE_POINTS: u32 = 10;
pub const INNATE_VITAL_POINTS: u32 = 50;

/// New vital points added per rank.
pub const VITAL_POINTS_PER_RANK: u32 = 10;

/// Experience granted the first time a character enters the world. There is no other source of experience in this prototype
/// (no combat, no kills), so world entry is where experience gaining shows up.
pub const WELCOME_EXPERIENCE: u64 = 1000;

/// Cost of the next rank: rank 0 costs 100, rank 1 costs 200, rank 2 costs
/// 300, and so on.
pub fn rank_cost(ranks: u32) -> u64 {
    100u64 * (ranks as u64 + 1)
}

/// Derived character level from lifetime experience earned.
pub fn level_for(total_experience: u64) -> u32 {
    let mut level = 1u32;
    let mut remaining = total_experience;
    while level < MAX_LEVEL {
        let cost = level as u64 * 1000;
        if remaining < cost {
            break;
        }
        remaining -= cost;
        level += 1;
    }
    level
}

/// State of one of the six attributes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributeStat {
    pub innate: u32,
    pub ranks: u32,
    pub experience_spent: u32,
}

/// State of one of the three vitals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VitalStat {
    pub innate: u32,
    pub ranks: u32,
    pub current: u32,
    pub experience_spent: u32,
}

/// The result of a training action: how many ranks were bought and how much
/// experience was spent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrainOutcome {
    pub ranks_gained: u32,
    pub experience_spent: u32,
}

/// Full per-character experience/attribute/vital state. Persisted by each
/// store adapter and loaded by the core at world entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterStats {
    /// Lifetime experience granted to this character.
    pub total_experience: u64,
    /// Experience the character can still spend on attributes and vitals.
    pub available_experience: u64,
    /// Derived from `total_experience`; kept in sync on every mutation.
    pub level: u32,
    /// Index 0..6: strength, endurance, quickness, coordination, focus, self.
    pub attributes: [AttributeStat; ATTRIBUTES_COUNT],
    /// Index 0..3: health, stamina, mana.
    pub vitals: [VitalStat; VITALS_COUNT],
    /// The skills it has trained. Older characters don't have them.
    #[serde(default)]
    pub skills: Skills,
    /// Whom the player doesn't want to hear. Older characters don't have it.
    #[serde(default)]
    pub squelches: Squelches,
    /// What the player doesn't want to hear from anyone.
    #[serde(default)]
    pub filter: Kinds,
    /// What others are told while the player is away, if they chose something.
    #[serde(default)]
    pub afk_message: Option<String>,
    /// The chat channels that the player doesn't listen to, by number.
    #[serde(default)]
    pub muted_channels: BTreeSet<u32>,
    /// The channels for staff that the player left, by number.
    #[serde(default)]
    pub left_staff_channels: BTreeSet<u32>,
    /// Older characters have none until they enter the world.
    #[serde(default)]
    pub titles: Titles,
    /// Whether friends are told that the player isn't in the world.
    #[serde(default)]
    pub appear_offline: bool,
    /// What the player chose about allegiances.
    #[serde(default)]
    pub allegiance: allegiance::Options,
}

impl CharacterStats {
    /// A fresh character: level 1, no experience, innate attribute/vital values.
    pub fn new() -> Self {
        let mut stats = Self {
            level: 1,
            ..Default::default()
        };
        for attribute in stats.attributes.iter_mut() {
            attribute.innate = INNATE_ATTRIBUTE_POINTS;
        }
        for vital in stats.vitals.iter_mut() {
            vital.innate = INNATE_VITAL_POINTS;
            vital.current = INNATE_VITAL_POINTS;
        }
        stats
    }

    /// Grant the experience for entering the world, once per character: having
    /// earned any means that it was granted. Returns `true` when the character
    /// levelled up.
    pub fn welcome(&mut self) -> bool {
        self.total_experience == 0 && self.gain_experience(WELCOME_EXPERIENCE)
    }

    /// Grant `amount` of experience and keep the level in sync.
    /// Returns `true` when the character levelled up.
    pub fn gain_experience(&mut self, amount: u64) -> bool {
        self.total_experience += amount;
        self.available_experience += amount;
        let new_level = level_for(self.total_experience);
        let leveled = new_level != self.level;
        self.level = new_level;
        leveled
    }

    /// Spend experience on the attribute at `index` (0..6). The client sends
    /// the amount it wants to spend; the server spends as much as it can.
    pub fn train_attribute(&mut self, index: usize, amount: u32) -> TrainOutcome {
        let stat = &mut self.attributes[index];
        let available = &mut self.available_experience;
        spend_ranks(
            &mut stat.ranks,
            &mut stat.experience_spent,
            available,
            amount,
        )
    }

    /// Spend experience on the vital at `index` (0..3). Each rank adds
    /// `VITAL_POINTS_PER_RANK` to the current value.
    pub fn train_vital(&mut self, index: usize, amount: u32) -> TrainOutcome {
        let stat = &mut self.vitals[index];
        let available = &mut self.available_experience;
        let outcome = spend_ranks(
            &mut stat.ranks,
            &mut stat.experience_spent,
            available,
            amount,
        );
        if outcome.ranks_gained > 0 {
            stat.current = stat.innate + stat.ranks * VITAL_POINTS_PER_RANK;
        }
        outcome
    }
}

/// Buy ranks one at a time out of the shared experience pool, until the
/// client's requested amount runs out or the pool can't afford the next rank.
fn spend_ranks(
    ranks: &mut u32,
    experience_spent: &mut u32,
    available: &mut u64,
    amount: u32,
) -> TrainOutcome {
    let mut remaining = amount as u64;
    let mut spent = 0u64;
    let mut ranks_gained = 0u32;
    loop {
        let cost = rank_cost(*ranks);
        if cost > remaining || cost > *available {
            break;
        }
        *ranks += 1;
        *experience_spent += cost as u32;
        *available -= cost;
        remaining -= cost;
        spent += cost;
        ranks_gained += 1;
    }
    TrainOutcome {
        ranks_gained,
        experience_spent: spent as u32,
    }
}
