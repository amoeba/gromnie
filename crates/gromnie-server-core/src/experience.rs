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
//! experience to spend. As in retail, all of it is spent or none. What each
//! rank takes in total is in the client's `client_portal.dat` (iteration 2072),
//! in its experience table (0x0E000018).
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
use crate::looks::Looks;
use crate::skills::{RaiseError, Skills};
use crate::squelch::{Kinds, Squelches};
use crate::titles::Titles;

pub const ATTRIBUTES_COUNT: usize = 6;
pub const VITALS_COUNT: usize = 3;
pub const MAX_LEVEL: u32 = 100;

/// Innate starting values: every attribute starts at 10, every vital at 50.
pub const INNATE_ATTRIBUTE_POINTS: u32 = 10;
pub const INNATE_VITAL_POINTS: u32 = 50;

/// Experience granted the first time a character enters the world. There is no other source of experience in this prototype
/// (no combat, no kills), so world entry is where experience gaining shows up.
pub const WELCOME_EXPERIENCE: u64 = 1000;

/// How much experience each rank of an attribute takes in total.
const ATTRIBUTE_EXPERIENCE: [u32; 191] = [
    0, 110, 277, 501, 784, 1125, 1527, 1988, 2511, 3097, 3746, 4459, 5238, 6084, 6998, 7982, 9038,
    10167, 11372, 12654, 14015, 15459, 16988, 18604, 20311, 22113, 24012, 26014, 28122, 30341,
    32676, 35132, 37716, 40434, 43293, 46301, 49465, 52795, 56300, 59991, 63878, 67975, 72295,
    76851, 81659, 86737, 92102, 97775, 103775, 110128, 116858, 123991, 131559, 139591, 148124,
    157194, 166843, 177113, 188053, 199715, 212153, 225429, 239609, 254762, 270967, 288306, 306870,
    326756, 348070, 370928, 395453, 421779, 450054, 480434, 513091, 548210, 585992, 626654, 670432,
    717582, 768378, 823122, 882136, 945773, 1014414, 1088469, 1168386, 1254649, 1347781, 1448351,
    1556972, 1674311, 1801089, 1938088, 2086155, 2246205, 2419233, 2606314, 2808613, 3027394,
    3264023, 3519983, 3796877, 4096444, 4420567, 4771285, 5150808, 5561528, 6006039, 6487148,
    7007896, 7571580, 8181768, 8842327, 9557443, 10331656, 11169877, 12077431, 13060084, 14124082,
    15276190, 16523738, 17874666, 19337572, 20921773, 22637359, 24495261, 26507320, 28686361,
    31046278, 33602120, 36370190, 39368147, 42615120, 46131828, 49940719, 54066105, 58534323,
    63373901, 68615745, 74293328, 80442912, 87103777, 94318471, 102133083, 110597540, 119765922,
    129696811, 140453665, 152105222, 164725942, 178396483, 193204214, 209243776, 226617688,
    245437001, 265822007, 287903011, 311821164, 337729361, 365793227, 396192167, 429120520,
    464788799, 503425038, 545276249, 590610001, 639716134, 692908610, 750527522, 812941268,
    880548904, 953782704, 1033110914, 1119040753, 1212121655, 1312948783, 1422166831, 1540474151,
    1668627219, 1807445467, 1957816530, 2120701915, 2297143157, 2488268472, 2695299977, 2919561502,
    3162487055, 3425629996, 3710672964, 4019438644,
];

/// The same for health, stamina and mana.
const VITAL_EXPERIENCE: [u32; 197] = [
    0, 73, 183, 331, 517, 743, 1008, 1312, 1658, 2044, 2472, 2943, 3457, 4015, 4619, 5268, 5965,
    6711, 7505, 8352, 9250, 10203, 11212, 12279, 13406, 14595, 15848, 17169, 18561, 20025, 21566,
    23187, 24893, 26687, 28574, 30559, 32647, 34845, 37158, 39594, 42160, 44864, 47715, 50722,
    53895, 57247, 60788, 64531, 68492, 72685, 77126, 81834, 86829, 92130, 97762, 103748, 110116,
    116895, 124115, 131812, 140021, 148784, 158142, 168143, 178838, 190282, 202534, 215659, 229726,
    244812, 260999, 278375, 297036, 317087, 338640, 361819, 386755, 413592, 442486, 473604, 507130,
    543260, 582210, 624211, 669513, 718390, 771135, 828069, 889536, 955912, 1027602, 1105046,
    1188719, 1279139, 1376862, 1482495, 1596694, 1720167, 1853685, 1998080, 2154256, 2323189,
    2505939, 2703654, 2917575, 3149049, 3399533, 3670609, 3963986, 4281518, 4625212, 4997243,
    5399967, 5835936, 6307913, 6818893, 7372119, 7971105, 8619656, 9321894, 10082286, 10905668,
    11797280, 12762798, 13808370, 14940657, 16166873, 17494831, 18932998, 20490543, 22177399,
    24004326, 25982977, 28125979, 30447007, 32960875, 35683629, 38632653, 41826775, 45286392,
    49033597, 53092322, 57488493, 62250191, 67407835, 72994377, 79045509, 85599896, 92699419,
    100389447, 108719122, 117741679, 127514781, 138100892, 149567674, 161988421, 175442525,
    190015988, 205801968, 222901379, 241423530, 261486830, 283219543, 306760608, 332260525,
    359882324, 389802601, 422212649, 457319683, 495348165, 536541237, 581162277, 629496585,
    681853203, 738566897, 800000293, 866546197, 938630108, 1016712940, 1101293965, 1192914009,
    1292158910, 1399663264, 1516114484, 1642257192, 1778897985, 1926910591, 2087241457, 2260915797,
    2449044157, 2652829505, 2873574933, 3112691986, 3371709687, 3652284316, 3956210003, 4285430197,
];

/// The rank that this much experience reaches. `table` has what each takes.
pub(crate) fn rank_for(table: &[u32], experience: u32) -> u32 {
    let reached = table.partition_point(|needed| *needed <= experience);
    reached.saturating_sub(1) as u32
}

/// Move `amount` from the `available` experience to what's `spent` on
/// something, all of it or none. `table` has what each of its ranks takes.
pub(crate) fn spend(
    table: &[u32],
    spent: &mut u32,
    available: &mut u64,
    amount: u32,
) -> Result<(), RaiseError> {
    if amount == 0 {
        return Err(RaiseError::Nothing);
    }
    let most = table.last().copied().unwrap_or_default();
    let total = spent.checked_add(amount).filter(|total| *total <= most);
    let total = total.ok_or(RaiseError::TooMuch)?;
    let left = available.checked_sub(amount.into());
    *available = left.ok_or(RaiseError::NotEnoughExperience)?;
    *spent = total;
    Ok(())
}

/// `spend` for something that has its rank stored. Returns how many ranks that
/// gained.
fn raise(
    table: &[u32],
    ranks: &mut u32,
    spent: &mut u32,
    available: &mut u64,
    amount: u32,
) -> Result<u32, RaiseError> {
    if is_highest(table, *ranks) {
        return Err(RaiseError::TooMuch);
    }
    spend(table, spent, available, amount)?;
    let before = *ranks;
    // Older characters can have a rank that was cheaper.
    *ranks = before.max(rank_for(table, *spent));
    Ok(*ranks - before)
}

fn is_highest(table: &[u32], ranks: u32) -> bool {
    ranks as usize + 1 >= table.len()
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

impl AttributeStat {
    /// How high it is without enchantments.
    pub fn base(&self) -> u32 {
        self.innate.saturating_add(self.ranks)
    }

    pub fn is_at_maximum(&self) -> bool {
        is_highest(&ATTRIBUTE_EXPERIENCE, self.ranks)
    }
}

impl VitalStat {
    pub fn is_at_maximum(&self) -> bool {
        is_highest(&VITAL_EXPERIENCE, self.ranks)
    }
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
    /// Older characters have none until they enter the world.
    #[serde(default)]
    pub titles: Titles,
    /// Whether friends are told that the player isn't in the world.
    #[serde(default)]
    pub appear_offline: bool,
    /// What the player chose about allegiances.
    #[serde(default)]
    pub allegiance: allegiance::Options,
    /// What the player chose at creation. Older characters don't have it.
    #[serde(default)]
    pub looks: Option<Looks>,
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

    /// Put experience into the attribute at `index` (0..6), all of it or none.
    /// Returns how many ranks that gained.
    pub fn train_attribute(&mut self, index: usize, amount: u32) -> Result<u32, RaiseError> {
        let stat = &mut self.attributes[index];
        raise(
            &ATTRIBUTE_EXPERIENCE,
            &mut stat.ranks,
            &mut stat.experience_spent,
            &mut self.available_experience,
            amount,
        )
    }

    /// The same for the vital at `index` (0..3). As in retail, that only raises
    /// its maximum, not what it's at now.
    pub fn train_vital(&mut self, index: usize, amount: u32) -> Result<u32, RaiseError> {
        let stat = &mut self.vitals[index];
        raise(
            &VITAL_EXPERIENCE,
            &mut stat.ranks,
            &mut stat.experience_spent,
            &mut self.available_experience,
            amount,
        )
    }

    /// The most that the vital at `index` can be, which is what the client
    /// shows. Attributes add to it.
    pub fn max_vital(&self, index: usize) -> u32 {
        const ENDURANCE: usize = 1;
        const SELF: usize = 5;
        let from_attributes = match index {
            0 => self.attributes[ENDURANCE].base().div_ceil(2),
            1 => self.attributes[ENDURANCE].base(),
            _ => self.attributes[SELF].base(),
        };
        let vital = &self.vitals[index];
        let points = vital.innate.saturating_add(vital.ranks);
        points.saturating_add(from_attributes)
    }

    /// Give a character from before ranks cost as much as in retail those that
    /// its experience is enough for. It keeps the ones that were cheaper, and
    /// everything that it spent.
    pub fn settle_ranks(&mut self) {
        for stat in &mut self.attributes {
            let reached = rank_for(&ATTRIBUTE_EXPERIENCE, stat.experience_spent);
            stat.ranks = stat.ranks.max(reached);
        }
        for stat in &mut self.vitals {
            let reached = rank_for(&VITAL_EXPERIENCE, stat.experience_spent);
            stat.ranks = stat.ranks.max(reached);
        }
        // Each rank of a vital used to add 10 to it.
        for index in 0..VITALS_COUNT {
            let max = self.max_vital(index);
            let current = &mut self.vitals[index].current;
            *current = max.min(*current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_in_order() {
        for table in [&ATTRIBUTE_EXPERIENCE[..], &VITAL_EXPERIENCE] {
            assert_eq!(table[0], 0);
            assert!(table.is_sorted_by(|a, b| a < b));
        }
    }
}
