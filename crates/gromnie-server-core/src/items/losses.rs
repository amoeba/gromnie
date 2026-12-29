//! What a character loses when it dies, and leaves in its corpse.
//!
//! The rules are those that Turbine's support once published, which ACE quotes
//! (`Player_Death.cs`, `CalculateDeathItems`), with the lower number of items since the
//! Throne of Destiny expansion.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use asheron_rs::enums::ItemType;

use super::deals::PYREAL;
use super::{Item, WORN};

/// Someone of this level or below loses nothing.
const KEEPS_ALL: u32 = 5;
/// The same for everything but coins.
const KEEPS_ITEMS: u32 = 10;
/// Up to this level, it's one item, if they have one to lose. It was in all 37 deaths to
/// monsters from level 11 to 20 in the captures from the eight servers where not everyone
/// is a Player Killer. Turbine's text says "possibly one", which is read here as "if they
/// have any". ACE rolls 0 or 1.
const LOSES_ONE: u32 = 20;
/// From this level on, what someone wears or holds can be lost too.
const LOSES_WORN: u32 = 35;
/// Nobody loses more items than this, as in ACE.
const MOST: u32 = 14;
/// By how much the value of an item can seem higher or lower, as in ACE.
const VARIANCE: f64 = 0.1;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Losses {
    pub(crate) coins: u32,
    /// The IDs of the items, the most valuable first. It's one of each, even of a stack.
    pub(crate) items: Vec<u32>,
}

impl Losses {
    pub(crate) fn is_empty(&self) -> bool {
        self.coins == 0 && self.items.is_empty()
    }
}

/// What someone of this level loses who has all of these. `roll` gives numbers from 0 to
/// 1, without 1.
///
/// Low levels don't protect Player Killers whom another player killed. ACE quotes that
/// too, but doesn't do it. The captures from Darktide show it: half of the coins at level
/// 5, up to 2 items below level 10, 1 to 3 below 20 and 4 to 6 from 40 to 49.
pub(crate) fn losses(
    level: u32,
    by_killer: bool,
    has: &[Item],
    mut roll: impl FnMut() -> f64,
) -> Losses {
    if level <= KEEPS_ALL && !by_killer {
        return Losses::default();
    }
    let coins = has.iter().filter(|item| item.stack.class() == PYREAL);
    let coins: u64 = coins.map(|item| u64::from(item.stack.amount)).sum();
    // It's rounded up: in 69 deaths in the captures from Solclaim, Verdantine and
    // Morningthaw, players kept as many as they lost, or one less. ACE rounds down.
    let coins = u32::try_from(coins.div_ceil(2)).unwrap_or(u32::MAX);
    let mut up_to = |most: u32| (roll() * f64::from(most + 1)) as u32;
    let count = if by_killer {
        (level / 10 + up_to(2)).min(MOST)
    } else if level <= KEEPS_ITEMS {
        0
    } else if level <= LOSES_ONE {
        1
    } else {
        (level / 20 + up_to(2)).min(MOST)
    };

    let mut at_risk: Vec<(&Item, Category)> = has
        .iter()
        .filter(|item| by_killer || level >= LOSES_WORN || item.container != WORN)
        .filter(|item| item.stack.class() != PYREAL)
        .filter(|item| item.stack.definition.bonded.unwrap_or(0) == 0)
        .filter_map(|item| Some((item, Category::of(item)?)))
        .collect();
    at_risk.sort_by_key(|(item, _)| Reverse(item.stack.definition.value));
    let mut seen = BTreeSet::new();
    let mut valued: Vec<(f64, u32)> = at_risk
        .into_iter()
        .map(|(item, category)| {
            let value = f64::from(item.stack.definition.value);
            // Only the most valuable one of its category counts in full.
            let value = if seen.insert(category) {
                value
            } else {
                value / 2.0
            };
            (value * (1.0 - VARIANCE + 2.0 * VARIANCE * roll()), item.id)
        })
        .collect();
    valued.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    let items = valued.into_iter().map(|(_, id)| id);
    Losses {
        coins,
        items: items.take(count as usize).collect(),
    }
}

/// The categories of items that Turbine listed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Category {
    MeleeWeapon,
    MissileWeapon,
    Caster,
    Armor,
    Clothing,
    Jewelry,
    Food,
    Gem,
    Component,
    ManaStone,
    Ingredient,
    Writable,
    Key,
    Note,
    Misc,
}

impl Category {
    /// `None` if such items are never lost, such as packs. It's the same as in ACE
    /// (`DeathItem.GetCategory`).
    fn of(item: &Item) -> Option<Self> {
        let kind = ItemType::from_bits_retain(item.stack.definition.kind);
        Some(match kind {
            ItemType::MELEE_WEAPON => Self::MeleeWeapon,
            ItemType::MISSILE_WEAPON => Self::MissileWeapon,
            ItemType::CASTER | ItemType::MAGIC_WIELDABLE => Self::Caster,
            ItemType::ARMOR => Self::Armor,
            ItemType::CLOTHING => Self::Clothing,
            ItemType::JEWELRY => Self::Jewelry,
            ItemType::FOOD => Self::Food,
            ItemType::GEM => Self::Gem,
            ItemType::SPELL_COMPONENTS => Self::Component,
            ItemType::MANA_STONE => Self::ManaStone,
            ItemType::CRAFT_ALCHEMY_BASE
            | ItemType::CRAFT_ALCHEMY_INTERMEDIATE
            | ItemType::CRAFT_COOKING_BASE
            | ItemType::CRAFT_FLETCHING_BASE
            | ItemType::CRAFT_FLETCHING_INTERMEDIATE => Self::Ingredient,
            ItemType::WRITABLE => Self::Writable,
            ItemType::KEY => Self::Key,
            ItemType::PROMISSORY_NOTE => Self::Note,
            ItemType::MISC => Self::Misc,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::BondedStatus;

    use super::super::definitions::temporary;
    use super::super::{Definition, Stack};
    use super::*;

    fn item(id: u32, kind: ItemType, value: u32) -> Item {
        let apple = temporary().swap_remove(0);
        let definition = Definition {
            class: 100_000 + id,
            kind: kind.bits(),
            value,
            bonded: None,
            ..apple
        };
        Item {
            id,
            stack: Stack::new(definition, 1).unwrap(),
            container: 0,
            place: id,
        }
    }

    fn coins(id: u32, amount: u32) -> Item {
        let mut coins = item(id, ItemType::MONEY, 1);
        let mut definition = (*coins.stack.definition).clone();
        definition.class = PYREAL;
        definition.max_stack = 25_000;
        coins.stack = Stack::new(definition, amount).unwrap();
        coins
    }

    /// Without any variance, and with as many items as this roll gives.
    fn lost(level: u32, has: &[Item], count: f64) -> Losses {
        let mut rolls = Some(count).into_iter();
        losses(level, false, has, || rolls.next().unwrap_or(0.5))
    }

    /// From the captures from Darktide, apart from the highest levels.
    #[test]
    fn player_killers_lose_more_to_each_other() {
        let mut has: Vec<Item> = (1..=20).map(|id| item(id, ItemType::GEM, id)).collect();
        has[19].container = WORN;
        has.push(coins(30, 10_000));
        for (level, least, most) in [
            (5, 0, 2),
            (9, 0, 2),
            (10, 1, 3),
            (19, 1, 3),
            (45, 4, 6),
            (126, 12, 14),
            (275, 14, 14),
        ] {
            for (roll, count) in [(0.0, least), (0.999, most)] {
                let mut rolls = Some(roll).into_iter();
                let lost = losses(level, true, &has, || rolls.next().unwrap_or(0.5));
                assert_eq!((lost.coins, lost.items.len()), (5000, count), "{level}");
                // What they wear isn't safe.
                assert_eq!(lost.items.contains(&20), count > 0);
            }
        }
    }

    #[test]
    fn how_much_is_lost_depends_on_the_level() {
        let mut has: Vec<Item> = (1..=20).map(|id| item(id, ItemType::GEM, id)).collect();
        has.push(coins(30, 7));
        for (level, half, least, most) in [
            (1, 0, 0, 0),
            (5, 0, 0, 0),
            (6, 4, 0, 0),
            (10, 4, 0, 0),
            (11, 4, 1, 1),
            (20, 4, 1, 1),
            (21, 4, 1, 3),
            (40, 4, 2, 4),
            (126, 4, 6, 8),
            (275, 4, 13, 14),
        ] {
            for (roll, count) in [(0.0, least), (0.999, most)] {
                let lost = lost(level, &has, roll);
                assert_eq!((lost.coins, lost.items.len()), (half, count), "{level}");
            }
        }
    }

    #[test]
    fn whoever_has_nothing_to_lose_loses_no_item() {
        let mut worn = item(1, ItemType::ARMOR, 1000);
        worn.container = WORN;
        assert_eq!(lost(15, &[worn], 0.999), Losses::default());
    }

    /// From the captures: what players had, and what they lost.
    #[test]
    fn half_of_the_coins_are_lost_and_rounded_up() {
        for (had, loses) in [(39, 20), (78, 39), (9681, 4841), (14_761, 7381)] {
            assert_eq!(lost(6, &[coins(1, had)], 0.0).coins, loses);
        }
        let stacks = [coins(1, 3), coins(2, 4)];
        assert_eq!(lost(6, &stacks, 0.0).coins, 4, "of all together");
    }

    #[test]
    fn the_most_valuable_items_are_lost_but_others_of_their_kind_count_half() {
        let has = [
            item(1, ItemType::GEM, 100),
            item(2, ItemType::ARMOR, 1000),
            item(3, ItemType::ARMOR, 900),
            item(4, ItemType::ARMOR, 880),
            item(5, ItemType::JEWELRY, 500),
            item(6, ItemType::JEWELRY, 445),
        ];
        // Not halved again for each further one: 880 counts as 440.
        assert_eq!(lost(60, &has, 0.999).items, [2, 5, 3, 4, 6]);
        assert_eq!(lost(20, &has, 0.999).items, [2]);
    }

    #[test]
    fn values_vary_a_little() {
        let has = [item(1, ItemType::GEM, 100), item(2, ItemType::ARMOR, 110)];
        let first = |rolls: [f64; 2]| {
            let mut rolls = rolls.into_iter();
            losses(20, false, &has, || rolls.next().unwrap()).items
        };
        // For each item, the most valuable first
        assert_eq!(first([0.5, 0.5]), [2]);
        assert_eq!(first([0.0, 0.999]), [1]);
        assert_eq!(first([0.4, 0.6]), [2]);
    }

    #[test]
    fn a_stack_counts_as_one_of_it() {
        let mut stack = item(1, ItemType::FOOD, 10);
        stack.stack.amount = 100;
        let has = [stack, item(2, ItemType::GEM, 20)];
        assert_eq!(lost(20, &has, 0.999).items, [2]);
    }

    #[test]
    fn some_things_are_never_lost() {
        let mut bonded = item(1, ItemType::GEM, 1000);
        let mut definition = (*bonded.stack.definition).clone();
        definition.bonded = Some(BondedStatus::Bonded as u8);
        bonded.stack = Stack::new(definition, 1).unwrap();
        let mut worn = item(2, ItemType::ARMOR, 1000);
        worn.container = WORN;
        let has = [bonded, worn, item(3, ItemType::CONTAINER, 1000)];
        assert_eq!(lost(34, &has, 0.999).items, [0; 0]);
        assert_eq!(lost(35, &has, 0.999).items, [2]);
    }
}
