//! What armor and shields that players wear protect them from.
//!
//! Each piece has a level, and a factor for each kind of damage. Only those count that
//! cover the part of the body where a hit lands, and they add up. That's as in ACE at
//! commit 5929bee (`WorldObjects/Creature_BodyPart.cs`). What that leaves of the damage is
//! in `combat`.

use std::collections::BTreeMap;

use asheron_rs::enums::{CoverageMask, DamageLocation, DamageType, EquipMask};

use crate::items::{Definition, Item};

/// The kinds of damage that armor has factors for. In the captures, the one against
/// nether was always 1.
const KINDS: [DamageType; 7] = [
    DamageType::SLASHING,
    DamageType::PIERCING,
    DamageType::BLUDGEONING,
    DamageType::COLD,
    DamageType::FIRE,
    DamageType::ACID,
    DamageType::ELECTRIC,
];

/// How an item protects whoever wears it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Armor {
    pub(crate) level: u32,
    /// In the order of `KINDS`
    pub(crate) factors: [f32; KINDS.len()],
    covers: CoverageMask,
    pub(crate) is_shield: bool,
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
        })
    }

    /// What a character with these items wears, by the ID of the item.
    pub(crate) fn worn<'a>(items: impl Iterator<Item = &'a Item>) -> BTreeMap<u32, Self> {
        let worn = items.filter(|item| item.worn_in().is_some());
        worn.filter_map(|item| Some((item.id, Self::of(&item.stack.definition)?)))
            .collect()
    }

    /// Its level against this kind of damage. Its spells add `more` to it first, as in ACE.
    pub(crate) fn against(&self, kind: DamageType, more: u32) -> f32 {
        let index = KINDS.iter().position(|it| *it == kind);
        self.level.saturating_add(more) as f32 * index.map_or(1.0, |index| self.factors[index])
    }

    /// Whether it protects this part of the body. Shields aren't for one part.
    pub(crate) fn covers(&self, location: &DamageLocation) -> bool {
        !self.is_shield && self.covers.intersects(part(location))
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
