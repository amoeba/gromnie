//! Tinkering: using a full bag of salvage on an item makes that better, or destroys it.
//!
//! The chance is ACE's (`GetTinkerChance` in `RecipeManager.cs`), which has it from a
//! calculator that players made. No official formula is known. It explains the chances of
//! one item's 7th to 10th tinkering in the retail captures to within about 2 points. What
//! the materials do and what they need is from ACE and the ACE-World database, v0.9.296.
//!
//! TODO: the other materials, and imbues.

use std::sync::Arc;

use asheron_rs::enums::{EquipMask, ItemType, MaterialType, SkillId};

use crate::items::{Own, Stack};
use crate::skills::{self, SkillInfo};

/// How often an item can be tinkered.
const MAX_TINKERS: u32 = 10;

/// How much harder each of these is than the first, in tenths.
const ATTEMPTS: [u32; MAX_TINKERS as usize] = [10, 11, 13, 16, 20, 25, 30, 35, 40, 45];

/// What a material does to an item.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    /// Steel
    Armor,
    /// Pine
    LowerValue,
}

/// A full bag of salvage and an item that it can be used on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tinkering {
    pub(crate) skill: &'static SkillInfo,
    effect: Effect,
    /// How hard the material is to use.
    hardness: u32,
    /// The average of the bag, and that of the item.
    bag: f64,
    item: u32,
    /// How often the item was tinkered before.
    tinkers: u32,
}

/// Why an item can't be tinkered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Unfit {
    /// It's as with any two items that don't go together.
    NoRecipe,
    /// The player reads this. The first was in the captures.
    Because(&'static str),
}

pub(crate) const TOO_MANY: &str = "The target item has been tinkered too many times already!";
pub(crate) const NOT_FULL: &str = "The material is not complete!";

/// `None` if the first isn't a bag of salvage.
pub(crate) fn find(bag: &Stack, item: &Stack) -> Option<Result<Tinkering, Unfit>> {
    bag.salvaged_items()?;
    Some(plan(bag, item).unwrap_or(Err(Unfit::NoRecipe)))
}

fn plan(bag: &Stack, item: &Stack) -> Option<Result<Tinkering, Unfit>> {
    let (skill, hardness, effect) = match bag.own.as_ref()?.material()? {
        MaterialType::Steel if takes_steel(item) => (SkillId::ArmorTinkering, 12, Effect::Armor),
        MaterialType::Pine if item.definition.value > 0 => {
            (SkillId::ItemTinkering, 11, Effect::LowerValue)
        }
        _ => return None,
    };
    let workmanship = item.workmanship().filter(|it| *it > 0)?;
    if item.salvaged_items().is_some() {
        return None;
    }
    let tinkers = item.own.as_ref()?.values().tinkers.unwrap_or(0);
    if tinkers >= MAX_TINKERS {
        return Some(Err(Unfit::Because(TOO_MANY)));
    }
    if bag.uses().is_none_or(|(left, max)| left < max) {
        return Some(Err(Unfit::Because(NOT_FULL)));
    }
    Some(Ok(Tinkering {
        skill: skills::info(skill as u32)?,
        effect,
        hardness,
        bag: bag.average_workmanship()?.into(),
        item: workmanship,
        tinkers,
    }))
}

/// Armor, and clothes with armor that only cover the head, the hands or the feet.
///
/// TODO: Not Covenant Armor, when there is any.
fn takes_steel(item: &Stack) -> bool {
    let definition = &item.definition;
    let ends = [EquipMask::HEAD, EquipMask::HANDS, EquipMask::FEET];
    let is_end = |slots: u32| ends.iter().any(|end| end.bits() == slots);
    let is_right_kind = definition.kind == ItemType::ARMOR.bits()
        || definition.kind == ItemType::CLOTHING.bits() && definition.slots.is_some_and(is_end);
    definition.armor.is_some_and(|armor| armor > 0) && is_right_kind
}

impl Tinkering {
    /// How likely it is to work for someone who's this good at the skill, from 0 to 1.
    pub(crate) fn chance(&self, level: u32) -> f64 {
        skills::chance(level, self.difficulty())
    }

    fn difficulty(&self) -> u32 {
        let help = match self.bag >= f64::from(self.item) {
            true => 2.0,
            false => 1.0,
        };
        let first = 5.0 + 2.0 * f64::from(self.item) - self.bag * help / 5.0;
        let attempt = ATTEMPTS.get(self.tinkers as usize).unwrap_or(&45);
        // Negative ones become 0.
        (f64::from(self.hardness) * first * f64::from(*attempt) / 10.0).floor() as u32
    }

    /// The item after this player tinkered it. `None` if that's impossible.
    pub(crate) fn improve(&self, item: &Stack, tinkerer: &str) -> Option<Stack> {
        let mut values = item.own.as_ref()?.values().clone();
        match self.effect {
            Effect::Armor => values.armor = Some(item.definition.armor?.saturating_add(20)),
            // A quarter less, rounded down as in ACE
            Effect::LowerValue => {
                let value = u64::from(item.definition.value) * 3 / 4;
                values.value = Some(value.try_into().ok()?);
            }
        }
        values.tinkers = Some(self.tinkers + 1);
        values.tinkerer = Some(tinkerer.into());
        let own = Some(Own::new(values)?);
        Stack::with_own(&Arc::clone(&item.definition), 1, item.uses, own)
    }
}

/// What everyone near reads. `scribe` is who inscribed the item.
pub(crate) fn describe(
    player: &str,
    [bag, item]: [&Stack; 2],
    scribe: Option<&str>,
    works: bool,
) -> String {
    let workmanship = bag.average_workmanship().unwrap_or_default();
    let [bag, item] = [bag, item].map(full_name);
    let does = match works {
        true => "successfully applies",
        false => "fails to apply",
    };
    let scribe = scribe.map(|name| format!(" inscribed by {name}"));
    let scribe = scribe.unwrap_or_default();
    let end = match works {
        true => "",
        false => " The target is destroyed.",
    };
    format!("{player} {does} the {bag} (workmanship {workmanship:.2}) to the {item}{scribe}.{end}")
}

/// With the material, as the client writes it: "Reed Shark Hide Coat".
fn full_name(stack: &Stack) -> String {
    let name = &stack.definition.name;
    let Some(material) = stack.own.as_ref().and_then(Own::material) else {
        return name.clone();
    };
    let mut full = String::new();
    for letter in format!("{material:?}").chars() {
        if letter.is_uppercase() && !full.is_empty() {
            full.push(' ');
        }
        full.push(letter);
    }
    format!("{full} {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tinkering(bag: f64, item: u32, tinkers: u32) -> Tinkering {
        Tinkering {
            skill: skills::info(SkillId::ArmorTinkering as u32).unwrap(),
            effect: Effect::Armor,
            hardness: 12,
            bag,
            item,
            tinkers,
        }
    }

    /// Worked out by hand from ACE's formula
    #[test]
    fn it_gets_harder_with_each_attempt() {
        // 60 + 24 * 7 - 12 * 7.5 * 2 / 5 = 192
        assert_eq!(tinkering(7.5, 7, 0).difficulty(), 192);
        assert_eq!(tinkering(7.5, 7, 1).difficulty(), 211);
        assert_eq!(tinkering(7.5, 7, 9).difficulty(), 864);
        // A worse bag helps half as much: 228 - 12 * 5 / 5
        assert_eq!(tinkering(5.0, 7, 0).difficulty(), 216);
        assert_eq!(tinkering(7.5, 7, 0).chance(192), 0.5);
    }
}
