//! Skills: which ones there are, what they cost, and how players raise them.
//!
//! The numbers come from the retail client's `client_portal.dat` (iteration
//! 2072): the costs and formulas from its skill table (0x0E000004), the
//! experience and level credits from its experience table (0x0E000018), and
//! the credits of new characters from its character generator (0x0E000002).
//!
//! Only what the player chose is stored: how far a skill is trained and how
//! much experience went into it. Ranks and credits are worked out from that
//! each time, so nothing can be spent twice.

use std::collections::BTreeMap;

use asheron_rs::enums::SkillId;
use serde::{Deserialize, Serialize};

use crate::experience::{CharacterStats, rank_for, spend};

/// How many skills a new character has to list. The first is number 0, which
/// isn't a skill.
pub const CREATION_SKILLS: usize = 55;

/// Trained skills of new characters start with this much experience, which is
/// 5 ranks. It isn't in the data files: this is what ACE gives.
const CREATION_EXPERIENCE: u32 = 526;

// How much experience it gives to use a skill, if that isn't harder than the last time: in
// this many milliseconds nothing, and then more and more until it's all of it again. Fitted
// to retail captures from January 2017: 437 of 439 heals, and all of 65 crafts and 152
// locks. ACE gives nothing for 15 minutes, which fits only 55, 14 and 31 of them.
const REST: u64 = 120_000;
const RECOVERY: u64 = 780_000;

/// Specialized skills start this many points higher, also according to ACE.
const SPECIALIZED_POINTS: u32 = 10;

// What `Advancement` is on the wire. 0 is for numbers that aren't a skill.
const INACTIVE: u32 = 0;
const UNTRAINED: u32 = 1;
const TRAINED: u32 = 2;
const SPECIALIZED: u32 = 3;

const OLTHOI_SOLDIER: u32 = 12;

/// How many credits specialized skills can take together, training included. No capture shows
/// anyone reach that. This is what ACE has (`VerifyRequirements` in `SkillAlterationDevice.cs`).
const MOST_SPECIALIZED: u32 = 70;

// The numbers of some skills.
pub(crate) const ASSESS_PERSON: u32 = 19;
pub(crate) const DECEPTION: u32 = 20;
pub(crate) const HEALING: u32 = 21;
pub(crate) const LOCKPICK: u32 = SkillId::Lockpick as u32;
pub(crate) const RUN: u32 = 24;
/// Heavy, Light and Finesse Weapons.
pub(crate) const ONE_HANDED: [u32; 3] = [44, 45, FINESSE_WEAPONS];
pub(crate) const FINESSE_WEAPONS: u32 = SkillId::FinesseWeapons as u32;
pub(crate) const TWO_HANDED: u32 = SkillId::TwoHandedCombat as u32;
pub(crate) const DUAL_WIELD: u32 = SkillId::DualWield as u32;
pub(crate) const MELEE_DEFENSE: u32 = 6;
const SHIELD: u32 = 48;
pub(crate) const MAGIC_DEFENSE: u32 = 15;
pub(crate) const MISSILE_DEFENSE: u32 = SkillId::MissileDefense as u32;

// Where the attributes are in `CharacterStats::attributes`.
pub(crate) const STRENGTH: usize = 0;
pub(crate) const ENDURANCE: usize = 1;
pub(crate) const QUICKNESS: usize = 2;
pub(crate) const COORDINATION: usize = 3;
const FOCUS: usize = 4;
const SELF: usize = 5;

#[derive(Debug, PartialEq)]
pub struct SkillInfo {
    pub id: u32,
    pub name: &'static str,
    /// The credits it takes to train it. Everyone has those that take none.
    pub training_cost: u32,
    /// The credits it takes a new character to specialize it, training
    /// included. `None` if they can't.
    specialization_cost: Option<u32>,
    /// The attributes that add to it. Their sum is divided by `divisor`.
    attributes: &'static [usize],
    divisor: u32,
}

const fn skill(
    id: u32,
    name: &'static str,
    training_cost: u32,
    specialization_cost: Option<u32>,
    attributes: &'static [usize],
    divisor: u32,
) -> SkillInfo {
    SkillInfo {
        id,
        name,
        training_cost,
        specialization_cost,
        attributes,
        divisor,
    }
}

/// Every skill that players can have. Retired ones aren't in the skill table.
///
/// Arcane Lore costs 4 and 6 there, but every heritage in the character
/// generator gets it for 0 and 2. The skill table's prices for specializing
/// Salvaging and tinkering are around 1000, because only augmentations do that.
#[rustfmt::skip]
pub const SKILLS: [SkillInfo; 38] = [
    skill(6, "Melee Defense", 10, Some(20), &[QUICKNESS, COORDINATION], 3),
    skill(7, "Missile Defense", 6, Some(10), &[QUICKNESS, COORDINATION], 5),
    skill(14, "Arcane Lore", 0, Some(2), &[FOCUS], 3),
    skill(15, "Magic Defense", 0, Some(12), &[SELF, FOCUS], 7),
    skill(16, "Mana Conversion", 6, Some(12), &[FOCUS, SELF], 6),
    skill(18, "Item Tinkering", 2, None, &[FOCUS, COORDINATION], 2),
    skill(ASSESS_PERSON, "Assess Person", 2, Some(4), &[], 1),
    skill(DECEPTION, "Deception", 4, Some(6), &[], 1),
    skill(HEALING, "Healing", 6, Some(10), &[FOCUS, COORDINATION], 3),
    skill(22, "Jump", 0, Some(4), &[STRENGTH, COORDINATION], 2),
    skill(LOCKPICK, "Lockpick", 6, Some(10), &[COORDINATION, FOCUS], 3),
    skill(RUN, "Run", 0, Some(4), &[QUICKNESS], 1),
    skill(27, "Assess Creature", 4, Some(6), &[], 1),
    skill(28, "Weapon Tinkering", 4, None, &[FOCUS, STRENGTH], 2),
    skill(29, "Armor Tinkering", 4, None, &[FOCUS, ENDURANCE], 2),
    skill(30, "Magic Item Tinkering", 4, None, &[FOCUS], 1),
    skill(31, "Creature Enchantment", 8, Some(16), &[FOCUS, SELF], 4),
    skill(32, "Item Enchantment", 8, Some(16), &[FOCUS, SELF], 4),
    skill(33, "Life Magic", 12, Some(20), &[FOCUS, SELF], 4),
    skill(34, "War Magic", 16, Some(28), &[FOCUS, SELF], 4),
    skill(35, "Leadership", 4, Some(6), &[], 1),
    skill(36, "Loyalty", 0, Some(2), &[], 1),
    skill(37, "Fletching", 4, Some(8), &[COORDINATION, FOCUS], 3),
    skill(38, "Alchemy", 6, Some(12), &[COORDINATION, FOCUS], 3),
    skill(39, "Cooking", 4, Some(8), &[COORDINATION, FOCUS], 3),
    skill(40, "Salvaging", 0, None, &[], 1),
    skill(41, "Two Handed Combat", 8, Some(16), &[STRENGTH, COORDINATION], 3),
    skill(43, "Void Magic", 16, Some(28), &[FOCUS, SELF], 4),
    skill(44, "Heavy Weapons", 6, Some(12), &[STRENGTH, COORDINATION], 3),
    skill(45, "Light Weapons", 4, Some(8), &[STRENGTH, COORDINATION], 3),
    skill(46, "Finesse Weapons", 4, Some(8), &[QUICKNESS, COORDINATION], 3),
    skill(47, "Missile Weapons", 6, Some(12), &[COORDINATION], 2),
    skill(48, "Shield", 2, Some(4), &[STRENGTH, COORDINATION], 2),
    skill(49, "Dual Wield", 2, Some(4), &[COORDINATION, COORDINATION], 3),
    skill(50, "Recklessness", 4, Some(6), &[STRENGTH, QUICKNESS], 3),
    skill(51, "Sneak Attack", 4, Some(6), &[COORDINATION, QUICKNESS], 3),
    skill(52, "Dirty Fighting", 2, Some(4), &[STRENGTH, COORDINATION], 3),
    skill(54, "Summoning", 8, Some(12), &[ENDURANCE, SELF], 3),
];

/// The levels that give a skill credit.
const CREDIT_LEVELS: [u32; 46] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 16, 18, 20, 23, 26, 29, 32, 35, 40, 45, 50, 55, 60, 65, 70,
    75, 80, 85, 90, 95, 100, 105, 110, 115, 120, 125, 130, 140, 150, 160, 180, 200, 225, 250, 275,
];

const TRAINED_EXPERIENCE: [u32; 209] = [
    0, 58, 138, 243, 372, 526, 704, 908, 1138, 1395, 1678, 1988, 2326, 2693, 3089, 3515, 3971,
    4459, 4980, 5534, 6122, 6747, 7408, 8107, 8846, 9625, 10448, 11316, 12230, 13192, 14206, 15273,
    16396, 17578, 18821, 20130, 21508, 22958, 24485, 26092, 27786, 29572, 31454, 33438, 35533,
    37743, 40078, 42545, 45152, 47911, 50830, 53921, 57196, 60668, 64350, 68259, 72409, 76818,
    81506, 86493, 91800, 97451, 103472, 109890, 116736, 124040, 131838, 140167, 149067, 158582,
    168758, 179646, 191301, 203781, 217149, 231474, 246830, 263297, 280959, 299911, 320252, 342089,
    365539, 390727, 417789, 446871, 478129, 511735, 547871, 586735, 628540, 673517, 721913, 773996,
    830054, 890401, 955370, 1025326, 1100659, 1181791, 1269177, 1363308, 1464714, 1573965, 1691679,
    1818520, 1955205, 2102508, 2261264, 2432373, 2616806, 2815610, 3029917, 3260945, 3510009,
    3778529, 4068034, 4380177, 4716738, 5079638, 5470950, 5892911, 6347931, 6838614, 7367765,
    7938414, 8553825, 9217523, 9933309, 10705283, 11537868, 12435837, 13404336, 14448918, 15575574,
    16790764, 18101461, 19515183, 21040043, 22684790, 24458865, 26372451, 28436532, 30662960,
    33064516, 35654992, 38449264, 41463378, 44714647, 48221744, 52004816, 56085593, 60487519,
    65235884, 70357967, 75883199, 81843326, 88272594, 95207949, 102689242, 110759467, 119465000,
    128855871, 138986049, 149913755, 161701793, 174417913, 188135201, 202932500, 218894860,
    236114028, 254688979, 274726480, 296341707, 319658907, 344812110, 371945902, 401216255,
    432791424, 466852915, 503596527, 543233477, 585991620, 632116749, 681874018, 735549461,
    793451636, 855913403, 923293832, 995980273, 1074390578, 1158975507, 1250221316, 1348652558,
    1454835090, 1569379334, 1692943784, 1826238790, 1970030642, 2125145977, 2292476532, 2472984268,
    2667706901, 2877763869, 3104362767, 3348806291, 3612499722, 3896959013, 4203819496,
];

const SPECIALIZED_EXPERIENCE: [u32; 227] = [
    0, 23, 56, 97, 149, 211, 282, 364, 456, 558, 671, 795, 931, 1077, 1236, 1406, 1589, 1784, 1992,
    2214, 2449, 2699, 2963, 3243, 3539, 3850, 4180, 4527, 4892, 5277, 5683, 6109, 6559, 7031, 7529,
    8052, 8603, 9183, 9794, 10437, 11115, 11829, 12582, 13376, 14213, 15098, 16031, 17018, 18061,
    19165, 20332, 21569, 22879, 24267, 25740, 27304, 28964, 30728, 32603, 34597, 36720, 38981,
    41389, 43956, 46695, 49616, 52736, 56067, 59627, 63433, 67504, 71859, 76521, 81513, 86860,
    92590, 98732, 105319, 112384, 119965, 128101, 136836, 146216, 156291, 167116, 178749, 191252,
    204694, 219149, 234694, 251416, 269407, 288765, 309599, 332022, 356161, 382148, 410131, 440264,
    472717, 507671, 545324, 585886, 629586, 676672, 726408, 777982, 831204, 886706, 944149,
    1004623, 1068144, 1134867, 1204278, 1276904, 1353312, 1434114, 1518971, 1607595, 1700755,
    1799280, 1903065, 2011073, 2124346, 2244006, 2368266, 2497430, 2631909, 2771224, 2917013,
    3067048, 3222235, 3383635, 3551467, 3725130, 3904206, 4089485, 4280974, 4478917, 4684816,
    4898446, 5119881, 5349513, 5587084, 5832707, 6086897, 6350606, 6623252, 6905759, 7199598,
    7510827, 7835138, 8185908, 8566254, 8983087, 9452180, 9978231, 10590938, 11292080, 12080597,
    12978687, 13957900, 14971249, 16103320, 17322402, 18634617, 20062065, 21585981, 23214900,
    24936844, 26808511, 28810492, 30975492, 33221583, 35528463, 38089744, 40943261, 43951402,
    47181470, 50806066, 54703511, 59258291, 64461548, 70511600, 77114508, 84284685, 92045555,
    100330262, 109182433, 118957009, 129861131, 141695103, 154193427, 167565923, 183038936,
    200856634, 221282414, 244600416, 271117157, 301163291, 336095513, 374298608, 418187661,
    466210448, 520850007, 581627417, 648104789, 721888505, 802632699, 890043017, 984880677,
    1085966844, 1196187351, 1315497790, 1443929007, 1582593030, 1730689458, 1891512364, 2064457725,
    2249031458, 2449858070, 2667631083, 2902448781, 3160874561, 3440192563, 3750444304, 4100490438,
];

/// Look up a skill by its number.
pub fn info(id: u32) -> Option<&'static SkillInfo> {
    SKILLS.iter().find(|skill| skill.id == id)
}

/// How likely someone with this skill is to succeed, from 0 to 1 (ACE's
/// `WorldObjects/SkillCheck.cs`).
pub(crate) fn chance(level: u32, difficulty: u32) -> f64 {
    chance_with(0.03, level, difficulty)
}

/// The same for casting a spell, where each point matters more.
pub(crate) fn magic_chance(level: u32, difficulty: u32) -> f64 {
    chance_with(0.07, level, difficulty)
}

fn chance_with(factor: f64, level: u32, difficulty: u32) -> f64 {
    let ahead = f64::from(level) - f64::from(difficulty);
    1.0 - 1.0 / (1.0 + (factor * ahead).exp())
}

/// How many skill credits a character has earned, spent or not.
pub fn total_credits(heritage: u32, level: u32) -> u32 {
    let first = if heritage == OLTHOI_SOLDIER { 68 } else { 52 };
    let earned = CREDIT_LEVELS.iter().filter(|earned| **earned <= level);
    first + earned.count() as u32
}

/// The first level after this one that earns a skill credit.
pub(crate) fn next_credit_level(level: u32) -> Option<u32> {
    CREDIT_LEVELS.into_iter().find(|earned| *earned > level)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Advancement {
    Trained,
    Specialized,
}

/// A skill that a character has trained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillStat {
    pub advancement: Advancement,
    pub experience_spent: u32,
    /// The last use that gave experience, or would have if there was any more to get.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_use: Option<LastUse>,
}

/// When a skill was used, and how hard that was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LastUse {
    pub(crate) difficulty: u32,
    /// In milliseconds
    at: u64,
}

impl LastUse {
    /// How long ago it was at this time, in seconds. If the clock was set back, that's 0.
    pub(crate) fn seconds_before(&self, now: u64) -> f64 {
        now.saturating_sub(self.at) as f64 / 1000.0
    }

    /// How much experience it gives to use the skill again at this time.
    fn again(&self, difficulty: u32, now: u64) -> u32 {
        // Hosts' clocks can be set back. Then nobody knows how long it was.
        let passed = now.checked_sub(self.at).unwrap_or(u64::MAX);
        if difficulty > self.difficulty {
            return difficulty;
        }
        let counts = passed.saturating_sub(REST).min(RECOVERY);
        // Rounded to the nearest
        let amount = (u64::from(difficulty) * counts + RECOVERY / 2) / RECOVERY;
        amount.try_into().unwrap_or(difficulty)
    }
}

/// What came of using a skill, in experience.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Practice {
    /// How much went into the skill.
    pub(crate) amount: u32,
    /// How many ranks that gained.
    pub(crate) ranks: u16,
}

impl Practice {
    /// How much more there is that isn't bound to the skill, for the character and its
    /// fellows: a tenth, rounded to the nearest, and halves up.
    pub(crate) fn extra(&self) -> u32 {
        self.amount.saturating_add(5) / 10
    }
}

impl SkillStat {
    /// How much experience each rank takes in total.
    fn experience_table(&self) -> &'static [u32] {
        match self.advancement {
            Advancement::Trained => &TRAINED_EXPERIENCE,
            Advancement::Specialized => &SPECIALIZED_EXPERIENCE,
        }
    }

    pub fn ranks(&self) -> u16 {
        rank_for(self.experience_table(), self.experience_spent) as u16
    }

    pub fn is_at_maximum(&self) -> bool {
        self.experience_left() == 0
    }

    /// How much more experience can go into it.
    fn experience_left(&self) -> u32 {
        let table = self.experience_table();
        let most = table.last().copied().unwrap_or_default();
        most.saturating_sub(self.experience_spent)
    }

    pub fn innate_points(&self) -> u32 {
        match self.advancement {
            Advancement::Trained => 0,
            Advancement::Specialized => SPECIALIZED_POINTS,
        }
    }

    /// What the advancement is on the wire.
    pub fn class(&self) -> u32 {
        match self.advancement {
            Advancement::Trained => TRAINED,
            Advancement::Specialized => SPECIALIZED,
        }
    }
}

/// What the client gets about a skill that a character hasn't trained.
pub const UNTRAINED_CLASS: u32 = UNTRAINED;

/// The skills that a character has trained, by number.
///
/// The default is a character that chose none: it has the free skills, and all
/// of its credits left. That's also what characters from before there were
/// skills get.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Skills(BTreeMap<u32, SkillStat>);

impl Default for Skills {
    fn default() -> Self {
        let free = SKILLS.iter().filter(|skill| skill.training_cost == 0);
        Self(free.map(|skill| (skill.id, new_skill(TRAINED))).collect())
    }
}

/// A skill that a new character chose.
fn new_skill(class: u32) -> SkillStat {
    let (advancement, experience_spent) = match class {
        SPECIALIZED => (Advancement::Specialized, 0),
        _ => (Advancement::Trained, CREATION_EXPERIENCE),
    };
    SkillStat {
        advancement,
        experience_spent,
        last_use: None,
    }
}

/// Why a character can't be created with some skills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreationError {
    WrongNumber(usize),
    /// This isn't a skill, or it's retired.
    NoSuchSkill(u32),
    NoSuchClass {
        skill: u32,
        class: u32,
    },
    CannotSpecialize(u32),
    TooExpensive(u32),
}

/// Why a skill can't be trained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrainError {
    AlreadyTrained,
    /// The client expected another price than this one.
    WrongPrice(u32),
    NotEnoughCredits,
}

/// Why a skill can't be specialized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecializeError {
    /// Only an augmentation could do that.
    Impossible,
    /// It's untrained, or specialized already.
    NotTrained,
    NotEnoughCredits,
    /// Too many credits are in specialized skills already.
    TooManySpecialized,
}

/// Why a skill can't be lowered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LowerError {
    AlreadyUntrained,
    /// Everyone has it.
    Free,
}

/// Why no experience can go into a skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaiseError {
    Untrained,
    Nothing,
    NotEnoughExperience,
    /// It's more than the highest rank takes.
    TooMuch,
}

impl Skills {
    /// Check the choices of a new character, which are one class per skill
    /// number. Free skills are always trained, whatever the client says.
    pub fn choose(classes: &[u32], heritage: u32) -> Result<Self, CreationError> {
        if classes.len() != CREATION_SKILLS {
            return Err(CreationError::WrongNumber(classes.len()));
        }
        let mut skills = Self::default();
        for (id, class) in (0..).zip(classes.iter().copied()) {
            let Some(info) = info(id) else {
                if class == INACTIVE {
                    continue;
                }
                return Err(CreationError::NoSuchSkill(id));
            };
            match class {
                INACTIVE | UNTRAINED => continue,
                TRAINED => {}
                SPECIALIZED if info.specialization_cost.is_some() => {}
                SPECIALIZED => return Err(CreationError::CannotSpecialize(id)),
                class => return Err(CreationError::NoSuchClass { skill: id, class }),
            }
            skills.0.insert(id, new_skill(class));
        }
        let cost = skills.credits_spent();
        if cost > total_credits(heritage, 1) {
            return Err(CreationError::TooExpensive(cost));
        }
        Ok(skills)
    }

    /// `None` if it isn't trained.
    pub fn get(&self, id: u32) -> Option<&SkillStat> {
        self.0.get(&id)
    }

    fn credits_spent(&self) -> u32 {
        let cost = |(id, stat): (&u32, &SkillStat)| {
            let info = info(*id)?;
            match stat.advancement {
                Advancement::Trained => Some(info.training_cost),
                Advancement::Specialized => info.specialization_cost,
            }
        };
        self.0.iter().filter_map(cost).sum()
    }

    /// How many of those are in specialized skills.
    fn credits_specialized(&self) -> u32 {
        let specialized = self.0.iter();
        let specialized = specialized.filter(|(_, it)| it.advancement == Advancement::Specialized);
        let cost = specialized.filter_map(|(id, _)| info(*id)?.specialization_cost);
        cost.sum()
    }
}

impl SkillInfo {
    /// How many more credits it takes to specialize it once it's trained. `None` if nobody can.
    pub(crate) fn upgrade_cost(&self) -> Option<u32> {
        let whole = self.specialization_cost?;
        Some(whole.saturating_sub(self.training_cost))
    }
}

impl CharacterStats {
    /// How many skill credits the character has left.
    pub fn available_skill_credits(&self, heritage: u32) -> u32 {
        total_credits(heritage, self.level).saturating_sub(self.skills.credits_spent())
    }

    /// Train a skill. `offered` is how many credits the client thinks it
    /// takes.
    pub fn train_skill(
        &mut self,
        skill: &SkillInfo,
        offered: u32,
        heritage: u32,
    ) -> Result<(), TrainError> {
        if self.skills.get(skill.id).is_some() {
            return Err(TrainError::AlreadyTrained);
        }
        if offered != skill.training_cost {
            return Err(TrainError::WrongPrice(skill.training_cost));
        }
        if skill.training_cost > self.available_skill_credits(heritage) {
            return Err(TrainError::NotEnoughCredits);
        }
        let trained = SkillStat {
            advancement: Advancement::Trained,
            experience_spent: 0,
            last_use: None,
        };
        self.skills.0.insert(skill.id, trained);
        Ok(())
    }

    /// Specialize a skill that's trained. What was put into it stays there.
    pub(crate) fn specialize_skill(
        &mut self,
        skill: &SkillInfo,
        heritage: u32,
    ) -> Result<(), SpecializeError> {
        let whole = skill.specialization_cost;
        let more = skill.upgrade_cost();
        let (whole, more) = whole.zip(more).ok_or(SpecializeError::Impossible)?;
        let credits = self.available_skill_credits(heritage);
        let specialized = self.skills.credits_specialized();
        let stat = self.skills.0.get_mut(&skill.id);
        let stat = stat.filter(|it| it.advancement == Advancement::Trained);
        let stat = stat.ok_or(SpecializeError::NotTrained)?;
        if more > credits {
            return Err(SpecializeError::NotEnoughCredits);
        }
        if specialized + whole > MOST_SPECIALIZED {
            return Err(SpecializeError::TooManySpecialized);
        }
        stat.advancement = Advancement::Specialized;
        Ok(())
    }

    /// Make a specialized skill trained, or a trained one untrained. All experience in it can be
    /// spent again. Returns how much that is.
    ///
    /// TODO: Free skills, which would stay trained: see `docs/server/left-out.md`.
    pub(crate) fn lower_skill(&mut self, skill: &SkillInfo) -> Result<u32, LowerError> {
        let stat = self.skills.0.get_mut(&skill.id);
        let stat = stat.ok_or(LowerError::AlreadyUntrained)?;
        let is_trained = stat.advancement == Advancement::Trained;
        if is_trained && skill.training_cost == 0 {
            return Err(LowerError::Free);
        }
        let experience = std::mem::take(&mut stat.experience_spent);
        stat.advancement = Advancement::Trained;
        if is_trained {
            self.skills.0.remove(&skill.id);
        }
        self.available_experience = self.available_experience.saturating_add(experience.into());
        Ok(experience)
    }

    /// Put experience into a skill, all of it or none. Returns how many ranks
    /// that gained. It can be none, as in retail: the experience still counts
    /// towards the next one.
    pub fn raise_skill(&mut self, skill: &SkillInfo, amount: u32) -> Result<u16, RaiseError> {
        let stat = self.skills.0.get_mut(&skill.id);
        let stat = stat.ok_or(RaiseError::Untrained)?;
        let ranks = stat.ranks();
        spend(
            stat.experience_table(),
            &mut stat.experience_spent,
            &mut self.available_experience,
            amount,
        )?;
        Ok(stat.ranks() - ranks)
    }

    /// The character used a skill with success, at this time in milliseconds. That gives as
    /// much experience as it was hard, at once if it's harder than the last use that counted.
    /// `share` is how much of the extra experience the character keeps, from 0 to 1.
    ///
    /// Returns `None` if this doesn't count. Someone who can't get any more experience, in
    /// the skill or at all, gets none, but it still counts as the last use.
    pub(crate) fn practice(
        &mut self,
        skill: &SkillInfo,
        difficulty: u32,
        now: u64,
        share: f64,
    ) -> Option<Practice> {
        let left = self.experience_left();
        let stat = self.skills.0.get_mut(&skill.id)?;
        let amount = match &stat.last_use {
            Some(last) => last.again(difficulty, now),
            None => difficulty,
        };
        if amount == 0 {
            return None;
        }
        stat.last_use = Some(LastUse {
            difficulty,
            at: now,
        });
        let left = u32::try_from(left).unwrap_or(u32::MAX);
        let amount = amount.min(stat.experience_left()).min(left);
        let before = stat.ranks();
        stat.experience_spent += amount;
        let practice = Practice {
            amount,
            ranks: stat.ranks() - before,
        };
        let kept = (f64::from(practice.extra()) * share).round() as u64;
        self.gain_experience(u64::from(amount) + kept);
        self.available_experience = self.available_experience.saturating_sub(amount.into());
        Some(practice)
    }

    /// How good the character is at a skill that it has trained.
    pub fn skill_level(&self, skill: &SkillInfo) -> Option<u32> {
        self.skills.get(skill.id)?;
        Some(self.untrained_level(skill))
    }

    /// The same without enchantments, which the client adds itself.
    pub(crate) fn base_skill_level(&self, skill: &SkillInfo) -> Option<u32> {
        self.skills.get(skill.id)?;
        Some(self.base_untrained_level(skill))
    }

    /// The same for a skill that also works without training. Then only the attributes
    /// count, and enchantments.
    pub(crate) fn untrained_level(&self, skill: &SkillInfo) -> u32 {
        let level = self.skill_points(skill, |index| self.attribute(index));
        self.enchantments.skill(skill.id, level)
    }

    /// The same without enchantments.
    pub(crate) fn base_untrained_level(&self, skill: &SkillInfo) -> u32 {
        self.skill_points(skill, |index| self.attributes[index].base())
    }

    /// What these attributes and the training add up to for a skill.
    fn skill_points(&self, skill: &SkillInfo, attribute: impl Fn(usize) -> u32) -> u32 {
        let sum = skill.attributes.iter().map(|index| attribute(*index));
        let sum = sum.fold(0, u32::saturating_add);
        // Rounded to the nearest, and halves up
        let share = sum.saturating_add(skill.divisor / 2) / skill.divisor;
        let stat = self.skills.get(skill.id);
        let points = stat.map_or(0, |it| it.innate_points() + u32::from(it.ranks()));
        share.saturating_add(points)
    }

    /// How good the character is with each kind of `ONE_HANDED`. Without training, only
    /// the attributes count.
    pub(crate) fn one_handed_skills(&self) -> [u32; ONE_HANDED.len()] {
        ONE_HANDED.map(|id| self.weapon_skill(id))
    }

    /// The same for weapons for two hands.
    pub(crate) fn two_handed_skill(&self) -> u32 {
        self.weapon_skill(TWO_HANDED)
    }

    /// The same for a second weapon in the left hand.
    pub(crate) fn dual_wield(&self) -> u32 {
        self.weapon_skill(DUAL_WIELD)
    }

    fn weapon_skill(&self, id: u32) -> u32 {
        let level = info(id).map(|skill| self.untrained_level(skill));
        level.unwrap_or_default()
    }

    /// How good the character is at evading melee attacks. Everyone can do that
    /// (ACE's `GetEffectiveDefenseSkill` in `Creature_Combat.cs`).
    ///
    /// TODO: Weapons, burden and stances change this too.
    pub(crate) fn melee_defense(&self) -> u32 {
        self.defense(MELEE_DEFENSE)
    }

    /// The same for arrows.
    pub(crate) fn missile_defense(&self) -> u32 {
        self.defense(MISSILE_DEFENSE)
    }

    /// How good the character is with bows. Without training, only the attributes count.
    pub(crate) fn missile_weapons(&self) -> u32 {
        self.defense(SkillId::MissleWeapons as u32)
    }

    /// The same for resisting spells (ACE's `GetEffectiveMagicDefense` in
    /// `Creature_Magic.cs`).
    pub(crate) fn magic_defense(&self) -> u32 {
        self.defense(MAGIC_DEFENSE)
    }

    /// The most that a shield's level counts for: the character's skill if it specialized
    /// in shields, and otherwise half of it (ACE's `GetShieldMod` in
    /// `Creature_Combat.cs`).
    pub(crate) fn shield_limit(&self) -> f32 {
        let skill = self.defense(SHIELD) as f32;
        let stat = self.skills.get(SHIELD);
        if stat.is_some_and(|stat| stat.advancement == Advancement::Specialized) {
            skill
        } else {
            (skill / 2.0).round_ties_even()
        }
    }

    fn defense(&self, id: u32) -> u32 {
        let level = info(id).map(|skill| self.untrained_level(skill));
        level.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::SkillId;

    use super::*;
    use crate::enchantments::Enchantment;
    use crate::experience::MAX_LEVEL;
    use crate::spells::temporary;

    #[test]
    fn tables_are_in_order() {
        assert!(SKILLS.is_sorted_by(|a, b| a.id < b.id));
        for table in [&TRAINED_EXPERIENCE[..], &SPECIALIZED_EXPERIENCE] {
            assert_eq!(table[0], 0);
            assert!(table.is_sorted_by(|a, b| a < b));
        }
        assert!(CREDIT_LEVELS.is_sorted_by(|a, b| a < b));
        assert_eq!(CREDIT_LEVELS.last(), Some(&MAX_LEVEL));
    }

    #[test]
    fn magic_defense_comes_from_focus_and_self() {
        assert_eq!(info(MAGIC_DEFENSE).unwrap().name, "Magic Defense");
        assert_eq!(MAGIC_DEFENSE, SkillId::MagicDefense as u32);
        let mut stats = CharacterStats::new();
        stats.attributes[FOCUS].innate = 40;
        stats.attributes[SELF].innate = 30;
        stats.attributes[QUICKNESS].innate = 1000;
        assert_eq!(stats.magic_defense(), 15, "10, and 5 for the training");
    }

    #[test]
    fn ranks_follow_from_experience() {
        let ranks = |advancement, experience_spent| {
            let stat = SkillStat {
                last_use: None,
                advancement,
                experience_spent,
            };
            stat.ranks()
        };
        use Advancement::{Specialized, Trained};
        assert_eq!(
            [0, 57, 58, 137, 138].map(|xp| ranks(Trained, xp)),
            [0, 0, 1, 1, 2]
        );
        assert_eq!(ranks(Trained, CREATION_EXPERIENCE), 5);
        assert_eq!([22, 23, 56].map(|xp| ranks(Specialized, xp)), [0, 1, 2]);
        // Even if the store has nonsense
        assert_eq!(
            [Trained, Specialized].map(|a| ranks(a, u32::MAX)),
            [208, 226]
        );
    }

    /// Someone at this level who has these skills besides the free ones.
    fn with(level: u32, chosen: &[(SkillId, Advancement)]) -> CharacterStats {
        let mut stats = CharacterStats::new();
        stats.level = level;
        for (id, advancement) in chosen {
            let stat = SkillStat {
                advancement: *advancement,
                experience_spent: 1000,
                last_use: None,
            };
            stats.skills.0.insert(id.clone() as u32, stat);
        }
        stats
    }

    const SUMMONING: u32 = SkillId::Summoning as u32;

    #[test]
    fn specializing_costs_what_is_missing() {
        let costs = [SUMMONING, 14, 34, 18].map(|id| info(id).unwrap().upgrade_cost());
        // Summoning, Arcane Lore, War Magic and Item Tinkering
        assert_eq!(costs, [Some(4), Some(2), Some(12), None]);
    }

    #[test]
    fn a_skill_can_be_specialized_and_lowered_without_losing_anything() {
        let summoning = info(SUMMONING).unwrap();
        let mut stats = with(1, &[(SkillId::Summoning, Advancement::Trained)]);
        stats.available_experience = 50;
        let credits = |stats: &CharacterStats| stats.available_skill_credits(1);
        assert_eq!(credits(&stats), 44);
        for _ in 0..3 {
            assert_eq!(stats.specialize_skill(summoning, 1), Ok(()));
            assert_eq!(credits(&stats), 40);
            let left = stats.available_experience;
            let spent = stats.skills.get(SUMMONING).unwrap().experience_spent;
            assert_eq!(left + u64::from(spent), 1050);
            assert_eq!(stats.lower_skill(summoning), Ok(spent));
            assert_eq!(credits(&stats), 44);
            assert_eq!(stats.available_experience, 1050);
            assert_eq!(stats.lower_skill(summoning), Ok(0));
            assert_eq!((credits(&stats), stats.available_experience), (52, 1050));
            assert_eq!(stats.skills.get(SUMMONING), None);
            let price = summoning.training_cost;
            stats.train_skill(summoning, price, 1).unwrap();
            stats.raise_skill(summoning, 1000).unwrap();
        }
    }

    #[test]
    fn some_skills_can_not_be_specialized() {
        use Advancement::{Specialized, Trained};
        use SpecializeError::*;
        let check = |stats: &CharacterStats, id: SkillId, expected| {
            let mut after = stats.clone();
            let result = after.specialize_skill(info(id as u32).unwrap(), 1);
            assert_eq!(result, expected);
            assert_eq!(after == *stats, result.is_err());
        };
        let none = with(1, &[]);
        check(&none, SkillId::Summoning, Err(NotTrained));
        let done = with(1, &[(SkillId::Summoning, Specialized)]);
        check(&done, SkillId::Summoning, Err(NotTrained));
        let tinker = with(1, &[(SkillId::ItemTinkering, Trained)]);
        check(&tinker, SkillId::ItemTinkering, Err(Impossible));
        // 8 of 52 are for Summoning, and 40 or 42 for others.
        let nearly = [
            (SkillId::WarMagic, Specialized),
            (SkillId::Healing, Specialized),
            (SkillId::Summoning, Trained),
            (SkillId::DirtyFighting, Trained),
        ];
        check(&with(1, &nearly[..3]), SkillId::Summoning, Ok(()));
        check(&with(1, &nearly), SkillId::Summoning, Ok(()));
        let poor = [&nearly[..], &[(SkillId::Shield, Trained)]].concat();
        check(&with(1, &poor), SkillId::Summoning, Err(NotEnoughCredits));
        check(&with(2, &poor), SkillId::Summoning, Err(NotEnoughCredits));
        check(&with(3, &poor), SkillId::Summoning, Ok(()));
    }

    #[test]
    fn at_most_70_credits_can_be_in_specialized_skills() {
        use Advancement::{Specialized, Trained};
        // 58 with training. Trained skills don't count.
        let mut chosen = vec![
            (SkillId::WarMagic, Specialized),
            (SkillId::VoidMagic, Specialized),
            (SkillId::ArcaneLore, Specialized),
            (SkillId::LifeMagic, Trained),
            (SkillId::Summoning, Trained),
        ];
        let summoning = info(SUMMONING).unwrap();
        let mut stats = with(275, &chosen);
        assert_eq!(stats.specialize_skill(summoning, 1), Ok(()));
        assert_eq!(stats.skills.credits_specialized(), 70);
        chosen.push((SkillId::Loyalty, Specialized));
        let mut stats = with(275, &chosen);
        let result = stats.specialize_skill(summoning, 1);
        assert_eq!(result, Err(SpecializeError::TooManySpecialized));
    }

    #[test]
    fn untrained_and_free_skills_can_not_be_lowered() {
        let mut stats = with(1, &[(SkillId::Run, Advancement::Trained)]);
        let before = stats.clone();
        let summoning = info(SUMMONING).unwrap();
        let result = stats.lower_skill(summoning);
        assert_eq!(result, Err(LowerError::AlreadyUntrained));
        let run = info(RUN).unwrap();
        assert_eq!(stats.lower_skill(run), Err(LowerError::Free));
        assert_eq!(stats, before);
        // But it can go back to trained.
        let mut stats = with(1, &[(SkillId::Run, Advancement::Specialized)]);
        assert_eq!(stats.lower_skill(run), Ok(1000));
        assert!(stats.skills.get(RUN).is_some());
    }

    #[test]
    fn attributes_make_everyone_good_with_weapons() {
        let mut stats = CharacterStats::new();
        stats.skills = Skills::default();
        for attribute in &mut stats.attributes {
            attribute.innate = 60;
        }
        // Heavy and Light Weapons: (Strength + Coordination) / 3
        assert_eq!(stats.one_handed_skills()[..2], [40, 40]);
        stats.attributes[QUICKNESS].innate = 90;
        // Finesse Weapons: (Quickness + Coordination) / 3
        assert_eq!(stats.one_handed_skills(), [40, 40, 50]);
        let traits = crate::examine::Traits::of(&stats);
        assert_eq!(traits.melee_attack(Some(45)), 40);
        assert_eq!(traits.melee_attack(None), 50, "the best one");
        // Two Handed Combat, which bare hands don't use: the same as for Heavy Weapons
        assert_eq!(traits.melee_attack(Some(41)), 40);
        stats.skills.0.insert(TWO_HANDED, new_skill(SPECIALIZED));
        let traits = crate::examine::Traits::of(&stats);
        assert_eq!([44, 41].map(|id| traits.melee_attack(Some(id))), [40, 50]);
        // The left hand is as good as the worse one of Dual Wield, which is 40, and the skill
        // of the weapon. Dual Wield is (Coordination + Coordination) / 3.
        let left = |traits: &crate::examine::Traits, id| traits.left_attack(Some(id));
        assert_eq!([44, 46].map(|id| left(&traits, id)), [40, 40]);
        stats.skills.0.insert(DUAL_WIELD, new_skill(SPECIALIZED));
        let traits = crate::examine::Traits::of(&stats);
        assert_eq!([44, 46].map(|id| left(&traits, id)), [40, 50]);
        for attribute in &mut stats.attributes {
            attribute.innate = u32::MAX;
        }
        assert!(stats.one_handed_skills()[0] >= u32::MAX / 3);
    }

    #[test]
    fn only_specialists_use_all_of_their_shield_skill() {
        let mut stats = CharacterStats::new();
        for index in [STRENGTH, COORDINATION] {
            stats.attributes[index].innate = 100;
        }
        assert_eq!(stats.shield_limit(), 50.0);
        for (advancement, limit) in [
            (Advancement::Trained, 50.0),
            (Advancement::Specialized, 110.0),
        ] {
            let stat = SkillStat {
                last_use: None,
                advancement,
                experience_spent: 0,
            };
            stats.skills.0.insert(SHIELD, stat);
            assert_eq!(stats.shield_limit(), limit);
        }
    }

    #[test]
    fn everyone_can_evade() {
        let mut stats = CharacterStats::new();
        for (attribute, points) in stats.attributes.iter_mut().zip([90, 80, 50, 40, 70, 60]) {
            attribute.innate = points;
        }
        // (Quickness + Coordination) / 3, without any training
        assert_eq!(stats.melee_defense(), 30);
        // A fifth of both, and half of Coordination
        assert_eq!(stats.missile_defense(), 18);
        assert_eq!(stats.missile_weapons(), 20);
        // The cloaks' set makes them better at it: this is what monsters have to hit.
        for spell in temporary()
            .iter()
            .filter(|it| (5693..=5697).contains(&it.id))
        {
            stats
                .enchantments
                .set_worn(vec![Enchantment::worn(spell, 1)]);
            let level = u32::from(spell.id) - 5692;
            assert_eq!(stats.melee_defense(), 30 + 2 * level);
            assert_eq!(stats.missile_defense(), 18);
        }
    }

    #[test]
    fn levels_give_credits() {
        let credits =
            [1, 2, 10, 11, 12, 100, 104, 105, 274, 275].map(|level| total_credits(1, level));
        assert_eq!(credits, [52, 53, 61, 61, 62, 84, 84, 85, 97, 98]);
        assert_eq!(total_credits(OLTHOI_SOLDIER, 1), 68);
        // The retail client shows this for the other kind of Olthoi.
        assert_eq!(total_credits(13, 1), 52);
    }

    /// Differences between the experience in a skill before and after uses, and how many
    /// seconds they came after the last one that counted.
    fn practiced(uses: &[(u32, u64)]) -> Vec<Option<u32>> {
        let mut stats = CharacterStats::new();
        let skill = info(HEALING).unwrap();
        stats.skills.0.insert(HEALING, new_skill(TRAINED));
        let mut now = 1_000_000;
        let one = |(difficulty, pause): &(u32, u64)| {
            let practice = stats.practice(skill, *difficulty, now + pause * 1000, 1.0)?;
            now += pause * 1000;
            Some(practice.amount)
        };
        uses.iter().map(one).collect()
    }

    #[test]
    fn harder_uses_count_at_once() {
        let uses = [(50, 0), (51, 0), (400, 1), (401, 1000)];
        assert_eq!(practiced(&uses), uses.map(|it| Some(it.0)));
    }

    #[test]
    fn others_count_more_and_more_after_two_minutes() {
        let first = (100, 0);
        for (difficulty, pause, amount) in [
            (100, 0, None),
            (100, 120, None),
            // Half a point is rounded up
            (100, 123, None),
            (100, 124, Some(1)),
            (100, 510, Some(50)),
            (60, 510, Some(30)),
            (100, 899, Some(100)),
            (100, 100_000, Some(100)),
            (1, 509, None),
            (1, 510, Some(1)),
            (0, 900, None),
        ] {
            let practiced = practiced(&[first, (difficulty, pause)]);
            assert_eq!(practiced, [Some(100), amount], "{difficulty} {pause}");
        }
        // The easier one is the last now.
        let uses = [first, (60, 510), (61, 0)];
        assert_eq!(practiced(&uses), [Some(100), Some(30), Some(61)]);
        // Uses that don't count don't start the time again.
        let uses = [first, (100, 100), (100, 510)];
        assert_eq!(practiced(&uses), [Some(100), None, Some(50)]);
    }

    #[test]
    fn clocks_that_were_set_back_do_not_stop_it() {
        let mut stats = CharacterStats::new();
        let skill = info(HEALING).unwrap();
        stats.skills.0.insert(HEALING, new_skill(TRAINED));
        for now in [5_000_000, 1000] {
            let practice = stats.practice(skill, 10, now, 1.0);
            assert_eq!(practice.unwrap().amount, 10);
        }
    }

    #[test]
    fn a_tenth_more_is_for_the_character_and_its_fellows() {
        // Halves are rounded up, and the share is of what's rounded.
        for (difficulty, share, kept) in [
            (4, 1.0, 0),
            (5, 1.0, 1),
            (15, 1.0, 2),
            (25, 1.0, 3),
            (180, 0.75, 14),
            (15, 0.6, 1),
        ] {
            let mut stats = CharacterStats::new();
            let skill = info(HEALING).unwrap();
            stats.skills.0.insert(HEALING, new_skill(TRAINED));
            let practice = stats.practice(skill, difficulty, 0, share).unwrap();
            assert_eq!(practice.amount, difficulty);
            assert_eq!(stats.available_experience, kept);
            assert_eq!(stats.total_experience, u64::from(difficulty) + kept);
        }
    }

    #[test]
    fn nothing_is_gained_beyond_the_highest_rank_or_level() {
        let skill = info(HEALING).unwrap();
        let mut stats = CharacterStats::new();
        assert_eq!(stats.practice(skill, 10, 0, 1.0), None, "untrained");

        stats.skills.0.insert(HEALING, new_skill(TRAINED));
        let most = *TRAINED_EXPERIENCE.last().unwrap();
        stats.skills.0.get_mut(&HEALING).unwrap().experience_spent = most - 3;
        let practice = stats.practice(skill, 10, 0, 1.0).unwrap();
        assert_eq!((practice.amount, practice.ranks), (3, 1));
        assert_eq!(stats.skills.get(HEALING).unwrap().experience_spent, most);
        // It's still the last use.
        let before = stats.total_experience;
        let practice = stats.practice(skill, 50, 0, 1.0);
        assert_eq!(practice, Some(Practice::default()));
        assert_eq!(stats.total_experience, before);
        let last = stats.skills.get(HEALING).unwrap().last_use;
        assert_eq!(last.unwrap().difficulty, 50);

        let mut stats = CharacterStats::new();
        stats.skills.0.insert(HEALING, new_skill(TRAINED));
        stats.gain_experience(u64::MAX);
        let before = stats.clone();
        let practice = stats.practice(skill, 10, 0, 1.0);
        assert_eq!(practice, Some(Practice::default()));
        assert_eq!(stats.total_experience, before.total_experience);
        assert_eq!(stats.available_experience, before.available_experience);
    }

    #[test]
    fn skills_without_a_last_use_are_stored_as_before() {
        let old = r#"{"advancement":"trained","experience_spent":526}"#;
        let stat: SkillStat = serde_json::from_str(old).unwrap();
        assert_eq!(stat, new_skill(TRAINED));
        assert_eq!(serde_json::to_string(&stat).unwrap(), old);
    }
}
