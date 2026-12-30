//! The magic of random treasure: which spells an item has, and what follows from those.
//!
//! The formulas are ACE's (`LootGenerationFactory_Magic.cs` at 5929bee4). 5,702 magic items of tier 1 in
//! the retail captures from January 2017 fit those here, apart from what's said about the value.

use asheron_rs::enums::{ItemType, SkillId};
use serde::Deserialize;

use super::{TOLERANCE, between, pick};
use crate::items::definitions::{
    CHAINMAIL_GIRTH, DOUBLET, Definition, LIGHT_CROSSBOW, STAFF, WAR_AXE,
};
use crate::items::own::Values;
use crate::npcs::{ANY, Column};
use crate::spells::SpellRecord;

/// One spell that an item can have, as it's stored: a row of `treasure_spells`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MagicRecord {
    /// An item has one spell at most of all those with the same number here.
    pub slot: u32,
    /// The number of the spell. If the server has no such one, there's no item.
    pub spell: u32,
    pub level: u32,
    /// How likely it is that the item has it, from 0 to 1. Those of a slot can be less than 1 together:
    /// otherwise, there's nothing in that slot.
    pub chance: f32,
    /// What the text about the item calls it: "Defender" is for "War Axe of Defender". Empty for spells
    /// that aren't in it. An item never has two spells with the same name: then, it's only the first.
    pub name: String,
}

/// The most slots, and the highest level.
const MAX_SLOTS: usize = 16;
const MAX_LEVEL: u32 = 8;

/// The same for all spells of a class, once it's clear that it makes sense.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Magic {
    /// What the class is called.
    name: String,
    needs: Needs,
    slots: Vec<Vec<Known>>,
}

/// Which skill the spells need besides Arcane Lore.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Needs {
    /// That of the weapon, always.
    Weapon(u32),
    /// Melee or Missile Defense, or none.
    Armor,
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
struct Known {
    record: MagicRecord,
    /// `None` if the server has no such spell.
    cost: Option<Cost>,
}

/// What a spell needs from whoever casts it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cost {
    power: u32,
    mana: u32,
    /// `SkillId`
    school: u32,
}

impl Cost {
    /// Whether it's for whoever holds a wand to cast, rather than working by itself.
    fn is_cast(&self) -> bool {
        self.school == SkillId::WarMagic as u32
    }

    /// Whether it strengthens whoever wears or holds the item, rather than being an aura or on the item.
    fn is_on_wearer(&self) -> bool {
        let schools = [SkillId::CreatureEnchantment, SkillId::LifeMagic];
        schools.into_iter().any(|it| self.school == it as u32)
    }
}

/// Its spellcraft is so many percent of the power of its strongest spell. In the captures, each was as likely.
const SPELLCRAFT: (f64, f64) = (90.0, 110.0);
/// How much more of the weapon's own skill the spells need than that. All 1,586 captured weapons had
/// this.
const MORE_SKILL: u32 = 20;
/// How often armor needs another skill, and how often that's Melee Defense, as in ACE. In the captures, 879 of
/// 1,621 pieces did: 440 needed Melee Defense, and 439 Missile Defense, which is 7 / 10 of what it would be otherwise.
const ARMOR_NEEDS_SKILL: f64 = 0.55;
const MELEE_DEFENSE: f64 = 0.5;
/// How often its costliest spell fits into its mana, each number as likely.
const LEAST_CASTS: u32 = 6;
const MOST_CASTS: u32 = 15;
/// How often a spell that a wand casts counts there. All 122 captured wands fit that.
const CASTS_OF_WANDS: u32 = 5;
/// How much more Arcane Lore each level of a spell on the wearer takes, but for the highest one.
const LORE_OF_LEVEL: (f64, f64) = (2.5, 7.5);
/// In how many seconds an item uses up as much mana as its costliest spell takes.
const SECONDS_PER_SPELL: u32 = 1200;
/// How often an item needs less Arcane Lore than the others, and what its spellcraft counts for that. That's
/// captured: of 3,964 items where it makes a difference, it was 1,257. Neither ACE nor any other source has it, and
/// nothing else about these items is different.
const EASIER: f64 = 0.32;
const EASIER_SHARE: f64 = 0.75;
/// What a point of mana and a level of a spell are worth.
const WORTH_OF_MANA: u32 = 2;
const WORTH_OF_LEVEL: u32 = 10;

impl Magic {
    /// `None` if it makes no sense. `is_armor` is for a class that comes with an armor level.
    pub(super) fn new(
        records: &[MagicRecord],
        definition: &Definition,
        is_armor: bool,
        spells: &[SpellRecord],
    ) -> Option<Self> {
        let is_wand = definition.kind == ItemType::CASTER.bits();
        let mut slots: Vec<Vec<Known>> = Vec::new();
        for record in records {
            // A semicolon would end the text of the item: see `Values`.
            let fits = (0.0..=1.0).contains(&record.chance)
                && record.level <= MAX_LEVEL
                && !record.name.contains(';');
            if !fits {
                return None;
            }
            let spell = spells.iter().find(|it| u32::from(it.id) == record.spell);
            let cost = spell.map(|it| Cost {
                power: it.power,
                mana: it.mana,
                school: it.skill,
            });
            let known = Known {
                record: record.clone(),
                cost,
            };
            let of_slot = |slot: &&mut Vec<Known>| slot[0].record.slot == record.slot;
            match slots.iter_mut().find(of_slot) {
                Some(slot) => slot.push(known),
                None => slots.push(vec![known]),
            }
        }
        // An item has room for one spell to cast, and only a wand can cast it.
        let can_cast =
            |it: &Known| it.record.chance > 0.0 && it.cost.is_some_and(|it| it.is_cast());
        let of_cast = slots.iter().filter(|slot| slot.iter().any(can_cast));
        if of_cast.count() > usize::from(is_wand) {
            return None;
        }
        let is_possible = |slot: &Vec<Known>| all_chances(slot) < 1.0 + TOLERANCE;
        let fits = !slots.is_empty() && slots.len() <= MAX_SLOTS && slots.iter().all(is_possible);
        let needs = match definition.weapon_time {
            Some(_) => Needs::Weapon(definition.weapon_skill?),
            None if is_armor => Needs::Armor,
            None => Needs::Nothing,
        };
        fits.then(|| Self {
            name: definition.name.clone(),
            needs,
            slots,
        })
    }

    /// Give an item magic that has these values already. `None` if there's no item: if it would
    /// have a spell that the server doesn't have, or none at all. `roll` gives numbers from 0 to 1, without 1.
    pub(super) fn add(&self, values: &mut Values, mut roll: impl FnMut() -> f64) -> Option<()> {
        let mut spells: Vec<(&MagicRecord, Cost)> = Vec::new();
        for slot in &self.slots {
            let Some(it) = one_of(slot, roll()) else {
                continue;
            };
            let cost = it.cost?;
            let name = &it.record.name;
            let is_there = !name.is_empty() && spells.iter().any(|(other, _)| other.name == *name);
            if !is_there {
                spells.push((&it.record, cost));
            }
        }
        let power = spells.iter().map(|(_, it)| it.power).max()?;
        // The one that a wand casts comes first.
        // As in 2,720 of 2,832 captured items with more than one: as in a table of 64 lists.
        spells.sort_by_key(|(it, cost)| (!cost.is_cast(), it.spell % 64, it.spell));
        let of_cast = spells.partition_point(|(_, it)| it.is_cast());
        let (cast, own) = spells.split_at(of_cast);
        let mana = |list: &[(&MagicRecord, Cost)]| list.iter().map(|(_, it)| it.mana).max();
        let own_mana = mana(own).unwrap_or(0);
        let cast_mana = mana(cast).unwrap_or(0).saturating_mul(CASTS_OF_WANDS);

        let spellcraft = spellcraft(power, roll());
        let casts = LEAST_CASTS + (roll() * f64::from(MOST_CASTS - LEAST_CASTS + 1)) as u32;
        let workmanship = values.workmanship.unwrap_or(1);
        let max_mana = max_mana(own_mana.max(cast_mana), workmanship, casts);
        let skill = self.needs.roll(spellcraft, &mut roll);
        let share = if roll() < EASIER { EASIER_SHARE } else { 1.0 };
        let on_wearer = own.iter().filter(|(_, it)| it.is_on_wearer());
        let mut on_wearer: Vec<u32> = on_wearer.map(|(it, _)| it.level).collect();
        on_wearer.sort_unstable();
        on_wearer.pop();
        let more = on_wearer.iter();
        let more = more.map(|level| f64::from(*level) * between(LORE_OF_LEVEL, roll()));
        let difficulty = difficulty(spellcraft, share, skill.map(|it| it.1), more.sum());

        // The first spell that has a name for it
        let named = spells.iter().map(|(it, _)| &it.name);
        let named = named.into_iter().find(|name| !name.is_empty());
        let description = match named {
            Some(name) => format!("{} of {name}", self.name),
            None => self.name.clone(),
        };
        let levels: u32 = spells.iter().map(|(it, _)| it.level).sum();
        let worth = WORTH_OF_MANA.saturating_mul(max_mana);
        let worth = worth.saturating_add(WORTH_OF_LEVEL * levels);
        let numbers = own.iter().map(|(it, _)| it.spell.try_into().ok());
        let numbers = numbers.collect::<Option<Vec<u16>>>()?;
        values.spell = cast.first().map(|(it, _)| it.spell);
        values.own_spells = Some(numbers).filter(|it| !it.is_empty());
        values.value = values.value.map(|it| it.saturating_add(worth));
        values.spellcraft = Some(spellcraft);
        values.difficulty = Some(difficulty);
        values.magic_skill = skill.map(|it| it.0);
        values.magic_skill_level = skill.map(|it| it.1);
        values.max_mana = Some(max_mana);
        values.mana_time = Some(SECONDS_PER_SPELL.div_ceil(own_mana.max(1)));
        values.description = Some(description.into());
        Some(())
    }
}

impl Needs {
    /// The skill, and how much of it the spells need.
    fn roll(self, spellcraft: u32, mut roll: impl FnMut() -> f64) -> Option<(u32, u32)> {
        let level = spellcraft.saturating_add(MORE_SKILL);
        match self {
            Self::Weapon(skill) => Some((skill, level)),
            Self::Armor if roll() >= ARMOR_NEEDS_SKILL => None,
            Self::Armor if roll() < MELEE_DEFENSE => Some((SkillId::MeleeDefense as u32, level)),
            Self::Armor => {
                let level = u64::from(level) * 7 / 10;
                Some((SkillId::MissileDefense as u32, level as u32))
            }
            Self::Nothing => None,
        }
    }
}

fn all_chances(slot: &[Known]) -> f64 {
    slot.iter().map(|it| f64::from(it.record.chance)).sum()
}

/// The spell of a slot for this roll, from 0 to 1, without 1. `None` if there's none in it.
fn one_of(slot: &[Known], roll: f64) -> Option<&Known> {
    let all = all_chances(slot);
    // Together, they can be a bit less than 1, as they're rounded.
    let is_there = roll < all || all > 1.0 - TOLERANCE;
    is_there.then(|| pick(slot.iter(), |it| it.record.chance, roll))?
}

fn spellcraft(power: u32, roll: f64) -> u32 {
    let (least, most) = SPELLCRAFT;
    // In whole percent, as 1.1 times 100 would be a bit more than 110, and none had 111.
    (f64::from(power) * between((least, most), roll) / 100.0).ceil() as u32
}

/// How much mana fits into an item whose costliest spell takes this much.
fn max_mana(spell: u32, workmanship: u32, casts: u32) -> u32 {
    let ninths = u64::from(spell) * (8 + u64::from(workmanship)) * u64::from(casts);
    // ACE rounds up a number that isn't quite exact. All 2,072 captured items where it should be a
    // whole one had one more, unless their workmanship was 1.
    let more = u64::from(ninths.is_multiple_of(9) && workmanship > 1);
    u32::try_from(ninths.div_ceil(9) + more).unwrap_or(u32::MAX)
}

/// How much Arcane Lore an item needs. If it also needs this much of another skill, that makes it
/// easier. `more` is for its spells on the wearer.
fn difficulty(spellcraft: u32, share: f64, skill: Option<u32>, more: f64) -> u32 {
    let easier = f64::from(skill.unwrap_or(0)) / 2.0;
    ((f64::from(spellcraft) * share - easier).max(0.0) + more) as u32
}

/// A spell at levels I to III: how likely an item has it, its name, and the numbers for each level.
type Line = (f32, &'static str, [u32; 3]);

const BLOOD_DRINKER: Line = (1.0, "Blood Drinker", [35, 1612, 1613]);
const SWIFT_KILLER: Line = (0.3, "Swift Killer", [49, 1623, 1624]);
const DEFENDER: Line = (0.25, "Defender", [1599, 1601, 1602]);
const HEART_SEEKER: Line = (0.25, "Heart Seeker", [1587, 1588, 1589]);

const IMPENETRABILITY: Line = (1.0, "", [51, 1482, 1483]);
const HERMETIC_LINK: Line = (1.0, "", [1475, 1476, 1477]);
const SPIRIT_DRINKER: Line = (0.25, "", [3253, 3254, 3255]);

/// What a Doublet has, as in ACE (`SpellSelectionTable.cs`), and other shirts and pants. Of 386 captured ones, 27% had
/// Armor Self, and 9 to 11% each of the protections.
const PROTECTIONS: [Line; 8] = [
    (0.3, "Protection", [24, 1308, 1309]),
    (0.1, "Acid Protection", [515, 516, 517]),
    (0.1, "Bludgeon Protection", [1018, 1019, 1020]),
    (0.1, "Cold Protection", [1030, 1031, 1032]),
    (0.1, "Lightning Protection", [1066, 1067, 1068]),
    (0.1, "Fire Protection", [20, 1090, 1091]),
    (0.1, "Blade Protection", [1109, 1110, 1111]),
    (0.1, "Piercing Protection", [1133, 1134, 1135]),
];

/// What wands cast (`WandSpells.cs`). Each of the 122 captured ones had one of these.
const BOLTS: [Line; 7] = [
    (0.14, "Blades", [92, 93, 94]),
    (0.14, "Force", [86, 87, 88]),
    (0.14, "Shockwave", [64, 65, 66]),
    (0.14, "Acid", [58, 59, 60]),
    (0.15, "Flame", [27, 81, 82]),
    (0.14, "Frost", [28, 70, 71]),
    (0.15, "Lightning", [75, 76, 77]),
];

/// What a wand can do for its holder: War Magic, Creature Enchantment, Item Enchantment, Life Magic and
/// Mana Conversion Mastery, Willpower, Focus, Arcane Enlightenment and Sneak Attack Mastery.
const OF_HOLDERS: [Line; 9] = [
    (0.25, "", [629, 630, 631]),
    (0.15, "", [1445, 1446, 1447]),
    (0.1, "", [557, 558, 559]),
    (0.1, "", [581, 582, 583]),
    (0.08, "", [605, 606, 607]),
    (0.08, "", [1421, 1422, 1423]),
    (0.08, "", [678, 679, 680]),
    (0.08, "", [653, 654, 655]),
    (0.08, "", [5875, 5876, 5877]),
];

/// How likely each level is, once it's clear that an item has the spell. That's ACE's for tier 1
/// (`SpellLevelChance.cs`), and in the captures, it was 24 to 29, 47 to 53 and 23 to 28% for each kind of item.
const LEVELS: [f32; 3] = [0.25, 0.5, 0.25];

/// How likely an item has a cantrip besides, as in ACE. In the captures, it was 238 of 5,985. The
/// server has none, so there's no item then.
const CANTRIP: MagicRecord = MagicRecord {
    slot: 0,
    spell: 0,
    level: 0,
    chance: 0.05,
    name: String::new(),
};

/// Some spells that share a slot, and how likely it is that an item has one of them.
type Slot = (f32, &'static [Line]);

/// The lists, each with its slots after that of the cantrip.
///
/// The chances are ACE's (`MissileSpells.cs`, `MeleeSpells.cs`, `ArmorSpells.cs`, `WandSpells.cs` and
/// `LootGenerationFactory_Spells.cs`). Of 300 captured bows and the like, 34% had
/// Swift Killer and 21% Defender. Of 1,286 other weapons, 30% had Swift Killer, 24% Defender and 23% Heart
/// Seeker. All of them had Blood Drinker. All 1,621 pieces of armor had Impenetrability, and 13 to 16% each of the
/// seven banes. 11% of 386 shirts and pants had a second spell. Of 122 wands, all had Hermetic Link, 25% Spirit Drinker, 25% Defender,
/// and 56% something for the holder.
///
/// In ACE, a second spell is never the same as the first, as it rolls again. Here, there's no second one then, so 8 instead of 10% have two.
const LISTS: [(&str, &[Slot]); 5] = [
    (
        "armor magic",
        &[
            (1.0, &[IMPENETRABILITY]),
            (0.15, &[(1.0, "", [1493, 1494, 1495])]), // Acid Bane
            (0.15, &[(1.0, "", [37, 1558, 1559])]),   // Blade Bane
            (0.15, &[(1.0, "", [1511, 1512, 1513])]), // Bludgeon Bane
            (0.15, &[(1.0, "", [1547, 1548, 1549])]), // Flame Bane
            (0.15, &[(1.0, "", [1523, 1524, 1525])]), // Frost Bane
            (0.15, &[(1.0, "", [1535, 1536, 1537])]), // Lightning Bane
            (0.15, &[(1.0, "", [1569, 1570, 1571])]), // Piercing Bane
        ],
    ),
    (
        "melee magic",
        &[
            (1.0, &[BLOOD_DRINKER]),
            (1.0, &[SWIFT_KILLER]),
            (1.0, &[DEFENDER]),
            (1.0, &[HEART_SEEKER]),
        ],
    ),
    (
        "missile magic",
        &[
            (1.0, &[BLOOD_DRINKER]),
            (1.0, &[SWIFT_KILLER]),
            (1.0, &[DEFENDER]),
        ],
    ),
    ("shirt magic", &[(1.0, &PROTECTIONS), (0.1, &PROTECTIONS)]),
    (
        "wand magic",
        &[
            (1.0, &BOLTS),
            (1.0, &[HERMETIC_LINK]),
            (1.0, &[SPIRIT_DRINKER]),
            (1.0, &[DEFENDER]),
            (0.6, &OF_HOLDERS),
        ],
    ),
];

/// The list of a class, or an empty name if it's never magic here.
pub(super) fn list_of(class: u32) -> &'static str {
    match class {
        LIGHT_CROSSBOW => "missile magic",
        WAR_AXE => "melee magic",
        CHAINMAIL_GIRTH => "armor magic",
        DOUBLET => "shirt magic",
        STAFF => "wand magic",
        _ => "",
    }
}

/// The spells of all lists, each with its list, in the order of the slots and spells.
pub(super) fn spells() -> Vec<(&'static str, MagicRecord)> {
    let lists = LISTS.into_iter().flat_map(|(list, slots)| {
        let slots = slots.iter().zip(1..);
        let lines = slots.flat_map(|((of_slot, lines), slot)| {
            let lines = lines.iter();
            lines.map(move |(chance, name, spells)| (of_slot * chance, *name, spells, slot))
        });
        let spells = lines.flat_map(|(chance, name, spells, slot)| {
            let levels = spells.iter().zip(LEVELS).zip(1..);
            levels.map(move |((spell, share), level)| MagicRecord {
                slot,
                spell: *spell,
                level,
                chance: chance * share,
                name: name.into(),
            })
        });
        let all = [CANTRIP].into_iter().chain(spells);
        all.map(move |it| (list, it))
    });
    let mut spells: Vec<_> = lists.collect();
    spells.sort_by_key(|(list, it)| (*list, it.slot, it.spell));
    spells
}

/// The columns of `treasure_spells`, apart from `temporary`.
pub(super) const COLUMNS: [(&str, Column); 6] = [
    ("list", Column::Name),
    ("slot", ANY),
    ("spell", ANY),
    ("level", Column::Number(0, MAX_LEVEL)),
    ("chance", Column::Real(0, 1)),
    ("name", Column::Text),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{SPINE_GLAIVE, by_class, temporary};
    use crate::spells;

    /// What such an item gets with these rolls: one for each slot, and those for the spellcraft, the mana and
    /// the Arcane Lore.
    fn rolled(class: u32, workmanship: u32, rolls: &[f64]) -> Option<Values> {
        let known = by_class(temporary());
        let records = super::super::details();
        let mut records = records.into_iter();
        let details = records.find(|it| it.item == class).unwrap();
        let (records, is_armor) = (details.magic.unwrap(), details.armors.is_some());
        let magic = Magic::new(&records, &known[&class], is_armor, &spells::temporary()).unwrap();
        let mut values = Values {
            value: Some(100),
            workmanship: Some(workmanship),
            ..Values::default()
        };
        let mut rolls = rolls.iter().copied();
        let added = magic.add(&mut values, || rolls.next().unwrap());
        added.map(|()| {
            assert_eq!(rolls.next(), None);
            values
        })
    }

    const LAST: f64 = 1.0f64.next_down();
    /// No cantrip, and nothing in the last three slots
    const NONE: f64 = 0.5;

    #[test]
    fn a_weapon_gets_what_follows_from_its_spells() {
        // Blood Drinker II, 6 times 20 mana, and the easier Arcane Lore
        let weak = Values {
            value: Some(100 + 2 * 134 + 20),
            workmanship: Some(2),
            own_spells: Some(vec![1612]),
            spellcraft: Some(45),
            difficulty: Some(1), // 33.75 - 32.5
            magic_skill: Some(47),
            magic_skill_level: Some(65),
            max_mana: Some(134), // 133.3
            mana_time: Some(60),
            description: Some("Light Crossbow of Blood Drinker".into()),
            ..Values::default()
        };
        let rolls = [NONE, 0.5, NONE, NONE, 0.0, 0.0, 0.0];
        assert_eq!(rolled(LIGHT_CROSSBOW, 2, &rolls), Some(weak));
        // Blood Drinker III and three of level I. The strongest and costliest counts, 15 times 30 mana.
        let strong = Values {
            value: Some(100 + 2 * 651 + 60),
            workmanship: Some(5),
            own_spells: Some(vec![1613, 49, 1587, 1599]),
            spellcraft: Some(110),
            difficulty: Some(45),
            magic_skill: Some(44),
            magic_skill_level: Some(130),
            max_mana: Some(651), // 650 and one more
            mana_time: Some(40),
            description: Some("War Axe of Blood Drinker".into()),
            ..Values::default()
        };
        let rolls = [NONE, LAST, 0.0, 0.0, 0.0, LAST, LAST, LAST];
        assert_eq!(rolled(WAR_AXE, 5, &rolls), Some(strong));
    }

    /// These would be Swift Killer II, Defender II and a cantrip.
    #[test]
    fn a_spell_that_the_server_lacks_leaves_no_item() {
        for slots in [
            [NONE, 0.0, 0.1, NONE],
            [NONE, 0.0, NONE, 0.1],
            [0.04, 0.0, NONE, NONE],
        ] {
            let rolls: Vec<f64> = slots.into_iter().chain([0.0; 3]).collect();
            assert_eq!(rolled(LIGHT_CROSSBOW, 1, &rolls), None, "{slots:?}");
        }
        let rolls = [0.0501, 0.0, 0.301, 0.251, 0.0, 0.0, 0.0];
        let values = rolled(LIGHT_CROSSBOW, 1, &rolls).unwrap();
        assert_eq!(values.own_spells, Some(vec![35]));
    }

    /// How many of 100 the server can make: the others would have a cantrip or a spell that it lacks.
    #[test]
    fn some_of_the_magic_items_are_there() {
        let known = spells::temporary();
        let share = |of: &str| {
            let spells = super::spells().into_iter().filter(|it| it.0 == of);
            let lacks =
                spells.filter(|(_, it)| known.iter().all(|spell| u32::from(spell.id) != it.spell));
            let mut slots = std::collections::BTreeMap::new();
            for (_, it) in lacks {
                *slots.entry(it.slot).or_insert(0.0) += it.chance;
            }
            (slots.values().map(|it| 1.0 - it).product::<f32>() * 100.0).round()
        };
        let shares = LISTS.map(|(list, _)| share(list));
        assert_eq!(shares, [24.0, 49.0, 60.0, 9.0, 4.0]);
    }

    /// Captured weapons: the mana of the costliest spell, the workmanship, how often it fits, and how much
    /// mana fits.
    #[test]
    fn mana_is_as_in_the_captures() {
        for (spell, workmanship, casts, expected) in [
            (10, 4, 14, 187),
            (20, 2, 9, 201),
            (20, 5, 12, 347),
            (30, 4, 15, 601),
            (30, 5, 14, 607),
            (30, 2, 14, 467),
            (20, 1, 6, 120), // Not captured, but the rule for this workmanship
        ] {
            let mana = max_mana(spell, workmanship, casts);
            assert_eq!(mana, expected, "{spell} {workmanship} {casts}");
        }
        assert_eq!(max_mana(u32::MAX, 10, 15), u32::MAX);
    }

    /// Captured weapons: the spellcraft, whether it's easier, and how much Arcane Lore they need.
    #[test]
    fn arcane_lore_is_as_in_the_captures() {
        for (spellcraft, share, expected) in [
            (109, 1.0, 44),
            (50, 1.0, 15),
            (47, 1.0, 13),
            (1, 1.0, 0),
            (92, 0.75, 13),
            (46, 0.75, 1),
            (99, 0.75, 14),
        ] {
            let lore = difficulty(spellcraft, share, Some(spellcraft + MORE_SKILL), 0.0);
            assert_eq!(lore, expected, "{spellcraft}");
        }
    }

    /// Captured weapons with several spells, in the order in which clients got them. The first one is in the
    /// text about the item.
    #[test]
    fn spells_are_in_the_order_of_retail() {
        let captured: [(&[u32], &str); 5] = [
            (&[1602, 1612, 49], "Defender"),
            (&[1601, 1612, 1624], "Defender"),
            (&[35, 49, 1599], "Blood Drinker"),
            (&[1624, 35], "Swift Killer"),
            (&[1612, 1623, 1589], "Blood Drinker"),
        ];
        let known = by_class(temporary());
        // A server that has all of these
        let spell = |id: u32| SpellRecord {
            id: id as u16,
            power: 1,
            mana: 10,
            ..SpellRecord::default()
        };
        for (expected, name) in captured {
            let mut records = expected.iter().zip(1..).map(|(id, slot)| {
                let all = super::spells();
                let mut all = all.into_iter().map(|it| it.1);
                let record = all.find(|it| it.spell == *id).unwrap();
                MagicRecord {
                    slot,
                    chance: 1.0,
                    ..record
                }
            });
            let mut backwards: Vec<_> = records.by_ref().collect();
            backwards.reverse();
            let spells: Vec<_> = expected.iter().map(|id| spell(*id)).collect();
            let magic = Magic::new(&backwards, &known[&WAR_AXE], false, &spells).unwrap();
            let mut values = Values::default();
            magic.add(&mut values, || 0.0).unwrap();
            let expected: Vec<u16> = expected.iter().map(|id| *id as u16).collect();
            assert_eq!(values.own_spells, Some(expected));
            let text = format!("War Axe of {name}");
            assert_eq!(values.description.as_deref(), Some(&*text));
        }
    }

    /// The rolls are for the eight slots, the spellcraft, the mana, the skill twice and the Arcane Lore. The numbers of the
    /// first and third are those of captured girths.
    #[test]
    fn armor_can_need_another_skill() {
        let girth = |needs: &[f64]| {
            // Impenetrability II, a spellcraft of 48, and 14 times 20 mana
            let rolls = [
                NONE, 0.5, NONE, NONE, NONE, NONE, NONE, NONE, NONE, 0.25, 0.85,
            ];
            let rolls: Vec<f64> = rolls.into_iter().chain(needs.iter().copied()).collect();
            let values = rolled(CHAINMAIL_GIRTH, 1, &rolls).unwrap();
            assert_eq!(values.own_spells, Some(vec![1482]));
            assert_eq!(values.description.as_deref(), Some("Chainmail Girth"));
            assert_eq!((values.spellcraft, values.max_mana), (Some(48), Some(280)));
            let skill = values.magic_skill.zip(values.magic_skill_level);
            (skill, values.difficulty.unwrap())
        };
        assert_eq!(girth(&[0.54, 0.5, 0.5]), (Some((7, 47)), 24));
        assert_eq!(girth(&[0.54, 0.49, 0.5]), (Some((6, 68)), 14));
        assert_eq!(girth(&[0.55, 0.5]), (None, 48));
        assert_eq!(girth(&[0.55, 0.0]), (None, 36));
    }

    /// A captured one with a single spell, and one with two, of which only the first one counts for the Arcane Lore.
    #[test]
    fn a_doublet_protects_its_wearer() {
        // Armor Self I, 13 times 15 mana. No cantrip and no second spell
        let one = rolled(DOUBLET, 3, &[NONE, 0.05, NONE, 0.9, 0.75, 0.5]).unwrap();
        let expected = Values {
            value: Some(100 + 2 * 239 + 10),
            workmanship: Some(3),
            own_spells: Some(vec![24]),
            spellcraft: Some(2),
            difficulty: Some(2),
            max_mana: Some(239),
            mana_time: Some(80),
            description: Some("Doublet of Protection".into()),
            ..Values::default()
        };
        assert_eq!(one, expected);
        // The first one is Fire Protection I.
        let both = |more| rolled(DOUBLET, 3, &[NONE, 0.0, 0.005, 0.9, 0.75, 0.5, more]).unwrap();
        let two = both(0.0);
        assert_eq!(two.own_spells, Some(vec![20, 24]));
        assert_eq!(
            two.description.as_deref(),
            Some("Doublet of Fire Protection")
        );
        // 2, and 2.5 to 7.5
        assert_eq!([two.difficulty, both(LAST).difficulty], [Some(4), Some(9)]);
        let same = rolled(DOUBLET, 3, &[NONE, 0.05, 0.005, 0.9, 0.75, 0.5]).unwrap();
        assert_eq!(same.own_spells, Some(vec![24]));
        // Armor Self II, which the server lacks: also nothing if the item has level I already
        let lacks = rolled(DOUBLET, 3, &[NONE, 0.05, 0.085, 0.9, 0.75, 0.5]);
        assert_eq!(lacks, None);
    }

    /// It has a spell that its holder casts. That one counts five times for the mana that fits, but not for how fast
    /// it's used up, and it gives the item its name.
    #[test]
    fn a_staff_casts_a_bolt() {
        // Flame Bolt II, Hermetic Link I, nothing else, and 13 times 50 mana
        let rolls = [NONE, 0.64, 0.0, NONE, NONE, 0.7, 0.45, 0.75, 0.5];
        let staff = rolled(STAFF, 1, &rolls).unwrap();
        let expected = Values {
            value: Some(100 + 2 * 650 + 30),
            workmanship: Some(1),
            spell: Some(81),
            own_spells: Some(vec![1475]),
            spellcraft: Some(50),
            difficulty: Some(50),
            max_mana: Some(650),
            mana_time: Some(120),
            description: Some("Staff of Flame".into()),
            ..Values::default()
        };
        assert_eq!(staff, expected);
        // With all that the server has: Focus Self III is the costliest one then.
        let rolls = [NONE, 0.64, 0.0, 0.0, 0.0, 0.456, 0.45, 0.75, 0.5];
        let staff = rolled(STAFF, 1, &rolls).unwrap();
        assert_eq!(staff.own_spells, Some(vec![1475, 1423, 3253, 1599]));
        assert_eq!((staff.max_mana, staff.mana_time), (Some(650), Some(30)));
    }

    /// Those that come with the server and that it has must do something for whoever wears or holds the item.
    #[test]
    fn the_spells_of_magic_items_work() {
        let known = spells::temporary();
        let mut found = Vec::new();
        for (list, it) in super::spells() {
            let Some(spell) = known.iter().find(|spell| u32::from(spell.id) == it.spell) else {
                continue;
            };
            let change = spell.change();
            let works = match list {
                "armor magic" => change.is_of_protection(),
                "wand magic" if it.slot == 1 => spell.bolt().is_some(),
                _ => change.works_from_items(),
            };
            assert!(works, "{}", spell.name);
            assert!(spell.power > 0 && spell.mana > 0, "{}", spell.name);
            let level = ["I", "II", "III"][it.level as usize - 1];
            assert!(spell.name.ends_with(&format!(" {level}")), "{}", spell.name);
            let names = (list == "melee magic").then_some(it.name);
            found.extend(names.filter(|name| spell.name.contains(name)));
        }
        let drinkers = ["Blood Drinker"; 3];
        let others = ["Swift Killer", "Defender", "Heart Seeker"];
        assert_eq!(found, [drinkers, others].concat());
    }

    /// The world database can have any number there.
    #[test]
    fn a_spell_that_costs_too_much_mana_is_worth_the_most() {
        let known = by_class(temporary());
        let blood_drinker = super::spells().into_iter().find(|it| it.1.spell == 35);
        let record = MagicRecord {
            chance: 1.0,
            ..blood_drinker.unwrap().1
        };
        let spell = SpellRecord {
            id: 35,
            power: 1,
            mana: u32::MAX,
            ..SpellRecord::default()
        };
        let magic = Magic::new(&[record], &known[&WAR_AXE], false, &[spell]).unwrap();
        let mut values = Values {
            value: Some(100),
            ..Values::default()
        };
        magic.add(&mut values, || 0.0).unwrap();
        assert_eq!(values.value, Some(u32::MAX));
        assert_eq!(values.max_mana, Some(u32::MAX));
    }

    #[test]
    fn magic_that_makes_no_sense_is_refused() {
        let known = by_class(temporary());
        let spells = spells::temporary();
        let good = || -> Vec<MagicRecord> {
            let all = super::spells().into_iter();
            all.filter(|it| it.0 == "missile magic")
                .map(|it| it.1)
                .collect()
        };
        let class = |class| known[&class].clone();
        assert!(Magic::new(&good(), &class(LIGHT_CROSSBOW), false, &spells).is_some());
        assert_eq!(
            Magic::new(&[], &class(LIGHT_CROSSBOW), false, &spells),
            None
        );
        // Only a wand can cast.
        let bolt = [MagicRecord {
            spell: 27,
            ..CANTRIP
        }];
        assert_eq!(
            Magic::new(&bolt, &class(SPINE_GLAIVE), false, &spells),
            None
        );
        assert!(Magic::new(&bolt, &class(STAFF), false, &spells).is_some());
        // There's only room for one.
        let two = [1, 2].map(|slot| MagicRecord {
            slot,
            ..bolt[0].clone()
        });
        assert_eq!(Magic::new(&two, &class(STAFF), false, &spells), None);
        // Operators take a spell out like this.
        let never = [
            good(),
            vec![MagicRecord {
                chance: 0.0,
                ..bolt[0].clone()
            }],
        ];
        assert!(Magic::new(&never.concat(), &class(LIGHT_CROSSBOW), false, &spells).is_some());
        let changes: [fn(&mut Vec<MagicRecord>); 5] = [
            |it| it[0].chance = f32::NAN,
            |it| it[1].chance = 0.5, // 1.25 together
            |it| it[1].level = 9,
            |it| it[1].name = "Fire;value=1".into(),
            |it| it.extend((10..30).map(|slot| MagicRecord { slot, ..CANTRIP })),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = good();
            change(&mut bad);
            assert_eq!(
                Magic::new(&bad, &class(LIGHT_CROSSBOW), false, &spells),
                None,
                "{i}"
            );
        }
    }
}
