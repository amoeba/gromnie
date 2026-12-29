//! What armor and shields that players wear protect them from.
//!
//! Each piece has a level, and a factor for each kind of damage. Only those count that
//! cover the part of the body where a hit lands, and they add up. That's as in ACE at
//! commit 5929bee (`WorldObjects/Creature_BodyPart.cs`). What that leaves of the damage is
//! in `combat`.

use std::collections::BTreeMap;

use asheron_rs::enums::{ArmorType, CoverageMask, DamageLocation, DamageType, EquipMask, Sound};

use crate::enchantments::Enchantments;
use crate::items::{Definition, Item};

/// The kinds of damage that armor has factors for. In the captures, the one against
/// nether was always 1.
pub(crate) const KINDS: [DamageType; 7] = [
    DamageType::SLASHING,
    DamageType::PIERCING,
    DamageType::BLUDGEONING,
    DamageType::COLD,
    DamageType::FIRE,
    DamageType::ACID,
    DamageType::ELECTRIC,
];

/// ACE's limit for what armor is multiplied by in a fight. Players can see more: 4 in the
/// captures.
const MOST_FACTOR: f32 = 2.0;

/// How an item protects whoever wears it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Armor {
    pub(crate) level: u32,
    /// In the order of `KINDS`
    pub(crate) factors: [f32; KINDS.len()],
    covers: CoverageMask,
    pub(crate) is_shield: bool,
    made_of: ArmorType,
}

impl Armor {
    /// `None` if it doesn't protect anyone.
    pub(crate) fn of(definition: &Definition) -> Option<Self> {
        let factors = [
            definition.armor_slashing,
            definition.armor_piercing,
            definition.armor_bludgeoning,
            definition.armor_cold,
            definition.armor_fire,
            definition.armor_acid,
            definition.armor_lightning,
        ];
        Some(Self {
            level: definition.armor?,
            factors: factors.map(|factor| factor.unwrap_or(1.0)),
            covers: CoverageMask::from_bits_retain(definition.coverage.unwrap_or(0)),
            is_shield: definition.slots == Some(EquipMask::SHIELD.bits()),
            made_of: definition
                .armor_type
                .and_then(|number| ArmorType::try_from(number).ok())
                .unwrap_or(ArmorType::None),
        })
    }

    /// What a character with these items wears, by the ID of the item.
    pub(crate) fn worn<'a>(items: impl Iterator<Item = &'a Item>) -> BTreeMap<u32, Self> {
        let worn = items.filter(|item| item.worn_in().is_some());
        worn.filter_map(|item| Some((item.id, Self::of(&item.stack.definition)?)))
            .collect()
    }

    /// Its level against this kind of damage, with the `spells` that work on it. As in ACE
    /// (`GetArmorMod` in `Creature_BodyPart.cs`), they add to both numbers first, and the factor
    /// can't be more than 2 or less than -2 then.
    pub(crate) fn against(&self, kind: DamageType, spells: &Enchantments) -> f32 {
        let index = KINDS.iter().position(|it| *it == kind);
        let factor = index.map_or(1.0, |index| self.factors[index]) + spells.item_factor(kind);
        let level = i64::from(self.level) + spells.item_armor();
        level as f32 * factor.clamp(-MOST_FACTOR, MOST_FACTOR)
    }

    /// Whether it protects this part of the body. Shields aren't for one part.
    pub(crate) fn covers(&self, location: &DamageLocation) -> bool {
        !self.is_shield && self.covers.intersects(part(location))
    }
}

/// What a hit there sounds like, with these on.
///
/// In retail captures of January 2017, that fits ACE World's types of what people wore: see
/// #516. ACE itself always plays the first one.
pub(crate) fn hit_sound<'a>(
    worn: impl Iterator<Item = &'a Armor>,
    location: &DamageLocation,
) -> Sound {
    // Nothing that exists here can be worn over other armor: a test makes sure of that.
    // TODO: which one counts then.
    // What has no armor level, such as a Doublet, can be worn under armor, but doesn't count.
    let mut there = worn.filter(|armor| armor.level > 0 && armor.covers(location));
    match there.next().map(|armor| &armor.made_of) {
        Some(ArmorType::Leather | ArmorType::StuddedLeather) => Sound::HitLeather1,
        Some(ArmorType::Scalemail | ArmorType::Chainmail) => Sound::HitChain1,
        Some(ArmorType::Metal) => Sound::HitPlate1,
        Some(ArmorType::None | ArmorType::Cloth) | None => Sound::HitFlesh1,
    }
}

/// What covers this part of the body (`Entity/BodyPart.cs`, `GetCoverageMask`).
fn part(location: &DamageLocation) -> CoverageMask {
    match location {
        DamageLocation::Head => CoverageMask::HEAD,
        DamageLocation::Chest => CoverageMask::CHEST | CoverageMask::CHEST_UNDERWEAR,
        DamageLocation::Abdomen => CoverageMask::ABDOMEN | CoverageMask::ABDOMEN_UNDERWEAR,
        DamageLocation::UpperArm => CoverageMask::UPPER_ARMS | CoverageMask::UPPER_ARMS_UNDERWEAR,
        DamageLocation::LowerArm => CoverageMask::LOWER_ARMS | CoverageMask::LOWER_ARMS_UNDERWEAR,
        DamageLocation::Hand => CoverageMask::HANDS,
        DamageLocation::UpperLeg => CoverageMask::UPPER_LEGS | CoverageMask::UPPER_LEGS_UNDERWEAR,
        DamageLocation::LowerLeg => CoverageMask::LOWER_LEGS | CoverageMask::LOWER_LEGS_UNDERWEAR,
        DamageLocation::Foot => CoverageMask::FEET,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::temporary;

    /// If this fails for a new item, find out what retail did about layers: which armor a hit
    /// sounds like, and which one is seen. ACE adds up what they protect from.
    #[test]
    fn no_armor_can_be_worn_over_other_armor() {
        let items = temporary();
        let armor = items.iter().filter_map(|it| Some((it, Armor::of(it)?)));
        let is_real = |armor: &Armor| !armor.is_shield && armor.level > 0;
        let armor: Vec<_> = armor.filter(|(_, armor)| is_real(armor)).collect();
        assert!(armor.len() > 5);
        let locations = || {
            [
                DamageLocation::Head,
                DamageLocation::Chest,
                DamageLocation::Abdomen,
                DamageLocation::UpperArm,
                DamageLocation::LowerArm,
                DamageLocation::Hand,
                DamageLocation::UpperLeg,
                DamageLocation::LowerLeg,
                DamageLocation::Foot,
            ]
        };
        for (one, first) in &armor {
            for (other, second) in &armor {
                let fits = !first.covers.intersects(second.covers);
                let is_double = |it: &DamageLocation| first.covers(it) && second.covers(it);
                let is_layered = fits && locations().iter().any(is_double);
                assert!(!is_layered, "{} and {}", one.name, other.name);
            }
        }
    }

    #[test]
    fn hits_sound_like_what_the_armor_is_made_of() {
        let armor = |made_of: u32| Armor {
            level: 100,
            factors: [1.0; KINDS.len()],
            covers: CoverageMask::HEAD,
            is_shield: false,
            made_of: ArmorType::try_from(made_of).unwrap(),
        };
        let sound = |armor: &Armor, location| hit_sound([armor].into_iter(), &location) as u32;
        // The numbers are those of the captures, and the types are ACE World's.
        for (made_of, expected) in [
            (0, 0x30),
            (1, 0x30),
            (2, 0x31),
            (4, 0x31),
            (8, 0x32),
            (16, 0x32),
            (32, 0x33),
        ] {
            let armor = armor(made_of);
            assert_eq!(sound(&armor, DamageLocation::Head), expected, "{made_of}");
            assert_eq!(sound(&armor, DamageLocation::Chest), 0x30, "it's not there");
        }
        let shield = Armor {
            is_shield: true,
            ..armor(32)
        };
        assert_eq!(sound(&shield, DamageLocation::Head), 0x30);
        // A doublet without an armor level, under a helm
        let doublet = Armor {
            level: 0,
            ..armor(1)
        };
        let helm = armor(32);
        let both = [&doublet, &helm].into_iter();
        assert_eq!(hit_sound(both, &DamageLocation::Head) as u32, 0x33);
    }
}
