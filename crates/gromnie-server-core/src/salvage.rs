//! Salvaging: what's left of an item when someone takes it apart with an Ust.
//!
//! The rules are ACE's (`Player_Crafting.cs`), apart from the value, which was lower in
//! retail. All are checked against retail captures of January 2017.
//!
//! TODO: augmentations that give more units.

use asheron_rs::enums::{MaterialType, SkillId};

use crate::experience::CharacterStats;
use crate::items::Stack;
use crate::items::own::Values;
use crate::skills;

/// The tool for it.
pub(crate) const UST: u32 = 20646;

pub(crate) const STEEL_BAG: u32 = 20993;
pub(crate) const PINE_BAG: u32 = 20990;

/// The full bags that Pathwardens give.
pub(crate) const FULL_GRANITE_BAG: u32 = 33620;
pub(crate) const FULL_STEEL_BAG: u32 = 33621;

/// The full bag that only the operator gives.
pub(crate) const FULL_FIRE_OPAL_BAG: u32 = 29575;

/// The most that a bag is worth, as in ACE and GDLE.
const MAX_VALUE: u32 = 75_000;

/// If several are as good, the first one counts.
const TINKERING: [SkillId; 4] = [
    SkillId::ArmorTinkering,
    SkillId::WeaponTinkering,
    SkillId::ItemTinkering,
    SkillId::MagicItemTinkering,
];

/// The class of the bags for a material.
///
/// TODO: the other materials. Until then, nobody can salvage them.
fn bag_class(material: &MaterialType) -> Option<u32> {
    match material {
        MaterialType::Steel => Some(STEEL_BAG),
        MaterialType::Pine => Some(PINE_BAG),
        _ => None,
    }
}

/// What the full bags of Pathwardens have of their own: the same for all 109 captured ones.
/// `None` for any other class.
pub(crate) fn values_of_full_bag(class: u32) -> Option<Values> {
    let material = match class {
        FULL_GRANITE_BAG => MaterialType::Granite,
        FULL_STEEL_BAG => MaterialType::Steel,
        _ => return None,
    };
    Some(Values {
        material: Some(material as u32),
        workmanship: Some(50),
        items: Some(10),
        ..Values::default()
    })
}

/// How good someone is at it. All of these skills work without training: in the captures,
/// someone used one that they hadn't trained.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Skills {
    salvaging: u32,
    /// The best one.
    tinkering: (SkillId, u32),
}

impl Skills {
    pub(crate) fn of(stats: &CharacterStats) -> Self {
        let level = |id: &SkillId| {
            let skill = skills::info(id.clone() as u32);
            skill.map_or(0, |skill| stats.untrained_level(skill))
        };
        let mut best = (SkillId::ArmorTinkering, 0);
        for id in &TINKERING {
            let level = level(id);
            if level > best.1 {
                best = (id.clone(), level);
            }
        }
        Self {
            salvaging: level(&SkillId::Salvaging),
            tinkering: best,
        }
    }
}

/// What can become a part of a bag.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub(crate) material: MaterialType,
    /// The class of the bag.
    pub(crate) bag: u32,
    value: u32,
    workmanship: u32,
    /// If it's already a bag: its units, and how many items were salvaged for it.
    salvaged: Option<(u32, u32)>,
}

impl Part {
    /// `None` if it can't be salvaged.
    pub(crate) fn of(stack: &Stack) -> Option<Self> {
        let material = stack.own.as_ref()?.material()?;
        let units = stack.uses().map_or(0, |(left, _)| left.into());
        Some(Self {
            bag: bag_class(&material)?,
            material,
            value: stack.value(),
            workmanship: stack.workmanship()?,
            salvaged: stack.salvaged_items().map(|items| (units, items)),
        })
    }
}

/// What becomes of all parts together.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Salvage {
    pub(crate) skill: SkillId,
    pub(crate) units: u16,
    pub(crate) values: Values,
}

impl Salvage {
    /// The average of all items in it.
    pub(crate) fn workmanship(&self) -> f64 {
        average(&self.values).unwrap_or_default()
    }
}

/// The average workmanship of all items in a bag. `None` if it isn't a bag.
pub(crate) fn average(values: &Values) -> Option<f64> {
    let items = values.items?.max(1);
    Some(f64::from(values.workmanship?) / f64::from(items))
}

/// How many units someone with this much skill gets from one item.
fn units(level: u32, workmanship: u32) -> u32 {
    let units = 1 + u64::from(level) * u64::from(workmanship) / 194;
    units.try_into().unwrap_or(u32::MAX)
}

/// What items add to the value of a bag, if they're worth this much together. ACE and GDLE
/// divide by 387 instead, and get 2.5 times as much. This is what fits all 86 items that
/// someone with 281 salvaged in a row on Frostfell, one with 140 on Darktide, and all 131
/// requests with several items that were checked. Rounding each item doesn't fit those.
fn value(level: u32, together: u64) -> u32 {
    let value = 1 + u128::from(level) * u128::from(together) * 31 / 30_000;
    value.try_into().unwrap_or(u32::MAX)
}

/// Salvage these, of the same material, into one bag that can have up to `most` units. The
/// rest is lost, as in the captures, also if items are added to a bag: there was only ever
/// one bag, even after it was full, and the whole value counted. ACE fills another bag with
/// the rest from items. No capture shows items alone that gave more than 100 units: that they
/// also make only one bag is inferred.
///
/// TODO: ACE also chooses the skill for each item, not for all together.
pub(crate) fn salvage(parts: &[Part], skills: &Skills, most: u16) -> Salvage {
    let (bags, items): (Vec<&Part>, Vec<&Part>) =
        parts.iter().partition(|part| part.salvaged.is_some());
    let items = || items.iter();
    let (tinkering, level) = &skills.tinkering;
    let by_salvaging = sum(items().map(|it| units(skills.salvaging, it.workmanship)));
    let by_tinkering = sum(items().map(|it| units(*level, it.workmanship).min(it.workmanship)));
    let skill = match by_salvaging > by_tinkering || items().len() == 0 {
        true => SkillId::Salvaging,
        false => tinkering.clone(),
    };
    let in_bags = bags.iter().filter_map(|bag| bag.salvaged);
    let units = sum(in_bags.map(|(units, _)| units))
        .saturating_add(by_salvaging.max(by_tinkering))
        .min(most.into());
    let of_items = match items().len() {
        0 => 0,
        _ => value(
            skills.salvaging,
            items().map(|it| u64::from(it.value)).sum(),
        ),
    };
    let worth = bags.iter().map(|bag| bag.value).chain([of_items]);
    let all_items = parts.iter().map(|part| part.salvaged.map_or(1, |it| it.1));
    Salvage {
        skill,
        units: units.try_into().unwrap_or(most),
        values: Values {
            value: Some(sum(worth).min(MAX_VALUE)),
            material: parts.first().map(|part| part.material.clone() as u32),
            workmanship: Some(sum(parts.iter().map(|part| part.workmanship))),
            items: Some(sum(all_items)),
            ..Values::default()
        },
    }
}

fn sum(numbers: impl Iterator<Item = u32>) -> u32 {
    numbers.fold(0, u32::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(value: u32, workmanship: u32) -> Part {
        Part {
            material: MaterialType::Steel,
            bag: STEEL_BAG,
            value,
            workmanship,
            salvaged: None,
        }
    }

    fn bag(value: u32, workmanship: u32, units: u32, items: u32) -> Part {
        Part {
            salvaged: Some((units, items)),
            ..item(value, workmanship)
        }
    }

    fn skills(salvaging: u32, tinkering: u32) -> Skills {
        Skills {
            salvaging,
            tinkering: (SkillId::ItemTinkering, tinkering),
        }
    }

    fn units_and_value(parts: &[Part], skills: &Skills) -> (u16, u32) {
        let salvage = salvage(parts, skills, 100);
        (salvage.units, salvage.values.value.unwrap())
    }

    /// Items of someone on Frostfell whose skill was 281, and what their bags had.
    #[test]
    fn units_and_values_are_as_in_retail() {
        for (value, workmanship, units, worth) in [
            (10_986, 4, 6, 3190),
            (2490, 8, 12, 724),
            (7182, 6, 9, 2086),
            (11_931, 7, 11, 3465),
            (25_457, 8, 12, 7392),
            (33_487, 9, 14, 9724),
            (33_877, 6, 9, 9837),
            (4221, 3, 5, 1226),
        ] {
            let bag = units_and_value(&[item(value, workmanship)], &skills(281, 0));
            assert_eq!(bag, (units, worth), "{value}");
        }
    }

    /// What several items added at once, from the captures: the values are added up before
    /// they're rounded, the units after.
    #[test]
    fn several_items_are_worth_what_they_are_in_retail() {
        for (level, values, worth) in [
            (77, &[4394, 4130, 994][..], 758),
            (77, &[3206, 3163, 11_400, 3884], 1723),
            (89, &[2254, 3280], 509),
            (89, &[1568, 157, 1092, 90], 268),
            (140, &[4652, 9039, 8454], 3204),
        ] {
            let items: Vec<_> = values.iter().map(|value| item(*value, 5)).collect();
            assert_eq!(units_and_value(&items, &skills(level, 0)).1, worth);
        }
        let units = units_and_value(&[item(2254, 5), item(3280, 5)], &skills(89, 0)).0;
        assert_eq!(units, 2 * 3);
    }

    /// Someone added these to a bag of 99 units: one bag of 100 came out, and the whole value
    /// counted.
    #[test]
    fn a_full_bag_takes_the_value_of_more_items() {
        let parts = [bag(5033, 0, 99, 1), item(2254, 5), item(3280, 5)];
        let worth = units_and_value(&parts, &skills(89, 0));
        assert_eq!(worth, (100, 5033 + 509));
    }

    /// Bags from the captures, too
    #[test]
    fn bags_are_added_up() {
        let bags = [bag(3465, 7, 11, 1), bag(6000, 18, 27, 3)];
        let both = salvage(&bags, &skills(281, 400), 100);
        assert_eq!(both.skill, SkillId::Salvaging);
        assert_eq!((both.units, both.values.value), (38, Some(9465)));
        assert_eq!((both.workmanship(), both.values.items), (6.25, Some(4)));

        let full = units_and_value(
            &[bag(20_856, 8, 60, 1), bag(20_151, 7, 55, 1)],
            &skills(1, 0),
        );
        assert_eq!(full, (100, 41_007));
        let most = units_and_value(&[bag(50_000, 8, 60, 1), item(u32::MAX, 7)], &skills(9, 0));
        assert_eq!(most, (61, 75_000));
    }

    #[test]
    fn tinkering_gives_at_most_as_many_units_as_the_workmanship() {
        let by = |salvaging, tinkering| {
            let salvage = salvage(&[item(100, 5)], &skills(salvaging, tinkering), 100);
            (salvage.skill, salvage.units)
        };
        assert_eq!(by(10, 80), (SkillId::ItemTinkering, 3));
        assert_eq!(by(10, 1000), (SkillId::ItemTinkering, 5));
        assert_eq!(by(156, 1000), (SkillId::ItemTinkering, 5), "As good");
        assert_eq!(by(200, 1000), (SkillId::Salvaging, 6));
        // The value only depends on the other skill.
        let value = |tinkering| units_and_value(&[item(30_000, 5)], &skills(10, tinkering)).1;
        assert_eq!((value(0), value(1000)), (311, 311));
    }

    #[test]
    fn numbers_that_make_no_sense_do_no_harm() {
        let huge = [
            item(u32::MAX, u32::MAX),
            bag(u32::MAX, u32::MAX, u32::MAX, u32::MAX),
        ];
        let salvage = salvage(&huge, &skills(u32::MAX, u32::MAX), 100);
        assert_eq!((salvage.units, salvage.values.value), (100, Some(75_000)));
        let empty = Values {
            workmanship: Some(5),
            items: Some(0),
            ..Values::default()
        };
        assert_eq!(average(&empty), Some(5.0));
    }
}
