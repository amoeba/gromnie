//! Dyes: using a pot of dye on a piece of armor gives that another color, or botches it.
//!
//! What a success and a failure say and change is from retail captures of January 2017, in which 95
//! of 97 tries worked. Which armor takes dye, the skill's difficulty, and what else a failure does
//! in ACE is from the ACE-World database, v0.9.296 (recipe 3844).

use std::sync::Arc;

use asheron_rs::enums::{ItemType, SkillId};

use crate::items::definitions::{
    CHAINMAIL_BREASTPLATE, CHAINMAIL_GIRTH, CHAINMAIL_LEGGINGS, GIRTH_APPEARANCE, HENNACIN_DYE_POT,
    LAPYAN_DYE_POT, STEEL_TOED_BOOTS, STUDDED_LEATHER_GIRTH,
};
use crate::items::{Own, Stack};
use crate::looks::clothing::Clothing;
use crate::skills::{self, SkillInfo};

const DIFFICULTY: u32 = 230;

/// The palette template of armor whose dyeing failed, and how much weaker that gets.
const BOTCHED: u32 = 87;
const DAMAGE: u32 = 20;

/// What the player reads. Both are from the captures.
pub(crate) const WORKED: &str = "You apply the dye.";
pub(crate) const FAILED: &str = "You apply the dye, but in the process, you damage the target.";
/// The same: it was there once.
const NOT_DYEABLE: &str = "The target is not dyeable!";

/// All armor here that has the property `Dyeable` in ACE World. Clothes with it stay as they are,
/// as the maintainer only wants dyes for armor.
const DYEABLE: [u32; 5] = [
    STUDDED_LEATHER_GIRTH,
    CHAINMAIL_LEGGINGS,
    CHAINMAIL_BREASTPLATE,
    CHAINMAIL_GIRTH,
    STEEL_TOED_BOOTS,
];

/// Whether armor of this class takes dye.
fn is_dyeable(class: u32) -> bool {
    DYEABLE.contains(&class)
}

/// Whether players see that when they examine something of this class. The look that a kit took off
/// a girth says so too, as in the captures, but only armor can be dyed.
pub(crate) fn shows_dyeable(class: u32) -> bool {
    is_dyeable(class) || class == GIRTH_APPEARANCE
}

/// A pot of dye and a piece of armor that it can be used on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dyeing {
    pub(crate) skill: &'static SkillInfo,
    /// What it becomes if that works, and if it doesn't.
    dyed: Color,
    botched: Color,
}

/// A palette template, and the icon that goes with it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Color {
    template: u32,
    icon: u32,
}

/// Why an item can't be dyed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Undyeable {
    /// It's as with any two items that don't go together.
    NoRecipe,
    /// The player reads this.
    Because(&'static str),
    /// Nobody knows what it would look like, as the operator didn't import that.
    NoLooks,
    /// Only an operator can make several of one, and the others would be lost.
    Several,
}

/// `None` if the first isn't a pot of dye. `look` is the clothing file of the second.
pub(crate) fn find(
    pot: &Stack,
    item: &Stack,
    look: Option<&Clothing>,
) -> Option<Result<Dyeing, Undyeable>> {
    // Each pot has the color of its dye.
    let template = match pot.class() {
        LAPYAN_DYE_POT => 88,
        HENNACIN_DYE_POT => 85,
        _ => return None,
    };
    Some(plan(template, item, look))
}

fn plan(template: u32, item: &Stack, look: Option<&Clothing>) -> Result<Dyeing, Undyeable> {
    let can_be_worn = ItemType::ARMOR | ItemType::CLOTHING;
    if item.definition.kind & can_be_worn.bits() == 0 {
        return Err(Undyeable::NoRecipe);
    }
    if !is_dyeable(item.class()) {
        return Err(Undyeable::Because(NOT_DYEABLE));
    }
    if item.amount != 1 {
        return Err(Undyeable::Several);
    }
    let color = |template| {
        // Icons of items go without their type.
        let icon = look?.colors.get(&template)?.icon & 0xFF_FFFF;
        (icon != 0).then_some(Color { template, icon })
    };
    let colors = color(template).zip(color(BOTCHED));
    let (dyed, botched) = colors.ok_or(Undyeable::NoLooks)?;
    Ok(Dyeing {
        skill: skills::info(SkillId::Cooking as u32).ok_or(Undyeable::NoRecipe)?,
        dyed,
        botched,
    })
}

impl Dyeing {
    /// How likely it is to work for someone who's this good at the skill, from 0 to 1.
    pub(crate) fn chance(&self, level: u32) -> f64 {
        skills::chance(level, DIFFICULTY)
    }

    pub(crate) fn difficulty(&self) -> u32 {
        DIFFICULTY
    }

    /// The item after someone used the dye on it. It keeps its shade, which still picks the color
    /// of the trim. `None` if that's impossible.
    pub(crate) fn apply(&self, item: &Stack, works: bool) -> Option<Stack> {
        let own = item.own.as_ref();
        let mut values = own.map(|own| own.values().clone()).unwrap_or_default();
        let color = if works { self.dyed } else { self.botched };
        values.palette = Some(color.template);
        values.icon = Some(color.icon);
        if !works {
            // That it never gets below 0 is only this server's caution.
            let armor = item.definition.armor.unwrap_or(0);
            values.armor = Some(armor.saturating_sub(DAMAGE));
        }
        let own = Some(Own::new(values)?);
        Stack::with_own(&Arc::clone(&item.definition), 1, item.uses, own)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{by_class, temporary};
    use crate::looks;

    /// The clothing file of the girth, only with its icons
    fn look(colors: &[(u32, u32)]) -> Clothing {
        let color = |icon| looks::clothing::Color {
            icon,
            dyes: Vec::new(),
        };
        Clothing {
            colors: colors
                .iter()
                .map(|(it, icon)| (*it, color(*icon)))
                .collect(),
            ..Clothing::default()
        }
    }

    fn stack(class: u32, own: &str) -> Stack {
        let definition = &by_class(temporary())[&class];
        let own = (!own.is_empty()).then(|| Own::parse(&own.into()).unwrap());
        Stack::with_own(definition, 1, None, own).unwrap()
    }

    fn dyeing() -> Dyeing {
        let look = look(&[(87, 0x0600_1787), (88, 0x0600_1786)]);
        let pot = stack(LAPYAN_DYE_POT, "");
        let found = find(&pot, &stack(CHAINMAIL_GIRTH, ""), Some(&look));
        found.unwrap().unwrap()
    }

    /// These are what ACE's formula gives for this difficulty.
    #[test]
    fn the_better_the_cook_the_better_the_chance() {
        let dyeing = dyeing();
        for (level, percent) in [(100, 2.0), (200, 29.0), (230, 50.0), (300, 89.0)] {
            let chance = dyeing.chance(level) * 100.0;
            assert_eq!(chance.round(), percent, "{level}");
        }
    }

    #[test]
    fn botched_armor_never_gets_worse_than_none() {
        for (armor, left) in [(130, 110), (20, 0), (7, 0)] {
            let own = format!("armor={armor};shade=0.25");
            let botched = dyeing().apply(&stack(CHAINMAIL_GIRTH, &own), false);
            let values = botched.unwrap().own.unwrap().values().clone();
            assert_eq!(values.armor, Some(left));
            assert_eq!((values.palette, values.icon), (Some(87), Some(0x1787)));
            assert_eq!(values.shade, Some(0.25));
        }
    }

    #[test]
    fn a_dye_needs_an_icon_for_both_ways_it_can_go() {
        let [pot, girth] = [LAPYAN_DYE_POT, CHAINMAIL_GIRTH].map(|class| stack(class, ""));
        for colors in [
            &[][..],
            &[(88, 0x0600_1786)],
            &[(87, 0x0600_1787)],
            &[(87, 0x0600_1787), (88, 0)],
        ] {
            let found = find(&pot, &girth, Some(&look(colors)));
            assert_eq!(found, Some(Err(Undyeable::NoLooks)), "{colors:?}");
        }
        assert_eq!(find(&pot, &girth, None), Some(Err(Undyeable::NoLooks)));
        assert_eq!(find(&girth, &girth, None), None);
    }

    #[test]
    fn everything_dyeable_is_armor() {
        for class in DYEABLE {
            let definition = &stack(class, "").definition;
            assert_eq!(definition.kind, ItemType::ARMOR.bits(), "{class}");
            assert!(definition.armor.is_some() && definition.clothing_id.is_some());
        }
    }
}
