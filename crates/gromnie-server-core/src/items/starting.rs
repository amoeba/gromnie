//! What new characters have.

use asheron_rs::enums::{HeritageGroup, SkillId};

use super::{NewItem, PATHWARDEN_TOKEN};
use crate::salvage::UST;
use crate::skills::{Advancement, Skills};
use crate::{bows, components};

pub(crate) const VIAMONT_TOAST: u32 = 4745;

/// They're all called "Letter From Home". What they say is in `books`.
pub(crate) const LETTER_FROM_ALUVIA: u32 = 30988;
pub(crate) const LETTER_FROM_GHARUN: u32 = 30986;
pub(crate) const LETTER_FROM_THE_SHO: u32 = 30985;
pub(crate) const LETTER_FROM_VIAMONT: u32 = 30987;
/// For Umbraen and Penumbraen.
pub(crate) const LETTER_TO_A_SHADOW: u32 = 43019;
pub(crate) const LETTER_TO_A_GEARKNIGHT: u32 = 43018;

pub(crate) const HEALING_TISSUE: u32 = 43701;
pub(crate) const ACIDIC_INFUSION: u32 = 43634;

pub(crate) const ROUND_SHIELD: u32 = 93;
pub(crate) const TRAINING_BATTLE_AXE: u32 = 12740;
pub(crate) const TRAINING_MACE: u32 = 12744;
pub(crate) const TRAINING_HAND_AXE: u32 = 45534;
/// A weapon for two hands.
pub(crate) const TRAINING_SPADONE: u32 = 41512;

const SACK: u32 = 166;
const APPLE: u32 = 258;
const BREAD: u32 = 259;
const PYREAL: u32 = 273;
const HEALING_KIT: u32 = 628;
const WATER: u32 = 4746;
const FLOUR: u32 = 4761;

/// What a new character of this heritage has with these skills, besides its clothes.
///
/// In the captures of January 2017, there were 129 new characters of level 1 at their first
/// login. All but one had this, and what's missing here. That one had what characters used to
/// get. None of them was Umbraen (`Shadowbound`) or Tumerok, so what those have is from ACE's
/// `starterGear.json` at commit 5929bee. 17 more were Olthoi.
///
/// TODO: What the server doesn't support yet:
/// - the Calling Stone, which was only for someone in the Training Academy
/// - Blackmoor's Favor or Asheron's Benediction, which is a gem that casts a spell
/// - training weapons that thrust or punch, or that need Finesse Weapons
/// - the Training Club, which nobody had in the captures. ACE World has a skill for it that
///   the game no longer had.
/// - what Fletching, Alchemy, Lockpick, Summoning and Void Magic came with
/// - the tools for the armor of Gearknights
/// - what Olthoi spit with: Salivatory Goo and Saliva Invigorators
pub(crate) fn starting(heritage: u32, skills: &Skills) -> Vec<NewItem> {
    let heritage = u8::try_from(heritage).ok();
    let heritage = heritage.and_then(|it| HeritageGroup::try_from(it).ok());
    let heritage = heritage.unwrap_or(HeritageGroup::Invalid);
    let one = |class| NewItem::new(class, 1);
    if matches!(heritage, HeritageGroup::Olthoi | HeritageGroup::OlthoiAcid) {
        let mut items = vec![one(HEALING_TISSUE), NewItem::new(ACIDIC_INFUSION, 10)];
        items.extend(components::foci(skills).map(one));
        return items;
    }

    let mut items = vec![
        one(SACK),
        NewItem::new(PYREAL, 10_000),
        one(UST),
        one(PATHWARDEN_TOKEN),
    ];
    items.extend(from_home(&heritage).iter().copied().map(one));

    let has = |skill: SkillId| skills.get(skill as u32).is_some();
    if let Some(healing) = skills.get(SkillId::Healing as u32) {
        // They were two items. ACE only gives one.
        let kits = 1 + usize::from(healing.advancement == Advancement::Specialized);
        items.extend(std::iter::repeat_n(one(HEALING_KIT), kits));
    }
    items.extend(components::starting(skills));
    let hands = 1 + usize::from(has(SkillId::DualWield));
    for (skill, weapon) in weapons(&heritage) {
        if has(skill) {
            items.extend(std::iter::repeat_n(one(weapon), hands));
        }
    }
    items.extend(bows::starting(&heritage, skills));
    if has(SkillId::Shield) {
        items.push(one(ROUND_SHIELD));
    }
    if has(SkillId::TwoHandedCombat) {
        items.push(one(TRAINING_SPADONE));
    }
    if has(SkillId::Cooking) {
        items.extend([NewItem::new(FLOUR, 6), NewItem::new(WATER, 6)]);
    }
    items
}

/// The food and the letter of each heritage. ACE gives bread to everyone.
fn from_home(heritage: &HeritageGroup) -> &'static [u32] {
    match heritage {
        HeritageGroup::Aluvian => &[BREAD, LETTER_FROM_ALUVIA],
        HeritageGroup::Gharundim => &[BREAD, LETTER_FROM_GHARUN],
        HeritageGroup::Sho => &[APPLE, LETTER_FROM_THE_SHO],
        HeritageGroup::Viamontian => &[VIAMONT_TOAST, LETTER_FROM_VIAMONT],
        HeritageGroup::Shadowbound | HeritageGroup::Penumbraen => &[BREAD, LETTER_TO_A_SHADOW],
        // They were two items.
        HeritageGroup::Gearknight => &[BREAD, BREAD, LETTER_TO_A_GEARKNIGHT],
        HeritageGroup::Empyrean | HeritageGroup::Tumerok => &[BREAD],
        HeritageGroup::Lugian
        | HeritageGroup::Undead
        | HeritageGroup::Invalid
        | HeritageGroup::Olthoi
        | HeritageGroup::OlthoiAcid => &[],
    }
}

/// The weapons for one hand that each heritage has, by skill. Those for shooting are in
/// `bows`.
fn weapons(heritage: &HeritageGroup) -> Vec<(SkillId, u32)> {
    match heritage {
        HeritageGroup::Lugian | HeritageGroup::Undead => vec![
            (SkillId::HeavyWeapons, TRAINING_BATTLE_AXE),
            (SkillId::LightWeapons, TRAINING_HAND_AXE),
        ],
        HeritageGroup::Gearknight => vec![(SkillId::HeavyWeapons, TRAINING_MACE)],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::SkillAdvancementClass;

    use super::*;
    use crate::items::Stack;
    use crate::items::books;
    use crate::items::definitions::temporary;

    #[test]
    fn everything_exists_and_fits_into_a_stack() {
        for heritage in 0..=14 {
            for skill in 0..55 {
                let mut classes = vec![0; 55];
                classes[skill] = SkillAdvancementClass::Trained as u32;
                // Not every number is a skill that someone can choose.
                let Ok(skills) = Skills::choose(&classes, 1) else {
                    continue;
                };
                for item in starting(heritage, &skills) {
                    let definition = temporary().into_iter().find(|it| it.class == item.class);
                    let definition = definition.unwrap_or_else(|| panic!("no {item:?}"));
                    let stack = Stack::new(definition, item.amount.into());
                    assert!(stack.is_some(), "{item:?}");
                }
            }
        }
    }

    /// Nobody can fight while they hold one that isn't supported.
    #[test]
    fn everyone_can_fight_with_their_weapon() {
        for heritage in [HeritageGroup::Lugian, HeritageGroup::Gearknight] {
            for (skill, class) in weapons(&heritage) {
                let definition = temporary().into_iter().find(|it| it.class == class);
                let weapon = definition.unwrap().weapon().expect("nobody can use it");
                assert_eq!(weapon.skill, skill as u32);
            }
        }
    }

    #[test]
    fn every_letter_says_something() {
        for letter in [
            LETTER_FROM_ALUVIA,
            LETTER_FROM_GHARUN,
            LETTER_FROM_THE_SHO,
            LETTER_FROM_VIAMONT,
            LETTER_TO_A_SHADOW,
            LETTER_TO_A_GEARKNIGHT,
        ] {
            assert_eq!(books::temporary(letter).len(), 1, "{letter}");
        }
    }
}
