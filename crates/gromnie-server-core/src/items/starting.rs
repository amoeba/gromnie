//! What new characters have.

use asheron_rs::enums::{HeritageGroup, SkillId};

use super::definitions::MUD_GOLEM_ESSENCE;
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

/// A gem that casts a spell. A few had Asheron's Benediction instead.
pub(crate) const BLACKMOORS_FAVOR: u32 = 31000;

pub(crate) const HEALING_TISSUE: u32 = 43701;
pub(crate) const ACIDIC_INFUSION: u32 = 43634;

pub(crate) const ROUND_SHIELD: u32 = 93;
pub(crate) const TRAINING_DIRK: u32 = 12739;
pub(crate) const TRAINING_BATTLE_AXE: u32 = 12740;
pub(crate) const TRAINING_CESTUS: u32 = 12742;
pub(crate) const TRAINING_STICK: u32 = 12743;
pub(crate) const TRAINING_MACE: u32 = 12744;
pub(crate) const TRAINING_TRIDENT: u32 = 12745;
pub(crate) const TRAINING_KEN: u32 = 12747;
pub(crate) const TRAINING_TUNGI: u32 = 45533;
pub(crate) const TRAINING_HAND_AXE: u32 = 45534;
pub(crate) const TRAINING_KNIFE: u32 = 45537;
pub(crate) const TRAINING_DAGGER: u32 = 45538;
pub(crate) const TRAINING_DABUS: u32 = 45541;
pub(crate) const TRAINING_CLUB: u32 = 45542;
pub(crate) const TRAINING_BUDIAQ: u32 = 45545;
pub(crate) const TRAINING_SPEAR: u32 = 45546;
pub(crate) const TRAINING_BASTONE: u32 = 45549;
pub(crate) const TRAINING_STAFF: u32 = 45550;
pub(crate) const TRAINING_SHORT_SWORD: u32 = 45553;
pub(crate) const TRAINING_BROAD_SWORD: u32 = 45554;
pub(crate) const TRAINING_HANDWRAPS: u32 = 45557;
pub(crate) const TRAINING_KNUCKLES: u32 = 45558;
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
/// - Asheron's Benediction, which a few had instead of Blackmoor's Favor
/// - what Fletching and Alchemy came with
/// - the tools for the armor of Gearknights
/// - what Olthoi spit with: Salivatory Goo and Saliva Invigorators
///
/// TODO: What Lockpick came with, as lockpicks work by now.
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
        one(BLACKMOORS_FAVOR),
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
    if has(SkillId::Summoning) {
        items.push(one(MUD_GOLEM_ESSENCE));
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
///
/// The new characters in the captures only had the Dirk, Knife, Cestus, Handwraps, Ken, Broad
/// Sword, Mace, Battle Axe and Hand Axe. The others are from ACE's `starterGear.json`.
fn weapons(heritage: &HeritageGroup) -> Vec<(SkillId, u32)> {
    let [heavy, light, finesse] = match heritage {
        HeritageGroup::Aluvian => [TRAINING_DIRK, TRAINING_DAGGER, TRAINING_KNIFE],
        HeritageGroup::Gharundim => [TRAINING_STICK, TRAINING_STAFF, TRAINING_BASTONE],
        HeritageGroup::Sho | HeritageGroup::Shadowbound | HeritageGroup::Penumbraen => {
            [TRAINING_CESTUS, TRAINING_KNUCKLES, TRAINING_HANDWRAPS]
        }
        HeritageGroup::Viamontian | HeritageGroup::Empyrean => {
            [TRAINING_KEN, TRAINING_BROAD_SWORD, TRAINING_SHORT_SWORD]
        }
        HeritageGroup::Gearknight => [TRAINING_MACE, TRAINING_CLUB, TRAINING_DABUS],
        HeritageGroup::Tumerok => [TRAINING_TRIDENT, TRAINING_SPEAR, TRAINING_BUDIAQ],
        HeritageGroup::Lugian | HeritageGroup::Undead => {
            [TRAINING_BATTLE_AXE, TRAINING_HAND_AXE, TRAINING_TUNGI]
        }
        HeritageGroup::Invalid | HeritageGroup::Olthoi | HeritageGroup::OlthoiAcid => {
            return Vec::new();
        }
    };
    vec![
        (SkillId::HeavyWeapons, heavy),
        (SkillId::LightWeapons, light),
        (SkillId::FinesseWeapons, finesse),
    ]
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
        for heritage in 1..=13 {
            let heritage = HeritageGroup::try_from(heritage).unwrap();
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
