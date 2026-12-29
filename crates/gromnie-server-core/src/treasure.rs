//! Random treasure: what's in a monster's corpse apart from what `monster_drops` says.
//!
//! As in retail, many kinds of monsters share a *treasure type*, a number. It says which *tier*
//! the treasure is of, which is how good it is, and which lists the server rolls on. First, how
//! many things there are. Then for each of them which kind it is, such as a lockpick, and which
//! item of that kind and tier. In each list, the chances add up to 1, so each roll has exactly
//! one result.
//!
//! There are two parts, each with its own lists of how many things there are and of which kind:
//! the mundane one, such as pyreals and lockpicks, and plain items, such as armor. Those come out
//! different each time: see `DetailsRecord`.
//!
//! The types are in `treasure_types`, the lists in `treasure_chances`, the items in
//! `treasure_items`, and what's different about those in `treasure_details` and `treasure_colors`.
//! A monster comes with all that it needs of the first three: see `MonsterRecord::mundane`.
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
//! TODO: Magic items, which each of these types has too, and higher tiers. In 58 of the
//! 4,514 corpses, there was also a Coalesced Mana, and in none of the 580. ACE has it in 2 of 100.

use asheron_rs::enums::MaterialType;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::items::NewItem;
use crate::items::deals::PYREAL;
use crate::items::definitions::{CHAINMAIL_GIRTH, Definition};
use crate::items::own::{Own, Values};
use crate::looks::clothing::ClothingTables;
use crate::npcs::{ANY, Column, table, table_name};

/// The most things that one corpse can have of this.
const MAX_THINGS: u32 = 32;
/// How far the chances of a list can be from 1 together, as they're rounded.
const TOLERANCE: f64 = 0.0001;

/// How far the armor level of an item can be from what its list says, up or down. Each number is
/// as likely. As in ACE (`armor_level_non_extremity.txt`), and all 2,364 captured ones fit.
const ARMOR_SPREAD: u32 = 5;
/// The most that armor can have before that. It's far more than any had.
const MAX_ARMOR: u32 = 10_000;
/// The best workmanship.
const MAX_WORKMANSHIP: u32 = 10;

/// One part of what a monster of one treasure type can leave.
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
    pub tier: u32,
    pub kind: u32,
    /// The class of the item. If there's no such one, there's nothing instead.
    pub item: u32,
    /// At least and at most this many, in one stack. Each number is as likely.
    pub least: u32,
    pub most: u32,
    /// How likely it is among those of its kind, from 0 to 1.
    pub chance: f32,
}

/// What's different each time about an item of this class that comes as treasure of this tier, as
/// it's stored: a row of `treasure_details`, with the lists that it names. An item without this is
/// as its definition says.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DetailsRecord {
    pub tier: u32,
    pub item: u32,
    pub workmanships: Vec<ChanceRecord>,
    /// Each result is a `MaterialType`.
    pub materials: Vec<ChanceRecord>,
    /// The colors that it can have in each of these materials. `None` if it always has its usual
    /// one.
    pub colors: Option<Vec<ColorRecord>>,
    /// Its armor level, give or take `ARMOR_SPREAD`. `None` if it always has its usual one.
    pub armors: Option<Vec<ChanceRecord>>,
    /// What its value is around, see `value`.
    pub worth: f32,
    /// Whether it can weigh less than usual: 0 or 1.
    pub lighter: u32,
}

/// A color that things of one material can have, as it's stored: a row of `treasure_colors`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ColorRecord {
    /// `MaterialType`
    pub material: u32,
    /// Which one of the colors in the clothing file of the item.
    pub palette: u32,
    /// How likely that is among those of the material, from 0 to 1.
    pub chance: f32,
}

/// The same as `DetailsRecord`, once it's clear that it makes sense.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Details {
    workmanships: Vec<ChanceRecord>,
    materials: Vec<ChanceRecord>,
    colors: Vec<Tint>,
    armors: Vec<ChanceRecord>,
    worth: f32,
    /// What it weighs usually, if it can weigh less.
    burden: Option<u32>,
}

/// A color, with the icon that goes with it if it has one.
#[derive(Clone, Debug, PartialEq)]
struct Tint {
    color: ColorRecord,
    icon: Option<u32>,
}

/// By tier and class. `None` are those that make no sense.
pub(crate) type AllDetails = BTreeMap<(u32, u32), Option<Arc<Details>>>;

/// The same as `TreasureRecord`, once it's clear that it makes sense.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Treasure {
    amounts: Vec<ChanceRecord>,
    kinds: Vec<ChanceRecord>,
    items: Vec<Find>,
}

/// An item that treasure can be.
#[derive(Clone, Debug, PartialEq)]
struct Find {
    tier: u32,
    kind: u32,
    class: u32,
    amounts: Amounts,
    chance: f32,
    /// What one of them weighs. `None` if there's no such item, or before `Treasure::weigh`.
    burden: Option<u32>,
    details: Option<Arc<Details>>,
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
            tier: self.tier,
            kind: self.kind,
            class: self.item,
            amounts: Amounts::new(self.least, self.most)?,
            chance: self.chance,
            burden: None,
            details: None,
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
    /// Find out what the items weigh, which of them there are, and what's different about each.
    pub(crate) fn weigh(
        &mut self,
        definitions: &HashMap<u32, Arc<Definition>>,
        details: &AllDetails,
    ) {
        for find in &mut self.items {
            let details = details.get(&(find.tier, find.class));
            find.details = details.cloned().flatten();
            let is_usable = details.is_none() || find.details.is_some();
            let definition = definitions.get(&find.class).filter(|_| is_usable);
            find.burden = definition.map(|it| it.burden);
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
            if let Some(details) = &find.details {
                let values = details.roll(&mut roll);
                let burden = values.burden.or(find.burden)?;
                let own = Some(Own::new(values)?);
                let item = NewItem::new(find.class, 1);
                return Some((NewItem { own, ..item }, burden));
            }
            let amount = find.amounts.roll(roll());
            let burden = find.burden?.saturating_mul(amount.into());
            Some((NewItem::new(find.class, amount), burden))
        });
        things.collect()
    }
}

impl DetailsRecord {
    /// `None` if it makes no sense, or if this isn't what the class is like. Without `looks`, which
    /// the operator imports, nobody knows which icon goes with a color, so items keep their
    /// usual one.
    pub(crate) fn details(
        &self,
        definition: &Definition,
        looks: &ClothingTables,
    ) -> Option<Details> {
        let is_list = |list: &[ChanceRecord]| are_all(list.iter().map(|it| it.chance));
        let is_material = |it: &ChanceRecord| {
            let of_it = |colors: &Vec<ColorRecord>| {
                let of_it = colors.iter().filter(|color| color.material == it.result);
                are_all(of_it.map(|it| it.chance))
            };
            MaterialType::try_from(it.result).is_ok() && self.colors.as_ref().is_none_or(of_it)
        };
        let fits = definition.max_stack == 1
            && is_list(&self.workmanships)
            && self
                .workmanships
                .iter()
                .all(|it| (1..=MAX_WORKMANSHIP).contains(&it.result))
            && is_list(&self.materials)
            && self
                .materials
                .iter()
                .filter(|it| it.chance > 0.0)
                .all(is_material)
            && self.armors.as_deref().is_none_or(is_list)
            && self
                .armors
                .iter()
                .flatten()
                .all(|it| (ARMOR_SPREAD..=MAX_ARMOR).contains(&it.result))
            && (0.0..=1_000_000.0).contains(&self.worth)
            && self.lighter <= 1;
        let look = definition.clothing_id.and_then(|id| looks.get(&id));
        let tint = |color: &ColorRecord| {
            let look = look?.colors.get(&color.palette)?;
            // Icons of items go without their type.
            let icon = look.icon & 0xFF_FFFF;
            Some(Tint {
                color: color.clone(),
                icon: (icon != 0).then_some(icon),
            })
        };
        let colors = self.colors.iter().flatten().filter(|it| it.chance > 0.0);
        // If one of them isn't in the file, the others would be too likely.
        let colors: Option<Vec<Tint>> = colors.map(tint).collect();
        fits.then(|| Details {
            workmanships: self.workmanships.clone(),
            materials: self.materials.clone(),
            colors: colors.unwrap_or_default(),
            armors: self.armors.clone().unwrap_or_default(),
            worth: self.worth,
            burden: (self.lighter == 1).then_some(definition.burden),
        })
    }
}

impl Details {
    /// What one such item is like. `roll` gives numbers from 0 to 1, without 1.
    fn roll(&self, mut roll: impl FnMut() -> f64) -> Values {
        let workmanship = pick(self.workmanships.iter(), |it| it.chance, roll());
        let material = pick(self.materials.iter(), |it| it.chance, roll()).map(|it| it.result);
        let tint = (!self.colors.is_empty()).then(|| {
            let colors = self.colors.iter();
            let of_it = colors.filter(|it| Some(it.color.material) == material);
            let tint = pick(of_it, |it| it.color.chance, roll())?;
            // As in the captures, any shade is as likely.
            Some((tint, roll() as f32))
        });
        let tint = tint.flatten();
        let armor = (!self.armors.is_empty()).then(|| {
            let armor = pick(self.armors.iter(), |it| it.chance, roll())?.result;
            let numbers = 2 * ARMOR_SPREAD + 1;
            Some(armor - ARMOR_SPREAD + (roll() * f64::from(numbers)) as u32)
        });
        let burden = self.burden.filter(|_| roll() >= KEEP_BURDEN);
        Values {
            workmanship: workmanship.map(|it| it.result),
            material,
            palette: tint.map(|(tint, _)| tint.color.palette),
            shade: tint.map(|(_, shade)| shade),
            icon: tint.and_then(|(tint, _)| tint.icon),
            armor: armor.flatten(),
            burden: burden.map(|it| (f64::from(it) * between(LIGHTER, roll())) as u32),
            value: Some(value(self.worth, roll(), roll())),
            ..Values::default()
        }
    }
}

/// How many items have the usual burden of their class: 1,449 of 2,875 pieces of armor in the
/// captures, and half of them in ACE.
const KEEP_BURDEN: f64 = 0.5;
/// What the burden of the others is multiplied by. They were evenly spread over this in the
/// captures. ACE takes off 6% from armor at most, and 4% from weapons.
const LIGHTER: (f64, f64) = (0.85, 0.95);

/// A number between these for a roll, each as likely.
fn between((least, most): (f64, f64), roll: f64) -> f64 {
    least + (most - least) * roll
}

/// The value of an item without spells that's worth about this much, for two rolls.
///
/// No source has how retail did it, so this is our own fit. Of all simple ways to spread the
/// values, this is the one that's nearest to those of 600 captured pieces of armor. It's within what
/// chance explains, and holds 585 of them. They depended on neither workmanship, material nor armor
/// level. In ACE, they do, and its range only holds 294 of 637.
fn value(worth: f32, first: f64, second: f64) -> u32 {
    let share = between((0.7, 1.25), first) * between((0.8, 1.2), second);
    (f64::from(worth) * share).round().max(1.0) as u32
}

/// Lists of how many things there are.
const NONE_OR_ONE: &str = "none or one";
const ONE_OR_TWO: &str = "one or two";
const NONE: &str = "none";
const ONE: &str = "one";
/// Lists of kinds, with the numbers that ACE World has for them.
const ALL_KINDS: &str = "mundane 7";
const FEW_KINDS: &str = "mundane 8";
const PLAIN_EVEN: &str = "plain 8";
const PLAIN_UNEVEN: &str = "plain 9";
/// Lists of what plain items are like.
const WORKMANSHIPS: &str = "workmanship";
const BODY_ARMOR: &str = "body armor";
const METALS: &str = "metals";
const METAL_ARMOR: &str = "metal armor";

/// The kinds, with the numbers of GDLE's table and of ACE's `TreasureItemType`.
const PYREALS: u32 = 1;
const GEMS: u32 = 2;
const JEWELRY: u32 = 3;
const TABLEWARE: u32 = 4;
const WEAPONS: u32 = 5;
const ARMOR: u32 = 6;
const CLOTHING: u32 = 7;
const SCROLLS: u32 = 8;
const MANA_STONES: u32 = 10;
const FOOD_AND_POTIONS: u32 = 11;
const HEALING_KITS: u32 = 12;
const LOCKPICKS: u32 = 13;
const PEAS: u32 = 14;
/// Only in ACE: GDLE's table is older than these.
const PET_DEVICES: u32 = 26;

/// Each type's number and tier, its lists of how many mundane things there are, and of which
/// kinds, and the same for the plain items.
///
/// How many mundane there are is captured: none in 2,228 of 4,514 corpses, and one in 2,286. With type
/// 465, it was one in 294 and two in 282, while 4 had none.
///
/// There was exactly one plain item with types 453 and 459, and none with type 465. GDLE's table
/// has one or two.
const TYPES: [(u32, u32, [&str; 2], [&str; 2]); 3] = [
    (453, 1, [NONE_OR_ONE, ALL_KINDS], [ONE, PLAIN_UNEVEN]),
    (459, 1, [NONE_OR_ONE, ALL_KINDS], [ONE, PLAIN_EVEN]),
    (465, 1, [ONE_OR_TWO, FEW_KINDS], [NONE, PLAIN_EVEN]),
];

/// The lists. In the captures, 100 corpses with type 453 had 7.8 stacks of pyreals, 8.6 times
/// food or a potion, 8.6 healing kits, 8.6 lockpicks, 8.3 peas and 8.5 mana stones. Half of these
/// chances is 8.5 or 8. With type 465, it was 52.6 pyreals, 45.5 peas and 49.8 stones, and one and
/// a half times these chances is 51 and 49.5. On four of the servers, 178 of those corpses had two
/// things. In 59, both were of the same kind, so each is a roll of its own.
///
/// The kinds of plain items, the workmanships and the armor levels are ACE's (`TreasureProfile_Item.cs`,
/// `WorkmanshipChance.cs` and `armor_level_non_extremity.txt`), and the metals ACE World's. The
/// captures fit all of those. Of 9,371 items, 4.8%, 15.3%, 30.7%, 29.8% and 19.3% had workmanship 1 to 5.
const CHANCES: [(&str, u32, f32); 51] = [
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
    (NONE, 0, 1.0),
    (ONE, 1, 1.0),
    (PLAIN_EVEN, GEMS, 0.125),
    (PLAIN_EVEN, JEWELRY, 0.125),
    (PLAIN_EVEN, TABLEWARE, 0.125),
    (PLAIN_EVEN, WEAPONS, 0.125),
    (PLAIN_EVEN, ARMOR, 0.125),
    (PLAIN_EVEN, CLOTHING, 0.125),
    (PLAIN_EVEN, SCROLLS, 0.125),
    (PLAIN_EVEN, PET_DEVICES, 0.125),
    (PLAIN_UNEVEN, GEMS, 0.05),
    (PLAIN_UNEVEN, JEWELRY, 0.05),
    (PLAIN_UNEVEN, TABLEWARE, 0.05),
    (PLAIN_UNEVEN, WEAPONS, 0.2),
    (PLAIN_UNEVEN, ARMOR, 0.2),
    (PLAIN_UNEVEN, CLOTHING, 0.05),
    (PLAIN_UNEVEN, SCROLLS, 0.2),
    (PLAIN_UNEVEN, PET_DEVICES, 0.2),
    (WORKMANSHIPS, 1, 0.05),
    (WORKMANSHIPS, 2, 0.15),
    (WORKMANSHIPS, 3, 0.3),
    (WORKMANSHIPS, 4, 0.3),
    (WORKMANSHIPS, 5, 0.2),
    (BODY_ARMOR, 120, 0.05),
    (BODY_ARMOR, 130, 0.15),
    (BODY_ARMOR, 140, 0.15),
    (BODY_ARMOR, 150, 0.15),
    (BODY_ARMOR, 160, 0.15),
    (BODY_ARMOR, 170, 0.2),
    (BODY_ARMOR, 180, 0.1),
    (BODY_ARMOR, 190, 0.05),
    (METALS, MaterialType::Brass as u32, 0.15),
    (METALS, MaterialType::Bronze as u32, 0.26),
    (METALS, MaterialType::Copper as u32, 0.26),
    (METALS, MaterialType::Gold as u32, 0.01),
    (METALS, MaterialType::Iron as u32, 0.06),
    (METALS, MaterialType::Silver as u32, 0.22),
    (METALS, MaterialType::Steel as u32, 0.04),
];

/// Palettes, each with its chance.
type Palettes = &'static [(u32, f32)];

/// The colors of metal armor: the metals that share them, and each color with its chance.
///
/// These are the shares of 803 captured pieces. ACE World's don't fit: it has 30% of the
/// likeliest one for copper, bronze and brass, and 25% for the others. Where a piece could have had
/// either 20 or 39, which look the same on it, it counts as the likelier one for its metal. There
/// were only 7 pieces of gold, so its colors are ACE World's.
const METAL_COLORS: [(&[MaterialType], Palettes); 4] = [
    (
        &[MaterialType::Copper],
        &[
            (2, 0.06),
            (8, 0.035),
            (13, 0.005),
            (14, 0.01),
            (19, 0.68),
            (21, 0.07),
            (22, 0.04),
            (39, 0.1),
        ],
    ),
    (
        &[MaterialType::Bronze, MaterialType::Brass],
        &[
            (2, 0.08),
            (8, 0.05),
            (13, 0.01),
            (14, 0.03),
            (19, 0.12),
            (21, 0.56),
            (22, 0.04),
            (39, 0.11),
        ],
    ),
    (
        &[
            MaterialType::Silver,
            MaterialType::Iron,
            MaterialType::Steel,
        ],
        &[
            (2, 0.1),
            (8, 0.06),
            (13, 0.02),
            (14, 0.03),
            (19, 0.12),
            (20, 0.56),
            (21, 0.05),
            (22, 0.04),
            (39, 0.02),
        ],
    ),
    (
        &[MaterialType::Gold],
        &[
            (2, 0.1),
            (8, 0.1),
            (13, 0.05),
            (14, 0.1),
            (19, 0.2),
            (20, 0.15),
            (21, 0.2),
            (22, 0.06),
            (39, 0.04),
        ],
    ),
];

/// The colors of all lists, each with its list, in the order of the materials and palettes.
fn colors() -> Vec<(&'static str, ColorRecord)> {
    let colors = METAL_COLORS.iter().flat_map(|(materials, colors)| {
        materials.iter().flat_map(|material| {
            let material = material.clone() as u32;
            colors.iter().map(move |(palette, chance)| ColorRecord {
                material,
                palette: *palette,
                chance: *chance,
            })
        })
    });
    let mut colors: Vec<_> = colors.map(|color| (METAL_ARMOR, color)).collect();
    colors.sort_by_key(|(list, color)| (*list, color.material, color.palette));
    colors
}

/// How the items of tier 1 differ: the class, the lists for its workmanship, its material, the
/// colors of that and its armor level, what its value is around, and whether it can be lighter.
///
/// What armor for the body is worth is our own fit, not a source: 2,482 times the size that ACE World
/// has for the class, which is 1.5 here. See `value`.
const DETAILS: [(u32, [&str; 4], f32, u32); 1] = [(
    CHAINMAIL_GIRTH,
    [WORKMANSHIPS, METALS, METAL_ARMOR, BODY_ARMOR],
    3723.0,
    1,
)];

/// Those that come with the server, in the order of the tiers and classes.
pub(crate) fn details() -> Vec<DetailsRecord> {
    let records = DETAILS.map(|(item, lists, worth, lighter)| {
        let [workmanships, materials, colors_of, armors] = lists;
        let of_list = colors().into_iter().filter(|it| it.0 == colors_of);
        DetailsRecord {
            tier: 1,
            item,
            workmanships: list(workmanships),
            materials: list(materials),
            colors: (!colors_of.is_empty()).then(|| of_list.map(|it| it.1).collect()),
            armors: (!armors.is_empty()).then(|| list(armors)),
            worth,
            lighter,
        }
    });
    records.into()
}

/// In `treasure_items`: all items of a kind that the server doesn't have, together.
const NOTHING: u32 = 0;

/// The items of tier 1 other than pyreals: each kind and class, and how likely it is among those
/// of its kind. There was never more than one of them in a stack.
///
/// In the captures, that was 298 Handy and 95 Adept Healing Kits, 308 Plain and 91 Reliable
/// Lockpicks, 505 Minor and 168 Lesser Mana Stones, and 638 Lead Peas. Of 394 times food or a
/// potion, 26% were Health Draughts, 23% Mana Draughts, 14% Stamina Potions, 11% Potions of Healing,
/// 9% Mana Potions, 8% Stamina Tinctures and 9% the ten kinds of food together.
///
/// Of 2,875 captured pieces of armor, 78 were Chainmail Girths. Plain and magic ones count
/// here, as they're of the same classes.
///
/// TODO: The draughts, the tincture and seven kinds of food have no definition yet, and neither
/// have the other plain items: those are `NOTHING`.
const ITEMS: [(u32, u32, f32); 32] = [
    (GEMS, NOTHING, 1.0),
    (JEWELRY, NOTHING, 1.0),
    (TABLEWARE, NOTHING, 1.0),
    (WEAPONS, NOTHING, 1.0),
    (ARMOR, NOTHING, 0.97287),
    (ARMOR, CHAINMAIL_GIRTH, 0.02713),
    (CLOTHING, NOTHING, 1.0),
    (SCROLLS, NOTHING, 1.0),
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
    (PET_DEVICES, NOTHING, 1.0),
];

/// All items, each with its tier.
///
/// The 647 stacks of pyreals in the captures had 5 to 50, each number about as often, as in ACE
/// (`coinRanges` in `LootGenerationFactory.cs`).
fn items() -> impl Iterator<Item = TreasureItemRecord> {
    let coins = TreasureItemRecord {
        tier: 1,
        kind: PYREALS,
        item: PYREAL,
        least: 5,
        most: 50,
        chance: 1.0,
    };
    let others = ITEMS.map(|(kind, item, chance)| TreasureItemRecord {
        tier: 1,
        kind,
        item,
        least: 1,
        most: 1,
        chance,
    });
    [coins].into_iter().chain(others)
}

/// The mundane part of this treasure type, from those that come with the server.
pub(crate) fn mundane(number: u32) -> TreasureRecord {
    let known = TYPES.into_iter().find(|it| it.0 == number);
    known.map_or_else(Default::default, |(_, tier, lists, _)| part(tier, lists))
}

/// The same for the plain items.
pub(crate) fn plain(number: u32) -> TreasureRecord {
    let known = TYPES.into_iter().find(|it| it.0 == number);
    known.map_or_else(Default::default, |(_, tier, _, lists)| part(tier, lists))
}

/// A list, from those that come with the server.
fn list(name: &str) -> Vec<ChanceRecord> {
    let rows = CHANCES.into_iter().filter(|(list, ..)| *list == name);
    rows.map(|(_, result, chance)| ChanceRecord { result, chance })
        .collect()
}

fn part(tier: u32, [amounts, kinds]: [&str; 2]) -> TreasureRecord {
    let kinds = list(kinds);
    let has = |kind| kinds.iter().any(|it| it.result == kind);
    let items = items().filter(|item| item.tier == tier && has(item.kind));
    TreasureRecord {
        amounts: list(amounts),
        items: items.collect(),
        kinds,
    }
}

/// The columns of `treasure_types`, apart from `temporary`.
const TYPE_COLUMNS: [(&str, Column); 6] = [
    ("type", Column::Number(1, u32::MAX)),
    ("tier", Column::Number(1, 8)),
    ("mundane_amounts", Column::Name),
    ("mundane_kinds", Column::Name),
    ("plain_amounts", Column::Name),
    ("plain_kinds", Column::Name),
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

/// The columns of `treasure_details`, apart from `temporary`. A list that isn't needed is empty.
const DETAIL_COLUMNS: [(&str, Column); 8] = [
    ("tier", Column::Number(1, 8)),
    ("item", ANY),
    ("workmanships", Column::Name),
    ("materials", Column::Name),
    ("colors", Column::Text),
    ("armors", Column::Text),
    ("worth", Column::Real(0, 1_000_000)),
    ("lighter", Column::Number(0, 1)),
];

/// The columns of `treasure_colors`, apart from `temporary`.
const COLOR_COLUMNS: [(&str, Column); 4] = [
    ("list", Column::Name),
    ("material", ANY),
    ("palette", ANY),
    ("chance", Column::Real(0, 1)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let names = [
        "treasure_types",
        "treasure_chances",
        "treasure_items",
        "treasure_details",
        "treasure_colors",
    ];
    let [of_types, of_chances, of_items, of_details, of_colors] =
        names.map(|it| table_name(prefix, it));
    let types = TYPES.map(|(number, tier, mundane, plain)| {
        let lists = [mundane, plain].concat();
        format!("{number}, {tier}, '{}'", lists.join("', '"))
    });
    let types = table(&of_types, &TYPE_COLUMNS, 1, &types);
    let chances = CHANCES.map(|(list, result, chance)| format!("'{list}', {result}, {chance:?}"));
    let chances = table(&of_chances, &CHANCE_COLUMNS, 2, &chances);
    let rows = items().map(|it| {
        let TreasureItemRecord {
            tier,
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
    let details = DETAILS.map(|(item, lists, worth, lighter)| {
        format!("1, {item}, '{}', {worth:?}, {lighter}", lists.join("', '"))
    });
    let details = table(&of_details, &DETAIL_COLUMNS, 2, &details);
    let rows = colors().into_iter().map(|(list, color)| {
        let ColorRecord {
            material,
            palette,
            chance,
        } = color;
        format!("'{list}', {material}, {palette}, {chance:?}")
    });
    let rows = rows.collect::<Vec<_>>();
    let colors_table = table(&of_colors, &COLOR_COLUMNS, 3, &rows);
    // What an older version had would make the chances of a list more than 1 together.
    let known_chances = CHANCES.map(|(list, result, _)| format!("('{list}', {result})"));
    let known_chances = known_chances.join(", ");
    let known_items = items().map(|it| format!("({}, {}, {})", it.tier, it.kind, it.item));
    let known_items = known_items.collect::<Vec<_>>().join(", ");
    let known_details = DETAILS.map(|(item, ..)| format!("(1, {item})")).join(", ");
    let known_colors = colors().into_iter();
    let known_colors =
        known_colors.map(|(list, it)| format!("('{list}', {}, {})", it.material, it.palette));
    let known_colors = known_colors.collect::<Vec<_>>().join(", ");
    format!(
        "{types} {chances} {items_table} {details} {colors_table} DELETE FROM {of_chances} WHERE temporary = 1 AND (list, result) NOT IN (VALUES {known_chances}); DELETE FROM {of_items} WHERE temporary = 1 AND (tier, kind, item) NOT IN (VALUES {known_items}); DELETE FROM {of_details} WHERE temporary = 1 AND (tier, item) NOT IN (VALUES {known_details}); DELETE FROM {of_colors} WHERE temporary = 1 AND (list, material, palette) NOT IN (VALUES {known_colors});"
    )
}

/// Selects `details`: each `DetailsRecord` as JSON, in the order of the tiers and classes.
pub fn list_details(prefix: Option<&str>) -> String {
    let [details, chances, colors] = ["treasure_details", "treasure_chances", "treasure_colors"]
        .map(|name| table_name(prefix, name));
    let list = |column: &str| {
        format!(
            "json(CASE d.{column} WHEN '' THEN 'null' ELSE (SELECT json_group_array(json_object('result', r.result, 'chance', r.chance)) FROM (SELECT c.* FROM {chances} c WHERE c.list = d.{column} ORDER BY c.result) r) END)"
        )
    };
    let [workmanships, materials, armors] = ["workmanships", "materials", "armors"].map(list);
    format!(
        "SELECT json_object('tier', d.tier, 'item', d.item, 'workmanships', {workmanships}, 'materials', {materials}, 'colors', json(CASE d.colors WHEN '' THEN 'null' ELSE (SELECT json_group_array(json_object('material', r.material, 'palette', r.palette, 'chance', r.chance)) FROM (SELECT c.* FROM {colors} c WHERE c.list = d.colors ORDER BY c.material, c.palette) r) END), 'armors', {armors}, 'worth', d.worth, 'lighter', d.lighter) AS details FROM {details} d ORDER BY d.tier, d.item"
    )
}

/// The SQL for one part of a type as JSON, a `TreasureRecord`. `number` is the SQL for the treasure
/// type, and `part` what the names of its columns start with.
pub(crate) fn part_of(prefix: Option<&str>, number: &str, part: &str) -> String {
    let [types, chances, items] = ["treasure_types", "treasure_chances", "treasure_items"]
        .map(|name| table_name(prefix, name));
    let list = |column: &str| {
        format!(
            "json((SELECT json_group_array(json_object('result', r.result, 'chance', r.chance)) FROM (SELECT c.* FROM {types} t JOIN {chances} c ON c.list = t.{column} WHERE t.type = {number} ORDER BY c.result) r))"
        )
    };
    let [amounts, kinds] = ["amounts", "kinds"].map(|it| list(&format!("{part}_{it}")));
    format!(
        "json_object('amounts', {amounts}, 'kinds', {kinds}, 'items', json((SELECT json_group_array(json_object('tier', r.tier, 'kind', r.kind, 'item', r.item, 'least', r.least, 'most', r.most, 'chance', r.chance)) FROM (SELECT i.* FROM {types} t JOIN {items} i ON i.tier = t.tier JOIN {chances} c ON c.list = t.{part}_kinds AND c.result = i.kind WHERE t.type = {number} ORDER BY i.kind, i.item) r)))"
    )
}

#[cfg(test)]
mod tests {
    use std::iter::repeat;

    use super::*;
    use crate::items::definitions::{by_class, temporary};
    use crate::looks::clothing::{Clothing, Color};

    fn known() -> HashMap<u32, Arc<Definition>> {
        by_class(temporary())
    }

    /// What's in a corpse with this treasure type if these are the rolls: each class, and how many.
    fn left(number: u32, rolls: &[f64]) -> Vec<(u32, u16)> {
        let mut treasure = mundane(number).treasure().unwrap();
        treasure.weigh(&known(), &AllDetails::new());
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
        treasure.weigh(&known(), &AllDetails::new());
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
        for it in items().filter(|it| it.item != NOTHING) {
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

    fn girth() -> DetailsRecord {
        let mut details = details().into_iter();
        details.find(|it| it.item == CHAINMAIL_GIRTH).unwrap()
    }

    /// The clothing file of the girth, with an icon for each color but 39.
    fn looks() -> ClothingTables {
        let palettes = METAL_COLORS.iter().flat_map(|(_, colors)| *colors);
        let colors = palettes.map(|(palette, _)| {
            let icon = if *palette == 39 {
                0
            } else {
                0x0600_1000 + palette
            };
            let dyes = Vec::new();
            (*palette, Color { icon, dyes })
        });
        let girth = Clothing {
            colors: colors.collect(),
            ..Clothing::default()
        };
        [(0x1000_0041, girth)].into()
    }

    /// What a girth is like if these are the rolls.
    fn rolled(details: &DetailsRecord, looks: &ClothingTables, rolls: &[f64]) -> Values {
        let known = known();
        let details = details.details(&known[&CHAINMAIL_GIRTH], looks).unwrap();
        let mut rolls = rolls.iter().copied();
        let values = details.roll(|| rolls.next().unwrap());
        assert_eq!(rolls.next(), None);
        values
    }

    /// The rolls are for the workmanship, the material, its color and the shade of that, the
    /// armor level twice, whether it's lighter and by how much, and the value twice.
    #[test]
    fn an_item_is_different_each_time() {
        let first = Values {
            value: Some(2085), // 0.7 x 0.8 x 3723
            armor: Some(115),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            palette: Some(2),
            shade: Some(0.0),
            icon: Some(0x1002),
            ..Values::default()
        };
        let lowest = [0.0; 9];
        assert_eq!(rolled(&girth(), &looks(), &lowest), first);

        let last = Values {
            value: Some(5585), // 1.25 x 1.2 x 3723
            burden: Some(442), // 0.95 x 466
            armor: Some(195),
            material: Some(MaterialType::Steel as u32),
            workmanship: Some(5),
            palette: Some(39),
            shade: Some(1.0),
            icon: None, // This color has none
            ..Values::default()
        };
        assert_eq!(rolled(&girth(), &looks(), &[LAST; 10]), last);

        // Copper that's a bit lighter
        let middle = [0.3, 0.5, 0.5, 0.25, 0.3, 0.5, 0.5, 0.5, 0.5, 0.5];
        let expected = Values {
            value: Some(3630),
            burden: Some(419),
            armor: Some(140),
            material: Some(MaterialType::Copper as u32),
            workmanship: Some(3),
            palette: Some(19),
            shade: Some(0.25),
            icon: Some(0x1013),
            ..Values::default()
        };
        assert_eq!(rolled(&girth(), &looks(), &middle), expected);
    }

    #[test]
    fn an_item_only_has_what_its_lists_say() {
        let plain = DetailsRecord {
            colors: None,
            armors: None,
            lighter: 0,
            ..girth()
        };
        let expected = Values {
            value: Some(2085),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            ..Values::default()
        };
        assert_eq!(rolled(&plain, &looks(), &[0.0; 4]), expected);
        // Without the clothing file, or without one of its colors, it has its usual one.
        let mut few = looks();
        few.get_mut(&0x1000_0041).unwrap().colors.remove(&39);
        for looks in [ClothingTables::new(), few] {
            let values = rolled(&girth(), &looks, &[0.0; 7]);
            assert_eq!(
                (values.palette, values.shade, values.icon),
                (None, None, None)
            );
            assert_eq!(values.armor, Some(115));
        }
    }

    /// The operator can take a color out of a list with a chance of 0.
    #[test]
    fn a_color_that_never_comes_need_not_be_in_the_clothing_file() {
        let mut few = looks();
        few.get_mut(&0x1000_0041).unwrap().colors.remove(&39);
        let mut girth = girth();
        for color in girth.colors.as_mut().unwrap() {
            color.chance = if color.palette == 19 { 1.0 } else { 0.0 };
        }
        let values = rolled(&girth, &few, &[0.0; 9]);
        assert_eq!((values.palette, values.icon), (Some(19), Some(0x1013)));
    }

    /// An item that treasure has with details, and what it weighs then.
    #[test]
    fn an_item_with_details_weighs_what_it_says() {
        let known = known();
        let girths = DetailsRecord {
            colors: None,
            ..girth()
        };
        let details = |it: &DetailsRecord| {
            let details = it.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new());
            AllDetails::from([((1, CHAINMAIL_GIRTH), details.map(Arc::new))])
        };
        let found = |details: &AllDetails| {
            let mut treasure = plain(453).treasure().unwrap();
            treasure.weigh(&known, details);
            // One thing, armor, the girth, and what it's like
            let rolls = [0.0, 0.4, 0.99, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0];
            let mut rolls = rolls.into_iter().chain(repeat(0.0));
            treasure.roll(|| rolls.next().unwrap())
        };
        let left = found(&details(&girths));
        let [(item, 396)] = &left[..] else {
            panic!("{left:?}");
        };
        assert_eq!((item.class, item.amount), (CHAINMAIL_GIRTH, 1));
        assert_eq!(item.own.as_ref().unwrap().values().burden, Some(396));

        let mut bad = girths;
        bad.worth = -1.0;
        assert_eq!(found(&details(&bad)), []);
    }

    /// As often as in the captures, where every corpse had one plain item, and those of golems
    /// none. That's 542 girths in 100,000 for skulkers.
    #[test]
    fn corpses_have_plain_items_as_often_as_in_retail() {
        for (number, expected) in [(453, 0.2 * 0.02713), (459, 0.125 * 0.02713), (465, 0.0)] {
            let treasure = plain(number);
            let chance = |list: &[ChanceRecord], result: u32| {
                let found = list.iter().find(|it| it.result == result);
                found.map_or(0.0, |it| it.chance)
            };
            let one = chance(&treasure.amounts, 1);
            assert_eq!(one + chance(&treasure.amounts, 0), 1.0);
            let mut girths = treasure
                .items
                .iter()
                .filter(|it| it.item == CHAINMAIL_GIRTH);
            let of_armor = girths.next().unwrap().chance;
            let all = one * chance(&treasure.kinds, ARMOR) * of_armor;
            assert!((all - expected).abs() < 0.000_01, "{number}: {all}");
        }
    }

    /// All items that come with the server can be made, and each has details if it has a
    /// workmanship.
    #[test]
    fn details_make_sense() {
        let known = known();
        for it in details() {
            let details = it.details(&known[&it.item], &ClothingTables::new());
            assert!(details.is_some(), "{}", it.item);
        }
        let girth = girth();
        let changes: [fn(&mut DetailsRecord); 12] = [
            |it| it.workmanships.clear(),
            |it| it.workmanships[0].result = 0,
            |it| it.workmanships[4].result = MAX_WORKMANSHIP + 1,
            |it| it.materials.clear(),
            |it| it.materials[0].chance = 0.5,
            |it| it.materials[0].result = 0x1000,
            |it| it.colors.as_mut().unwrap().truncate(8), // Only for brass
            |it| it.colors.as_mut().unwrap()[0].chance = 0.5,
            |it| it.armors.as_mut().unwrap().clear(),
            |it| it.armors.as_mut().unwrap()[0].result = ARMOR_SPREAD - 1,
            |it| it.worth = f32::NAN,
            |it| it.lighter = 2,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = girth.clone();
            change(&mut bad);
            let details = bad.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new());
            assert_eq!(details, None, "change {i}");
        }
        // That's how to take a material out, as deleted rows come back.
        let mut no_brass = girth.clone();
        (no_brass.materials[0].chance, no_brass.materials[1].chance) = (0.0, 0.41);
        no_brass.colors.as_mut().unwrap().drain(..8);
        let details = no_brass.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new());
        assert!(details.is_some());
        // Lead Peas are in stacks, whose items are all the same.
        let peas = girth.details(&known[&8329], &ClothingTables::new());
        assert_eq!(peas, None);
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
