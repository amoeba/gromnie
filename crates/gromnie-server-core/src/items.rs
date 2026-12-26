//! What items there are, and what characters carry.
//!
//! A template describes a kind of item, such as an apple. The store has the
//! items themselves, one row each, so an item can only be in one place.
//!
//! Nothing that a client sends can create an item: `Store` has no way to do it.
//! Only the operator can, outside of the game.

pub mod store;

use asheron_rs::enums::{ItemType, ObjectDescriptionFlag, Usable};

/// The IDs that items can have, which is ACE's range for everything that isn't
/// a player or part of the landscape (`ObjectGuid.cs`, `DynamicMin` and
/// `DynamicMax`). An ID is never used again, not even after the item is gone.
pub const FIRST_ITEM_ID: u32 = 0x8000_0000;
pub const LAST_ITEM_ID: u32 = 0xFFFF_FFFE;

/// How many items fit in a character's main pack. The client is told this about
/// every player.
pub const MAX_PACK_ITEMS: u8 = 102;

/// A kind of item. All of this is from what retail servers sent about them in
/// January 2017.
#[derive(Debug, PartialEq)]
pub struct Template {
    /// Retail's number for it, the weenie class ID.
    pub class: u32,
    pub name: &'static str,
    /// If it isn't the name with an "s".
    pub(crate) plural: Option<&'static str>,
    pub(crate) kind: ItemType,
    pub(crate) behavior: ObjectDescriptionFlag,
    pub(crate) usable: Usable,
    /// Without the 0x06000000 that such IDs start with.
    pub(crate) icon: u32,
    pub(crate) setup_id: u32,
    /// Its sounds and effects, if it has any.
    pub(crate) sounds_and_effects: Option<(u32, u32)>,
    /// Of one.
    pub(crate) value: u32,
    /// Of one.
    pub(crate) burden: u32,
    /// How many can be one item.
    pub max_stack: u16,
}

/// What most small items have.
const COMMON_SOUNDS_AND_EFFECTS: Option<(u32, u32)> = Some((0x2000_0014, 0x3400_002B));

pub static TEMPLATES: [Template; 3] = [
    Template {
        class: 258,
        name: "Apple",
        plural: None,
        kind: ItemType::FOOD,
        behavior: ObjectDescriptionFlag::ATTACKABLE.union(ObjectDescriptionFlag::FOOD),
        usable: Usable::SOURCE_CONTAINED,
        icon: 0x1049,
        setup_id: 0x0200_00EB,
        sounds_and_effects: COMMON_SOUNDS_AND_EFFECTS,
        value: 7,
        burden: 50,
        max_stack: 100,
    },
    Template {
        class: 259,
        name: "Bread",
        plural: Some("Loaves of Bread"),
        kind: ItemType::FOOD,
        behavior: ObjectDescriptionFlag::ATTACKABLE.union(ObjectDescriptionFlag::FOOD),
        usable: Usable::SOURCE_CONTAINED,
        icon: 0x103F,
        setup_id: 0x0200_0176,
        sounds_and_effects: COMMON_SOUNDS_AND_EFFECTS,
        value: 5,
        burden: 35,
        max_stack: 100,
    },
    Template {
        class: 273,
        name: "Pyreal",
        plural: None,
        kind: ItemType::MONEY,
        behavior: ObjectDescriptionFlag::ATTACKABLE,
        usable: Usable::SOURCE_UNUSABLE,
        icon: 0x229F,
        setup_id: 0x0200_0B77,
        sounds_and_effects: None,
        value: 1,
        burden: 0,
        max_stack: 25_000,
    },
];

/// An item, or a stack of the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stack {
    pub(crate) template: &'static Template,
    pub(crate) amount: u16,
}

impl Stack {
    /// `None` if there's no such item, or if that many don't fit in a stack.
    pub fn new(class: u32, amount: u32) -> Option<Self> {
        let template = TEMPLATES.iter().find(|template| template.class == class)?;
        let amount = u16::try_from(amount).ok()?;
        (1..=template.max_stack)
            .contains(&amount)
            .then_some(Self { template, amount })
    }

    pub fn class(self) -> u32 {
        self.template.class
    }

    pub fn name(self) -> &'static str {
        self.template.name
    }

    pub fn amount(self) -> u16 {
        self.amount
    }

    pub(crate) fn value(self) -> u32 {
        self.template.value * u32::from(self.amount)
    }

    pub(crate) fn burden(self) -> u32 {
        self.template.burden * u32::from(self.amount)
    }
}

/// An item that a character has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub id: u32,
    pub stack: Stack,
}

/// An item as it's stored. The operator can write to the database, so it may be
/// one that doesn't exist.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemRecord {
    pub id: u32,
    pub class: u32,
    pub amount: u32,
}

impl ItemRecord {
    pub(crate) fn item(self) -> Option<Item> {
        let stack = Stack::new(self.class, self.amount)?;
        Some(Item { id: self.id, stack })
    }
}

/// What came of giving someone an item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GiveItem {
    /// The new item has this ID.
    Given(u32),
    NoCharacter,
    /// They have `MAX_PACK_ITEMS`.
    PackFull,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacks_have_at_least_one_and_at_most_as_many_as_fit() {
        for (class, amount, valid) in [
            (258, 0, false),
            (258, 1, true),
            (258, 100, true),
            (258, 101, false),
            (258, 0x1_0001, false),
            (273, 25_000, true),
            (273, 25_001, false),
            (1, 1, false),
        ] {
            assert_eq!(
                Stack::new(class, amount).is_some(),
                valid,
                "{class} {amount}"
            );
        }
    }

    /// The client gets the burden of a stack in 16 bits.
    #[test]
    fn templates_have_their_own_class_and_a_burden_that_fits() {
        for (index, template) in TEMPLATES.iter().enumerate() {
            let same =
                |other: &Template| other.class == template.class || other.name == template.name;
            assert!(!TEMPLATES[..index].iter().any(same), "{}", template.name);
            assert!(template.burden * u32::from(template.max_stack) <= u16::MAX.into());
        }
    }
}
