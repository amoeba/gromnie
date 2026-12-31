//! Tinkering: using a full bag of salvage on an item makes that better, or destroys it.
//!
//! The chance is ACE's (`GetTinkerChance` in `RecipeManager.cs`), which has it from a
//! calculator that players made, but without its factor for each material. In the retail
//! captures, clients were told the difficulty of each success, and that's 10 for all
//! materials: 127 of 127 fit within 1 point, where ACE has 12 for steel and 11 for pine.
//! What the materials do and what they need is from ACE and the ACE-World database,
//! v0.9.296. What granite does fits all weapons that someone examined before and after.
//!
//! Fire opal is the one imbue so far: a tinker that an item can only have once, and that works a
//! third as often as others. The captures have 15 imbues, whose difficulty also fits the 10, and
//! dialogs that never said more than 33 percent without an augmentation.
//!
//! TODO: the other materials and imbues, and the augmentation that makes imbues 5% more likely.

use std::sync::Arc;

use asheron_rs::enums::{EquipMask, ImbuedEffectType, ItemType, MaterialType, SkillId};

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
    /// Granite. The most damage stays the same, and the least gets higher.
    LowerVariance,
    /// Fire opal
    CripplingBlow,
}

/// A full bag of salvage and an item that it can be used on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tinkering {
    pub(crate) skill: &'static SkillInfo,
    effect: Effect,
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
    /// The player reads this. `TOO_MANY` was in the captures, and the others are from ACE World.
    Because(&'static str),
    /// Only an operator can make several of one, and the others would be lost.
    Several,
}

pub(crate) const TOO_MANY: &str = "The target item has been tinkered too many times already!";
pub(crate) const NO_WORKMANSHIP: &str = "The target item cannot be tinkered!";
pub(crate) const IMBUED: &str = "The target item has been imbued already!";
pub(crate) const NOT_FULL: &str = "The material is not complete!";

/// `None` if the first isn't a bag of salvage.
pub(crate) fn find(bag: &Stack, item: &Stack) -> Option<Result<Tinkering, Unfit>> {
    bag.salvaged_items()?;
    Some(plan(bag, item).unwrap_or(Err(Unfit::NoRecipe)))
}

fn plan(bag: &Stack, item: &Stack) -> Option<Result<Tinkering, Unfit>> {
    let (skill, effect) = match bag.own.as_ref()?.material()? {
        MaterialType::Steel if takes_steel(item) => (SkillId::ArmorTinkering, Effect::Armor),
        MaterialType::Pine if item.definition.value > 0 => {
            (SkillId::ItemTinkering, Effect::LowerValue)
        }
        MaterialType::Granite if takes_granite(item) => {
            (SkillId::WeaponTinkering, Effect::LowerVariance)
        }
        MaterialType::FireOpal if takes_fire_opal(item) => {
            (SkillId::MagicItemTinkering, Effect::CripplingBlow)
        }
        _ => return None,
    };
    let is_imbue = effect == Effect::CripplingBlow;
    let Some(workmanship) = item.workmanship().filter(|it| *it > 0) else {
        return is_imbue.then_some(Err(Unfit::Because(NO_WORKMANSHIP)));
    };
    if item.salvaged_items().is_some() {
        return None;
    }
    let values = item.own.as_ref()?.values();
    let tinkers = values.tinkers.unwrap_or(0);
    if tinkers >= MAX_TINKERS {
        return Some(Err(Unfit::Because(TOO_MANY)));
    }
    if is_imbue && values.imbue.is_some() {
        return Some(Err(Unfit::Because(IMBUED)));
    }
    if bag.uses().is_none_or(|(left, max)| left < max) {
        return Some(Err(Unfit::Because(NOT_FULL)));
    }
    if [bag, item].iter().any(|it| it.amount != 1) {
        return Some(Err(Unfit::Several));
    }
    Some(Ok(Tinkering {
        skill: skills::info(skill as u32)?,
        effect,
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

/// Only melee weapons, as in ACE, although clients let players use it on bows too. In the
/// captures, nobody tried that.
fn takes_granite(item: &Stack) -> bool {
    let definition = &item.definition;
    definition.kind == ItemType::MELEE_WEAPON.bits() && definition.damage_variance.is_some()
}

/// Unlike granite, it's for weapons that shoot and for wands too. In the captures, clients let
/// players use it on all three.
fn takes_fire_opal(item: &Stack) -> bool {
    let kinds = ItemType::MELEE_WEAPON | ItemType::MISSILE_WEAPON | ItemType::CASTER;
    item.definition.kind & kinds.bits() != 0
}

impl Tinkering {
    /// How likely it is to work for someone who's this good at the skill, from 0 to 1. An imbue
    /// is as hard, but works a third as often: ACE and GDLE divide it like that.
    pub(crate) fn chance(&self, level: u32) -> f64 {
        let chance = skills::chance(level, self.difficulty());
        if self.imbues() { chance / 3.0 } else { chance }
    }

    pub(crate) fn imbues(&self) -> bool {
        self.effect == Effect::CripplingBlow
    }

    pub(crate) fn difficulty(&self) -> u32 {
        let help = match self.bag >= f64::from(self.item) {
            true => 2.0,
            false => 1.0,
        };
        let first = 5.0 + 2.0 * f64::from(self.item) - self.bag * help / 5.0;
        let attempt = ATTEMPTS.get(self.tinkers as usize).unwrap_or(&45);
        // Times 10, and by tenths. Negative ones become 0.
        (first * f64::from(*attempt)).floor() as u32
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
            Effect::LowerVariance => {
                let variance = f64::from(item.definition.damage_variance?) * 0.8;
                values.tinkered_variance = Some(variance as f32);
            }
            Effect::CripplingBlow => values.imbue = Some(ImbuedEffectType::CripplingBlow as u32),
        }
        values.tinkers = Some(self.tinkers + 1);
        // Retail had two names for it, and left the other one as it was.
        let by = match self.imbues() {
            true => &mut values.imbuer,
            false => &mut values.tinkerer,
        };
        *by = Some(tinkerer.into());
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
    let [bag, item] = [bag, item].map(Stack::full_name);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{SPINE_GLAIVE, by_class, temporary};
    use crate::salvage::FULL_FIRE_OPAL_BAG;

    fn tinkering(bag: f64, item: u32, tinkers: u32) -> Tinkering {
        Tinkering {
            skill: skills::info(SkillId::ArmorTinkering as u32).unwrap(),
            effect: Effect::Armor,
            bag,
            item,
            tinkers,
        }
    }

    /// Difficulties of captured successes. The client is told them with the experience for
    /// the skill.
    #[test]
    fn it_is_as_hard_as_in_the_captures() {
        for (bag, item, tinkers, difficulty) in [
            (5.0, 7, 0, 180),
            (5.0, 9, 1, 242),
            (5.0, 8, 2, 260),
            (7.36, 7, 3, 256),
            (7.3, 7, 4, 321),
            (7.6, 7, 5, 399),
            (5.0, 8, 6, 600),
            (5.0, 9, 7, 770),
            (9.0, 6, 8, 536), // With brass
            (5.0, 7, 9, 810),
            // With granite
            (5.0, 9, 0, 220),
            (5.0, 9, 1, 242),
            (5.0, 9, 2, 286),
            (5.0, 9, 3, 352),
            (5.0, 9, 4, 440),
            (5.0, 9, 5, 550),
            (5.0, 6, 7, 560),
            (5.0, 6, 8, 640),
            (5.0, 7, 8, 720),
            (5.0, 8, 8, 800),
            (7.5, 9, 8, 860),
        ] {
            let tinkering = tinkering(bag, item, tinkers);
            assert_eq!(tinkering.difficulty(), difficulty, "{tinkering:?}");
            assert_eq!(tinkering.chance(difficulty), 0.5);
        }
    }

    /// Those of captured imbues with other gems, on items without any tinkers.
    #[test]
    fn an_imbue_is_as_hard_as_other_tinkers_but_works_a_third_as_often() {
        for (bag, item, difficulty) in [(7.36, 4, 100), (6.53, 9, 216), (6.73, 6, 143)] {
            let imbue = Tinkering {
                effect: Effect::CripplingBlow,
                ..tinkering(bag, item, 0)
            };
            assert_eq!(imbue.difficulty(), difficulty, "{imbue:?}");
            assert_eq!(imbue.chance(difficulty), 0.5 / 3.0);
            for level in [0, difficulty, 1000, u32::MAX] {
                assert!(imbue.chance(level) <= 1.0 / 3.0);
            }
        }
    }

    /// The order is ACE World's.
    #[test]
    fn why_an_item_cannot_be_imbued() {
        let known = by_class(temporary());
        let stack = |class: u32, uses, own: &str| {
            let own = Own::parse(&own.into());
            Stack::with_own(&known[&class], 1, uses, own).unwrap()
        };
        let bag = |uses| {
            let own = "material=22;workmanship=100;items=10";
            stack(FULL_FIRE_OPAL_BAG, Some(uses), own)
        };
        let refusal = |uses, own| match find(&bag(uses), &stack(SPINE_GLAIVE, None, own)) {
            Some(Err(Unfit::Because(text))) => Some(text),
            Some(Ok(_)) => None,
            other => panic!("{other:?}"),
        };
        for (uses, own, expected) in [
            (99, "", Some(NO_WORKMANSHIP)),
            (99, "tinkers=10;imbue=2", Some(NO_WORKMANSHIP)),
            (99, "workmanship=5;tinkers=10;imbue=2", Some(TOO_MANY)),
            (99, "workmanship=5;tinkers=9;imbue=2", Some(IMBUED)),
            (99, "workmanship=5;tinkers=9", Some(NOT_FULL)),
            (100, "workmanship=5;tinkers=9", None),
        ] {
            assert_eq!(refusal(uses, own), expected, "{uses} {own}");
        }
    }
}
