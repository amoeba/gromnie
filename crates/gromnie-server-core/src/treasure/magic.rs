//! The magic of random treasure: which spells an item has, and what follows from those.
//!
//! The formulas are ACE's (`LootGenerationFactory_Magic.cs` at 5929bee4). 5,702 magic items of tier 1 in
//! the retail captures from January 2017 fit those here, apart from what's said about the value.

use serde::Deserialize;

use super::{TOLERANCE, between, pick};
use crate::items::definitions::{Definition, LIGHT_CROSSBOW, WAR_AXE};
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
    /// that aren't in it.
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
    /// The skill that such a weapon is for.
    skill: u32,
    slots: Vec<Vec<Known>>,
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
}

/// Its spellcraft is so many percent of the power of its strongest spell. In the captures, each was as likely.
const SPELLCRAFT: (f64, f64) = (90.0, 110.0);
/// How much more of the weapon's own skill the spells need than that. All 1,586 captured weapons had
/// this.
const MORE_SKILL: u32 = 20;
/// How often its costliest spell fits into its mana, each number as likely.
const LEAST_CASTS: u32 = 6;
const MOST_CASTS: u32 = 15;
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
    /// `None` if it makes no sense, or if the class is no weapon.
    pub(super) fn new(
        records: &[MagicRecord],
        definition: &Definition,
        spells: &[SpellRecord],
    ) -> Option<Self> {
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
            let known = Known {
                record: record.clone(),
                cost: spell.map(|it| Cost {
                    power: it.power,
                    mana: it.mana,
                }),
            };
            let of_slot = |slot: &&mut Vec<Known>| slot[0].record.slot == record.slot;
            match slots.iter_mut().find(of_slot) {
                Some(slot) => slot.push(known),
                None => slots.push(vec![known]),
            }
        }
        let is_possible = |slot: &Vec<Known>| all_chances(slot) < 1.0 + TOLERANCE;
        let fits = !slots.is_empty() && slots.len() <= MAX_SLOTS && slots.iter().all(is_possible);
        definition.weapon_time.filter(|_| fits)?;
        Some(Self {
            name: definition.name.clone(),
            skill: definition.weapon_skill?,
            slots,
        })
    }

    /// Give an item magic that has these values already. `None` if there's no item: if it would
    /// have a spell that the server doesn't have, or none at all. `roll` gives numbers from 0 to 1, without 1.
    pub(super) fn add(&self, values: &mut Values, mut roll: impl FnMut() -> f64) -> Option<()> {
        let spells = self.slots.iter().filter_map(|slot| one_of(slot, roll()));
        let mut spells: Vec<&Known> = spells.collect();
        // As in 2,720 of 2,832 captured items with more than one: as in a table of 64 lists.
        spells.sort_by_key(|it| (it.record.spell % 64, it.record.spell));
        let costs = spells.iter().map(|it| it.cost);
        let costs = costs.collect::<Option<Vec<Cost>>>()?;
        let power = costs.iter().map(|it| it.power).max()?;
        let mana = costs.iter().map(|it| it.mana).max()?;

        let spellcraft = spellcraft(power, roll());
        let skill = spellcraft.saturating_add(MORE_SKILL);
        let casts = LEAST_CASTS + (roll() * f64::from(MOST_CASTS - LEAST_CASTS + 1)) as u32;
        let max_mana = max_mana(mana, values.workmanship.unwrap_or(1), casts);
        let share = if roll() < EASIER { EASIER_SHARE } else { 1.0 };

        // The first spell that has a name for it
        let named = spells.iter().map(|it| &it.record.name);
        let named = named.into_iter().find(|name| !name.is_empty());
        let description = match named {
            Some(name) => format!("{} of {name}", self.name),
            None => self.name.clone(),
        };
        let levels: u32 = spells.iter().map(|it| it.record.level).sum();
        let worth = WORTH_OF_MANA.saturating_mul(max_mana);
        let worth = worth.saturating_add(WORTH_OF_LEVEL * levels);
        let numbers = spells.iter().map(|it| it.record.spell.try_into().ok());
        values.own_spells = Some(numbers.collect::<Option<_>>()?);
        values.value = values.value.map(|it| it.saturating_add(worth));
        values.spellcraft = Some(spellcraft);
        values.difficulty = Some(difficulty(spellcraft, share, skill));
        values.magic_skill = Some(self.skill);
        values.magic_skill_level = Some(skill);
        values.max_mana = Some(max_mana);
        values.mana_time = Some(SECONDS_PER_SPELL.div_ceil(mana.max(1)));
        values.description = Some(description.into());
        Some(())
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

/// How much Arcane Lore an item needs if it also needs this much of another skill, which makes it
/// easier.
fn difficulty(spellcraft: u32, share: f64, skill: u32) -> u32 {
    (f64::from(spellcraft) * share - f64::from(skill) / 2.0).max(0.0) as u32
}

/// A spell at levels I to III: how likely an item has it, its name, and the numbers for each level.
type Line = (f32, &'static str, [u32; 3]);

const BLOOD_DRINKER: Line = (1.0, "Blood Drinker", [35, 1612, 1613]);
const SWIFT_KILLER: Line = (0.3, "Swift Killer", [49, 1623, 1624]);
const DEFENDER: Line = (0.25, "Defender", [1599, 1601, 1602]);
const HEART_SEEKER: Line = (0.25, "Heart Seeker", [1587, 1588, 1589]);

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

/// The lists, each with its spells, in the order of the slots after that of the cantrip.
///
/// The chances are ACE's (`MissileSpells.cs` and `MeleeSpells.cs`). Of 300 captured bows and the like, 34% had
/// Swift Killer and 21% Defender. Of 1,286 other weapons, 30% had Swift Killer, 24% Defender and 23% Heart
/// Seeker. All of them had Blood Drinker.
const LISTS: [(&str, &[Line]); 2] = [
    (
        "melee magic",
        &[BLOOD_DRINKER, SWIFT_KILLER, DEFENDER, HEART_SEEKER],
    ),
    ("missile magic", &[BLOOD_DRINKER, SWIFT_KILLER, DEFENDER]),
];

/// The list of a class, or an empty name if it's never magic here.
pub(super) fn list_of(class: u32) -> &'static str {
    match class {
        LIGHT_CROSSBOW => "missile magic",
        WAR_AXE => "melee magic",
        _ => "",
    }
}

/// The spells of all lists, each with its list, in the order of the slots and spells.
pub(super) fn spells() -> Vec<(&'static str, MagicRecord)> {
    let lists = LISTS.into_iter().flat_map(|(list, lines)| {
        let slots = lines.iter().zip(1..);
        let spells = slots.flat_map(|((chance, name, spells), slot)| {
            let levels = spells.iter().zip(LEVELS).zip(1..);
            levels.map(move |((spell, share), level)| MagicRecord {
                slot,
                spell: *spell,
                level,
                chance: chance * share,
                name: (*name).into(),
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
    use crate::items::definitions::{CHAINMAIL_GIRTH, by_class, temporary};
    use crate::spells;

    /// What such an item gets with these rolls: one for each slot, and those for the spellcraft, the mana and
    /// the Arcane Lore.
    fn rolled(class: u32, workmanship: u32, rolls: &[f64]) -> Option<Values> {
        let known = by_class(temporary());
        let records = super::super::details();
        let mut records = records.into_iter();
        let records = records.find(|it| it.item == class).unwrap().magic.unwrap();
        let magic = Magic::new(&records, &known[&class], &spells::temporary()).unwrap();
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

    /// How many of 100 crossbows and axes the server can make: the others would have a cantrip or a spell of a
    /// level that it lacks.
    #[test]
    fn about_half_of_the_magic_weapons_are_there() {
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
        assert_eq!([share("missile magic"), share("melee magic")], [60.0, 49.0]);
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
            let lore = difficulty(spellcraft, share, spellcraft + MORE_SKILL);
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
            let magic = Magic::new(&backwards, &known[&WAR_AXE], &spells).unwrap();
            let mut values = Values::default();
            magic.add(&mut values, || 0.0).unwrap();
            let expected: Vec<u16> = expected.iter().map(|id| *id as u16).collect();
            assert_eq!(values.own_spells, Some(expected));
            let text = format!("War Axe of {name}");
            assert_eq!(values.description.as_deref(), Some(&*text));
        }
    }

    /// Those that come with the server and that it has must do something for whoever holds the item.
    #[test]
    fn the_spells_of_magic_items_work() {
        let known = spells::temporary();
        let mut works = Vec::new();
        for (list, it) in super::spells() {
            let Some(spell) = known.iter().find(|spell| u32::from(spell.id) == it.spell) else {
                continue;
            };
            assert!(spell.change().works_from_items(), "{}", spell.name);
            assert!(spell.power > 0 && spell.mana > 0, "{}", spell.name);
            assert!(spell.name.contains(&it.name), "{}", spell.name);
            if list == "melee magic" {
                works.push(it.spell);
            }
        }
        assert_eq!(works, [35, 1612, 1613, 49, 1599, 1587]);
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
        let magic = Magic::new(&[record], &known[&WAR_AXE], &[spell]).unwrap();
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
        assert!(Magic::new(&good(), &class(LIGHT_CROSSBOW), &spells).is_some());
        assert_eq!(Magic::new(&good(), &class(CHAINMAIL_GIRTH), &spells), None);
        assert_eq!(Magic::new(&[], &class(LIGHT_CROSSBOW), &spells), None);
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
                Magic::new(&bad, &class(LIGHT_CROSSBOW), &spells),
                None,
                "{i}"
            );
        }
    }
}
