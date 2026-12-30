//! Random treasure: what's in a monster's corpse apart from what `monster_drops` says.
//!
//! As in retail, many kinds of monsters share a *treasure type*, a number. It says which *tier*
//! the treasure is of, which is how good it is, and which lists the server rolls on. First, how
//! many things there are. Then for each of them which kind it is, such as a lockpick, and which
//! item of that kind and tier. In each list, the chances add up to 1, so each roll has exactly
//! one result.
//!
//! There are three parts, each with its own lists of how many things there are and of which kind:
//! the mundane one, such as pyreals and lockpicks, plain items, such as armor, and magic items. Both kinds
//! of items come out different each time: see `DetailsRecord`. Magic ones are of the same classes as
//! plain ones, but have spells: see `magic`.
//!
//! The types are in `treasure_types`, the lists in `treasure_chances`, the items in
//! `treasure_items`, and what's different about those in `treasure_details`, `treasure_weapons`,
//! `treasure_colors` and `treasure_spells`.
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
//! TODO: Higher tiers, and more classes of magic items. In 58 of the
//! 4,514 corpses, there was also a Coalesced Mana, and in none of the 580. ACE has it in 2 of 100.

use asheron_rs::enums::{ItemType, MaterialType};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::items::NewItem;
use crate::items::deals::PYREAL;
use crate::items::definitions::{
    CHAINMAIL_BREASTPLATE, CHAINMAIL_GIRTH, CHAINMAIL_LEGGINGS, CLOTH_GLOVES, DOUBLET, Definition,
    LIGHT_CROSSBOW, SHOES, SPINE_GLAIVE, STAFF, STEEL_TOED_BOOTS, STUDDED_LEATHER_GIRTH, WAR_AXE,
};
use crate::items::own::{Own, Values};
use crate::looks::clothing::ClothingTables;
use crate::npcs::{ANY, Column, table, table_name};
use crate::spells::SpellRecord;

pub use magic::MagicRecord;

mod magic;

/// The most things that one corpse can have of this.
const MAX_THINGS: u32 = 32;
/// How far the chances of a list can be from 1 together, as they're rounded.
const TOLERANCE: f64 = 0.0001;

/// How far the armor level of an item can be from what its list says, up or down. Each number is
/// as likely. As in ACE (`armor_level_non_extremity.txt`), and all 2,364 captured ones fit.
const ARMOR_SPREAD: u32 = 5;
/// The most that armor can have before that. It's far more than any had.
const MAX_ARMOR: u32 = 10_000;
/// The same for the damage of a weapon, for its bonuses in percent, and for the factor of a bow in
/// hundredths.
const MAX_DAMAGE: u32 = 10_000;
const MAX_BONUS: u32 = 100;
const MAX_FACTOR: u32 = 1_000;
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
    /// Only weapons have this.
    pub weapon: Option<WeaponRecord>,
    /// The spells that it can have as a magic item. `None` if there are no such ones of this class.
    pub magic: Option<Vec<MagicRecord>>,
}

/// What's different each time about a weapon, as it's stored: a row of `treasure_weapons`, with
/// the lists that it names. `None` is what always is as usual.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct WeaponRecord {
    /// The most damage that it does.
    pub damages: Option<Vec<ChanceRecord>>,
    /// Its damage variance, in hundredths.
    pub variances: Option<Vec<ChanceRecord>>,
    /// By how many percent it raises the skill that someone attacks with.
    pub attacks: Option<Vec<ChanceRecord>>,
    /// The same for Melee Defense.
    pub defenses: Option<Vec<ChanceRecord>>,
    /// What a bow or the like multiplies the damage by, in hundredths.
    pub factors: Option<Vec<ChanceRecord>>,
    /// By how many percent a wand raises Mana Conversion.
    pub mana_conversions: Option<Vec<ChanceRecord>>,
    /// Whether it can be faster than usual: 0 or 1.
    pub faster: u32,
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
    weapon: Option<WeaponDetails>,
    magic: Option<magic::Magic>,
}

/// The same as `WeaponRecord`. A list without anything is what always is as usual.
#[derive(Clone, Debug, PartialEq)]
struct WeaponDetails {
    damages: Vec<ChanceRecord>,
    variances: Vec<ChanceRecord>,
    attacks: Vec<ChanceRecord>,
    defenses: Vec<ChanceRecord>,
    factors: Vec<ChanceRecord>,
    mana_conversions: Vec<ChanceRecord>,
    /// How fast it is usually, if it can be faster.
    time: Option<u32>,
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
    /// Whether these are the magic items.
    is_magic: bool,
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
    /// The same for the magic items.
    pub(crate) fn magic(&self) -> Option<Treasure> {
        let treasure = self.treasure()?;
        Some(Treasure {
            is_magic: true,
            ..treasure
        })
    }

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
            is_magic: false,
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
                let values = details.roll(self.is_magic, &mut roll)?;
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
    /// usual one. `spells` are those that the server has.
    pub(crate) fn details(
        &self,
        definition: &Definition,
        looks: &ClothingTables,
        spells: &[SpellRecord],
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
        let weapon = match &self.weapon {
            Some(weapon) => Some(weapon.details(definition)?),
            None => None,
        };
        let magic = match &self.magic {
            Some(records) => Some(magic::Magic::new(
                records,
                definition,
                self.armors.is_some(),
                spells,
            )?),
            None => None,
        };
        // Only the value of armor doesn't depend on the material.
        let is_armor = weapon.is_none() && self.armors.is_some();
        let mut materials = self.materials.iter().filter(|it| it.chance > 0.0);
        let fits = fits && (is_armor || materials.all(|it| material_worth(it.result).is_some()));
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
            weapon,
            magic,
        })
    }
}

impl WeaponRecord {
    /// `None` if it makes no sense, or if the class is no weapon or wand.
    fn details(&self, definition: &Definition) -> Option<WeaponDetails> {
        // The results of a list are at most this.
        let list = |list: &Option<Vec<ChanceRecord>>, most| {
            let Some(list) = list else {
                return Some(Vec::new());
            };
            let fits =
                are_all(list.iter().map(|it| it.chance)) && list.iter().all(|it| it.result <= most);
            fits.then(|| list.clone())
        };
        let usual = definition.weapon_time;
        let is_wand = definition.kind == ItemType::CASTER.bits();
        let fits = match is_wand {
            true => self.faster == 0,
            false => usual.is_some() && self.faster <= 1 && self.mana_conversions.is_none(),
        };
        fits.then_some(WeaponDetails {
            damages: list(&self.damages, MAX_DAMAGE)?,
            variances: list(&self.variances, 100)?,
            attacks: list(&self.attacks, MAX_BONUS)?,
            defenses: list(&self.defenses, MAX_BONUS)?,
            factors: list(&self.factors, MAX_FACTOR)?,
            mana_conversions: list(&self.mana_conversions, MAX_BONUS)?,
            time: usual.filter(|_| self.faster == 1),
        })
    }
}

impl WeaponDetails {
    /// Only what's different about a weapon.
    fn roll(&self, mut roll: impl FnMut() -> f64) -> Values {
        let mut one = |list: &[ChanceRecord]| {
            let is_there = !list.is_empty();
            let picked = is_there.then(|| pick(list.iter(), |it| it.chance, roll()));
            picked.flatten().map(|it| it.result)
        };
        Values {
            damage: one(&self.damages),
            damage_variance: one(&self.variances),
            attack: one(&self.attacks),
            melee_defense: one(&self.defenses),
            damage_factor: one(&self.factors),
            mana_conversion: one(&self.mana_conversions),
            weapon_time: self
                .time
                .filter(|_| roll() >= KEEP_TIME)
                .map(|it| (f64::from(it) * between(FASTER, roll())) as u32),
            ..Values::default()
        }
    }
}

impl Details {
    /// What one such item is like. `None` if it should be a magic one, but there's no such one.
    /// `roll` gives numbers from 0 to 1, without 1.
    fn roll(&self, is_magic: bool, mut roll: impl FnMut() -> f64) -> Option<Values> {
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
        let weapon = self.weapon.as_ref().map(|it| it.roll(&mut roll));
        let burden = self.burden.filter(|_| roll() >= KEEP_BURDEN);
        let burden = burden.map(|it| (f64::from(it) * between(LIGHTER, roll())) as u32);
        let workmanship = workmanship.map(|it| it.result);
        let made = (workmanship.unwrap_or(0), material.and_then(material_worth));
        let value = match (&weapon, armor.flatten()) {
            (Some(_), _) => made_value(self.worth, OF_ANY_WEAPON, made, roll()),
            (None, Some(_)) => value(self.worth, roll(), roll()),
            (None, None) => made_value(self.worth, OF_ANY_CLOTHES, made, roll()),
        };
        let mut values = Values {
            workmanship,
            material,
            palette: tint.map(|(tint, _)| tint.color.palette),
            shade: tint.map(|(_, shade)| shade),
            icon: tint.and_then(|(tint, _)| tint.icon),
            armor: armor.flatten(),
            burden,
            value: Some(value),
            ..weapon.unwrap_or_default()
        };
        if is_magic {
            self.magic.as_ref()?.add(&mut values, roll)?;
        }
        Some(values)
    }
}

/// How many items have the usual burden of their class: 1,449 of 2,875 pieces of armor in the
/// captures, and half of them in ACE.
const KEEP_BURDEN: f64 = 0.5;
/// What the burden of the others is multiplied by. They were evenly spread over this in the
/// captures. ACE takes off 6% from armor at most, and 4% from weapons.
const LIGHTER: (f64, f64) = (0.85, 0.95);

/// The same for how fast weapons are: 72 of 134 captured ones of the classes here had the usual speed.
/// The times of the others are our own fit: for a crossbow, whose usual one is 60, they were 55 to
/// 58. ACE makes all weapons 0 to 5% faster, so 57 at least.
const KEEP_TIME: f64 = 0.5;
const FASTER: (f64, f64) = (0.925, 0.975);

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

/// The value of a weapon, or of clothes without an armor level, that have no spells, for a roll. `made`
/// is its workmanship, and what its material is worth: see `material_worth`.
///
/// No source has how retail did this either. It's ACE's formula (`MutateValue_Generic` in
/// `LootGenerationFactory.cs`) with our own numbers for the material, 3 instead of 25, and for the constant,
/// `more`. That holds 54 of the 58 captured weapons of the classes here: 31 of 32 Light Crossbows, 11
/// of 12 Staffs, 5 of 6 War Axes and 7 of 8 Spine Glaives. It also holds all 12 Doublets, and 112 of 137 clothes without
/// an armor level in general.
fn made_value(usual: f32, more: f64, made: (u32, Option<f64>), roll: f64) -> u32 {
    let (workmanship, material) = made;
    let usual = f64::from(usual);
    let good = 1.0 + f64::from(workmanship) / 9.0;
    let varies = (usual / 3.0 + 3.0 * material.unwrap_or(0.0) + more) * good;
    (varies * between((0.7, 1.25), roll) + usual * 2.0 / 3.0).ceil() as u32
}

/// What `made_value` adds to the value of any weapon, and of any such clothes.
const OF_ANY_WEAPON: f64 = 40.0;
const OF_ANY_CLOTHES: f64 = 35.0;

/// What a material adds to the value in `made_value`, compared to the others. As in ACE
/// (`MaterialTable.cs`). `None` for those that nothing here can be of.
fn material_worth(material: u32) -> Option<f64> {
    Some(match MaterialType::try_from(material).ok()? {
        MaterialType::Linen
        | MaterialType::Wool
        | MaterialType::Pine
        | MaterialType::Bronze
        | MaterialType::Iron => 0.0,
        MaterialType::Oak | MaterialType::Brass => 0.5,
        MaterialType::Copper | MaterialType::Steel => 1.0,
        MaterialType::Mahogany => 1.5,
        MaterialType::Silver => 2.0,
        MaterialType::Gold => 3.0,
        _ => return None,
    })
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
const MAGIC_EVEN: &str = "magic 8";
const MAGIC_UNEVEN: &str = "magic 9";
/// Lists of what plain items are like.
const WORKMANSHIPS: &str = "workmanship";
const BODY_ARMOR: &str = "body armor";
const HANDS_AND_FEET: &str = "hands and feet";
const METALS: &str = "metals";
const METAL_ARMOR: &str = "metal armor";
const LEATHERS: &str = "leather";
const LEATHER_ARMOR: &str = "leather armor";
const OF_GLOVES: &str = "gloves";
const CLOTH: &str = "cloth";
const CLOTHES: &str = "clothes";
const WOOD_AND_METAL: &str = "wood and metal";
const WEAPON_COLORS: &str = "weapons";
const AXE_DAMAGE: &str = "heavy axe damage";
const AXE_VARIANCE: &str = "heavy axe variance";
const SPEAR_DAMAGE: &str = "heavy spear damage";
const SPEAR_VARIANCE: &str = "heavy spear variance";
const BONUS: &str = "bonus";
const AXE_DEFENSE: &str = "axe defense";
const SPEAR_DEFENSE: &str = "spear defense";
const CROSSBOW_FACTOR: &str = "crossbow factor";
const WAND_CONVERSION: &str = "wand mana conversion";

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
const CLOAKS: u32 = 25;
const PET_DEVICES: u32 = 26;
const SPIRITS: u32 = 27;

/// Each type's number and tier, its lists of how many mundane things there are, and of which
/// kinds, and the same for the plain and the magic items.
///
/// How many mundane there are is captured: none in 2,228 of 4,514 corpses, and one in 2,286. With type
/// 465, it was one in 294 and two in 282, while 4 had none.
///
/// There was exactly one plain item with types 453 and 459, and none with type 465. GDLE's table
/// has one or two.
///
/// There were one or two magic items with types 453 and 459, about as often. With type 465, there was one in
/// 573 of 580. GDLE's table has two or three there.
const TYPES: [(u32, u32, [[&str; 2]; 3]); 3] = [
    (
        453,
        1,
        [
            [NONE_OR_ONE, ALL_KINDS],
            [ONE, PLAIN_UNEVEN],
            [ONE_OR_TWO, MAGIC_UNEVEN],
        ],
    ),
    (
        459,
        1,
        [
            [NONE_OR_ONE, ALL_KINDS],
            [ONE, PLAIN_EVEN],
            [ONE_OR_TWO, MAGIC_EVEN],
        ],
    ),
    (
        465,
        1,
        [
            [ONE_OR_TWO, FEW_KINDS],
            [NONE, PLAIN_EVEN],
            [ONE, MAGIC_EVEN],
        ],
    ),
];

/// The lists. In the captures, 100 corpses with type 453 had 7.8 stacks of pyreals, 8.6 times
/// food or a potion, 8.6 healing kits, 8.6 lockpicks, 8.3 peas and 8.5 mana stones. Half of these
/// chances is 8.5 or 8. With type 465, it was 52.6 pyreals, 45.5 peas and 49.8 stones, and one and
/// a half times these chances is 51 and 49.5. On four of the servers, 178 of those corpses had two
/// things. In 59, both were of the same kind, so each is a roll of its own.
///
/// The kinds of plain and magic items, the workmanships and the armor levels are ACE's (`TreasureProfile_Item.cs`, `TreasureProfile_MagicItem.cs`,
/// `WorkmanshipChance.cs` and `armor_level_non_extremity.txt`), and the metals ACE World's. The
/// captures fit all of those. Of 9,371 items, 4.8%, 15.3%, 30.7%, 29.8% and 19.3% had workmanship 1 to 5.
///
/// Armor for hands and feet is ACE's too (`armor_level_extremity.txt`), and leather and cloth are ACE World's.
/// The captures fit both.
///
/// The numbers of weapons are ACE's (`Entity/Mutations/MeleeWeapons` and `MissileWeapons`), and their materials
/// ACE World's: 29% metal and 71% wood. There were only 25 Spine Glaives and 23 War Axes in the captures,
/// which is enough to see that all of theirs are in these lists, but not to see how likely each is.
/// The bonuses of Staffs are ACE's too (`Casters/caster.txt` and `weapon_defense.txt` there). Of 48 captured ones, 12,
/// 22 and 14 had 0, 1 and 2% for Mana Conversion.
const CHANCES: [(&str, u32, f32); 145] = [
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
    (MAGIC_EVEN, GEMS, 0.14),
    (MAGIC_EVEN, JEWELRY, 0.14),
    (MAGIC_EVEN, TABLEWARE, 0.125),
    (MAGIC_EVEN, WEAPONS, 0.15),
    (MAGIC_EVEN, ARMOR, 0.15),
    (MAGIC_EVEN, CLOTHING, 0.14),
    (MAGIC_EVEN, SCROLLS, 0.14),
    (MAGIC_EVEN, CLOAKS, 0.01),
    (MAGIC_EVEN, SPIRITS, 0.005),
    (MAGIC_UNEVEN, GEMS, 0.05),
    (MAGIC_UNEVEN, JEWELRY, 0.1),
    (MAGIC_UNEVEN, TABLEWARE, 0.035),
    (MAGIC_UNEVEN, WEAPONS, 0.3),
    (MAGIC_UNEVEN, ARMOR, 0.3),
    (MAGIC_UNEVEN, CLOTHING, 0.1),
    (MAGIC_UNEVEN, SCROLLS, 0.1),
    (MAGIC_UNEVEN, CLOAKS, 0.01),
    (MAGIC_UNEVEN, SPIRITS, 0.005),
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
    (HANDS_AND_FEET, 150, 0.05),
    (HANDS_AND_FEET, 160, 0.15),
    (HANDS_AND_FEET, 170, 0.15),
    (HANDS_AND_FEET, 180, 0.15),
    (HANDS_AND_FEET, 190, 0.15),
    (HANDS_AND_FEET, 200, 0.2),
    (HANDS_AND_FEET, 210, 0.1),
    (HANDS_AND_FEET, 220, 0.05),
    (LEATHERS, MaterialType::Leather as u32, 0.95),
    (LEATHERS, MaterialType::GromnieHide as u32, 0.05),
    (OF_GLOVES, MaterialType::Linen as u32, 0.375),
    (OF_GLOVES, MaterialType::Wool as u32, 0.375),
    (OF_GLOVES, MaterialType::Leather as u32, 0.238),
    (OF_GLOVES, MaterialType::GromnieHide as u32, 0.012),
    (CLOTH, MaterialType::Linen as u32, 0.5),
    (CLOTH, MaterialType::Wool as u32, 0.5),
    (METALS, MaterialType::Brass as u32, 0.15),
    (METALS, MaterialType::Bronze as u32, 0.26),
    (METALS, MaterialType::Copper as u32, 0.26),
    (METALS, MaterialType::Gold as u32, 0.01),
    (METALS, MaterialType::Iron as u32, 0.06),
    (METALS, MaterialType::Silver as u32, 0.22),
    (METALS, MaterialType::Steel as u32, 0.04),
    (WOOD_AND_METAL, MaterialType::Brass as u32, 0.0435),
    (WOOD_AND_METAL, MaterialType::Bronze as u32, 0.0754),
    (WOOD_AND_METAL, MaterialType::Copper as u32, 0.0754),
    (WOOD_AND_METAL, MaterialType::Gold as u32, 0.0029),
    (WOOD_AND_METAL, MaterialType::Iron as u32, 0.0174),
    (WOOD_AND_METAL, MaterialType::Silver as u32, 0.0638),
    (WOOD_AND_METAL, MaterialType::Steel as u32, 0.0116),
    (WOOD_AND_METAL, MaterialType::Mahogany as u32, 0.0355),
    (WOOD_AND_METAL, MaterialType::Oak as u32, 0.2343),
    (WOOD_AND_METAL, MaterialType::Pine as u32, 0.4402),
    (AXE_DAMAGE, 13, 0.03),
    (AXE_DAMAGE, 14, 0.07),
    (AXE_DAMAGE, 15, 0.1),
    (AXE_DAMAGE, 16, 0.3),
    (AXE_DAMAGE, 18, 0.15),
    (AXE_DAMAGE, 20, 0.15),
    (AXE_DAMAGE, 22, 0.1),
    (AXE_DAMAGE, 24, 0.07),
    (AXE_DAMAGE, 26, 0.03),
    (AXE_VARIANCE, 90, 0.1),
    (AXE_VARIANCE, 93, 0.2),
    (AXE_VARIANCE, 95, 0.4),
    (AXE_VARIANCE, 97, 0.2),
    (AXE_VARIANCE, 99, 0.1),
    (SPEAR_DAMAGE, 11, 0.03),
    (SPEAR_DAMAGE, 12, 0.07),
    (SPEAR_DAMAGE, 13, 0.1),
    (SPEAR_DAMAGE, 15, 0.3),
    (SPEAR_DAMAGE, 17, 0.15),
    (SPEAR_DAMAGE, 19, 0.15),
    (SPEAR_DAMAGE, 21, 0.1),
    (SPEAR_DAMAGE, 23, 0.07),
    (SPEAR_DAMAGE, 25, 0.03),
    (SPEAR_VARIANCE, 59, 0.1),
    (SPEAR_VARIANCE, 63, 0.2),
    (SPEAR_VARIANCE, 68, 0.4),
    (SPEAR_VARIANCE, 72, 0.2),
    (SPEAR_VARIANCE, 75, 0.1),
    (BONUS, 0, 0.05),
    (BONUS, 1, 0.15),
    (BONUS, 2, 0.3),
    (BONUS, 3, 0.3),
    (BONUS, 4, 0.15),
    (BONUS, 5, 0.05),
    (AXE_DEFENSE, 0, 0.5),
    (AXE_DEFENSE, 1, 0.3),
    (AXE_DEFENSE, 2, 0.15),
    (AXE_DEFENSE, 3, 0.05),
    (SPEAR_DEFENSE, 0, 0.95),
    (SPEAR_DEFENSE, 1, 0.05),
    (CROSSBOW_FACTOR, 180, 0.1),
    (CROSSBOW_FACTOR, 190, 0.1),
    (CROSSBOW_FACTOR, 200, 0.1),
    (CROSSBOW_FACTOR, 210, 0.2),
    (CROSSBOW_FACTOR, 220, 0.25),
    (CROSSBOW_FACTOR, 230, 0.15),
    (CROSSBOW_FACTOR, 240, 0.1),
    (WAND_CONVERSION, 0, 0.3),
    (WAND_CONVERSION, 1, 0.4),
    (WAND_CONVERSION, 2, 0.3),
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

/// The colors of leather armor: the shares of 1,791 captured pieces. ACE World's don't fit.
const LEATHER_COLORS: [(&[MaterialType], Palettes); 1] = [(
    &[MaterialType::Leather, MaterialType::GromnieHide],
    &[
        (1, 0.034),
        (2, 0.13),
        (3, 0.016),
        (4, 0.169),
        (5, 0.056),
        (6, 0.145),
        (7, 0.036),
        (8, 0.091),
        (9, 0.146),
        (10, 0.006),
        (11, 0.004),
        (12, 0.002),
        (13, 0.009),
        (14, 0.079),
        (18, 0.077),
    ],
)];

/// Those of clothes, whatever they're of. They're ACE World's, which the captures fit.
const COLORS_OF_CLOTHES: [(&[MaterialType], Palettes); 1] = [(
    &[
        MaterialType::Linen,
        MaterialType::Wool,
        MaterialType::Leather,
        MaterialType::GromnieHide,
    ],
    &[
        (1, 0.06),
        (2, 0.06),
        (3, 0.02),
        (4, 0.08),
        (5, 0.06),
        (6, 0.06),
        (7, 0.06),
        (8, 0.06),
        (9, 0.1),
        (10, 0.06),
        (11, 0.06),
        (12, 0.02),
        (13, 0.06),
        (14, 0.08),
        (15, 0.02),
        (16, 0.02),
        (17, 0.06),
        (18, 0.06),
    ],
)];

/// The color of weapons: in the captures, all 210 of the classes here had the one of their material. Gold
/// is ACE World's, as none of them was of that.
const COLORS_OF_WEAPONS: [(&[MaterialType], Palettes); 3] = [
    (&[MaterialType::Brass, MaterialType::Gold], &[(21, 1.0)]),
    (
        &[
            MaterialType::Silver,
            MaterialType::Iron,
            MaterialType::Steel,
        ],
        &[(20, 1.0)],
    ),
    (
        &[
            MaterialType::Bronze,
            MaterialType::Copper,
            MaterialType::Mahogany,
            MaterialType::Oak,
            MaterialType::Pine,
        ],
        &[(4, 1.0)],
    ),
];

/// The colors of all lists, each with its list, in the order of the materials and palettes.
fn colors() -> Vec<(&'static str, ColorRecord)> {
    let armor = METAL_COLORS.iter().map(|it| (METAL_ARMOR, it));
    let weapons = COLORS_OF_WEAPONS.iter().map(|it| (WEAPON_COLORS, it));
    let leather = LEATHER_COLORS.iter().map(|it| (LEATHER_ARMOR, it));
    let clothes = COLORS_OF_CLOTHES.iter().map(|it| (CLOTHES, it));
    let all = armor.chain(weapons).chain(leather).chain(clothes);
    let colors = all.flat_map(|(list, (materials, colors))| {
        materials.iter().flat_map(move |material| {
            let material = material.clone() as u32;
            colors.iter().map(move |(palette, chance)| {
                let color = ColorRecord {
                    material,
                    palette: *palette,
                    chance: *chance,
                };
                (list, color)
            })
        })
    });
    let mut colors: Vec<_> = colors.collect();
    colors.sort_by_key(|(list, color)| (*list, color.material, color.palette));
    colors
}

/// How the items of tier 1 differ: the class, the lists for its workmanship, its material, the
/// colors of that and its armor level, what its value is around, and whether it can be lighter.
///
/// What armor is worth is our own fit, not a source: see `value`. For the body, it's 2,482 times the size that
/// ACE World has for the class, which is 1.5 for a girth, 2 for leggings and 2.5 for a breastplate. For hands
/// and feet, it's 4,724 times that, which is 2 for the boots. Gloves and Shoes have no size there, so 2,950 is
/// a fit to the 34 captured ones without spells, and holds all of them.
///
/// For weapons and the Doublet, it's the usual value of the class in ACE World, see `made_value`. That doesn't
/// fit the Spine Glaive, so 360 is our own fit there, to only eight of them.
///
/// The Staffs were only of metal, and all had the usual burden. With ACE World's value, the formula holds 11 of the
/// 12 without spells.
const DETAILS: [(u32, [&str; 4], f32, u32); 12] = [
    (STUDDED_LEATHER_GIRTH, OF_LEATHER, 3723.0, 1),
    (CHAINMAIL_LEGGINGS, OF_CHAINMAIL, 4964.0, 1),
    (
        CLOTH_GLOVES,
        [WORKMANSHIPS, OF_GLOVES, CLOTHES, HANDS_AND_FEET],
        2950.0,
        1,
    ),
    (
        SHOES,
        [WORKMANSHIPS, LEATHERS, CLOTHES, HANDS_AND_FEET],
        2950.0,
        1,
    ),
    (LIGHT_CROSSBOW, OF_WEAPONS, 275.0, 1),
    (CHAINMAIL_BREASTPLATE, OF_CHAINMAIL, 6205.0, 1),
    (CHAINMAIL_GIRTH, OF_CHAINMAIL, 3723.0, 1),
    (STAFF, [WORKMANSHIPS, METALS, WEAPON_COLORS, ""], 200.0, 0),
    // All 51 in the captures had the usual burden.
    (DOUBLET, [WORKMANSHIPS, CLOTH, CLOTHES, ""], 10.0, 0),
    (
        STEEL_TOED_BOOTS,
        [WORKMANSHIPS, LEATHERS, LEATHER_ARMOR, HANDS_AND_FEET],
        9448.0,
        1,
    ),
    (WAR_AXE, OF_WEAPONS, 360.0, 1),
    (SPINE_GLAIVE, OF_WEAPONS, 360.0, 1),
];
const OF_CHAINMAIL: [&str; 4] = [WORKMANSHIPS, METALS, METAL_ARMOR, BODY_ARMOR];
const OF_LEATHER: [&str; 4] = [WORKMANSHIPS, LEATHERS, LEATHER_ARMOR, BODY_ARMOR];
const OF_WEAPONS: [&str; 4] = [WORKMANSHIPS, WOOD_AND_METAL, WEAPON_COLORS, ""];

/// The weapons among them: the lists for the damage, its variance, the bonuses for attacks and for
/// Melee Defense, the factor of a bow, and the bonus of a wand for Mana Conversion, and whether it can be
/// faster.
const WEAPON_DETAILS: [(u32, [&str; 6], u32); 4] = [
    (LIGHT_CROSSBOW, ["", "", "", BONUS, CROSSBOW_FACTOR, ""], 1),
    (STAFF, ["", "", "", BONUS, "", WAND_CONVERSION], 0),
    (
        WAR_AXE,
        [AXE_DAMAGE, AXE_VARIANCE, BONUS, AXE_DEFENSE, "", ""],
        1,
    ),
    (
        SPINE_GLAIVE,
        [SPEAR_DAMAGE, SPEAR_VARIANCE, BONUS, SPEAR_DEFENSE, "", ""],
        1,
    ),
];

/// Those that come with the server, in the order of the tiers and classes.
pub(crate) fn details() -> Vec<DetailsRecord> {
    let records = DETAILS.map(|(item, lists, worth, lighter)| {
        let [workmanships, materials, colors_of, armors] = lists;
        let some = |name: &str| (!name.is_empty()).then(|| list(name));
        let weapon = WEAPON_DETAILS.into_iter().find(|it| it.0 == item);
        let weapon = weapon.map(|(_, lists, faster)| {
            let [
                damages,
                variances,
                attacks,
                defenses,
                factors,
                mana_conversions,
            ] = lists.map(some);
            WeaponRecord {
                damages,
                variances,
                attacks,
                defenses,
                factors,
                mana_conversions,
                faster,
            }
        });
        let of_list = colors().into_iter().filter(|it| it.0 == colors_of);
        let spells_of = magic::list_of(item);
        let spells = magic::spells().into_iter().filter(|it| it.0 == spells_of);
        DetailsRecord {
            tier: 1,
            item,
            workmanships: list(workmanships),
            materials: list(materials),
            colors: (!colors_of.is_empty()).then(|| of_list.map(|it| it.1).collect()),
            armors: some(armors),
            worth,
            lighter,
            weapon,
            magic: (!spells_of.is_empty()).then(|| spells.map(|it| it.1).collect()),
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
/// Of 2,875 captured pieces of armor, 84 were Studded Leather Girths, 81 Chainmail Leggings, 78 Chainmail
/// Girths, 77 Steel Toed Boots and 70 Chainmail Breastplates. Of 2,849 weapons, 114 were Light
/// Crossbows, 55 Staffs, 25 Spine Glaives and 23 War Axes, and of 1,124 clothes, 103 Cloth Gloves, 54 Shoes and
/// 51 Doublets. Plain and magic ones count here, as they're of the same classes. The Glaives and axes are
/// few, so their real chances can easily be a fifth more or less.
///
/// TODO: The draughts, the tincture and seven kinds of food have no definition yet, and neither
/// have the other plain items: those are `NOTHING`.
const ITEMS: [(u32, u32, f32); 44] = [
    (GEMS, NOTHING, 1.0),
    (JEWELRY, NOTHING, 1.0),
    (TABLEWARE, NOTHING, 1.0),
    (WEAPONS, NOTHING, 0.92384),
    (WEAPONS, LIGHT_CROSSBOW, 0.04001),
    (WEAPONS, STAFF, 0.0193),
    (WEAPONS, WAR_AXE, 0.00807),
    (WEAPONS, SPINE_GLAIVE, 0.00878),
    (ARMOR, NOTHING, 0.86435),
    (ARMOR, STUDDED_LEATHER_GIRTH, 0.02922),
    (ARMOR, CHAINMAIL_LEGGINGS, 0.02817),
    (ARMOR, CHAINMAIL_BREASTPLATE, 0.02435),
    (ARMOR, CHAINMAIL_GIRTH, 0.02713),
    (ARMOR, STEEL_TOED_BOOTS, 0.02678),
    (CLOTHING, NOTHING, 0.81495),
    (CLOTHING, CLOTH_GLOVES, 0.09164),
    (CLOTHING, SHOES, 0.04804),
    (CLOTHING, DOUBLET, 0.04537),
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
    (CLOAKS, NOTHING, 1.0),
    (PET_DEVICES, NOTHING, 1.0),
    (SPIRITS, NOTHING, 1.0),
];

/// How many spells of level I to III the scrolls of a corpse can have, each as likely among those of its
/// level, and how likely each level is.
///
/// Both are ACE's (`ScrollSpells.cs` and `ScrollLevelChance.cs`). Its list has 270 spells, but the seven blasts and
/// seven volleys only begin at level III. In the captures, 1,677 scrolls in corpses with
/// tier 1 had 262 spells, the commonest one 14 times, and 27, 49 and 24% were of level I to III.
const SPELLS_ON_SCROLLS: [f64; 3] = [256.0, 256.0, 270.0];
const LEVELS_OF_SCROLLS: [f64; 3] = [0.25, 0.5, 0.25];

/// The scrolls of these levels that the server has. Those for portals and lifestones aren't in ACE's list,
/// and none was in a corpse.
const SCROLLS_OF_LEVEL: [&[u32]; 3] = [
    &[
        1549, 1550, 1552, 1554, 1555, 1556, 1559, 1569, 1573, 1577, 1578, 1584, 1585, 1588, 1589,
        1638, 1639, 1640, 1641, 1642, 1658, 1776, 1778, 1785, 1837, 1857, 1859, 1862, 1872, 1874,
        1879, 1880, 1885, 1887, 1891, 1894, 1895, 1896, 1898, 3725, 8920, 21302, 28002, 43286,
        43294, 43302, 43310, 43318, 43320, 43329, 43338,
    ],
    &[1782, 2702, 2782, 5998],
    &[1783, 2135, 2703, 2783, 5492, 5999],
];

/// Each scroll, and how likely it is among all of them. The others, together, are nothing.
fn scrolls() -> Vec<(u32, f32)> {
    let chances = LEVELS_OF_SCROLLS.into_iter().zip(SPELLS_ON_SCROLLS);
    let levels = SCROLLS_OF_LEVEL.into_iter().zip(chances);
    let chances = levels.flat_map(|(classes, (chance, spells))| {
        let chance = (chance / spells) as f32;
        classes.iter().map(move |class| (*class, chance))
    });
    let mut scrolls: Vec<_> = chances.collect();
    let known: f64 = scrolls.iter().map(|it| f64::from(it.1)).sum();
    scrolls.push((NOTHING, (1.0 - known) as f32));
    scrolls
}

/// All items, each with its tier.
///
/// The 647 stacks of pyreals in the captures had 5 to 50, each number about as often, as in ACE
/// (`coinRanges` in `LootGenerationFactory.cs`).
fn items() -> Vec<TreasureItemRecord> {
    let coins = TreasureItemRecord {
        tier: 1,
        kind: PYREALS,
        item: PYREAL,
        least: 5,
        most: 50,
        chance: 1.0,
    };
    let scrolls = scrolls().into_iter();
    let scrolls = scrolls.map(|(item, chance)| (SCROLLS, item, chance));
    let others = ITEMS.into_iter().chain(scrolls);
    let others = others.map(|(kind, item, chance)| TreasureItemRecord {
        tier: 1,
        kind,
        item,
        least: 1,
        most: 1,
        chance,
    });
    let mut items: Vec<_> = [coins].into_iter().chain(others).collect();
    items.sort_by_key(|it| (it.tier, it.kind, it.item));
    items
}

/// The mundane part of this treasure type, from those that come with the server.
pub(crate) fn mundane(number: u32) -> TreasureRecord {
    let known = TYPES.into_iter().find(|it| it.0 == number);
    known.map_or_else(Default::default, |(_, tier, [lists, ..])| part(tier, lists))
}

/// The same for the plain items.
pub(crate) fn plain(number: u32) -> TreasureRecord {
    let known = TYPES.into_iter().find(|it| it.0 == number);
    known.map_or_else(Default::default, |(_, tier, [_, lists, _])| {
        part(tier, lists)
    })
}

/// The same for the magic items.
pub(crate) fn magic(number: u32) -> TreasureRecord {
    let known = TYPES.into_iter().find(|it| it.0 == number);
    known.map_or_else(Default::default, |(_, tier, [.., lists])| part(tier, lists))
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
    let items = items().into_iter();
    let items = items.filter(|item| item.tier == tier && has(item.kind));
    TreasureRecord {
        amounts: list(amounts),
        items: items.collect(),
        kinds,
    }
}

/// The columns of `treasure_types`, apart from `temporary`.
const TYPE_COLUMNS: [(&str, Column); 8] = [
    ("type", Column::Number(1, u32::MAX)),
    ("tier", Column::Number(1, 8)),
    ("mundane_amounts", Column::Name),
    ("mundane_kinds", Column::Name),
    ("plain_amounts", Column::Name),
    ("plain_kinds", Column::Name),
    ("magic_amounts", Column::Name),
    ("magic_kinds", Column::Name),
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
const DETAIL_COLUMNS: [(&str, Column); 9] = [
    ("tier", Column::Number(1, 8)),
    ("item", ANY),
    ("workmanships", Column::Name),
    ("materials", Column::Name),
    ("colors", Column::Text),
    ("armors", Column::Text),
    ("worth", Column::Real(0, 1_000_000)),
    ("lighter", Column::Number(0, 1)),
    ("magic", Column::Text),
];

/// The columns of `treasure_weapons`, apart from `temporary`. A list that isn't needed is empty.
const WEAPON_COLUMNS: [(&str, Column); 9] = [
    ("tier", Column::Number(1, 8)),
    ("item", ANY),
    ("damages", Column::Text),
    ("variances", Column::Text),
    ("attacks", Column::Text),
    ("defenses", Column::Text),
    ("factors", Column::Text),
    ("mana_conversions", Column::Text),
    ("faster", Column::Number(0, 1)),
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
        "treasure_weapons",
        "treasure_spells",
    ];
    let [
        of_types,
        of_chances,
        of_items,
        of_details,
        of_colors,
        of_weapons,
        of_spells,
    ] = names.map(|it| table_name(prefix, it));
    let types = TYPES.map(|(number, tier, parts)| {
        let lists = parts.concat();
        format!("{number}, {tier}, '{}'", lists.join("', '"))
    });
    let types = table(&of_types, &TYPE_COLUMNS, 1, &types);
    let chances = CHANCES.map(|(list, result, chance)| format!("'{list}', {result}, {chance:?}"));
    let chances = table(&of_chances, &CHANCE_COLUMNS, 2, &chances);
    let rows = items().into_iter().map(|it| {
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
        let (lists, magic) = (lists.join("', '"), magic::list_of(item));
        format!("1, {item}, '{lists}', {worth:?}, {lighter}, '{magic}'")
    });
    let details = table(&of_details, &DETAIL_COLUMNS, 2, &details);
    let weapons = WEAPON_DETAILS
        .map(|(item, lists, faster)| format!("1, {item}, '{}', {faster}", lists.join("', '")));
    let weapons = table(&of_weapons, &WEAPON_COLUMNS, 2, &weapons);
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
    let rows = magic::spells().into_iter().map(|(list, it)| {
        let MagicRecord {
            slot,
            spell,
            level,
            chance,
            name,
        } = it;
        format!("'{list}', {slot}, {spell}, {level}, {chance:?}, '{name}'")
    });
    let rows = rows.collect::<Vec<_>>();
    let spells_table = table(&of_spells, &magic::COLUMNS, 3, &rows);
    // What an older version had would make the chances of a list more than 1 together.
    let known_chances = CHANCES.map(|(list, result, _)| format!("('{list}', {result})"));
    let known_chances = known_chances.join(", ");
    let known_items = items().into_iter();
    let known_items = known_items.map(|it| format!("({}, {}, {})", it.tier, it.kind, it.item));
    let known_items = known_items.collect::<Vec<_>>().join(", ");
    let known_details = DETAILS.map(|(item, ..)| format!("(1, {item})")).join(", ");
    let known_weapons = WEAPON_DETAILS.map(|(item, ..)| format!("(1, {item})"));
    let known_weapons = known_weapons.join(", ");
    let known_colors = colors().into_iter();
    let known_colors =
        known_colors.map(|(list, it)| format!("('{list}', {}, {})", it.material, it.palette));
    let known_colors = known_colors.collect::<Vec<_>>().join(", ");
    let known_spells = magic::spells().into_iter();
    let known_spells =
        known_spells.map(|(list, it)| format!("('{list}', {}, {})", it.slot, it.spell));
    let known_spells = known_spells.collect::<Vec<_>>().join(", ");
    format!(
        "{types} {chances} {items_table} {details} {weapons} {colors_table} {spells_table} DELETE FROM {of_chances} WHERE temporary = 1 AND (list, result) NOT IN (VALUES {known_chances}); DELETE FROM {of_items} WHERE temporary = 1 AND (tier, kind, item) NOT IN (VALUES {known_items}); DELETE FROM {of_details} WHERE temporary = 1 AND (tier, item) NOT IN (VALUES {known_details}); DELETE FROM {of_weapons} WHERE temporary = 1 AND (tier, item) NOT IN (VALUES {known_weapons}); DELETE FROM {of_colors} WHERE temporary = 1 AND (list, material, palette) NOT IN (VALUES {known_colors}); DELETE FROM {of_spells} WHERE temporary = 1 AND (list, slot, spell) NOT IN (VALUES {known_spells});"
    )
}

/// Selects `details`: each `DetailsRecord` as JSON, in the order of the tiers and classes.
pub fn list_details(prefix: Option<&str>) -> String {
    let [details, chances, colors, weapons, spells] = [
        "treasure_details",
        "treasure_chances",
        "treasure_colors",
        "treasure_weapons",
        "treasure_spells",
    ]
    .map(|name| table_name(prefix, name));
    let list = |column: &str| {
        format!(
            "json(CASE {column} WHEN '' THEN 'null' ELSE (SELECT json_group_array(json_object('result', r.result, 'chance', r.chance)) FROM (SELECT c.* FROM {chances} c WHERE c.list = {column} ORDER BY c.result) r) END)"
        )
    };
    let [workmanships, materials, armors] = ["d.workmanships", "d.materials", "d.armors"].map(list);
    let [
        damages,
        variances,
        attacks,
        defenses,
        factors,
        mana_conversions,
    ] = [
        "w.damages",
        "w.variances",
        "w.attacks",
        "w.defenses",
        "w.factors",
        "w.mana_conversions",
    ]
    .map(list);
    let weapon = format!(
        "json(CASE WHEN w.item IS NULL THEN 'null' ELSE json_object('damages', {damages}, 'variances', {variances}, 'attacks', {attacks}, 'defenses', {defenses}, 'factors', {factors}, 'mana_conversions', {mana_conversions}, 'faster', w.faster) END)"
    );
    let magic = format!(
        "json(CASE d.magic WHEN '' THEN 'null' ELSE (SELECT json_group_array(json_object('slot', r.slot, 'spell', r.spell, 'level', r.level, 'chance', r.chance, 'name', r.name)) FROM (SELECT s.* FROM {spells} s WHERE s.list = d.magic ORDER BY s.slot, s.spell) r) END)"
    );
    format!(
        "SELECT json_object('tier', d.tier, 'item', d.item, 'workmanships', {workmanships}, 'materials', {materials}, 'colors', json(CASE d.colors WHEN '' THEN 'null' ELSE (SELECT json_group_array(json_object('material', r.material, 'palette', r.palette, 'chance', r.chance)) FROM (SELECT c.* FROM {colors} c WHERE c.list = d.colors ORDER BY c.material, c.palette) r) END), 'armors', {armors}, 'worth', d.worth, 'lighter', d.lighter, 'weapon', {weapon}, 'magic', {magic}) AS details FROM {details} d LEFT JOIN {weapons} w ON w.tier = d.tier AND w.item = d.item ORDER BY d.tier, d.item"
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
        for it in items().into_iter().filter(|it| it.item != NOTHING) {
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
        known_details(CHAINMAIL_GIRTH)
    }

    fn known_details(class: u32) -> DetailsRecord {
        let mut details = details().into_iter();
        details.find(|it| it.item == class).unwrap()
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

    /// What such an item is like if these are the rolls.
    fn rolled(details: &DetailsRecord, looks: &ClothingTables, rolls: &[f64]) -> Values {
        let known = known();
        let details = details.details(&known[&details.item], looks, &[]).unwrap();
        let mut rolls = rolls.iter().copied();
        let values = details.roll(false, || rolls.next().unwrap()).unwrap();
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

    /// The rolls are for the workmanship, the material, the damage, its variance, both bonuses,
    /// whether it's faster and by how much, whether it's lighter and by how much, and the value.
    /// Without looks, there are none for the color.
    #[test]
    fn a_weapon_is_different_each_time() {
        let none = ClothingTables::new();
        let first = Values {
            // 240, and 0.7 x (120 + 3 x 0.5 + 40) x 10/9, rounded up
            value: Some(366),
            damage: Some(13),
            damage_variance: Some(90),
            attack: Some(0),
            melee_defense: Some(0),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            ..Values::default()
        };
        let axe = known_details(WAR_AXE);
        assert_eq!(rolled(&axe, &none, &[0.0; 9]), first);
        let last = Values {
            // 240, and 1.25 x 160 x 14/9, rounded up
            value: Some(552),
            burden: Some(760),
            damage: Some(26),
            damage_variance: Some(99),
            weapon_time: Some(58),
            attack: Some(5),
            melee_defense: Some(3),
            material: Some(MaterialType::Pine as u32),
            workmanship: Some(5),
            ..Values::default()
        };
        assert_eq!(rolled(&axe, &none, &[LAST; 11]), last);

        // A bow has a factor instead of damage, and no bonus for attacks.
        let first = Values {
            // 183.3, and 0.7 x (91.7 + 1.5 + 40) x 10/9, rounded up
            value: Some(287),
            damage_factor: Some(180),
            melee_defense: Some(0),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            ..Values::default()
        };
        let crossbow = known_details(LIGHT_CROSSBOW);
        assert_eq!(rolled(&crossbow, &none, &[0.0; 7]), first);
    }

    /// The rolls are for the workmanship, the material, both bonuses and the value. The numbers of the
    /// plain ones in the captures are all within these.
    #[test]
    fn a_staff_is_different_each_time() {
        let staff = known_details(STAFF);
        let first = Values {
            // 133.3, and 0.7 x (66.7 + 3 x 0.5 + 40) x 10/9, rounded up
            value: Some(218),
            melee_defense: Some(0),
            mana_conversion: Some(0),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            ..Values::default()
        };
        let none = ClothingTables::new();
        assert_eq!(rolled(&staff, &none, &[0.0; 5]), first);
        let last = Values {
            // 133.3, and 1.25 x (66.7 + 3 + 40) x 14/9, rounded up
            value: Some(347),
            melee_defense: Some(5),
            mana_conversion: Some(2),
            material: Some(MaterialType::Steel as u32),
            workmanship: Some(5),
            ..Values::default()
        };
        assert_eq!(rolled(&staff, &none, &[LAST; 5]), last);
    }

    /// The rolls are for the workmanship, the material, the armor level twice, whether it's lighter and by
    /// how much, and the value.
    #[test]
    fn clothes_are_different_each_time() {
        let none = ClothingTables::new();
        let ends = |class, few, many| {
            let details = known_details(class);
            let first = rolled(&details, &none, &vec![0.0; few]);
            let last = rolled(&details, &none, &vec![LAST; many]);
            [first, last].map(|it| (it.armor, it.burden, it.value.unwrap()))
        };
        // Armor for hands and feet is better than that for the body.
        let gloves = [(Some(145), None, 1652), (Some(225), Some(36), 4425)];
        assert_eq!(ends(CLOTH_GLOVES, 7, 8), gloves);
        // 6.7, and 0.7 x 38.3 x 10/9 or 1.25 x 38.3 x 14/9, rounded up
        let doublets = [(None, None, 37), (None, None, 82)];
        assert_eq!(ends(DOUBLET, 3, 3), doublets);
        // For the body, and of 2.5 times the size
        let plates = [(Some(115), None, 3475), (Some(195), Some(885), 9308)];
        assert_eq!(ends(CHAINMAIL_BREASTPLATE, 7, 8), plates);
    }

    /// Of 25 captured Spine Glaives, those that were faster than usual had 32, 33 and 34 for it, and
    /// of 91 Light Crossbows, 55 to 58.
    #[test]
    fn a_weapon_can_be_faster_than_usual() {
        let speeds = |class| {
            let faster = |roll| {
                let rolls = match class {
                    LIGHT_CROSSBOW => vec![0.0, 0.0, 0.0, 0.0, 0.5, roll, 0.0, 0.0],
                    _ => vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, roll, 0.0, 0.0],
                };
                let details = known_details(class);
                rolled(&details, &ClothingTables::new(), &rolls).weapon_time
            };
            [0.0, 0.5, LAST].map(|roll| faster(roll).unwrap())
        };
        assert_eq!(speeds(SPINE_GLAIVE), [32, 33, 34]);
        assert_eq!(speeds(LIGHT_CROSSBOW), [55, 57, 58]);
    }

    /// The color of a weapon only depends on its material: the captures show these three icons.
    #[test]
    fn each_material_gives_a_weapon_one_color() {
        let crossbow = known_details(LIGHT_CROSSBOW);
        let colors = crossbow.colors.as_ref().unwrap();
        for material in &crossbow.materials {
            let mut of_it = colors.iter().filter(|it| it.material == material.result);
            let expected = match MaterialType::try_from(material.result).unwrap() {
                MaterialType::Brass | MaterialType::Gold => 21,
                MaterialType::Silver | MaterialType::Iron | MaterialType::Steel => 20,
                _ => 4,
            };
            let color = of_it.next().unwrap();
            assert_eq!((color.palette, color.chance), (expected, 1.0));
            assert_eq!(of_it.next(), None);
        }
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
            // Without an armor level, 2,482, and 0.7 x (1,241 + 3 x 0.5 + 35) x 10/9, rounded up
            value: Some(3476),
            material: Some(MaterialType::Brass as u32),
            workmanship: Some(1),
            ..Values::default()
        };
        assert_eq!(rolled(&plain, &looks(), &[0.0; 3]), expected);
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
            let details = it.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new(), &[]);
            AllDetails::from([((1, CHAINMAIL_GIRTH), details.map(Arc::new))])
        };
        let found = |details: &AllDetails| {
            let mut treasure = plain(453).treasure().unwrap();
            treasure.weigh(&known, details);
            // One thing, armor, the girth, and what it's like
            let rolls = [0.0, 0.4, 0.96, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0];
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
        // How many of the 2,875 pieces of armor, 2,849 weapons and 1,124 clothes in the
        // captures they were
        let classes = [
            (ARMOR, STUDDED_LEATHER_GIRTH, 84.0 / 2875.0),
            (ARMOR, CHAINMAIL_LEGGINGS, 81.0 / 2875.0),
            (ARMOR, CHAINMAIL_BREASTPLATE, 70.0 / 2875.0),
            (ARMOR, CHAINMAIL_GIRTH, 78.0 / 2875.0),
            (ARMOR, STEEL_TOED_BOOTS, 77.0 / 2875.0),
            (WEAPONS, LIGHT_CROSSBOW, 114.0 / 2849.0),
            (WEAPONS, STAFF, 55.0 / 2849.0),
            (WEAPONS, SPINE_GLAIVE, 25.0 / 2849.0),
            (WEAPONS, WAR_AXE, 23.0 / 2849.0),
            (CLOTHING, CLOTH_GLOVES, 103.0 / 1124.0),
            (CLOTHING, SHOES, 54.0 / 1124.0),
            (CLOTHING, DOUBLET, 51.0 / 1124.0),
        ];
        for (number, most, clothes) in [(453, 0.2, 0.05), (459, 0.125, 0.125), (465, 0.0, 0.0)] {
            let treasure = plain(number);
            let chance = |list: &[ChanceRecord], result: u32| {
                let found = list.iter().find(|it| it.result == result);
                found.map_or(0.0, |it| it.chance)
            };
            let one = chance(&treasure.amounts, 1);
            assert_eq!(one + chance(&treasure.amounts, 0), 1.0);
            for (kind, class, share) in classes {
                let mut items = treasure.items.iter().filter(|it| it.item == class);
                let item = items.next().unwrap();
                assert_eq!(item.kind, kind);
                let all = one * chance(&treasure.kinds, kind) * item.chance;
                let of_kind = if kind == CLOTHING { clothes } else { most };
                let expected: f32 = of_kind * share;
                assert!((all - expected).abs() < 0.000_01, "{number}: {class} {all}");
            }
        }
    }

    /// The kinds are those of the plain items, and so are the classes of each. What has no spells here, such as a
    /// Spine Glaive, isn't there. Scrolls are, as they are.
    #[test]
    fn a_magic_item_has_spells() {
        let known = known();
        let spells = crate::spells::temporary();
        let details = details().into_iter().map(|it| {
            let details = it.details(&known[&it.item], &ClothingTables::new(), &spells);
            ((it.tier, it.item), details.map(Arc::new))
        });
        let details: AllDetails = details.collect();
        let mut treasure = magic(465).magic().unwrap();
        treasure.weigh(&known, &details);
        let found = |kind: f64, item: f64, then: f64| {
            let mut rolls = [0.0, kind, item].into_iter().chain(repeat(then));
            let left = treasure.roll(|| rolls.next().unwrap());
            let one = left.first().map(|(it, _)| (it.class, it.own.clone()));
            one.map(|(class, own)| (class, own.map(|it| it.values().own_spells.clone())))
        };
        const WEAPON: f64 = 0.41;
        let crossbow = Some((LIGHT_CROSSBOW, Some(Some(vec![1612]))));
        assert_eq!(found(WEAPON, 0.95, 0.5), crossbow);
        assert_eq!(found(WEAPON, 0.999, 0.5), None);
        assert_eq!(found(0.56, 0.99, 0.5), None); // Boots
        let scroll = found(0.85, 0.5, 0.5);
        assert_eq!(scroll, None); // One that the server lacks
        let (class, own) = found(0.85, LAST, 0.5).unwrap();
        assert!(known[&class].teaches().is_some() && own.is_none());
    }

    /// A scroll is as its definition says, so it has the value that all of its level had in the captures.
    #[test]
    fn scrolls_are_as_likely_as_in_retail() {
        let known = known();
        let treasure = plain(453);
        let of_kind = |it: &&TreasureItemRecord| it.kind == SCROLLS;
        let scrolls: Vec<_> = treasure.items.iter().filter(of_kind).collect();
        for (level, value) in [1, 5, 20].into_iter().enumerate() {
            let of_level = scrolls.iter().filter(|it| {
                let scroll = known.get(&it.item);
                scroll.is_some_and(|scroll| scroll.value == value)
            });
            let of_level: Vec<_> = of_level.collect();
            assert_eq!(of_level.len(), [51, 4, 6][level]);
            for it in of_level {
                assert!(known[&it.item].teaches().is_some(), "{}", it.item);
                assert_eq!(it.chance, [0.25 / 256.0, 0.5 / 256.0, 0.25 / 270.0][level]);
            }
        }
        assert_eq!((scrolls.len(), scrolls[0].item), (62, NOTHING));
        // The others that the server has are for lifestones and portals, and none was in a corpse.
        let of_these_levels =
            |it: &&Arc<Definition>| it.teaches().is_some() && [1, 5, 20].contains(&it.value);
        let others = known.values().filter(of_these_levels).map(|it| it.class);
        let mut others: Vec<_> = others
            .filter(|class| scrolls.iter().all(|it| it.item != *class))
            .collect();
        others.sort_unstable();
        assert_eq!(others, [1564, 2903, 20618, 20620, 20621]);
        // One in 79 corpses of a skulker: 20% of them have a scroll, and 6.3% of these are here.
        assert!((0.2 * (1.0 - scrolls[0].chance) - 0.01263).abs() < 0.0001);
        assert!(treasure.treasure().is_some());
    }

    /// All items that come with the server can be made, and each has details if it has a
    /// workmanship.
    #[test]
    fn details_make_sense() {
        let known = known();
        for it in details() {
            let details = it.details(&known[&it.item], &ClothingTables::new(), &[]);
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
            let details = bad.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new(), &[]);
            assert_eq!(details, None, "change {i}");
        }
        let axe = known_details(WAR_AXE);
        let changes: [fn(&mut WeaponRecord); 8] = [
            |it| it.damages.as_mut().unwrap().clear(),
            |it| it.damages.as_mut().unwrap()[0].result = MAX_DAMAGE + 1,
            |it| it.variances.as_mut().unwrap()[0].result = 101,
            |it| it.attacks.as_mut().unwrap()[0].result = MAX_BONUS + 1,
            |it| it.defenses.as_mut().unwrap()[0].chance = 0.9,
            |it| it.factors = Some(vec![]),
            |it| it.mana_conversions = Some(list(WAND_CONVERSION)), // Only for wands
            |it| it.faster = 2,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = axe.clone();
            change(bad.weapon.as_mut().unwrap());
            let details = bad.details(&known[&WAR_AXE], &ClothingTables::new(), &[]);
            assert_eq!(details, None, "change {i}");
        }
        // Nobody knows what weapons and clothes of this are worth, but for armor it doesn't matter.
        for (class, is_known) in [(WAR_AXE, false), (DOUBLET, false), (CLOTH_GLOVES, true)] {
            let mut silk = known_details(class);
            silk.colors = None;
            silk.materials[0].result = MaterialType::Silk as u32;
            let details = silk.details(&known[&class], &ClothingTables::new(), &[]);
            assert_eq!(details.is_some(), is_known, "{class}");
        }
        let staff = known_details(STAFF);
        let changes: [fn(&mut WeaponRecord); 2] = [
            |it| it.mana_conversions.as_mut().unwrap()[0].result = MAX_BONUS + 1,
            |it| it.faster = 1, // It has no speed
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut bad = staff.clone();
            change(bad.weapon.as_mut().unwrap());
            let details = bad.details(&known[&STAFF], &ClothingTables::new(), &[]);
            assert_eq!(details, None, "change {i}");
        }
        // Armor is no weapon.
        let details = axe.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new(), &[]);
        assert_eq!(details, None);
        // That's how to take a material out, as deleted rows come back.
        let mut no_brass = girth.clone();
        (no_brass.materials[0].chance, no_brass.materials[1].chance) = (0.0, 0.41);
        no_brass.colors.as_mut().unwrap().drain(..8);
        let details = no_brass.details(&known[&CHAINMAIL_GIRTH], &ClothingTables::new(), &[]);
        assert!(details.is_some());
        // Lead Peas are in stacks, whose items are all the same.
        let peas = girth.details(&known[&8329], &ClothingTables::new(), &[]);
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
