//! Spells: which ones there are, the spellbook of a character, and its spell bars.
//!
//! The table `spells` in the world database has the spells. Clients have their
//! names, icons and texts themselves, and only get their numbers.
//!
//! `connection::scrolls` has learning them, and `connection::casting` casting them.

use std::collections::BTreeSet;

use asheron_rs::enums::{
    AttributeId, Command, CurVitalId, EnchantmentTypeFlags, ItemType, PropertyFloat, PropertyInt,
    SkillAdvancementClass, SkillId, SpellBookFilterOptions, SpellCategory,
};
use serde::{Deserialize, Serialize};

use crate::bolts;
use crate::combat::{rated, rating_factor};
use crate::components::{self, Scarab};
use crate::emotes::Pose;
use crate::enchantments::Change;
use crate::experience::{CharacterStats, find_vital};
use crate::items::Definition;
use crate::npcs::{ANY, Column, table, table_name};
use crate::skills::{self, Skills};

/// How many spell bars there are, as in the client.
pub const BARS: usize = 8;

/// A spell as it's stored: a row of `spells`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SpellRecord {
    /// Its number in the client's spell table.
    pub id: u16,
    /// Players read this in the texts about casting it. In the spellbook, clients show
    /// their own names.
    pub name: String,
    /// The number of the skill that it belongs to.
    pub skill: u32,
    /// How far a new character has to have trained that skill to know the spell,
    /// as in `SkillAdvancementClass`: 2 is trained, 3 is specialized.
    pub training: u32,
    /// Where it is on a new character's first spell bar, compared to others. 0 is
    /// for spells that no new character knows.
    pub place: u32,
    /// `SpellEffect`: 0 is for spells that nobody can cast yet. Then the rest means
    /// nothing, apart from what it changes if an item has the spell.
    pub effect: u32,
    pub mana: u32,
    /// How much more it takes for each piece of armor or clothes and each shield that its target
    /// wears, if that's a player: `ManaMod` in ACE.
    pub mana_per_piece: u32,
    /// How likely a component is used up, at most: see `burns`.
    pub loss: f32,
    /// The scarab that it takes, by its number in the client's table of components: 1 is for
    /// lead. It says how many tapers the spell takes, too, which gesture comes first, and how
    /// strong the effect looks: see `components`. 0 is for spells that nobody can cast.
    pub scarab: u32,
    /// The scarab that it takes besides, in the same way: 110 is for diamond. Its gesture is the
    /// second one. 0 for none.
    pub second_scarab: u32,
    /// How many Chorizites it takes.
    pub chorizite: u32,
    /// 1 if casting it begins with the spell's own gesture, whatever the scarab. That's the flag
    /// 0x4000 in the client's spell table, and `FastCast` in ACE's `SpellFlags`. 0 for others.
    pub quick: u32,
    /// How hard it is to cast.
    pub power: u32,
    /// From how far away, in meters.
    pub range: f32,
    /// How much farther for each point of the caster's skill.
    pub range_per_skill: f32,
    /// What the caster says.
    pub words: String,
    /// The number of the caster's gesture, as in `Command`. Harder spells have another before
    /// it, which depends on the scarab, unless they're `quick`.
    pub gesture: u32,
    /// How many seconds after the gesture began the spell works, and how many more
    /// it takes until the next one.
    pub lands: f32,
    pub recovers: f32,
    /// The number of ACE's `PlayScript` for what everyone sees on the target.
    pub script: u32,
    /// How many points it gives or takes. If it moves them from one vital to another, the
    /// second is the limit for both what one loses and what the other gets. If it dispels
    /// others, it's how many of them, and 0 for all.
    pub least: u32,
    pub most: u32,
    /// If it dispels others: the number of the skill that these belong to, or 0 for any, and the
    /// `power` that they can have at most.
    pub dispels: u32,
    pub dispel_limit: u32,
    /// 1 if it also ends those that do good. 0 for others.
    pub ends_good: u32,
    /// `CurVitalId`: which vital of the caster gets something, and which one it's taken
    /// from. 0 for spells that don't need this.
    pub vital: u32,
    pub from_vital: u32,
    /// If it moves points: which part of the vital it takes, and how much of that the
    /// other gets.
    pub share: f32,
    pub returns: f32,
    /// If it throws a bolt: the number of the bolt's definition.
    pub bolt: u32,
    /// How many of them it throws, if that's more than one: see `Bolt::volley`.
    pub bolts: u32,
    /// How many degrees there are between the outer ones, or 0 if they fly side by side.
    pub spread: u32,
    /// If it lasts: which spells don't work at the same time, as in `SpellCategory`.
    pub category: u16,
    /// For how many seconds.
    pub lasts: u32,
    /// What it changes, as in `EnchantmentTypeFlags`. For a skill, `stat_key` is its
    /// number, for an attribute that of `AttributeId`, for the damage and the speed of a weapon
    /// and how hard a lock is to pick, that of `PropertyInt`, such as `WeaponAuraDamage`, and for
    /// what a weapon adds to attacks and Melee Defense, what a wand adds to spells and Mana
    /// Conversion, a resistance, how fast health comes back or how much experience someone earns,
    /// that of `PropertyFloat`.
    pub stat: u32,
    pub stat_key: u32,
    /// How much it adds, or takes if it's below 0. Or what it multiplies by. For experience,
    /// attacks, Melee Defense and what a wand adds to spells, 0.04 is 4% more. For the speed of a
    /// weapon, it's how much time it takes off.
    pub points: f32,
}

/// What a spell does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpellEffect {
    /// Gives the caster health, stamina or mana.
    RestoreSelf = 1,
    /// Takes health from someone else.
    Harm = 2,
    /// The same, and gives it to the caster.
    DrainHealth = 3,
    /// Throws a bolt that hurts someone else.
    Bolt = 4,
    /// Changes one of the caster's skills or attributes, their weapons, their
    /// armor, what one kind of damage does to them, or how fast their health comes back, for
    /// some time.
    EnchantSelf = 5,
    /// Changes the last three for someone else, or their Strength or Magic Defense.
    EnchantOther = 6,
    /// Turns one of the caster's vitals into another.
    MoveOwn = 7,
    /// Gives a player health, stamina or mana.
    RestoreOther = 8,
    /// Changes the same for a player as `EnchantSelf` does for the caster.
    StrengthenOther = 9,
    /// Takes stamina from a player and gives it to the caster. Only monsters can cast it.
    DrainStamina = 10,
    /// Ties the caster to a lifestone.
    TieLifestone = 11,
    /// Takes the caster to the lifestone that they're tied to.
    RecallLifestone = 12,
    /// Ties the caster to a portal. They can have two such ties.
    TieFirstPortal = 13,
    TieSecondPortal = 14,
    /// Takes the caster to where the portal of that tie leads.
    RecallFirstPortal = 15,
    RecallSecondPortal = 16,
    /// Takes the caster to where the portal leads that they went through last.
    RecallLastPortal = 17,
    /// Opens a gateway in front of the caster for as long as `lasts` says, which leads where
    /// the portal of that tie does.
    SummonFirstPortal = 18,
    SummonSecondPortal = 19,
    /// Changes how hard the lock of a door or a chest is to pick, for some time.
    EnchantLock = 20,
    /// Changes how well items protect whoever wears them, for some time: all that the caster
    /// wears, one item of the caster or on the ground, or the shield of another player.
    EnchantArmor = 21,
    /// Makes an item worse for some time: the shield, weapon or wand in the hands of someone else, or
    /// a single item of the caster or on the ground.
    HarmItem = 22,
    /// Ends spells on the caster: those that do them no good, or all.
    DispelSelf = 23,
    /// The same for a player.
    DispelOther = 24,
}

/// The number of the last `SpellEffect`.
pub(crate) const LAST_EFFECT: u32 = SpellEffect::DispelOther as u32;

/// `AttribUpRed`, `AttribDownRed`, `AttribUpOrange`, `AttribUpYellow`, `AttribUpGreen`,
/// `AttribUpBlue`, `AttribUpPurple`, `SkillUpYellow`, `SkillDownYellow`, `SkillUpBlue`,
/// `HealthUpRed`, `HealthDownRed`, `HealthUpYellow`, `HealthDownYellow`, `RegenUpRed`, `RegenDownRed`,
/// `ShieldUpRed`, `ShieldDownRed`, `ShieldUpYellow`, `ShieldUpGrey`, `ShieldDownGrey`, `EnchantUpRed`,
/// `EnchantUpOrange`, `EnchantUpYellow`, `EnchantUpGreen`, `EnchantUpPurple`,
/// `EnchantDownOrange`, `SwapHealth_Red_To_Blue`, `SwapHealth_Yellow_To_Red`,
/// `SwapHealth_Yellow_To_Blue`, `EnchantUpWhite`, `EnchantDownRed`, `EnchantDownYellow` and
/// `EnchantDownWhite` in ACE's `PlayScript`. asheron-rs has no names for these.
const ATTRIBUTE_UP_RED: u32 = 0x06;
const ATTRIBUTE_DOWN_RED: u32 = 0x07;
const ATTRIBUTE_UP_ORANGE: u32 = 0x08;
const ATTRIBUTE_UP_YELLOW: u32 = 0x0A;
const ATTRIBUTE_UP_GREEN: u32 = 0x0C;
const ATTRIBUTE_UP_BLUE: u32 = 0x0E;
const ATTRIBUTE_UP_PURPLE: u32 = 0x10;
const SKILL_UP_YELLOW: u32 = 0x16;
const SKILL_DOWN_YELLOW: u32 = 0x17;
const SKILL_UP_BLUE: u32 = 0x1A;
const HEALTH_UP: u32 = 0x1F;
const HEALTH_DOWN: u32 = 0x20;
const STAMINA_UP: u32 = 0x23;
const STAMINA_DOWN: u32 = 0x24;
const REGENERATION_UP_RED: u32 = 0x25;
const REGENERATION_DOWN_RED: u32 = 0x26;
const SHIELD_UP_RED: u32 = 0x2B;
const SHIELD_DOWN_RED: u32 = 0x2C;
const SHIELD_UP_YELLOW: u32 = 0x2F;
const SHIELD_UP_GREY: u32 = 0x37;
const SHIELD_DOWN_GREY: u32 = 0x38;
const ENCHANT_UP_RED: u32 = 0x39;
const ENCHANT_UP_ORANGE: u32 = 0x3B;
const ENCHANT_DOWN_ORANGE: u32 = 0x3C;
const ENCHANT_UP_YELLOW: u32 = 0x3D;
const ENCHANT_UP_GREEN: u32 = 0x3F;
const ENCHANT_UP_PURPLE: u32 = 0x43;
const HEALTH_TO_MANA: u32 = 0x4A;
const STAMINA_TO_HEALTH: u32 = 0x4B;
const STAMINA_TO_MANA: u32 = 0x4C;
const ENCHANT_UP_WHITE: u32 = 0x8E;
const ENCHANT_DOWN_RED: u32 = 0x3A;
const ENCHANT_DOWN_YELLOW: u32 = 0x3E;
const ENCHANT_DOWN_WHITE: u32 = 0x8F;
/// `HealthDownVoid` there. Everyone near also sees it at each tick of a curse.
pub(crate) const HEALTH_DOWN_VOID: u32 = 0xA7;
/// `RegenDownVoid` and `SkillDownVoid` there.
const HEAL_DOWN_VOID: u32 = 0xA8;
const DAMAGE_DOWN_VOID: u32 = 0xA9;
/// `DispelLife` and `DispelCreature` there.
const DISPEL_LIFE: u32 = 0x92;
const DISPEL_CREATURE: u32 = 0x93;
const DISPEL_ALL: u32 = 0x94;

/// The longest that a gesture and the time after it can take, in seconds.
const LONGEST: i32 = 10;
/// How far away the target of any spell can be, in meters: ACE's
/// `MaxRadarRange_Outdoors`.
const FARTHEST: i32 = 75;
/// How many bolts a spell can throw at once. Corruption VII and VIII had as many in the captures.
const MOST_BOLTS: u32 = 5;
/// How far apart the outer ones can fly, in degrees. TODO: Rings have 360, but work differently.
const WIDEST: u32 = 180;
const BLOOD_DRINKER: u16 = 35;
/// Impenetrability II, which makes an item's armor better while someone wears it.
const IMPENETRABILITY: u16 = 1482;
/// How many of the spells in `temporary` a new character can know. They come first.
const STARTING: u32 = 27;
/// How much a spell can do at most.
const MOST: u32 = 10_000;
/// How long a spell can last, in seconds: a day.
const MAX_LASTS: u32 = 86_400;

impl SpellEffect {
    /// Whether it's for the caster alone.
    pub(crate) fn is_for_self(self) -> bool {
        matches!(
            self,
            Self::RestoreSelf
                | Self::EnchantSelf
                | Self::MoveOwn
                | Self::DispelSelf
                | Self::RecallLifestone
                | Self::RecallFirstPortal
                | Self::RecallSecondPortal
                | Self::RecallLastPortal
                | Self::SummonFirstPortal
                | Self::SummonSecondPortal
        )
    }

    /// Whether it ends other spells.
    pub(crate) fn dispels(self) -> bool {
        matches!(self, Self::DispelSelf | Self::DispelOther)
    }

    /// Whether it ties the caster to its target.
    pub(crate) fn is_tie(self) -> bool {
        matches!(
            self,
            Self::TieLifestone | Self::TieFirstPortal | Self::TieSecondPortal
        )
    }

    /// Whether it's for things such as doors and portals, and not for creatures.
    pub(crate) fn is_for_objects(self) -> bool {
        self.is_tie() || self == Self::EnchantLock
    }

    /// Whether it's for items that someone holds or carries.
    pub(crate) fn is_for_items(self) -> bool {
        matches!(self, Self::EnchantArmor | Self::HarmItem)
    }

    /// Whether it does any player good.
    pub(crate) fn helps_others(self) -> bool {
        matches!(
            self,
            Self::RestoreOther | Self::StrengthenOther | Self::EnchantArmor | Self::DispelOther
        )
    }
}

impl SpellRecord {
    /// What casting it does, and how that looks. `None` if no player can cast it.
    pub(crate) fn effect(&self) -> Option<(SpellEffect, Pose)> {
        // Nobody has the components for others.
        let effect = self.does();
        let effect = effect.filter(|_| components::needed(self).is_some())?;
        Some((effect, Pose::casting(self.gesture)?))
    }

    /// What it does, also if only items cast it. `None` if that doesn't work yet.
    pub(crate) fn does(&self) -> Option<SpellEffect> {
        use SpellEffect::{
            Bolt, DispelOther, DispelSelf, DrainHealth, DrainStamina, EnchantArmor, EnchantLock,
            EnchantOther, EnchantSelf, Harm, HarmItem, MoveOwn, RecallFirstPortal,
            RecallLastPortal, RecallLifestone, RecallSecondPortal, RestoreOther, RestoreSelf,
            StrengthenOther, SummonFirstPortal, SummonSecondPortal, TieFirstPortal, TieLifestone,
            TieSecondPortal,
        };
        let effects = [
            RestoreSelf,
            Harm,
            DrainHealth,
            Bolt,
            EnchantSelf,
            EnchantOther,
            MoveOwn,
            RestoreOther,
            StrengthenOther,
            TieLifestone,
            RecallLifestone,
            TieFirstPortal,
            TieSecondPortal,
            RecallFirstPortal,
            RecallSecondPortal,
            RecallLastPortal,
            SummonFirstPortal,
            SummonSecondPortal,
            EnchantLock,
            EnchantArmor,
            HarmItem,
            DispelSelf,
            DispelOther,
        ];
        let effect = effects.into_iter().find(|it| *it as u32 == self.effect)?;
        let is_complete = match effect {
            Bolt => self.bolt().is_some(),
            EnchantSelf | StrengthenOther => {
                let change = self.change();
                let is_known = change.is_of_skill()
                    || change.is_of_attribute()
                    || change.is_of_weapon()
                    || change.is_of_toughness();
                is_known && self.lasts > 0
            }
            EnchantOther => self.change().works_on_monsters() && self.lasts > 0,
            EnchantLock => self.change().is_of_lock() && self.lasts > 0,
            EnchantArmor => self.change().is_of_protection() && self.lasts > 0,
            HarmItem => {
                let change = self.change();
                let is_known = change.is_of_protection()
                    || change.is_of_item_damage()
                    || change.is_of_item_defense();
                is_known && self.lasts > 0
            }
            RestoreSelf | RestoreOther => find_vital(self.vital).is_some(),
            MoveOwn => self.vital != self.from_vital && self.moves().is_some(),
            Harm | DrainHealth | DispelSelf | DispelOther => true,
            TieLifestone | TieFirstPortal | TieSecondPortal => true,
            RecallLifestone | RecallFirstPortal | RecallSecondPortal | RecallLastPortal => true,
            SummonFirstPortal | SummonSecondPortal => self.lasts > 0,
            DrainStamina => false,
        };
        is_complete.then_some(effect)
    }

    /// Whether a spell for items is for one like this. As in ACE, those that change what a
    /// weapon does for the Melee Defense also work on wands.
    pub(crate) fn fits(&self, item: &Definition) -> bool {
        let change = self.change();
        if change.is_of_protection() {
            return item.is_vestment();
        }
        let is_wand = item.kind & ItemType::CASTER.bits() != 0;
        item.is_weapon() || is_wand && change.is_of_item_defense()
    }

    pub(crate) fn scarab(&self) -> Option<&'static Scarab> {
        Scarab::find(self.scarab)
    }

    /// The gestures before the spell's own, one for each scarab, and how long they take, in
    /// seconds. Spells of level I and quick ones have none. In the captures, 18,139 spells of level
    /// VIII with the gesture of Focus Self came without it, and 24 with it.
    pub(crate) fn power_ups(&self) -> Vec<(Pose, f32)> {
        let scarabs = [self.scarab(), Scarab::find(self.second_scarab)];
        let scarabs = scarabs.into_iter().flatten().filter(|_| self.quick == 0);
        scarabs.filter_map(Scarab::power_up).collect()
    }

    /// What a player reads who can't learn it from a scroll (ACE's `CanReadScroll` in
    /// `Player_Skills.cs`). `None` if they can. The easiest spells and those of levels VII and
    /// VIII are for everyone.
    ///
    /// The first text is from the captures, where it came 104 times. The other is ACE's.
    pub(crate) fn why_not_learn(&self, stats: &CharacterStats) -> Option<String> {
        if !(50..300).contains(&self.power) {
            return None;
        }
        let skill = skills::info(self.skill)?;
        match stats.skill_level(skill) {
            Some(level) if level >= self.power - 50 => None,
            Some(_) => Some(format!(
                "You are not skilled enough in {} to learn this spell.",
                skill.name
            )),
            None => Some(format!("You are not trained in {}!", skill.name)),
        }
    }

    /// Whether it takes stamina from a player for a monster.
    pub(crate) fn drains_stamina(&self) -> bool {
        self.effect == SpellEffect::DrainStamina as u32
    }

    /// Whether it does any player good: `SpellEffect::helps_others`.
    pub(crate) fn helps_others(&self) -> bool {
        self.does().is_some_and(SpellEffect::helps_others)
    }

    /// The bolt that it throws, if it does that.
    pub(crate) fn bolt(&self) -> Option<&'static bolts::Bolt> {
        bolts::Bolt::find(self.bolt)
    }

    /// How strong the effects of its bolt are when that starts and hits something, or its
    /// effect on the caster, from 0 to 1. It depends on the level: `GetProjectileScriptIntensity`
    /// in ACE's `SpellProjectile.cs`. The bolts in the captures have just these values.
    pub(crate) fn intensity(&self) -> f32 {
        self.scarab().map_or(0.0, |scarab| scarab.intensity)
    }

    /// What it changes while it lasts.
    pub(crate) fn change(&self) -> Change {
        Change {
            kind: self.stat,
            key: self.stat_key,
            points: self.points,
        }
    }

    /// The vital that it takes from, and the one that gets it, as in `find_vital`.
    pub(crate) fn moves(&self) -> Option<[(usize, &'static str); 2]> {
        Some([find_vital(self.from_vital)?, find_vital(self.vital)?])
    }

    /// How far away the target can be for someone with this much skill, in meters (ACE's
    /// `IsInRange` in `Player_Magic.cs`).
    pub(crate) fn reach(&self, skill: u32) -> f32 {
        (self.range + skill as f32 * self.range_per_skill).min(FARTHEST as f32)
    }

    /// Twice what a critical hit adds if the caster's wand has this `blow` (`Stack::blow`): that many
    /// times the spell's most, or its least between players. That Crippling Blow only multiplies
    /// this part is from ACE (`SpellProjectile.cs`).
    pub(crate) fn critical(&self, is_between_players: bool, blow: f32) -> u32 {
        let whole = match is_between_players {
            true => self.least,
            false => self.most,
        };
        // An `f32` like 5 / 3 can be a bit less than that.
        (f64::from(whole) * f64::from(blow) * (1.0 + 1e-6)) as u32
    }

    /// The points of health that a bolt takes. The caster's wand multiplies it by `boost`, and a
    /// critical hit adds half of `critical`: see the method with that name
    /// (ACE's `CalculateDamage` in `SpellProjectile.cs`). Then the caster's damage rating raises
    /// it, and the target's `resistance` leaves some of it.
    ///
    /// The first two are rounded down, and the last to the nearest number. In the captures, all
    /// 13,363 hits of level VII by two characters fit that, and all 75 values that it gives came
    /// up in each of the four captures. ACE differs in three ways:
    ///
    /// - It only rounds once.
    /// - It adds 1 / 1000 of `least` for each point of skill beyond the spell's power. But
    ///   characters with a skill of 434 and 494 did just the same.
    /// - Its wands multiply what a critical hit adds. But 712 of 713 critical hits in those
    ///   captures only fit without that.
    pub(crate) fn damage(
        &self,
        roll: f64,
        critical: u32,
        boost: f32,
        rating: i32,
        resistance: f32,
    ) -> u32 {
        // An `f32` like 1.02 can be a bit less than that.
        let boosted = f64::from(self.points(roll)) * f64::from(boost) * (1.0 + 1e-6);
        let rated = rated(boosted as u32 + critical / 2, rating);
        (f64::from(rated) * f64::from(resistance)).round() as u32
    }

    /// The same for a monster's bolt. The captures don't show how those are rounded, so it's as in
    /// ACE: once, to the nearest number.
    pub(crate) fn damage_by_monster(
        &self,
        roll: f64,
        critical: u32,
        rating: i32,
        resistance: f32,
    ) -> u32 {
        let whole = f64::from(self.points(roll)) + 0.5 * f64::from(critical);
        (whole * f64::from(rating_factor(rating)) * f64::from(resistance)).round() as u32
    }

    /// The curse that a bolt of it brings. Skill beyond the spell's power adds to it, and `boost`
    /// is what the caster's wand multiplies it by (`CalculateDotEnchantment_StatModValue` in ACE's
    /// `WorldObject_Magic.cs`). The skill fits the captures.
    pub(crate) fn thrown_curse(&self, skill: u32, boost: f32) -> Self {
        let spare = skill.saturating_sub(self.power) as f32;
        Self {
            points: self.points * (1.0 + spare / 1000.0) * boost,
            ..self.clone()
        }
    }

    /// How likely someone with this much skill is to cast it (ACE's
    /// `GetCastingPreCheckStatus` in `Player_Magic.cs`). 0 is for the untrained.
    pub(crate) fn chance(&self, skill: u32) -> f64 {
        if skill == 0 || skill.saturating_add(50) < self.power {
            return 0.0;
        }
        skills::magic_chance(skill, self.power)
    }

    /// The points that it gives or takes this time.
    pub(crate) fn points(&self, roll: f64) -> u32 {
        let more = f64::from(self.most.saturating_sub(self.least)) + 1.0;
        self.least + (roll * more) as u32
    }

    /// How much a vital that has `points` loses, and how much another gets that misses
    /// `missing` (ACE's `HandleCastSpell_Transfer` in `WorldObject_Magic.cs`). Nobody loses
    /// more than the other can use.
    ///
    /// The rounding isn't ACE's, but fits 327 of 327 captured spells of level I that turned
    /// one of the caster's vitals into another: half a point more is lost, but not gained,
    /// and if there isn't room for everything, the loss is rounded down. No capture shows
    /// what both sides of Drain Health Other had, so its loss is rounded as in ACE.
    pub(crate) fn moved(&self, points: u32, missing: u32) -> [u32; 2] {
        let limit = f64::from(self.most);
        let taken = (f64::from(points) * f64::from(self.share)).round();
        let taken = taken.min(limit);
        let gained = (taken * f64::from(self.returns) - 0.5).ceil().max(0.0);
        let room = f64::from(missing).min(limit);
        if gained <= room {
            return [taken as u32, gained as u32];
        }
        let taken = taken * room / gained;
        let taken = match self.effect == SpellEffect::MoveOwn as u32 {
            true => taken.floor(),
            false => taken.round(),
        };
        [taken as u32, room as u32]
    }
}

/// What a character knows, and how the player arranged it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spellbook {
    known: BTreeSet<u16>,
    /// Each has a spell at most once.
    bars: [Vec<u16>; BARS],
    /// The bits of `SpellBookFilterOptions`: what the client's list shows.
    filter: u32,
}

/// Knows nothing. The list would show everything, as for retail's new characters.
impl Default for Spellbook {
    fn default() -> Self {
        Self {
            known: BTreeSet::new(),
            bars: Default::default(),
            filter: SpellBookFilterOptions::all().bits(),
        }
    }
}

impl Spellbook {
    /// What a new character with these skills gets. Retail put the spells on the
    /// first bar too.
    pub(crate) fn starting(skills: &Skills, mut spells: Vec<SpellRecord>) -> Self {
        spells.retain(|spell| {
            let skill = skills.get(spell.skill);
            spell.place > 0 && skill.is_some_and(|skill| skill.class() >= spell.training)
        });
        spells.sort_by_key(|spell| (spell.place, spell.id));
        let spells: Vec<u16> = spells.iter().map(|spell| spell.id).collect();
        let mut book = Self {
            known: spells.iter().copied().collect(),
            ..Self::default()
        };
        book.bars[0] = spells;
        book
    }

    /// In the order of their numbers.
    pub fn known(&self) -> &BTreeSet<u16> {
        &self.known
    }

    /// Returns whether that's new. It isn't on any bar then.
    pub fn learn(&mut self, spell: u16) -> bool {
        self.known.insert(spell)
    }

    pub(crate) fn bars(&self) -> &[Vec<u16>; BARS] {
        &self.bars
    }

    pub(crate) fn filter(&self) -> SpellBookFilterOptions {
        SpellBookFilterOptions::from_bits_truncate(self.filter)
    }

    /// Take a spell off a bar if it's there, then put it before the one that's at
    /// `index`, or at the end. Does nothing without such a bar, or if the character
    /// doesn't know the spell.
    pub(crate) fn add_to_bar(&mut self, bar: usize, index: usize, spell: u16) {
        if !self.known.contains(&spell) {
            return;
        }
        self.remove_from_bar(bar, spell);
        if let Some(bar) = self.bars.get_mut(bar) {
            bar.insert(index.min(bar.len()), spell);
        }
    }

    pub(crate) fn remove_from_bar(&mut self, bar: usize, spell: u16) {
        if let Some(bar) = self.bars.get_mut(bar) {
            bar.retain(|other| *other != spell);
        }
    }

    /// Choose what the client's list shows.
    pub(crate) fn show(&mut self, filter: SpellBookFilterOptions) {
        self.filter = (filter & SpellBookFilterOptions::all()).bits();
    }
}

/// TODO: These are temporary, until there's data for all spells.
///
/// They're what new characters on retail servers knew who had trained one of these
/// schools, in this order on their first spell bar: 38 logins in captures from
/// January 2017. ACE has the same spells for each (`starterGear.json`, 5929bee4).
/// Those of Void Magic are from four new characters, two of whom had specialized it.
/// Item Enchantment had some too. Those without a `place` aren't among them:
/// they have to be learned from their scrolls, or no player can cast them. The latter are those
/// of level II up to Drain Stamina Other I: only monsters cast that and the two bolts, and only
/// items have the others, but players can cast Focus Self II too. Flame Blast and Flame Volley are the
/// examples for blasts and volleys, which begin at level III. Flame Bolt, Focus Self and
/// Imperil Other are the examples for all higher levels, and Aura of Blood Drinker Self at levels II
/// to IV for spells on weapons. No scroll teaches Imperil Other at level VIII, see
/// `items::definitions`. The dispels are at levels VII and VIII, except for the three
/// that only vendors cast. The ties and recalls have no level in their names, but take
/// what those of level III take. Those that summon portals at levels I, II and III take what others
/// of levels IV, V and VI take. The five weaves at the end are those of cloaks.
/// The names are from the retail client's `client_portal.dat` (iteration 2072,
/// file 0x0E00000E).
pub fn temporary() -> [SpellRecord; 123] {
    use SkillAdvancementClass::{Specialized, Trained};
    use SkillId::{
        CreatureEnchantment as Creature, ItemEnchantment as Item, LifeMagic as Life,
        VoidMagic as Void, WarMagic as War,
    };
    let mut place = 0;
    [
        (27, "Flame Bolt I", War, Trained),
        (86, "Force Bolt I", War, Trained),
        (28, "Frost Bolt I", War, Trained),
        (64, "Shock Wave I", War, Trained),
        (75, "Lightning Bolt I", War, Specialized),
        (92, "Whirling Blade I", War, Specialized),
        (58, "Acid Stream I", War, Specialized),
        (5, "Heal Other I", Life, Trained),
        (24, "Armor Self I", Life, Trained),
        (6, "Heal Self I", Life, Trained),
        (23, "Armor Other I", Life, Trained),
        (25, "Imperil Other I", Life, Trained),
        (1237, "Drain Health Other I", Life, Specialized),
        (7, "Harm Other I", Life, Specialized),
        (1421, "Focus Self I", Creature, Trained),
        (18, "Invulnerability Self I", Creature, Trained),
        (17, "Invulnerability Other I", Creature, Trained),
        (1445, "Willpower Self I", Creature, Specialized),
        (653, "Mana Conversion Mastery Self I", Creature, Specialized),
        (5339, "Destructive Curse I", Void, Trained),
        (5387, "Corrosion I", Void, Trained),
        (5395, "Corruption I", Void, Trained),
        (5349, "Nether Bolt I", Void, Trained),
        (5371, "Festering Curse I", Void, Specialized),
        (5379, "Weakening Curse I", Void, Specialized),
        (5357, "Nether Streak I", Void, Specialized),
        (5369, "Nether Arc I", Void, Specialized),
        (BLOOD_DRINKER, "Aura of Blood Drinker Self I", Item, Trained),
        (1177, "Revitalize Self I", Life, Trained),
        (1278, "Health to Mana Self I", Life, Trained),
        (1664, "Stamina to Health Self I", Life, Trained),
        (1676, "Stamina to Mana Self I", Life, Trained),
        (1796, "Flame Streak I", War, Trained),
        (2739, "Flame Arc I", War, Trained),
        (20, "Fire Protection Self I", Life, Trained),
        (21, "Fire Vulnerability Other I", Life, Trained),
        (165, "Regeneration Self I", Life, Trained),
        (171, "Fester Other I", Life, Trained),
        (280, "Magic Yield Other I", Creature, Trained),
        (3, "Weakness Other I", Creature, Trained),
        (2644, "Lifestone Tie", Item, Trained),
        (1635, "Lifestone Recall", Item, Trained),
        (2645, "Portal Recall", Item, Trained),
        (47, "Primary Portal Tie", Item, Trained),
        (2646, "Secondary Portal Tie", Item, Trained),
        (48, "Primary Portal Recall", Item, Trained),
        (2647, "Secondary Portal Recall", Item, Trained),
        (157, "Summon Primary Portal I", Item, Trained),
        (2648, "Summon Secondary Portal I", Item, Trained),
        (IMPENETRABILITY, "Impenetrability II", Item, Trained),
        (1328, "Strength Self II", Creature, Trained),
        (1350, "Endurance Self II", Creature, Trained),
        (1374, "Coordination Self II", Creature, Trained),
        (1398, "Quickness Self II", Creature, Trained),
        (1422, "Focus Self II", Creature, Trained),
        (1446, "Willpower Self II", Creature, Trained),
        (5154, "Augmented Understanding II", Life, Trained),
        (59, "Acid Stream II", War, Trained),
        (65, "Shock Wave II", War, Trained),
        (1249, "Drain Stamina Other I", Life, Trained),
        (81, "Flame Bolt II", War, Trained),
        (82, "Flame Bolt III", War, Trained),
        (83, "Flame Bolt IV", War, Trained),
        (84, "Flame Bolt V", War, Trained),
        (85, "Flame Bolt VI", War, Trained),
        (2128, "Ilservian's Flame", War, Trained),
        (4439, "Incantation of Flame Bolt", War, Trained),
        (115, "Flame Blast III", War, Trained),
        (118, "Flame Blast VI", War, Trained),
        (143, "Flame Volley III", War, Trained),
        (146, "Flame Volley VI", War, Trained),
        (1423, "Focus Self III", Creature, Trained),
        (1424, "Focus Self IV", Creature, Trained),
        (1425, "Focus Self V", Creature, Trained),
        (1426, "Focus Self VI", Creature, Trained),
        (2067, "Inner Calm", Creature, Trained),
        (4305, "Incantation of Focus Self", Creature, Trained),
        (1323, "Imperil Other II", Life, Trained),
        (1324, "Imperil Other III", Life, Trained),
        (1325, "Imperil Other IV", Life, Trained),
        (1326, "Imperil Other V", Life, Trained),
        (1327, "Imperil Other VI", Life, Trained),
        (2074, "Gossamer Flesh", Life, Trained),
        (4312, "Incantation of Imperil Other", Life, Trained),
        (158, "Summon Primary Portal II", Item, Trained),
        (1637, "Summon Primary Portal III", Item, Trained),
        (2649, "Summon Secondary Portal II", Item, Trained),
        (2650, "Summon Secondary Portal III", Item, Trained),
        (1587, "Aura of Heart Seeker Self I", Item, Trained),
        (1599, "Aura of Defender Self I", Item, Trained),
        (49, "Aura of Swift Killer Self I", Item, Trained),
        (1612, "Aura of Blood Drinker Self II", Item, Trained),
        (1613, "Aura of Blood Drinker Self III", Item, Trained),
        (1614, "Aura of Blood Drinker Self IV", Item, Trained),
        (1475, "Aura of Hermetic Link Self I", Item, Trained),
        (3253, "Aura of Spirit Drinker Self I", Item, Trained),
        (1575, "Strengthen Lock I", Item, Trained),
        (1581, "Weaken Lock I", Item, Trained),
        (1586, "Weaken Lock VI", Item, Trained),
        (51, "Impenetrability I", Item, Trained),
        (37, "Blade Bane I", Item, Trained),
        (1487, "Brittlemail I", Item, Trained),
        (36, "Blood Loather I", Item, Trained),
        (1606, "Lure Blade I", Item, Trained),
        (3811, "Blackmoor’s Favor", Life, Trained),
        (2393, "Force Armor", Life, Trained),
        (2400, "Slashing Shield", Life, Trained),
        (3194, "Eradicate Life Magic Self", Life, Trained),
        (
            4346,
            "Incantation of Nullify Life Magic Self",
            Life,
            Trained,
        ),
        (3185, "Eradicate Creature Magic Self", Creature, Trained),
        (
            4337,
            "Incantation of Nullify Creature Magic Self",
            Creature,
            Trained,
        ),
        (3193, "Eradicate Life Magic Other", Life, Trained),
        (
            4345,
            "Incantation of Nullify Life Magic Other",
            Life,
            Trained,
        ),
        (3180, "Eradicate All Magic Self", Life, Trained),
        (1847, "Evaporate All Magic Other", Life, Trained),
        (1853, "Extinguish All Magic Other", Life, Trained),
        (1859, "Cleanse All Magic Other", Life, Trained),
        (5693, "Weave of Invulnerability I", Creature, Trained),
        (5694, "Weave of Invulnerability II", Creature, Trained),
        (5695, "Weave of Invulnerability III", Creature, Trained),
        (5696, "Weave of Invulnerability IV", Creature, Trained),
        // That is its name, as in the captures too, 20 of 20 times.
        (5697, "Weave of the Invulnerability V", Creature, Trained),
        (5753, "Cloaked in Skill", Creature, Trained),
    ]
    .map(|(id, name, skill, training)| {
        place += 1;
        castable(SpellRecord {
            id,
            name: name.into(),
            skill: skill as u32,
            training: training as u32,
            place: if place > STARTING { 0 } else { place },
            scarab: 1,
            ..SpellRecord::default()
        })
    })
}

/// Add what casting needs, for the spells that players can cast.
///
/// Mana, loss, scarabs, power, range, words, gestures and scripts are from the same file, and the
/// words' parts from the components (0x0E00000F). What the spells do is from ACE World
/// 0.9.296, and fits the client's texts. The times are medians from the captures: 16
/// casts of Harm Other I, 250 of Drain Health Other I and 3 of Heal Self I that nothing
/// else followed at once. Those of the bolts are from 76 of level I, which nobody cast as a
/// streak or an arc of War Magic in the captures. Those of Void Magic have the same gesture, and
/// 790 requests for Nether Bolt I and 89 for Nether Streak I fit that. Those of
/// Invulnerability Self I, Focus Self I and Willpower Self I from 30 other spells of level I
/// on the caster, and those of
/// Imperil Other I from about 200 spells with the same gesture. The auras for weapons and wands have the
/// gesture and the times of Invulnerability Self I, which the casts of them in the captures
/// fit: 0.42 to 0.45 at level I. What they change is from the captured
/// enchantments, except for Spirit Drinker Self I. Revitalize Self I and the three that turn one vital into
/// another have those of Heal Self I, which fits 668 casts: 0.37 or 0.38, then 1.15 to 1.24.
/// It also fits Regeneration Self, which has the same gesture. Those of Armor Self I and Fire
/// Protection Self I are from about 80 spells of any level with their gesture, and those of
/// Fester Other I from 35. Magic Yield Other I was cast 7 times that nothing else followed at
/// once, and Weakness Other I, which nobody cast in the captures, has the same gesture.
///
/// How long a gesture takes until the spell works doesn't depend on the level: in the captures,
/// it's the same for all levels up to VIII, within a few hundredths of a second. So the higher
/// levels have the times of level I. Monsters don't make the gesture that players make first.
///
/// The damage of the harder bolts of flame, and how much the others raise Focus and for how long,
/// is also in the captured scrolls and enchantments.
///
/// The times of the ties are from the captured spells that tied someone to a lifestone (9) or a
/// portal (59), and those of the recalls from 2,366 that took someone somewhere. The
/// spells that summon portals make the same gesture as the recalls: 238 of them opened one.
///
/// Those of the blasts and volleys are from 223 casts of any level, and the words from 73 with flame.
///
/// Those of the spells for other players are from fewer than ten casts of Heal Other I, 4 of Armor
/// Other I, and 46 of any level with the gesture of Invulnerability Other I.
///
/// For a spell that only items have, it's what the spell changes. In the captures, the armor of
/// items with Impenetrability II was 50 better while it worked, and clients were told that each
/// attribute was 15 better, or that there's 4% more experience.
fn castable(spell: SpellRecord) -> SpellRecord {
    use CurVitalId::{CurrentHealth, CurrentMana, CurrentStamina};
    use SpellEffect::{
        Bolt, DispelOther, DispelSelf, DrainHealth, DrainStamina, EnchantArmor, EnchantLock,
        EnchantOther, EnchantSelf, Harm, HarmItem, MoveOwn, RecallFirstPortal, RecallLastPortal,
        RecallLifestone, RecallSecondPortal, RestoreOther, RestoreSelf, StrengthenOther,
        SummonFirstPortal, SummonSecondPortal, TieFirstPortal, TieLifestone, TieSecondPortal,
    };
    // What the spells on the caster's own vitals have in common.
    let on_vitals = |effect: SpellEffect, words: &str, vital: CurVitalId, spell| SpellRecord {
        effect: effect as u32,
        loss: 0.01,
        power: 1,
        words: words.into(),
        gesture: Command::MagicSelfHeart as u32,
        lands: 0.37,
        recovers: 1.21,
        vital: vital as u32,
        ..spell
    };
    let moving = |from: CurVitalId, to, words, script, spell| SpellRecord {
        mana: 10,
        script,
        most: 50,
        from_vital: from as u32,
        share: 0.5,
        returns: 0.9,
        ..on_vitals(MoveOwn, words, to, spell)
    };
    let throwing = |bolt, words: &str, spell| SpellRecord {
        effect: Bolt as u32,
        mana: 5,
        power: 1,
        range: 30.0,
        range_per_skill: 0.7,
        words: words.into(),
        gesture: Command::MagicRecoilMissile as u32,
        lands: 0.61,
        recovers: 1.02,
        least: 16,
        most: 31,
        bolt,
        ..spell
    };
    let nether = |bolt, words: &str, spell| SpellRecord {
        least: 21,
        most: 52,
        ..throwing(bolt, words, spell)
    };
    // The scarab of a level, and how likely spells of it use up a component.
    let of_level = |level, spell| {
        let (scarab, loss) = match level {
            2 => (2, 0.05),
            3 => (3, 0.1),
            4 => (4, 0.15),
            5 => (5, 0.2),
            6 => (6, 0.3),
            7 => (112, 0.15),
            _ => (193, 0.15),
        };
        SpellRecord {
            scarab,
            loss,
            ..spell
        }
    };
    // What the bolts of level II have in common.
    let second = |spell| SpellRecord {
        mana: 10,
        power: 50,
        range_per_skill: 0.6,
        least: 26,
        most: 52,
        ..of_level(2, spell)
    };
    let flame_bolt = |spell| throwing(1499, "Zojak Quaguz", spell);
    let harder_flame =
        |level, [mana, power]: [u32; 2], range_per_skill, [least, most]: [u32; 2]| {
            let spell = SpellRecord {
                mana,
                power,
                range_per_skill,
                least,
                most,
                ..flame_bolt(spell.clone())
            };
            of_level(level, spell)
        };
    // Of level III or VI. The two take the same, but volleys don't reach as far.
    let several_flames = |level, range, spread, words, spell| {
        let ([mana, power], range_per_skill, loss, [least, most]) = match level {
            3 => ([15, 125], 0.5, 0.15, [15, 31]),
            _ => ([30, 275], 0.2, 0.4, [34, 69]),
        };
        SpellRecord {
            mana,
            power,
            range,
            range_per_skill,
            loss,
            least,
            most,
            gesture: Command::MagicBlast as u32,
            lands: 0.42,
            recovers: 1.32,
            bolts: 3,
            spread,
            ..of_level(level, throwing(1499, words, spell))
        }
    };
    let flame_blast = |level, spell| several_flames(level, 30.0, 90, "Tugak Quaguz", spell);
    let flame_volley = |level, spell| several_flames(level, 15.0, 0, "Jevak Quaguz", spell);
    // What the auras for the caster's weapons have in common. What each changes (`stat`,
    // `stat_key` and `points`) is from `on_weapon_factor` or `on_weapon_number`.
    let on_weapons = |words: &str, category: SpellCategory, script, spell| SpellRecord {
        effect: EnchantSelf as u32,
        mana: 10,
        loss: 0.01,
        power: 1,
        words: words.into(),
        gesture: Command::MagicSelfHead as u32,
        lands: 0.45,
        recovers: 1.08,
        script,
        category: category as u16,
        lasts: 1800,
        ..spell
    };
    let on_weapon_factor = |key: PropertyFloat, spell| SpellRecord {
        stat: (EnchantmentTypeFlags::FLOAT
            | EnchantmentTypeFlags::SINGLE_STAT
            | EnchantmentTypeFlags::ADDITIVE
            | EnchantmentTypeFlags::BENEFICIAL)
            .bits(),
        stat_key: key as u32,
        points: 0.03,
        ..spell
    };
    let on_weapon_number = |key: PropertyInt, points, spell| SpellRecord {
        stat: (EnchantmentTypeFlags::INT
            | EnchantmentTypeFlags::SINGLE_STAT
            | EnchantmentTypeFlags::ADDITIVE
            | EnchantmentTypeFlags::BENEFICIAL)
            .bits(),
        stat_key: key as u32,
        points,
        ..spell
    };
    let blood_drinker = |points, spell| {
        let category = SpellCategory::DamageRaising;
        let spell = on_weapons("Malar Aeril", category, ENCHANT_UP_RED, spell);
        SpellRecord {
            loss: 0.0, // Also in the client's table
            ..on_weapon_number(PropertyInt::WeaponAuraDamage, points, spell)
        }
    };
    let harder_blood_drinker = |level, [mana, power]: [u32; 2], points| {
        let spell = SpellRecord {
            mana,
            power,
            ..blood_drinker(points, spell.clone())
        };
        of_level(level, spell)
    };
    let on_attribute =
        |attribute: AttributeId, category: SpellCategory, words: &str, script, spell| SpellRecord {
            effect: EnchantSelf as u32,
            mana: 15,
            loss: 0.01,
            power: 1,
            quick: 1,
            words: words.into(),
            gesture: Command::MagicSelfHead as u32,
            lands: 0.45,
            recovers: 1.08,
            script,
            category: category as u16,
            lasts: 1800,
            stat: (EnchantmentTypeFlags::ATTRIBUTE
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            stat_key: attribute as u32,
            points: 10.0,
            ..spell
        };
    let focusing = |spell| {
        let (attribute, category) = (AttributeId::Focus, SpellCategory::FocusRaising);
        on_attribute(
            attribute,
            category,
            "Malar Caril",
            ATTRIBUTE_UP_PURPLE,
            spell,
        )
    };
    let harder_focus = |level, [mana, power, lasts]: [u32; 3], points| {
        let spell = SpellRecord {
            mana,
            power,
            lasts,
            points,
            ..focusing(spell.clone())
        };
        of_level(level, spell)
    };
    let of_items = |attribute: AttributeId, category: SpellCategory, script, spell| SpellRecord {
        scarab: 2,
        script,
        // How much mana random items have depends on this and `power`: see `treasure::magic`.
        mana: 30,
        power: 50,
        category: category as u16,
        stat: (EnchantmentTypeFlags::ATTRIBUTE
            | EnchantmentTypeFlags::SINGLE_STAT
            | EnchantmentTypeFlags::ADDITIVE
            | EnchantmentTypeFlags::BENEFICIAL)
            .bits(),
        stat_key: attribute as u32,
        points: 15.0,
        ..spell
    };
    // For what makes someone take damage better or worse.
    const MULTIPLIES: EnchantmentTypeFlags = EnchantmentTypeFlags::FLOAT
        .union(EnchantmentTypeFlags::SINGLE_STAT)
        .union(EnchantmentTypeFlags::MULTIPLICATIVE);
    let protecting = |words: &str, category: SpellCategory, script, spell| SpellRecord {
        effect: EnchantSelf as u32,
        mana: 15,
        loss: 0.01,
        power: 1,
        quick: 1,
        words: words.into(),
        gesture: Command::MagicPray as u32,
        lands: 0.37,
        recovers: 1.47,
        script,
        category: category as u16,
        lasts: 1800,
        ..spell
    };
    let weakening = |words: &str, category: SpellCategory, script, spell| SpellRecord {
        effect: EnchantOther as u32,
        mana: 10,
        loss: 0.01,
        power: 25,
        range: 5.0,
        range_per_skill: 1.0,
        words: words.into(),
        gesture: Command::MagicClap as u32,
        lands: 0.94,
        recovers: 0.61,
        script,
        category: category as u16,
        lasts: 60,
        ..spell
    };
    let imperil = |spell| SpellRecord {
        stat: (EnchantmentTypeFlags::BODY_ARMOR_VALUE
            | EnchantmentTypeFlags::MULTIPLE_STAT
            | EnchantmentTypeFlags::ADDITIVE)
            .bits(),
        points: -20.0,
        ..weakening(
            "Cruath Quasith",
            SpellCategory::ArmorLowering,
            SHIELD_DOWN_GREY,
            spell,
        )
    };
    let harder_imperil = |level, [mana, power, lasts]: [u32; 3], range_per_skill, points| {
        let spell = SpellRecord {
            mana,
            power,
            lasts,
            range_per_skill,
            points,
            ..imperil(spell.clone())
        };
        of_level(level, spell)
    };
    // For another's skills and attributes. What it changes has to add `kind`.
    let sapping =
        |words: &str, category, script, kind: EnchantmentTypeFlags, key, spell| SpellRecord {
            power: 1,
            gesture: Command::MagicPenalty as u32,
            lands: 0.56,
            recovers: 0.69,
            stat: (kind | EnchantmentTypeFlags::SINGLE_STAT | EnchantmentTypeFlags::ADDITIVE)
                .bits(),
            stat_key: key,
            points: -10.0,
            ..weakening(words, category, script, spell)
        };
    // What spells for another player have in common. Everything else is as in the same
    // spell for the caster.
    let on_other = |effect: SpellEffect, gesture: Command, times: [f32; 2], spell| SpellRecord {
        effect: effect as u32,
        mana: 10,
        quick: 0,
        range: 5.0,
        range_per_skill: 1.0,
        gesture: gesture as u32,
        lands: times[0],
        recovers: times[1],
        ..spell
    };
    // What ties and recalls have in common.
    let traveling = |effect: SpellEffect, words: &str, spell| SpellRecord {
        effect: effect as u32,
        mana: 50,
        loss: 0.25,
        scarab: 3,
        power: 100,
        words: words.into(),
        script: ATTRIBUTE_UP_PURPLE,
        ..spell
    };
    let tying = |effect, words, spell| SpellRecord {
        power: 150,
        range: 30.0,
        gesture: Command::MagicPortal as u32,
        lands: 0.38,
        recovers: 1.38,
        ..traveling(effect, words, spell)
    };
    let recalling = |effect, words, spell| SpellRecord {
        gesture: Command::MagicSelfHead as u32,
        lands: 0.43,
        recovers: 1.09,
        ..traveling(effect, words, spell)
    };
    // Everything about the higher levels is in the client's table too. The captures have 48 casts
    // of level II and 70 of level III, with the same words and gesture as level I.
    let summoning = |level, effect, words, spell| {
        let [mana, power, scarab, lasts] = match level {
            1 => [70, 200, 4, 60],
            2 => [90, 225, 5, 180],
            _ => [110, 250, 6, 300],
        };
        SpellRecord {
            mana,
            loss: if level < 3 { 0.5 } else { 1.0 },
            scarab,
            power,
            lasts,
            ..recalling(effect, words, spell)
        }
    };
    // The times are medians of 41 casts of Item Enchantment at level I with this gesture. Those of
    // Weaken Lock at levels VI to VIII fit: 0.6 to 0.7 after the gesture for the scarab, and then
    // 0.97 to 1.
    let on_item =
        |effect: SpellEffect, words: &str, category: SpellCategory, script, spell| SpellRecord {
            effect: effect as u32,
            mana: 10,
            loss: 0.01,
            power: 1,
            range: 25.0,
            words: words.into(),
            gesture: Command::MagicEnchantItem as u32,
            lands: 0.59,
            recovers: 0.98,
            script,
            category: category as u16,
            ..spell
        };
    let on_lock =
        |words: &str, category: SpellCategory, script, points, lasts, spell| SpellRecord {
            lasts,
            stat: (EnchantmentTypeFlags::INT
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE)
                .bits(),
            stat_key: PropertyInt::ResistLockpick as u32,
            points,
            ..on_item(EnchantLock, words, category, script, spell)
        };
    let on_armor = |words: &str, category, script, spell| SpellRecord {
        mana_per_piece: 2,
        lasts: 1800,
        ..on_item(EnchantArmor, words, category, script, spell)
    };
    let harming = |words: &str, category, script, spell| SpellRecord {
        power: 25,
        lasts: 60,
        ..on_item(HarmItem, words, category, script, spell)
    };
    // For what changes a number of an item or a creature by some points.
    let whole_points = EnchantmentTypeFlags::INT
        | EnchantmentTypeFlags::SINGLE_STAT
        | EnchantmentTypeFlags::ADDITIVE;
    let weaken_lock = |points, lasts, spell| {
        let category = SpellCategory::LockpickResistanceLowering;
        on_lock(
            "Equin Aeti",
            category,
            ENCHANT_DOWN_ORANGE,
            points,
            lasts,
            spell,
        )
    };
    // The limits are ACE's. They fit the captures, where level VII ended spells with a power of
    // 332 and left one of 400, and level VIII ended one of 410 and left one of 500. The times are
    // medians of 229 casts.
    let dispelling = |level, words: &str, script, spell: SpellRecord| {
        let [mana, power, dispel_limit] = match level {
            7 => [280, 350, 335],
            _ => [320, 400, 435],
        };
        SpellRecord {
            effect: DispelSelf as u32,
            mana,
            loss: 0.35,
            second_scarab: components::DIAMOND,
            chorizite: 1,
            power,
            words: words.into(),
            gesture: Command::MagicSelfHead as u32,
            lands: 0.43,
            recovers: 1.05,
            script,
            least: 3,
            most: 6,
            dispels: spell.skill,
            dispel_limit,
            ..of_level(level, spell)
        }
    };
    let service = |scarab, dispel_limit, spell| SpellRecord {
        effect: DispelOther as u32,
        script: DISPEL_ALL,
        scarab,
        dispel_limit,
        ends_good: 1,
        ..spell
    };
    // The times are medians of 6 casts.
    let dispelling_other = |level, spell| SpellRecord {
        effect: DispelOther as u32,
        range: 5.0,
        range_per_skill: 0.25,
        gesture: Command::MagicClap as u32,
        lands: 0.93,
        recovers: 0.61,
        ..dispelling(level, "Equin Zhachor", DISPEL_LIFE, spell)
    };
    let like = |id| SpellRecord {
        id: spell.id,
        ..castable(SpellRecord {
            id,
            ..spell.clone()
        })
    };
    match spell.id {
        1328 => of_items(
            AttributeId::Strength,
            SpellCategory::StrengthRaising,
            ATTRIBUTE_UP_RED,
            spell,
        ),
        1350 => of_items(
            AttributeId::Endurance,
            SpellCategory::EnduranceRaising,
            ATTRIBUTE_UP_YELLOW,
            spell,
        ),
        1374 => of_items(
            AttributeId::Coordination,
            SpellCategory::CoordinationRaising,
            ATTRIBUTE_UP_ORANGE,
            spell,
        ),
        1398 => of_items(
            AttributeId::Quickness,
            SpellCategory::QuicknessRaising,
            ATTRIBUTE_UP_GREEN,
            spell,
        ),
        1422 => harder_focus(2, [30, 50, 1800], 15.0),
        1423 => harder_focus(3, [40, 100, 1800], 20.0),
        1424 => harder_focus(4, [50, 150, 1800], 25.0),
        1425 => harder_focus(5, [60, 200, 1800], 30.0),
        1426 => harder_focus(6, [70, 250, 2700], 35.0),
        2067 => harder_focus(7, [70, 300, 3600], 40.0),
        4305 => harder_focus(8, [80, 400, 5400], 45.0),
        1446 => of_items(
            AttributeId::Self_,
            SpellCategory::SelfRaising,
            ATTRIBUTE_UP_BLUE,
            spell,
        ),
        // It has more scarabs. This is the first, which says how strong the effect looks: as at
        // level VI in all of the captures.
        5154 => SpellRecord {
            scarab: 6,
            script: STAMINA_UP,
            power: 2,
            category: SpellCategory::TrinketXPRaising as u16,
            stat: (EnchantmentTypeFlags::FLOAT
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            stat_key: PropertyFloat::GlobalXpMod as u32,
            points: 0.04,
            ..spell
        },
        // Only cloaks have these five, one for each level: see `cloaks`. What they do is from the
        // captured enchantments. All of their effects were as strong as at level VI.
        5693..=5697 => {
            let level = u32::from(spell.id - 5692);
            SpellRecord {
                scarab: 6,
                script: SKILL_UP_YELLOW,
                power: 2 * level,
                category: SpellCategory::CloakSkillRaising as u16,
                stat: (EnchantmentTypeFlags::SKILL
                    | EnchantmentTypeFlags::SINGLE_STAT
                    | EnchantmentTypeFlags::ADDITIVE
                    | EnchantmentTypeFlags::BENEFICIAL)
                    .bits(),
                stat_key: SkillId::MeleeDefense as u32,
                points: 2.0 * level as f32,
                ..spell
            }
        }
        // Only cloaks cast it, and only on their wearer. It's all from the captured enchantments.
        5753 => SpellRecord {
            scarab: 6,
            script: SKILL_UP_YELLOW,
            power: 1,
            category: SpellCategory::CloakAllSkillRaising as u16,
            lasts: 20,
            stat: (EnchantmentTypeFlags::SKILL
                | EnchantmentTypeFlags::MULTIPLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            points: 20.0,
            ..spell
        },
        // Only gems cast these two. They have no gesture, so no player can.
        2393 => SpellRecord {
            effect: EnchantSelf as u32,
            scarab: 3,
            script: SHIELD_UP_GREY,
            power: 100,
            category: SpellCategory::ArmorRaising as u16,
            lasts: 1800,
            stat: (EnchantmentTypeFlags::BODY_ARMOR_VALUE
                | EnchantmentTypeFlags::MULTIPLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            points: 75.0,
            ..spell
        },
        2400 => SpellRecord {
            effect: EnchantSelf as u32,
            scarab: 3,
            script: SHIELD_UP_YELLOW,
            power: 100,
            category: SpellCategory::SlashProtection as u16,
            lasts: 1800,
            stat: (MULTIPLIES | EnchantmentTypeFlags::BENEFICIAL).bits(),
            stat_key: PropertyFloat::ResistSlash as u32,
            points: 0.67,
            ..spell
        },
        // Only gems cast it: it has no gesture either. It ends the harmful spells of all schools.
        3180 => SpellRecord {
            gesture: 0,
            least: 0,
            most: 0,
            dispels: 0,
            ..dispelling(7, "", DISPEL_ALL, spell)
        },
        // Only vendors cast these, so they have no gesture. The limits are those in ACE World, where
        // they also end the spells of all schools, whatever these do. In the captures, the same spell
        // of level VII ended good and bad ones, and all of them.
        1847 => service(1, 35, spell),
        1853 => service(2, 85, spell),
        1859 => service(3, 135, spell),
        // Only gems cast it, so it has no scarab here. What it does is from the captures.
        3811 => SpellRecord {
            effect: EnchantSelf as u32,
            script: SHIELD_UP_GREY,
            scarab: 0,
            power: 100,
            category: SpellCategory::ACTDPurchaseRewardSpell as u16,
            lasts: MAX_LASTS,
            stat: (EnchantmentTypeFlags::BODY_ARMOR_VALUE
                | EnchantmentTypeFlags::MULTIPLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            points: 50.0,
            ..spell
        },
        5 => SpellRecord {
            loss: 0.0, // Also in the client's table
            ..on_other(RestoreOther, Command::MagicHeal, [0.59, 1.11], like(6))
        },
        17 => SpellRecord {
            loss: 0.01,
            ..on_other(StrengthenOther, Command::MagicBonus, [0.56, 1.37], like(18))
        },
        23 => SpellRecord {
            loss: 0.01,
            ..on_other(StrengthenOther, Command::MagicClap, [0.94, 0.56], like(24))
        },
        6 => SpellRecord {
            mana: 15,
            script: HEALTH_UP,
            least: 10,
            most: 25,
            ..on_vitals(RestoreSelf, "Malar Zhapaj", CurrentHealth, spell)
        },
        1177 => SpellRecord {
            mana: 15,
            script: STAMINA_UP,
            least: 15,
            most: 35,
            ..on_vitals(RestoreSelf, "Malar Zhavik", CurrentStamina, spell)
        },
        1278 => moving(
            CurrentHealth,
            CurrentMana,
            "Puish Zhafeth",
            HEALTH_TO_MANA,
            spell,
        ),
        1664 => moving(
            CurrentStamina,
            CurrentHealth,
            "Puish Zhasith",
            STAMINA_TO_HEALTH,
            spell,
        ),
        1676 => moving(
            CurrentStamina,
            CurrentMana,
            "Puish Zharil",
            STAMINA_TO_MANA,
            spell,
        ),
        7 => SpellRecord {
            effect: Harm as u32,
            mana: 10,
            loss: 0.01,
            power: 1,
            range: 10.0,
            words: "Equin Zhapaj".into(),
            gesture: Command::MagicHarm as u32,
            lands: 0.5,
            recovers: 0.86,
            script: HEALTH_DOWN,
            least: 4,
            most: 6,
            ..spell
        },
        18 => SpellRecord {
            effect: EnchantSelf as u32,
            mana: 15,
            loss: 0.0, // Also in the client's table
            power: 1,
            quick: 1,
            words: "Malar Ozael".into(),
            gesture: Command::MagicSelfHead as u32,
            lands: 0.45,
            recovers: 1.08,
            script: SKILL_UP_YELLOW,
            category: SpellCategory::MeleeDefenseRaising as u16,
            lasts: 1800,
            stat: (EnchantmentTypeFlags::SKILL
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            stat_key: SkillId::MeleeDefense as u32,
            points: 10.0,
            ..spell
        },
        // Only items cast it so far. A player who did in the captures got these numbers, and GDLE's
        // `spells.json` has the same, along with the effect.
        653 => SpellRecord {
            mana: 15,
            power: 1,
            script: SKILL_UP_BLUE,
            category: SpellCategory::ManaConversionRaising as u16,
            stat: (EnchantmentTypeFlags::SKILL
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            stat_key: SkillId::ManaConversion as u32,
            points: 10.0,
            ..spell
        },
        24 => SpellRecord {
            loss: 0.0, // Also in the client's table
            stat: (EnchantmentTypeFlags::BODY_ARMOR_VALUE
                | EnchantmentTypeFlags::MULTIPLE_STAT
                | EnchantmentTypeFlags::ADDITIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            points: 20.0,
            ..protecting(
                "Helkas Quasith",
                SpellCategory::ArmorRaising,
                SHIELD_UP_GREY,
                spell,
            )
        },
        20 => SpellRecord {
            stat: (MULTIPLIES | EnchantmentTypeFlags::BENEFICIAL).bits(),
            stat_key: PropertyFloat::ResistFire as u32,
            points: 0.91,
            ..protecting(
                "Helkas Quatak",
                SpellCategory::FireProtection,
                SHIELD_UP_RED,
                spell,
            )
        },
        165 => SpellRecord {
            mana: 20,
            gesture: Command::MagicSelfHeart as u32,
            recovers: 1.21,
            stat: (MULTIPLIES | EnchantmentTypeFlags::BENEFICIAL).bits(),
            stat_key: PropertyFloat::HealthRate as u32,
            points: 1.1,
            ..protecting(
                "Boquar Zhapaj",
                SpellCategory::HealthAccelerating,
                REGENERATION_UP_RED,
                spell,
            )
        },
        25 => imperil(spell),
        1323 => harder_imperil(2, [20, 75, 90], 0.85, -50.0),
        1324 => harder_imperil(3, [30, 125, 120], 0.7, -75.0),
        1325 => harder_imperil(4, [40, 175, 150], 0.55, -100.0),
        1326 => harder_imperil(5, [50, 225, 180], 0.4, -150.0),
        1327 => harder_imperil(6, [60, 275, 210], 0.25, -200.0),
        2074 => harder_imperil(7, [70, 325, 240], 0.25, -225.0),
        4312 => harder_imperil(8, [80, 400, 300], 0.25, -225.0),
        21 => SpellRecord {
            stat: MULTIPLIES.bits(),
            stat_key: PropertyFloat::ResistFire as u32,
            points: 1.1,
            ..weakening(
                "Cruath Quatak",
                SpellCategory::FireVulnerability,
                SHIELD_DOWN_RED,
                spell,
            )
        },
        171 => SpellRecord {
            gesture: Command::MagicHarm as u32,
            lands: 0.49,
            recovers: 1.25,
            stat: MULTIPLIES.bits(),
            stat_key: PropertyFloat::HealthRate as u32,
            points: 0.91,
            ..weakening(
                "Yanoi Zhapaj",
                SpellCategory::HealthDecelerating,
                REGENERATION_DOWN_RED,
                spell,
            )
        },
        280 => sapping(
            "Equin Opaj",
            SpellCategory::MagicDefenseLowering,
            SKILL_DOWN_YELLOW,
            EnchantmentTypeFlags::SKILL,
            SkillId::MagicDefense as u32,
            spell,
        ),
        3 => sapping(
            "Equin Cazael",
            SpellCategory::StrengthLowering,
            ATTRIBUTE_DOWN_RED,
            EnchantmentTypeFlags::ATTRIBUTE,
            AttributeId::Strength as u32,
            spell,
        ),
        1421 => focusing(spell),
        1445 => on_attribute(
            AttributeId::Self_,
            SpellCategory::SelfRaising,
            "Malar Casith",
            ATTRIBUTE_UP_BLUE,
            spell,
        ),
        BLOOD_DRINKER => blood_drinker(2.0, spell),
        1612 => harder_blood_drinker(2, [20, 50], 4.0),
        1613 => harder_blood_drinker(3, [30, 100], 8.0),
        1614 => harder_blood_drinker(4, [40, 150], 12.0),
        // Its scroll and the client's text say 2.5%, but in the captures, clients got 0.03.
        1587 => on_weapon_factor(
            PropertyFloat::WeaponAuraOffense,
            on_weapons(
                "Malar Aereth",
                SpellCategory::AttackModRaising,
                ENCHANT_UP_ORANGE,
                spell,
            ),
        ),
        1599 => on_weapon_factor(
            PropertyFloat::WeaponAuraDefense,
            on_weapons(
                "Malar Aeguz",
                SpellCategory::DefenseModRaising,
                ENCHANT_UP_YELLOW,
                spell,
            ),
        ),
        // ACE World has -10, but in the captures, clients got 10.
        49 => SpellRecord {
            loss: 0.0, // Also in the client's table
            ..on_weapon_number(
                PropertyInt::WeaponAuraSpeed,
                10.0,
                on_weapons(
                    "Malar Aetak",
                    SpellCategory::WeaponTimeRaising,
                    ENCHANT_UP_GREEN,
                    spell,
                ),
            )
        },
        1475 => SpellRecord {
            power: 25,
            stat: (EnchantmentTypeFlags::FLOAT
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::MULTIPLICATIVE
                | EnchantmentTypeFlags::BENEFICIAL)
                .bits(),
            stat_key: PropertyFloat::WeaponAuraManaConv as u32,
            points: 1.1,
            ..on_weapons(
                "Equin Aevik",
                SpellCategory::ManaConversionModRaising,
                ENCHANT_UP_PURPLE,
                spell,
            )
        },
        // The captures only have levels II and V to VIII, which add 2% and 5 to 8%. This is what
        // ACE World has, and what the scroll says.
        3253 => SpellRecord {
            loss: 0.0, // Also in the client's table
            points: 0.01,
            ..on_weapon_factor(
                PropertyFloat::WeaponAuraElemental,
                on_weapons(
                    "Malar Aeril",
                    SpellCategory::SpellDamageRaising,
                    ENCHANT_UP_RED,
                    spell,
                ),
            )
        },
        // Nobody cast this one in the captures. It's from the client's table and ACE World.
        1575 => on_lock(
            "Malar Aeti",
            SpellCategory::LockpickResistanceRaising,
            ENCHANT_UP_ORANGE,
            10.0,
            780,
            spell,
        ),
        1581 => weaken_lock(-10.0, 60, spell),
        1586 => {
            let spell = SpellRecord {
                mana: 60,
                power: 250,
                ..weaken_lock(-150.0, 210, spell)
            };
            of_level(6, spell)
        }
        51 => SpellRecord {
            loss: 0.0,
            stat: whole_points.bits(),
            stat_key: PropertyInt::ArmorLevel as u32,
            points: 20.0,
            ..on_armor(
                "Malar Quasith",
                SpellCategory::ArmorValueRaising,
                ENCHANT_UP_WHITE,
                spell,
            )
        },
        37 => SpellRecord {
            stat: (EnchantmentTypeFlags::FLOAT
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE)
                .bits(),
            stat_key: PropertyFloat::ArmorModVsSlash as u32,
            points: 0.111,
            ..on_armor(
                "Malar Quaguz",
                SpellCategory::SlashResistanceRaising,
                ENCHANT_UP_YELLOW,
                spell,
            )
        },
        1487 => SpellRecord {
            stat: whole_points.bits(),
            stat_key: PropertyInt::ArmorLevel as u32,
            points: -20.0,
            ..harming(
                "Equin Quasith",
                SpellCategory::ArmorValueLowering,
                ENCHANT_DOWN_WHITE,
                spell,
            )
        },
        36 => SpellRecord {
            loss: 0.05,
            // The same kind of number as the level of armor
            stat: whole_points.bits(),
            stat_key: PropertyInt::Damage as u32,
            points: -2.0,
            ..harming(
                "Equin Aeril",
                SpellCategory::DamageLowering,
                ENCHANT_DOWN_RED,
                spell,
            )
        },
        1606 => SpellRecord {
            stat: (EnchantmentTypeFlags::FLOAT
                | EnchantmentTypeFlags::SINGLE_STAT
                | EnchantmentTypeFlags::ADDITIVE)
                .bits(),
            stat_key: PropertyFloat::WeaponDefense as u32,
            points: -0.03,
            ..harming(
                "Equin Aeguz",
                SpellCategory::DefenseModLowering,
                ENCHANT_DOWN_YELLOW,
                spell,
            )
        },
        3194 => dispelling(7, "Equin Zhachor", DISPEL_LIFE, spell),
        4346 => dispelling(8, "Equin Zhachor", DISPEL_LIFE, spell),
        3193 => dispelling_other(7, spell),
        4345 => dispelling_other(8, spell),
        3185 => dispelling(7, "Equin Ochor", DISPEL_CREATURE, spell),
        4337 => dispelling(8, "Equin Ochor", DISPEL_CREATURE, spell),
        IMPENETRABILITY => SpellRecord {
            scarab: 2,
            mana: 20, // As for `of_items`
            script: ENCHANT_UP_WHITE,
            power: 50,
            category: SpellCategory::ArmorValueRaising as u16,
            stat: whole_points.bits(),
            stat_key: PropertyInt::ArmorLevel as u32,
            points: 50.0,
            ..spell
        },
        2644 => SpellRecord {
            power: 100,
            range: 10.0,
            script: ATTRIBUTE_UP_BLUE,
            ..tying(TieLifestone, "Quavosh Thiguz", spell)
        },
        1635 => SpellRecord {
            script: ATTRIBUTE_UP_BLUE,
            ..recalling(RecallLifestone, "Shurov Thiguz", spell)
        },
        47 => tying(TieFirstPortal, "Quavosh Thiloi", spell),
        2646 => tying(TieSecondPortal, "Quavosh Thiril", spell),
        48 => recalling(RecallFirstPortal, "Shurov Thiloi", spell),
        2647 => recalling(RecallSecondPortal, "Shurov Thiril", spell),
        157 => summoning(1, SummonFirstPortal, "Roiga Thiloi", spell),
        158 => summoning(2, SummonFirstPortal, "Roiga Thiloi", spell),
        1637 => summoning(3, SummonFirstPortal, "Roiga Thiloi", spell),
        2648 => summoning(1, SummonSecondPortal, "Roiga Thiril", spell),
        2649 => summoning(2, SummonSecondPortal, "Roiga Thiril", spell),
        2650 => summoning(3, SummonSecondPortal, "Roiga Thiril", spell),
        2645 => recalling(RecallLastPortal, "Shurov Thipaj", spell),
        27 => flame_bolt(spell),
        81 => second(flame_bolt(spell)),
        82 => harder_flame(3, [15, 100], 0.5, [42, 84]),
        83 => harder_flame(4, [20, 150], 0.4, [52, 105]),
        84 => harder_flame(5, [25, 200], 0.3, [68, 136]),
        85 => harder_flame(6, [30, 250], 0.2, [84, 168]),
        2128 => harder_flame(7, [35, 300], 0.2, [115, 189]),
        4439 => harder_flame(8, [40, 400], 0.2, [142, 204]),
        115 => flame_blast(3, spell),
        118 => flame_blast(6, spell),
        143 => flame_volley(3, spell),
        146 => flame_volley(6, spell),
        28 => SpellRecord {
            loss: 0.01,
            ..throwing(1503, "Zojak Quapaj", spell)
        },
        58 => SpellRecord {
            loss: 0.01,
            ..throwing(1633, "Zojak Quafeth", spell)
        },
        64 => SpellRecord {
            loss: 0.01,
            ..throwing(1634, "Zojak Quareth", spell)
        },
        59 => second(throwing(1633, "Zojak Quafeth", spell)),
        65 => second(throwing(1634, "Zojak Quareth", spell)),
        75 => throwing(1635, "Zojak Quasith", spell),
        86 => throwing(1667, "Zojak Quazael", spell),
        92 => SpellRecord {
            loss: 0.01,
            ..throwing(1636, "Zojak Quati", spell)
        },
        1796 => SpellRecord {
            mana: 10,
            quick: 1,
            ..throwing(7263, "Jevak Quaguz", spell)
        },
        2739 => SpellRecord {
            most: 30,
            ..throwing(20974, "Zojak Quaguz", spell)
        },
        // The captures show the change at higher levels, times a bonus of 5%. For level I, the points
        // are ACE World's, and the client says that the target loses 56 points in 30 seconds, which
        // are seven times 8. The gesture is that of Fester Other, and so are the times.
        5339 => SpellRecord {
            effect: EnchantOther as u32,
            mana: 10,
            power: 25,
            range: 10.0,
            words: "Slavu Bor".into(),
            gesture: Command::MagicHarm as u32,
            lands: 0.49,
            recovers: 1.25,
            script: HEALTH_DOWN_VOID,
            category: SpellCategory::NetherDamageOverTimeRaising as u16,
            lasts: 30,
            stat: whole_points.bits(),
            stat_key: PropertyInt::NetherOverTime as u32,
            points: 8.0,
            ..spell
        },
        // The points are ACE World's again. In the captures, they were 19 times that bonus and what
        // the caster's skill adds. The client says 76 points in 15 seconds, which are four times 19.
        // Nobody saw an effect on the target when it hit.
        5387 => SpellRecord {
            least: 0,
            most: 0,
            category: SpellCategory::NetherDamageOverTimeRaising2 as u16,
            lasts: 15,
            stat: whole_points.bits(),
            stat_key: PropertyInt::NetherOverTime as u32,
            points: 19.0,
            ..throwing(43344, "Zojak Bor", spell)
        },
        // As many points and bolts as in ACE World. The captures show 5 bolts of levels VII and VIII.
        5395 => SpellRecord {
            mana: 10,
            least: 0,
            most: 0,
            bolts: 3,
            spread: 90,
            category: SpellCategory::NetherDamageOverTimeRaising3 as u16,
            lasts: 30,
            stat: whole_points.bits(),
            stat_key: PropertyInt::NetherOverTime as u32,
            points: 8.0,
            ..throwing(43344, "Jevak Bor", spell)
        },
        // For the next two, the captures show the change, how long it lasts and the effect at higher
        // levels. The points of level I are what the client's text says. The words are what its
        // formula says, and the times those of Destructive Curse, which has the same gesture.
        5371 => SpellRecord {
            loss: 0.15,
            range: 20.0,
            range_per_skill: 0.0,
            gesture: Command::MagicHarm as u32,
            lands: 0.49,
            recovers: 1.25,
            lasts: 30,
            stat: whole_points.bits(),
            stat_key: PropertyInt::HealingResistRating as u32,
            points: 5.0,
            ..weakening(
                "Drosta Ves",
                SpellCategory::NetherDamageHealingReductionRaising,
                HEAL_DOWN_VOID,
                spell,
            )
        },
        5379 => SpellRecord {
            loss: 0.0,
            range: 20.0,
            range_per_skill: 0.0,
            gesture: Command::MagicHarm as u32,
            lands: 0.49,
            recovers: 1.25,
            lasts: 15,
            stat: whole_points.bits(),
            stat_key: PropertyInt::WeaknessRating as u32,
            points: 1.0,
            ..weakening(
                "Traku Ves",
                SpellCategory::NetherDamageRatingLowering,
                DAMAGE_DOWN_VOID,
                spell,
            )
        },
        5349 => nether(43230, "Zojak Ves", spell),
        5357 => SpellRecord {
            mana: 10,
            quick: 1,
            least: 10,
            most: 27,
            ..nether(43232, "Jevak Ves", spell)
        },
        // Nobody cast this level in the captures. The words are what the client's formula says.
        5369 => nether(43231, "Zojak Ves", spell),
        1237 => SpellRecord {
            effect: DrainHealth as u32,
            mana: 10,
            loss: 0.1,
            power: 38,
            range: 10.0,
            words: "Feazh Zhapaj".into(),
            gesture: Command::MagicTransfer as u32,
            lands: 0.53,
            recovers: 1.07,
            script: HEALTH_DOWN,
            most: 60,
            share: 0.25,
            returns: 2.0,
            ..spell
        },
        // It takes a tenth of the target's stamina. That the caster gets twice as much is from ACE
        // World. In the captures, whatever players got from Drain Mana Other I was even, too.
        1249 => SpellRecord {
            effect: DrainStamina as u32,
            words: "Feazh Zhavik".into(),
            script: STAMINA_DOWN,
            share: 0.1,
            ..like(1237)
        },
        _ => spell,
    }
}

/// The columns, apart from `temporary`. The first is the key.
const COLUMNS: [(&str, Column); 38] = [
    ("id", Column::Number(1, u16::MAX as u32)),
    ("name", Column::Name),
    ("skill", Column::Number(0, u32::MAX)),
    (
        "training",
        Column::Number(
            SkillAdvancementClass::Trained as u32,
            SkillAdvancementClass::Specialized as u32,
        ),
    ),
    ("place", Column::Number(0, u32::MAX)),
    ("effect", Column::Number(0, LAST_EFFECT)),
    ("mana", ANY),
    ("mana_per_piece", ANY),
    ("loss", Column::Real(0, 1)),
    ("scarab", ANY),
    ("second_scarab", ANY),
    ("chorizite", Column::Number(0, 1)),
    ("quick", Column::Number(0, 1)),
    ("power", ANY),
    ("range", Column::Real(0, FARTHEST)),
    ("range_per_skill", Column::Real(0, 10)),
    ("words", Column::Text),
    ("gesture", ANY),
    ("lands", Column::Real(0, LONGEST)),
    ("recovers", Column::Real(0, LONGEST)),
    ("script", Column::Number(0, i32::MAX as u32)),
    ("least", Column::Number(0, MOST)),
    ("most", Column::Number(0, MOST)),
    ("dispels", ANY),
    ("dispel_limit", ANY),
    ("ends_good", Column::Number(0, 1)),
    ("vital", Column::Number(0, CurVitalId::CurrentMana as u32)),
    (
        "from_vital",
        Column::Number(0, CurVitalId::CurrentMana as u32),
    ),
    ("share", Column::Real(0, 1)),
    ("returns", Column::Real(0, 10)),
    ("bolt", ANY),
    ("bolts", Column::Number(0, MOST_BOLTS)),
    ("spread", Column::Number(0, WIDEST)),
    ("category", Column::Number(0, u16::MAX as u32)),
    ("lasts", Column::Number(0, MAX_LASTS)),
    ("stat", ANY),
    ("stat_key", ANY),
    ("points", Column::Real(-(MOST as i32), MOST as i32)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let rows = temporary().map(|spell| {
        let [name, words] = [&spell.name, &spell.words].map(|text| text.replace('\'', "''"));
        format!(
            "{}, '{name}', {}, {}, {}, {}, {}, {}, {:?}, {}, {}, {}, {}, {}, {:?}, {:?}, '{words}', {}, {:?}, {:?}, {}, {}, {}, {}, {}, {}, {}, {}, {:?}, {:?}, {}, {}, {}, {}, {}, {}, {}, {:?}",
            spell.id,
            spell.skill,
            spell.training,
            spell.place,
            spell.effect,
            spell.mana,
            spell.mana_per_piece,
            spell.loss,
            spell.scarab,
            spell.second_scarab,
            spell.chorizite,
            spell.quick,
            spell.power,
            spell.range,
            spell.range_per_skill,
            spell.gesture,
            spell.lands,
            spell.recovers,
            spell.script,
            spell.least,
            spell.most,
            spell.dispels,
            spell.dispel_limit,
            spell.ends_good,
            spell.vital,
            spell.from_vital,
            spell.share,
            spell.returns,
            spell.bolt,
            spell.bolts,
            spell.spread,
            spell.category,
            spell.lasts,
            spell.stat,
            spell.stat_key,
            spell.points,
        )
    });
    table(&table_name(prefix, "spells"), &COLUMNS, 1, &rows)
}

/// Selects `spell`: a `SpellRecord` as JSON.
pub fn list(prefix: Option<&str>) -> String {
    let spells = table_name(prefix, "spells");
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.join(", ");
    format!("SELECT json_object({fields}) AS spell FROM {spells} ORDER BY id")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Knows these, and has nothing on its bars.
    fn book(known: impl IntoIterator<Item = u16>) -> Spellbook {
        Spellbook {
            known: known.into_iter().collect(),
            ..Spellbook::default()
        }
    }

    /// Those of level II and the drain are for monsters. No scroll teaches them either.
    #[test]
    fn players_cannot_cast_or_start_with_a_drain_of_stamina() {
        let drain = temporary().into_iter().find(|it| it.id == 1249).unwrap();
        assert!(drain.drains_stamina());
        assert_eq!(drain.effect(), None);
        assert_eq!(drain.place, 0);
        assert_eq!((drain.mana, drain.power, drain.reach(500)), (10, 38, 10.0));
    }

    #[test]
    fn a_bar_has_a_spell_once() {
        let mut book = book(1..=4);
        for (index, spell) in [(9, 1), (0, 2), (1, 3), (usize::MAX, 4), (0, 1)] {
            book.add_to_bar(BARS - 1, index, spell);
        }
        assert_eq!(book.bars()[BARS - 1], [1, 2, 3, 4]);
        book.remove_from_bar(BARS - 1, 3);
        book.remove_from_bar(0, 1);
        assert_eq!(book.bars()[BARS - 1], [1, 2, 4]);
        assert!(book.bars()[..BARS - 1].iter().all(Vec::is_empty));
    }

    #[test]
    fn only_known_spells_go_on_bars_that_exist() {
        let mut book = book([1]);
        let before = book.clone();
        book.add_to_bar(0, 0, 2);
        book.add_to_bar(BARS, 0, 1);
        book.remove_from_bar(BARS, 1);
        assert_eq!(book, before);
    }

    #[test]
    fn new_characters_do_not_get_every_spell() {
        let mut classes = [0; crate::skills::CREATION_SKILLS];
        classes[SkillId::WarMagic as usize] = SkillAdvancementClass::Trained as u32;
        let skills = Skills::choose(&classes, 1).unwrap();
        let [first, second, third, ..] = temporary();
        let spells = vec![
            SpellRecord {
                place: 0,
                ..first.clone()
            },
            SpellRecord {
                training: SkillAdvancementClass::Specialized as u32,
                ..first
            },
            SpellRecord { place: 9, ..second },
            SpellRecord { place: 8, ..third },
        ];
        let book = Spellbook::starting(&skills, spells);
        assert_eq!(book.bars()[0], [28, 86]);
        assert!(book.known().iter().eq(&[28, 86]));
    }

    fn spell(id: u16) -> SpellRecord {
        temporary().into_iter().find(|it| it.id == id).unwrap()
    }

    #[test]
    fn harder_spells_fail_more_often() {
        let [harm, drain] = [7, 1237].map(spell);
        assert!((drain.chance(38) - 0.5).abs() < 1e-9);
        // 0.07 for each point
        assert!((drain.chance(48) - 0.668_188).abs() < 1e-6);
        assert!(harm.chance(20) > 0.79 && harm.chance(0) == 0.0);
        let hard = SpellRecord { power: 100, ..harm };
        assert_eq!(hard.chance(49), 0.0);
        assert!(hard.chance(50) > 0.0);
    }

    /// The first is the easiest that not everyone can learn.
    #[test]
    fn learning_takes_50_less_than_the_power() {
        let item = skills::info(SkillId::ItemEnchantment as u32).unwrap();
        let tie = spell(2644);
        let with_power = |power| SpellRecord {
            power,
            ..tie.clone()
        };
        let mut stats = CharacterStats::new();
        let untrained = "You are not trained in Item Enchantment!";
        for (power, text) in [
            (49, None),
            (50, Some(untrained)),
            (299, Some(untrained)),
            (300, None),
        ] {
            let told = with_power(power).why_not_learn(&stats);
            assert_eq!(told.as_deref(), text, "{power}");
        }
        stats.train_skill(item, item.training_cost, 1).unwrap();
        let level = stats.skill_level(item).unwrap();
        assert_eq!(with_power(level + 50).why_not_learn(&stats), None);
        let told = with_power(level + 51).why_not_learn(&stats);
        let text = "You are not skilled enough in Item Enchantment to learn this spell.";
        assert_eq!(told.as_deref(), Some(text));
    }

    /// The levels of the bolts and the times are from the captures.
    #[test]
    fn the_scarab_says_how_a_spell_looks() {
        let looks = |id| {
            let spell = spell(id);
            let first = spell
                .power_ups()
                .first()
                .map(|(pose, time)| (pose.command(), *time));
            (first, spell.intensity())
        };
        assert_eq!(looks(64), (None, 0.0));
        assert_eq!(looks(65).1, 0.2);
        let copper = Some((Command::MagicPowerUp04, 1.07));
        assert_eq!(looks(2644), (copper.clone(), 0.4));
        assert_eq!(looks(1635), (copper, 0.4));
        let purple = Some((Command::MagicPowerUp08Purple, 1.87));
        assert_eq!(looks(2128), (purple.clone(), 1.0));
        assert_eq!(looks(4439), (purple, 1.0));
        // Quick spells have no gesture for the scarab.
        assert_eq!(looks(1425), (None, 0.8));
        assert_eq!(looks(4305), (None, 1.0));
        let unknown = SpellRecord {
            scarab: 0,
            ..self::spell(64)
        };
        assert_eq!(unknown.effect(), None);
    }

    #[test]
    fn spells_do_what_the_client_says() {
        let points = |id, roll| spell(id).points(roll);
        assert_eq!([0.0, 0.5, 0.999].map(|roll| points(7, roll)), [4, 5, 6]);
        assert_eq!([0.0, 0.999].map(|roll| points(6, roll)), [10, 25]);
        for (id, damage) in [
            (59, [26, 52]),
            (65, [26, 52]),
            (81, [26, 52]),
            (82, [42, 84]),
            (83, [52, 105]),
            (84, [68, 136]),
            (85, [84, 168]),
            (2128, [115, 189]),
            (4439, [142, 204]),
            (115, [15, 31]),
            (118, [34, 69]),
            (143, [15, 31]),
            (146, [34, 69]),
        ] {
            assert_eq!([0.0, 0.999].map(|roll| points(id, roll)), damage, "{id}");
        }
    }

    #[test]
    fn skill_lets_bolts_fly_farther() {
        let wave = spell(64);
        assert_eq!(
            [1, 11, 1000].map(|skill| wave.reach(skill)),
            [30.7, 37.7, 75.0]
        );
    }

    /// Bolts of level I by characters without any other rating did 16 to 32 in the captures, but
    /// hardly ever 20. Those of level VII had 75 different values on monsters that take 2.25 times
    /// as much from them.
    #[test]
    fn bolts_do_as_many_different_things_as_in_the_captures() {
        let every = |id: u16, resistance| {
            let spell = spell(id);
            let count = spell.most - spell.least + 1;
            let rolls = (0..count).map(move |it| (f64::from(it) + 0.5) / f64::from(count));
            let all = rolls.map(move |roll| spell.damage(roll, 0, 1.0, 5, resistance));
            all.collect::<Vec<_>>()
        };
        let but_20: Vec<_> = (16..=32).filter(|it| *it != 20).collect();
        assert_eq!(every(64, 1.0), but_20);
        let harder = every(2128, 2.25);
        assert_eq!(harder.len(), 75);
        assert_eq!((harder[0], harder[74]), (270, 446));
    }

    #[test]
    fn bolts_of_monsters_are_rounded_once() {
        let wave = spell(64);
        // 31.5, 15.84 and 10.56
        assert_eq!(wave.damage_by_monster(0.0, wave.most, 0, 1.0), 32);
        assert_eq!(wave.damage_by_monster(0.0, 0, -1, 1.0), 16);
        assert_eq!(wave.damage_by_monster(0.0, 0, 0, 0.66), 11);
    }

    #[test]
    fn a_bolt_depends_on_the_wand_the_rating_and_the_resistance() {
        let wave = spell(64);
        // Half of the most is 15.5, and half of the least 8.
        assert_eq!(wave.damage(0.0, wave.most, 1.0, 0, 1.0), 31);
        assert_eq!(wave.damage(0.0, wave.least, 1.0, 0, 1.0), 24);
        assert_eq!(wave.damage(0.0, 0, 1.0, 0, 0.66), 11);
        assert_eq!(wave.damage(0.0, 0, 1.0, -1, 1.0), 15);
        // The wand doesn't make what a critical hit adds more: 20 + 15.
        assert_eq!(wave.damage(0.0, wave.most, 1.25, 0, 1.0), 35);
        // 16 x 1.25 is 20, and that x 1.05 is 21.
        assert_eq!(wave.damage(0.0, 0, 1.25, 5, 1.0), 21);
        // 24.96, 25.2 and 12.5
        assert_eq!(wave.damage(0.0, 0, 1.56, 5, 0.5), 13);
    }

    #[test]
    fn skill_and_a_wand_make_curses_that_fly_stronger() {
        let corrosion = spell(5387);
        let points = |skill, boost| corrosion.thrown_curse(skill, boost).points;
        assert_eq!(points(1, 1.0), 19.0);
        assert_eq!(points(0, 1.0), 19.0);
        assert!((points(101, 1.0) - 20.9).abs() < 0.001);
        assert!((points(101, 1.5) - 31.35).abs() < 0.001);
        // The rest stays as it is.
        let expected = SpellRecord {
            points: 28.5,
            ..corrosion.clone()
        };
        assert_eq!(corrosion.thrown_curse(1, 1.5), expected);
    }

    /// They have the flag 0x4000 in the client's table.
    #[test]
    fn quick_spells_are_those_of_the_client() {
        let spells = temporary().into_iter();
        let quick = spells.filter(|it| it.quick == 1 && it.effect().is_some());
        let mut ids: Vec<u16> = quick.map(|it| it.id).collect();
        ids.sort_unstable();
        let expected = [
            18, 20, 24, 165, 1421, 1422, 1423, 1424, 1425, 1426, 1445, 1796, 2067, 4305, 5357,
        ];
        assert_eq!(ids, expected);
    }

    /// The hardest that someone can cast has 50 more power than their skill.
    #[test]
    fn harder_spells_of_a_family_take_more_skill_and_reach_less_far() {
        let family = [27, 81, 82, 83, 84, 85, 2128, 4439].map(spell);
        let levels: Vec<_> = family.iter().map(|it| (it.power, it.loss)).collect();
        let expected = [
            (1, 0.0),
            (50, 0.05),
            (100, 0.1),
            (150, 0.15),
            (200, 0.2),
            (250, 0.3),
            (300, 0.15),
            (400, 0.15),
        ];
        assert_eq!(levels, expected);
        let reach = family.each_ref().map(|it| it.reach(50).round());
        assert_eq!(reach, [65.0, 60.0, 55.0, 50.0, 45.0, 40.0, 40.0, 40.0]);
        let imperil = [25, 1323, 1324, 1325, 1326, 1327, 2074, 4312].map(spell);
        let reach = imperil.map(|it| it.reach(100).round());
        assert_eq!(reach, [75.0, 75.0, 75.0, 60.0, 45.0, 30.0, 30.0, 30.0]);
        let best = &family[7];
        assert!(best.chance(349) == 0.0 && best.chance(350) > 0.0);
    }

    #[test]
    fn volleys_reach_less_far_than_blasts_and_take_the_same() {
        for ([blast, volley], power, loss, reach) in [
            ([115, 143], 125, 0.15, [80.0, 65.0]),
            ([118, 146], 275, 0.4, [50.0, 35.0]),
        ] {
            for (id, reach) in [(blast, reach[0]), (volley, reach[1])] {
                let spell = spell(id);
                let takes = (spell.power, spell.loss, spell.lands, spell.recovers);
                assert_eq!(takes, (power, loss, 0.42, 1.32), "{id}");
                assert_eq!(spell.reach(100).round(), f32::min(reach, 75.0), "{id}");
            }
        }
    }

    #[test]
    fn only_gems_cast_some_spells() {
        for id in [2393, 2400] {
            let of_gem = spell(id);
            assert_eq!(of_gem.does(), Some(SpellEffect::EnchantSelf));
            assert_eq!((of_gem.effect(), of_gem.place), (None, 0));
            assert_eq!(of_gem.intensity(), 0.4);
        }
        let stillness = spell(3180);
        assert_eq!(stillness.does(), Some(SpellEffect::DispelSelf));
        assert_eq!((stillness.effect(), stillness.place), (None, 0));
        assert_eq!(stillness.intensity(), 1.0);
        let favor = spell(3811);
        assert_eq!(favor.does(), Some(SpellEffect::EnchantSelf));
        assert_eq!((favor.effect(), favor.place), (None, 0));
        assert!(favor.scarab().is_none());
        // Like a spell of level I
        assert_eq!(favor.intensity(), 0.0);
    }

    #[test]
    fn nobody_can_throw_a_bolt_that_does_not_exist() {
        let wave = spell(64);
        assert!(wave.effect().is_some());
        assert_eq!(SpellRecord { bolt: 1, ..wave }.effect(), None);
    }

    #[test]
    fn draining_gives_twice_the_health_up_to_what_is_missing() {
        let drain = spell(1237);
        assert_eq!(drain.moved(40, 100), [10, 20]);
        assert_eq!(drain.moved(40, 5), [3, 5]);
        assert_eq!(drain.moved(40, 1), [1, 1]);
        assert_eq!(drain.moved(40, 0), [0, 0]);
        // Retail had a limit of 60 for each.
        assert_eq!(drain.moved(1000, 100), [30, 60]);
        assert_eq!(drain.moved(1, 100), [0, 0]);
    }

    /// All of these are from the captures.
    #[test]
    fn turning_vitals_rounds_like_retail() {
        let spell = spell(1676);
        for (points, lost, gained) in [
            (6, 3, 3),
            (30, 15, 13),
            (31, 16, 14),
            (49, 25, 22),
            (56, 28, 25),
            (67, 34, 31),
            (89, 45, 40),
            (95, 48, 43),
            (97, 49, 44),
            (372, 50, 45),
        ] {
            assert_eq!(spell.moved(points, 500), [lost, gained], "{points}");
        }
        for (missing, lost) in [
            (1, 1),
            (17, 18),
            (22, 24),
            (24, 26),
            (25, 27),
            (26, 28),
            (33, 36),
            (34, 37),
            (35, 38),
            (37, 41),
            (41, 45),
            (42, 46),
            (44, 48),
        ] {
            assert_eq!(spell.moved(200, missing), [lost, missing], "{missing}");
        }
    }

    #[test]
    fn nobody_can_turn_a_vital_into_itself() {
        let spell = spell(1676);
        assert!(spell.effect().is_some());
        for (from_vital, vital) in [(4, 4), (0, 6), (4, 0), (4, 5)] {
            let odd = SpellRecord {
                from_vital,
                vital,
                ..spell.clone()
            };
            assert_eq!(odd.effect(), None, "{from_vital} {vital}");
        }
    }

    #[test]
    fn it_can_be_stored() {
        let mut book = book([1, 2]);
        book.add_to_bar(3, 0, 2);
        book.show(SpellBookFilterOptions::WAR);
        let json = serde_json::to_string(&book).unwrap();
        assert_eq!(
            json,
            r#"{"known":[1,2],"bars":[[],[],[],[2],[],[],[],[]],"filter":8}"#
        );
        assert_eq!(serde_json::from_str::<Spellbook>(&json).unwrap(), book);
    }
}
