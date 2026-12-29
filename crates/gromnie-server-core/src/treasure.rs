//! Random treasure: what's in a monster's corpse apart from what `monster_drops` says.
//!
//! As in retail, many kinds of monsters share a *treasure type*, a number. It says which *tier*
//! the treasure is of, which is how good it is, and which lists the server rolls on. First, how
//! many things there are. Then for each of them which kind it is, such as a lockpick, and which
//! item of that kind and tier. In each list, the chances add up to 1, so each roll has exactly
//! one result.
//!
//! The types are in `treasure_types`, the first two lists in `treasure_chances`, and the items in
//! `treasure_items`. A monster comes with all that it needs of them: see `MonsterRecord::mundane`.
//!
//! The numbers are those of the retail captures from January 2017, 4,514 corpses of monsters
//! with types 453 and 459 and 580 with type 465. Where those agree with the round numbers of
//! the treasure table that came with GDLE (`treasureTables.json` at 353cbab5), which ACE has too
//! (5929bee4), it's these. The numbers of the types, the lists 7 and 8 and the kinds are from
//! there as well.
//!
//! An item can be one that the server doesn't have. Then whoever finds the treasure gets nothing
//! instead, and everything else stays as likely as it was in retail.
//!
//! TODO: Plain and magic items, which each of these types has too, and higher tiers. In 58 of the
//! 4,514 corpses, there was also a Coalesced Mana, and in none of the 580. ACE has it in 2 of 100.

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

use crate::items::NewItem;
use crate::items::deals::PYREAL;
use crate::items::definitions::Definition;
use crate::npcs::{ANY, Column, table, table_name};

/// The most things that one corpse can have of this.
const MAX_THINGS: u32 = 32;
/// How far the chances of a list can be from 1 together, as they're rounded.
const TOLERANCE: f64 = 0.0001;

/// What a monster of one treasure type can leave.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct TreasureRecord {
    /// How many things there are.
    pub amounts: Vec<ChanceRecord>,
    /// Which kind each of them is: `TreasureItemRecord::kind`.
    pub kinds: Vec<ChanceRecord>,
    /// The items of all those kinds, in the order of the kinds and classes.
    pub items: Vec<TreasureItemRecord>,
}

/// One result of a list, as it's stored: a row of `treasure_chances`. They're in the order of
/// their numbers.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ChanceRecord {
    pub result: u32,
    /// From 0 to 1.
    pub chance: f32,
}

/// An item that treasure can be, as it's stored: a row of `treasure_items`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TreasureItemRecord {
    pub kind: u32,
    /// The class of the item. If there's no such one, there's nothing instead.
    pub item: u32,
    /// At least and at most this many, in one stack. Each number is as likely.
    pub least: u32,
    pub most: u32,
    /// How likely it is among those of its kind, from 0 to 1.
    pub chance: f32,
}

/// The same, once it's clear that it makes sense.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Treasure {
    amounts: Vec<ChanceRecord>,
    kinds: Vec<ChanceRecord>,
    items: Vec<Find>,
}

/// An item that treasure can be.
#[derive(Clone, Debug, PartialEq)]
struct Find {
    kind: u32,
    class: u32,
    amounts: Amounts,
    chance: f32,
    /// What one of them weighs. `None` if there's no such item, or before `Treasure::weigh`.
    burden: Option<u32>,
}

/// How many of an item there are, in one stack. Each number is as likely.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Amounts {
    least: u16,
    most: u16,
}

impl Amounts {
    /// `None` if it makes no sense.
    pub(crate) fn new(least: u32, most: u32) -> Option<Self> {
        let (least, most) = (u16::try_from(least).ok()?, u16::try_from(most).ok()?);
        (1..=most).contains(&least).then_some(Self { least, most })
    }

    /// `roll` is from 0 to 1, without 1.
    pub(crate) fn roll(self, roll: f64) -> u16 {
        let numbers = f64::from(self.most - self.least) + 1.0;
        self.least + (roll * numbers) as u16
    }
}

/// The result of a list for this roll, from 0 to 1, without 1.
fn pick<'a, T>(
    list: impl Iterator<Item = &'a T>,
    chance: impl Fn(&T) -> f32,
    roll: f64,
) -> Option<&'a T> {
    let mut left = roll;
    let mut last = None;
    for it in list.filter(|it| chance(it) > 0.0) {
        left -= f64::from(chance(it));
        last = Some(it);
        if left < 0.0 {
            break;
        }
    }
    // Together, they can be a bit less than 1, as they're rounded.
    last
}

/// Whether these are all chances of a list: then they add up to 1.
fn are_all(chances: impl Iterator<Item = f32>) -> bool {
    let mut sum = 0.0;
    for chance in chances {
        if !(0.0..=1.0).contains(&chance) {
            return false;
        }
        sum += f64::from(chance);
    }
    (sum - 1.0).abs() < TOLERANCE
}

impl TreasureItemRecord {
    /// `None` if it makes no sense.
    fn find(&self) -> Option<Find> {
        Some(Find {
            kind: self.kind,
            class: self.item,
            amounts: Amounts::new(self.least, self.most)?,
            chance: self.chance,
            burden: None,
        })
    }
}

impl TreasureRecord {
    /// `None` if it makes no sense.
    pub(crate) fn treasure(&self) -> Option<Treasure> {
        let amounts = &self.amounts;
        let kinds = &self.kinds;
        let has_items = |kind: &ChanceRecord| {
            let of_kind = self.items.iter().filter(|it| it.kind == kind.result);
            are_all(of_kind.map(|it| it.chance))
        };
        let fits = are_all(amounts.iter().map(|it| it.chance))
            && amounts.iter().all(|it| it.result <= MAX_THINGS)
            && are_all(kinds.iter().map(|it| it.chance))
            && kinds.iter().filter(|it| it.chance > 0.0).all(has_items);
        let items = self.items.iter().map(TreasureItemRecord::find);
        let items = items.collect::<Option<Vec<_>>>()?;
        fits.then(|| Treasure {
            amounts: amounts.clone(),
            kinds: kinds.clone(),
            items,
        })
    }
}

impl Treasure {
    /// Find out what the items weigh, and which of them there are.
    pub(crate) fn weigh(&mut self, definitions: &HashMap<u32, Arc<Definition>>) {
        for find in &mut self.items {
            find.burden = definitions.get(&find.class).map(|it| it.burden);
        }
    }

    /// What's in one corpse, each with what all of it weighs. `roll` gives numbers from 0 to 1,
    /// without 1.
    pub(crate) fn roll(&self, mut roll: impl FnMut() -> f64) -> Vec<(NewItem, u32)> {
        let amount = pick(self.amounts.iter(), |it| it.chance, roll());
        let things = (0..amount.map_or(0, |it| it.result)).filter_map(|_| {
            let kind = pick(self.kinds.iter(), |it| it.chance, roll())?.result;
            let of_kind = self.items.iter().filter(|it| it.kind == kind);
            let find = pick(of_kind, |it| it.chance, roll())?;
            let amount = find.amounts.roll(roll());
            let burden = find.burden?.saturating_mul(amount.into());
            Some((NewItem::new(find.class, amount), burden))
        });
        things.collect()
    }
}

/// Lists of how many things there are.
const NONE_OR_ONE: &str = "none or one";
const ONE_OR_TWO: &str = "one or two";
/// Lists of kinds, with the numbers that ACE World has for them.
const ALL_KINDS: &str = "mundane 7";
const FEW_KINDS: &str = "mundane 8";

/// The kinds, with the numbers of GDLE's table and of ACE's `TreasureItemType`.
const PYREALS: u32 = 1;
const MANA_STONES: u32 = 10;
const FOOD_AND_POTIONS: u32 = 11;
const HEALING_KITS: u32 = 12;
const LOCKPICKS: u32 = 13;
const PEAS: u32 = 14;

/// Each type's number and tier, and its lists of how many mundane things there are, and of which
/// kinds.
///
/// How many there are is captured: none in 2,228 of 4,514 corpses, and one in 2,286. With type
/// 465, it was one in 294 and two in 282, while 4 had none.
const TYPES: [(u32, u32, &str, &str); 3] = [
    (453, 1, NONE_OR_ONE, ALL_KINDS),
    (459, 1, NONE_OR_ONE, ALL_KINDS),
    (465, 1, ONE_OR_TWO, FEW_KINDS),
];

/// The lists. In the captures, 100 corpses with type 453 had 7.8 stacks of pyreals, 8.6 times
/// food or a potion, 8.6 healing kits, 8.6 lockpicks, 8.3 peas and 8.5 mana stones. Half of these
/// chances is 8.5 or 8. With type 465, it was 52.6 pyreals, 45.5 peas and 49.8 stones, and one and
/// a half times these chances is 51 and 49.5. On four of the servers, 178 of those corpses had two
/// things. In 59, both were of the same kind, so each is a roll of its own.
const CHANCES: [(&str, u32, f32); 13] = [
    (NONE_OR_ONE, 0, 0.5),
    (NONE_OR_ONE, 1, 0.5),
    (ONE_OR_TWO, 1, 0.5),
    (ONE_OR_TWO, 2, 0.5),
    (ALL_KINDS, PYREALS, 0.17),
    (ALL_KINDS, MANA_STONES, 0.17),
    (ALL_KINDS, FOOD_AND_POTIONS, 0.17),
    (ALL_KINDS, HEALING_KITS, 0.16),
    (ALL_KINDS, LOCKPICKS, 0.16),
    (ALL_KINDS, PEAS, 0.17),
    (FEW_KINDS, PYREALS, 0.34),
    (FEW_KINDS, MANA_STONES, 0.33),
    (FEW_KINDS, PEAS, 0.33),
];

/// The items of tier 1 other than pyreals: each kind and class, and how likely it is among those
/// of its kind. There was never more than one of them in a stack.
///
/// In the captures, that was 298 Handy and 95 Adept Healing Kits, 308 Plain and 91 Reliable
/// Lockpicks, 505 Minor and 168 Lesser Mana Stones, and 638 Lead Peas. Of 394 times food or a
/// potion, 26% were Health Draughts, 23% Mana Draughts, 14% Stamina Potions, 11% Potions of Healing,
/// 9% Mana Potions, 8% Stamina Tinctures and 9% the ten kinds of food together.
///
/// TODO: The draughts, the tincture and seven kinds of food have no definition yet.
const ITEMS: [(u32, u32, f32); 23] = [
    (MANA_STONES, 2434, 0.25),       // Lesser Mana Stone
    (MANA_STONES, 27331, 0.75),      // Minor Mana Stone
    (FOOD_AND_POTIONS, 258, 0.01),   // Apple
    (FOOD_AND_POTIONS, 259, 0.01),   // Bread
    (FOOD_AND_POTIONS, 260, 0.01),   // Cabbage
    (FOOD_AND_POTIONS, 261, 0.01),   // Cheese
    (FOOD_AND_POTIONS, 262, 0.01),   // Chicken
    (FOOD_AND_POTIONS, 263, 0.01),   // Fish
    (FOOD_AND_POTIONS, 264, 0.01),   // Grapes
    (FOOD_AND_POTIONS, 377, 0.08),   // Potion of Healing
    (FOOD_AND_POTIONS, 378, 0.16),   // Stamina Potion
    (FOOD_AND_POTIONS, 379, 0.08),   // Mana Potion
    (FOOD_AND_POTIONS, 546, 0.01),   // Egg
    (FOOD_AND_POTIONS, 547, 0.01),   // Brimstone-cap Mushroom
    (FOOD_AND_POTIONS, 2457, 0.25),  // Health Draught
    (FOOD_AND_POTIONS, 2460, 0.25),  // Mana Draught
    (FOOD_AND_POTIONS, 4753, 0.01),  // Side of Beef
    (FOOD_AND_POTIONS, 27326, 0.08), // Stamina Tincture
    (HEALING_KITS, 628, 0.75),       // Handy Healing Kit
    (HEALING_KITS, 629, 0.25),       // Adept Healing Kit
    (LOCKPICKS, 513, 0.75),          // Plain Lockpick
    (LOCKPICKS, 545, 0.25),          // Reliable Lockpick
    (PEAS, 8329, 1.0),               // Lead Pea
];

/// All items, each with its tier.
///
/// The 647 stacks of pyreals in the captures had 5 to 50, each number about as often, as in ACE
/// (`coinRanges` in `LootGenerationFactory.cs`).
fn items() -> impl Iterator<Item = (u32, TreasureItemRecord)> {
    let coins = TreasureItemRecord {
        kind: PYREALS,
        item: PYREAL,
        least: 5,
        most: 50,
        chance: 1.0,
    };
    let others = ITEMS.map(|(kind, item, chance)| TreasureItemRecord {
        kind,
        item,
        least: 1,
        most: 1,
        chance,
    });
    [coins].into_iter().chain(others).map(|it| (1, it))
}

/// The mundane part of this treasure type, from those that come with the server.
pub(crate) fn mundane(number: u32) -> TreasureRecord {
    let mut types = TYPES.into_iter();
    let Some((_, tier, amounts, kinds)) = types.find(|it| it.0 == number) else {
        return TreasureRecord::default();
    };
    let list = |name: &str| {
        let rows = CHANCES.into_iter().filter(|(list, ..)| *list == name);
        rows.map(|(_, result, chance)| ChanceRecord { result, chance })
            .collect::<Vec<_>>()
    };
    let kinds = list(kinds);
    let has = |kind| kinds.iter().any(|it| it.result == kind);
    let items = items().filter(|(of, item)| *of == tier && has(item.kind));
    let items = items.map(|(_, item)| item).collect();
    TreasureRecord {
        amounts: list(amounts),
        kinds,
        items,
    }
}

/// The columns of `treasure_types`, apart from `temporary`.
const TYPE_COLUMNS: [(&str, Column); 4] = [
    ("type", Column::Number(1, u32::MAX)),
    ("tier", Column::Number(1, 8)),
    ("mundane_amounts", Column::Name),
    ("mundane_kinds", Column::Name),
];

/// The columns of `treasure_chances`, apart from `temporary`.
const CHANCE_COLUMNS: [(&str, Column); 3] = [
    ("list", Column::Name),
    ("result", ANY),
    ("chance", Column::Real(0, 1)),
];

/// The columns of `treasure_items`, apart from `temporary`.
const ITEM_COLUMNS: [(&str, Column); 6] = [
    ("tier", Column::Number(1, 8)),
    ("kind", ANY),
    ("item", ANY),
    ("least", Column::Number(1, 0xFFFF)),
    ("most", Column::Number(1, 0xFFFF)),
    ("chance", Column::Real(0, 1)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [of_types, of_chances, of_items] =
        ["treasure_types", "treasure_chances", "treasure_items"].map(|it| table_name(prefix, it));
    let types = TYPES
        .map(|(number, tier, amounts, kinds)| format!("{number}, {tier}, '{amounts}', '{kinds}'"));
    let types = table(&of_types, &TYPE_COLUMNS, 1, &types);
    let chances = CHANCES.map(|(list, result, chance)| format!("'{list}', {result}, {chance:?}"));
    let chances = table(&of_chances, &CHANCE_COLUMNS, 2, &chances);
    let rows = items().map(|(tier, it)| {
        let TreasureItemRecord {
            kind,
            item,
            least,
            most,
            chance,
        } = it;
        format!("{tier}, {kind}, {item}, {least}, {most}, {chance:?}")
    });
    let rows = rows.collect::<Vec<_>>();
    let items_table = table(&of_items, &ITEM_COLUMNS, 3, &rows);
    // What an older version had would make the chances of a list more than 1 together.
    let known_chances = CHANCES.map(|(list, result, _)| format!("('{list}', {result})"));
    let known_chances = known_chances.join(", ");
    let known_items = items().map(|(tier, it)| format!("({tier}, {}, {})", it.kind, it.item));
    let known_items = known_items.collect::<Vec<_>>().join(", ");
    format!(
        "{types} {chances} {items_table} DELETE FROM {of_chances} WHERE temporary = 1 AND (list, result) NOT IN (VALUES {known_chances}); DELETE FROM {of_items} WHERE temporary = 1 AND (tier, kind, item) NOT IN (VALUES {known_items});"
    )
}

/// The SQL for a `TreasureRecord` as JSON. `number` is the SQL for the treasure type.
pub(crate) fn mundane_of(prefix: Option<&str>, number: &str) -> String {
    let [types, chances, items] = ["treasure_types", "treasure_chances", "treasure_items"]
        .map(|name| table_name(prefix, name));
    let list = |column: &str| {
        format!(
            "json((SELECT json_group_array(json_object('result', r.result, 'chance', r.chance)) FROM (SELECT c.* FROM {types} t JOIN {chances} c ON c.list = t.{column} WHERE t.type = {number} ORDER BY c.result) r))"
        )
    };
    let [amounts, kinds] = ["mundane_amounts", "mundane_kinds"].map(list);
    format!(
        "json_object('amounts', {amounts}, 'kinds', {kinds}, 'items', json((SELECT json_group_array(json_object('kind', r.kind, 'item', r.item, 'least', r.least, 'most', r.most, 'chance', r.chance)) FROM (SELECT i.* FROM {types} t JOIN {items} i ON i.tier = t.tier JOIN {chances} c ON c.list = t.mundane_kinds AND c.result = i.kind WHERE t.type = {number} ORDER BY i.kind, i.item) r)))"
    )
}

#[cfg(test)]
mod tests {
    use std::iter::repeat;

    use super::*;
    use crate::items::definitions::{by_class, temporary};

    fn known() -> HashMap<u32, Arc<Definition>> {
        by_class(temporary())
    }

    /// What's in a corpse with this treasure type if these are the rolls: each class, and how many.
    fn left(number: u32, rolls: &[f64]) -> Vec<(u32, u16)> {
        let mut treasure = mundane(number).treasure().unwrap();
        treasure.weigh(&known());
        let mut rolls = rolls.iter().copied().chain(repeat(0.0));
        let left = treasure.roll(|| rolls.next().unwrap());
        left.iter().map(|(it, _)| (it.class, it.amount)).collect()
    }

    const LAST: f64 = 1.0f64.next_down();

    #[test]
    fn each_thing_is_of_one_kind_and_one_item() {
        // One thing, a lockpick, which one it is, and how many
        assert_eq!(left(453, &[0.5, 0.68, 0.74]), [(513, 1)]);
        assert_eq!(left(453, &[0.5, 0.82, 0.76]), [(545, 1)]);
        assert_eq!(left(453, &[0.5, 0.84, 0.76]), [(8329, 1)]);
        assert_eq!(left(459, &[LAST; 4]), [(8329, 1)]);
        // Nothing
        assert_eq!(left(453, &[0.49, 0.68, 0.74]), []);
        // One, or two, which can be the same
        assert_eq!(left(465, &[0.0, 0.33, 0.0, LAST]), [(273, 50)]);
        assert_eq!(
            left(465, &[0.5, 0.0, 0.0, 0.0, 0.33, 0.0, 0.5]),
            [(273, 5), (273, 28)]
        );
        assert_eq!(
            left(465, &[0.5, 0.35, 0.0, 0.0, 0.68, 0.0, 0.0]),
            [(2434, 1), (8329, 1)]
        );
    }

    #[test]
    fn an_item_that_does_not_exist_leaves_nothing_and_no_other() {
        // The kind is food and potions. These are an apple, a cabbage and a Health Draught.
        assert_eq!(left(453, &[0.5, 0.35, 0.005]), [(258, 1)]);
        assert_eq!(left(453, &[0.5, 0.35, 0.025]), []);
        assert_eq!(left(453, &[0.5, 0.35, 0.6]), []);
    }

    #[test]
    fn treasure_weighs_as_much_as_its_items() {
        let mut treasure = mundane(465).treasure().unwrap();
        treasure.weigh(&known());
        let mut rolls = [0.5, 0.35, 0.0, 0.0, 0.68, 0.0, 0.0].into_iter();
        let left = treasure.roll(|| rolls.next().unwrap());
        let weights: Vec<u32> = left.iter().map(|(_, weight)| *weight).collect();
        assert_eq!(weights, [50, 10]);
    }

    /// Otherwise, a wrong number would look like an item that isn't there yet.
    #[test]
    fn only_these_ten_items_are_missing() {
        let known = known();
        let mut missing = Vec::new();
        for (_, it) in items() {
            match known.get(&it.item) {
                Some(definition) => {
                    let stack = 1..=u32::from(definition.max_stack);
                    assert!(stack.contains(&it.most), "{}", it.item);
                }
                None => missing.push(it.item),
            }
        }
        let expected = [260, 261, 263, 264, 546, 547, 2457, 2460, 4753, 27326];
        assert_eq!(missing, expected);
    }

    /// The chances of a list are rounded, so together they can be a bit less than 1.
    #[test]
    fn the_highest_roll_gives_the_last_thing_that_is_possible() {
        let mut thirds = mundane(453);
        let chances = [0.33333, 0.33333, 0.33333, 0.0];
        thirds.kinds.truncate(chances.len());
        for (kind, chance) in thirds.kinds.iter_mut().zip(chances) {
            kind.chance = chance;
        }
        let expected = thirds.kinds[2].result;
        assert!(thirds.treasure().is_some());
        let picked = pick(thirds.kinds.iter(), |it| it.chance, LAST);
        assert_eq!(picked.unwrap().result, expected);
    }

    /// That's how to take a kind out, as deleted rows come back.
    #[test]
    fn a_kind_that_is_never_there_needs_no_items() {
        let mut no_peas = mundane(465);
        no_peas.items.retain(|it| it.kind != PEAS);
        assert_eq!(no_peas.treasure(), None);
        for kind in &mut no_peas.kinds {
            kind.chance = if kind.result == PEAS { 0.0 } else { 0.5 };
        }
        assert!(no_peas.treasure().is_some());
    }

    #[test]
    fn treasure_that_makes_no_sense_is_refused() {
        let good = mundane(453);
        assert!(good.treasure().is_some());
        let changes: [fn(&mut TreasureRecord); 13] = [
            |it| *it = TreasureRecord::default(), // There's no such type
            |it| it.amounts.clear(),
            |it| it.kinds.clear(),
            |it| it.amounts[0].chance = 0.4,
            |it| it.amounts[0].chance = f32::NAN,
            |it| it.amounts[1].result = MAX_THINGS + 1,
            |it| (it.kinds[0].chance, it.kinds[1].chance) = (-0.17, 0.51),
            |it| it.kinds[0].chance = 0.18,
            |it| it.items.retain(|item| item.kind != LOCKPICKS),
            |it| it.items[0].chance = 0.9,
            |it| it.items[0].least = 0,
            |it| it.items[0].least = it.items[0].most + 1,
            |it| it.items[0].most = 0x1_0000,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut treasure = good.clone();
            change(&mut treasure);
            assert_eq!(treasure.treasure(), None, "change {i}");
        }
    }
}
