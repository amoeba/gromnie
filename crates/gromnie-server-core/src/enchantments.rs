//! What spells do to a character for some time, and what it lost by dying.
//!
//! `connection::enchantments` begins and ends them. What they add up to is ACE's
//! `CreatureSkill.Current` and `CreatureVital.GetMaxValue`: vitae takes its part of the
//! character's own points, and spells come on top of what's left.
//!
//! Several spells of the same category can be there at once, but only one of them works:
//! the strongest, and of those the newest (ACE's `GetEnchantmentsTopLayer` in
//! `PropertiesEnchantmentRegistryExtensions.cs`). When it ends, the next one works again.
//!
//! Spells of items work for as long as someone wears these, see `connection::item_spells`.
//! They follow from what the character wears, so the store doesn't have them.

use std::collections::BTreeMap;

use asheron_rs::enums::{
    DamageType, EnchantmentTypeFlags, PropertyFloat, PropertyInt, SpellCategory,
};
use serde::{Deserialize, Serialize};

use crate::armor;
use crate::experience::ATTRIBUTES_COUNT;
use crate::regeneration::BEAT;
use crate::skills::{MAGIC_DEFENSE, STRENGTH};
use crate::spells::SpellRecord;
use crate::store::{FIRST_CHARACTER_ID, LAST_CHARACTER_ID};

/// What an enchantment changes, as in `StatMod`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// The bits of `EnchantmentTypeFlags`.
    pub kind: u32,
    /// For a skill, its number. For an attribute, 1 more than its place in
    /// `CharacterStats::attributes`. For a number of an item, that of `PropertyInt`, and
    /// for what it multiplies, that of `PropertyFloat`.
    pub key: u32,
    /// How much it adds, or what it multiplies by.
    pub points: f32,
}

impl Change {
    /// Whether it multiplies something. Clients list those before the others.
    pub(crate) fn is_factor(&self) -> bool {
        self.kind().contains(EnchantmentTypeFlags::MULTIPLICATIVE)
    }

    /// Whether it does the character good. In the captures, that fits the flag in the client's
    /// table of spells, 107,998 of 107,998 times.
    pub(crate) fn is_beneficial(&self) -> bool {
        self.kind().contains(EnchantmentTypeFlags::BENEFICIAL)
    }

    /// Whether it adds points to a skill, or takes some.
    pub(crate) fn is_of_skill(&self) -> bool {
        const SKILL: EnchantmentTypeFlags = EnchantmentTypeFlags::SKILL
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(SKILL)
    }

    /// The same for all skills at once.
    pub(crate) fn is_of_all_skills(&self) -> bool {
        const SKILLS: EnchantmentTypeFlags = EnchantmentTypeFlags::SKILL
            .union(EnchantmentTypeFlags::MULTIPLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(SKILLS)
    }

    /// The same for an attribute.
    pub(crate) fn is_of_attribute(&self) -> bool {
        const ATTRIBUTE: EnchantmentTypeFlags = EnchantmentTypeFlags::ATTRIBUTE
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(ATTRIBUTE) && (1..=ATTRIBUTES_COUNT as u32).contains(&self.key)
    }

    /// The same for the armor of the whole body.
    pub(crate) fn is_of_armor(&self) -> bool {
        const ARMOR: EnchantmentTypeFlags =
            EnchantmentTypeFlags::BODY_ARMOR_VALUE.union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(ARMOR)
    }

    /// Whether it multiplies the damage of this kind that someone takes.
    fn is_of_resistance(&self, kind: DamageType) -> bool {
        let key = match kind {
            DamageType::SLASHING => PropertyFloat::ResistSlash,
            DamageType::PIERCING => PropertyFloat::ResistPierce,
            DamageType::BLUDGEONING => PropertyFloat::ResistBludgeon,
            DamageType::FIRE => PropertyFloat::ResistFire,
            DamageType::COLD => PropertyFloat::ResistCold,
            DamageType::ACID => PropertyFloat::ResistAcid,
            DamageType::ELECTRIC => PropertyFloat::ResistElectric,
            _ => return false,
        };
        self.multiplies(key)
    }

    /// Whether it multiplies the health that comes back over time.
    fn is_of_healing(&self) -> bool {
        self.multiplies(PropertyFloat::HealthRate)
    }

    /// Whether it changes how well someone can take damage, which works on characters
    /// and monsters.
    pub(crate) fn is_of_toughness(&self) -> bool {
        const KINDS: [DamageType; 7] = [
            DamageType::SLASHING,
            DamageType::PIERCING,
            DamageType::BLUDGEONING,
            DamageType::FIRE,
            DamageType::COLD,
            DamageType::ACID,
            DamageType::ELECTRIC,
        ];
        self.is_of_armor()
            || self.is_of_healing()
            || KINDS.iter().any(|kind| self.is_of_resistance(*kind))
    }

    /// Whether it works on whoever wears or holds an item that has the spell. The others work on the
    /// item, or not at all.
    pub(crate) fn works_from_items(&self) -> bool {
        self.is_of_attribute()
            || self.is_of_skill()
            || self.is_of_weapon()
            || self.is_of_toughness()
            || self.is_of_experience()
    }

    /// Whether it changes something that monsters have too.
    pub(crate) fn works_on_monsters(&self) -> bool {
        self.is_of_toughness()
            || self.is_curse()
            || self.is_of_number(PropertyInt::HealingResistRating)
            || self.is_of_number(PropertyInt::WeaknessRating)
            || self.is_of_skill() && self.key == MAGIC_DEFENSE
            || self.is_of_attribute() && self.key as usize == STRENGTH + 1
    }

    /// Nothing can be multiplied by less than 0.
    fn multiplies(&self, key: PropertyFloat) -> bool {
        const FACTOR: EnchantmentTypeFlags = EnchantmentTypeFlags::FLOAT
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::MULTIPLICATIVE);
        self.kind().contains(FACTOR) && self.key == key as u32 && self.points >= 0.0
    }

    /// Whether it adds to the factor for the experience that someone earns.
    pub(crate) fn is_of_experience(&self) -> bool {
        self.is_of_factor(PropertyFloat::GlobalXpMod) && self.points >= 0.0
    }

    /// Whether it adds to this factor, or takes something from it.
    fn is_of_factor(&self, key: PropertyFloat) -> bool {
        const PART: EnchantmentTypeFlags = EnchantmentTypeFlags::FLOAT
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(PART) && self.key == key as u32
    }

    /// Whether it changes something in `WeaponAura`.
    pub(crate) fn is_of_weapon(&self) -> bool {
        self.is_of_number(PropertyInt::WeaponAuraDamage)
            || self.is_of_number(PropertyInt::WeaponAuraSpeed)
            || self.is_of_factor(PropertyFloat::WeaponAuraOffense)
            || self.is_of_factor(PropertyFloat::WeaponAuraDefense)
            || self.is_of_factor(PropertyFloat::WeaponAuraElemental)
            || self.multiplies(PropertyFloat::WeaponAuraManaConv)
    }

    /// The same for the armor of the item that has the spell.
    pub(crate) fn is_of_item_armor(&self) -> bool {
        self.is_of_number(PropertyInt::ArmorLevel)
    }

    /// Whether it changes how hard a lock is to pick.
    pub(crate) fn is_of_lock(&self) -> bool {
        self.is_of_number(PropertyInt::ResistLockpick)
    }

    /// Whether it adds to what the armor of an item is multiplied by against this kind of damage.
    pub(crate) fn is_of_item_factor(&self, kind: DamageType) -> bool {
        let key = match kind {
            DamageType::SLASHING => PropertyFloat::ArmorModVsSlash,
            DamageType::PIERCING => PropertyFloat::ArmorModVsPierce,
            DamageType::BLUDGEONING => PropertyFloat::ArmorModVsBludgeon,
            DamageType::COLD => PropertyFloat::ArmorModVsCold,
            DamageType::FIRE => PropertyFloat::ArmorModVsFire,
            DamageType::ACID => PropertyFloat::ArmorModVsAcid,
            DamageType::ELECTRIC => PropertyFloat::ArmorModVsElectric,
            _ => return false,
        };
        self.is_of_factor(key)
    }

    /// Whether it changes the damage of the weapon that has the spell.
    pub(crate) fn is_of_item_damage(&self) -> bool {
        self.is_of_number(PropertyInt::Damage)
    }

    /// The same for what a weapon or a wand multiplies the Melee Defense of its holder by.
    pub(crate) fn is_of_item_defense(&self) -> bool {
        self.is_of_factor(PropertyFloat::WeaponDefense)
    }

    /// Whether it changes how well an item protects whoever wears it.
    pub(crate) fn is_of_protection(&self) -> bool {
        self.is_of_item_armor() || armor::KINDS.iter().any(|it| self.is_of_item_factor(*it))
    }

    /// Whether it takes health again and again while it lasts: see `world::curses`.
    pub(crate) fn is_curse(&self) -> bool {
        self.is_of_number(PropertyInt::NetherOverTime) && self.points >= 0.0
    }

    fn is_of_number(&self, key: PropertyInt) -> bool {
        const NUMBER: EnchantmentTypeFlags = EnchantmentTypeFlags::INT
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(NUMBER) && self.key == key as u32
    }

    pub(crate) fn kind(&self) -> EnchantmentTypeFlags {
        EnchantmentTypeFlags::from_bits_retain(self.kind)
    }
}

/// A spell that lasts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Enchantment {
    pub(crate) spell: u16,
    /// Clients tell several of the same spell apart by this. It's from 1 up, and each
    /// spell counts for itself.
    #[serde(default = "first_layer")]
    pub(crate) layer: u16,
    pub(crate) category: u16,
    pub(crate) power: u32,
    /// Whoever or whatever it comes from: any object.
    pub(crate) caster: u32,
    /// How long it lasts, in seconds.
    pub(crate) duration: u32,
    /// How long the character will have been played when it runs out, in seconds. As in
    /// ACE, it only runs out while the character is in the world. `None` if it has no end.
    pub(crate) until: Option<u32>,
    /// How many milliseconds before `until` a cooldown is over, or a curse, as that can decide how
    /// many ticks it has. Other spells have none of that, as they always run out at a whole second.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) early: u16,
    /// What the player is called who cast a curse. The corpse of whoever it kills has that name,
    /// also when the caster is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) caster_name: Option<String>,
    pub(crate) change: Change,
}

/// See `Enchantment::layer`.
pub(crate) const FIRST_LAYER: u16 = 1;
/// Clients know a cooldown by its number with this bit, where others have the number of a spell.
/// It's from the captures, and from the client of September 2013
/// (`CEnchantmentRegistry::OnCooldown` in Mag-nus/acclient-AI-RE at 6d74cf5).
const COOLDOWN: u16 = 0x8000;

fn first_layer() -> u16 {
    FIRST_LAYER
}

fn is_zero(number: &u16) -> bool {
    *number == 0
}

/// The next whole second at or after this age, and how many milliseconds are left until then.
fn whole(age: f64) -> (u32, u16) {
    let next = age.ceil();
    (next as u32, ((next - age) * 1000.0).round() as u16)
}

impl Enchantment {
    /// A spell that someone cast on a character that has been played for `age` seconds.
    pub(crate) fn cast(spell: &SpellRecord, caster: u32, age: u32) -> Self {
        Self {
            spell: spell.id,
            layer: first_layer(),
            category: spell.category,
            power: spell.power,
            caster,
            duration: spell.lasts,
            until: Some(age.saturating_add(spell.lasts)),
            early: 0,
            caster_name: None,
            change: spell.change(),
        }
    }

    /// The same for a curse, which has to know the exact age.
    pub(crate) fn curse(spell: &SpellRecord, caster: u32, age: f64) -> Self {
        let (begun, early) = whole(age);
        let mut curse = Self {
            early,
            ..Self::cast(spell, caster, begun)
        };
        if (FIRST_CHARACTER_ID..=LAST_CHARACTER_ID).contains(&caster) {
            curse.change.points *= Self::MASTERY;
        }
        curse
    }

    /// What a player's curse has more, whatever the spell is.
    ///
    /// In the captures, all 7 Destructive Curses I and III that players cast had just this, such as
    /// 8.4 instead of 8 points, and all 34 curses of players had at least this. The 7,700 of monsters
    /// had other factors, and none of them this one. ACE says that it's the
    /// mastery of a weapon, which every player had with any of them at the end of retail
    /// (`GetHeritageBonus` in `Player_Skills.cs`).
    const MASTERY: f32 = 1.05;

    /// How long the character will have been played when it's over, in seconds. A curse has its
    /// last tick then, or the first one after that.
    fn end(&self) -> f64 {
        self.until.map_or(f64::INFINITY, f64::from) - f64::from(self.early) / 1000.0
    }

    /// Whether it hasn't run out when the character has been played for `age` seconds, and can't
    /// begin later than that. The clock may have been set back.
    ///
    /// A curse is there until its last tick, and then `Enchantments::expire_by` takes it away.
    pub(crate) fn is_there(&self, age: u32) -> bool {
        self.until.is_none_or(|until| {
            let begun = until.saturating_sub(self.duration);
            (age < until || self.change.is_curse()) && begun <= age.saturating_add(1)
        })
    }

    /// What keeps a character that has been played for `age` seconds from using items with this
    /// cooldown again. It isn't a spell, but clients get it like one.
    pub(crate) fn cooldown(number: u16, seconds: u32, character: u32, age: f64) -> Self {
        // It can be so short that a part of a second counts.
        let (begun, early) = whole(age);
        Self {
            spell: COOLDOWN | number,
            layer: first_layer(),
            category: SpellCategory::Cooldown as u16,
            power: 0,
            caster: character,
            duration: seconds,
            until: Some(begun.saturating_add(seconds)),
            early,
            caster_name: None,
            change: Change {
                kind: EnchantmentTypeFlags::COOLDOWN.bits(),
                key: 0,
                points: 0.0,
            },
        }
    }

    /// A spell of an item that someone wears. It has no end of its own.
    pub(crate) fn worn(spell: &SpellRecord, item: u32) -> Self {
        Self {
            until: None,
            ..Self::cast(spell, item, 0)
        }
    }
}

/// What spells on a character change about the weapons in its hands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WeaponAura {
    /// What they add to the most damage that a weapon can do.
    pub(crate) damage: f32,
    /// What they add to the factor for the skill that the character attacks with.
    pub(crate) attack: f32,
    /// The same for Melee Defense. Wands have that too.
    pub(crate) defense: f32,
    /// What they take off the time of a weapon, which makes it faster. In the captures, these
    /// points were above 0, but in ACE World they're below.
    pub(crate) haste: f32,
    /// What they multiply the bonus of a wand for Mana Conversion by.
    pub(crate) mana_conversion: f32,
    /// What they add to the factor of a wand for the damage of war spells.
    pub(crate) spell_damage: f32,
}

/// Without any spells.
impl Default for WeaponAura {
    fn default() -> Self {
        Self {
            damage: 0.0,
            attack: 0.0,
            defense: 0.0,
            haste: 0.0,
            mana_conversion: 1.0,
            spell_damage: 0.0,
        }
    }
}

impl WeaponAura {
    /// Together with the spells on the weapon or wand itself.
    pub(crate) fn and(self, on_item: &Enchantments) -> Self {
        Self {
            damage: self.damage + on_item.item_damage(),
            defense: self.defense + on_item.item_defense(),
            ..self
        }
    }

    /// What's left of a weapon's time. In the captures, it was never below 0.
    pub(crate) fn time(&self, weapon_time: u32) -> u32 {
        (f64::from(weapon_time) - f64::from(self.haste)).round() as u32
    }
}

/// How a new spell gets along with the others of its category, as players read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// There's no other.
    Alone,
    /// The same one works already.
    Refreshes,
    /// It works now instead of this spell.
    Surpasses(u16),
    /// This spell is stronger, and goes on.
    SurpassedBy(u16),
}

/// Everything that changes a character for some time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Enchantments {
    /// How many percent of its skills and vitals the character lost by dying.
    #[serde(default)]
    vitae: u8,
    #[serde(default)]
    spells: Vec<Enchantment>,
    /// The spells of what the character wears, whose casters are the items. Only the world
    /// knows them.
    #[serde(skip)]
    worn: Vec<Enchantment>,
    /// At most one for each number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cooldowns: Vec<Enchantment>,
}

impl Enchantments {
    pub fn vitae(&self) -> u8 {
        self.vitae
    }

    /// At most 100. Whoever calls this knows the limits for the character's level.
    pub fn set_vitae(&mut self, percent: u8) {
        self.vitae = percent.min(100);
    }

    /// Also those of items.
    pub(crate) fn spells(&self) -> impl Iterator<Item = &Enchantment> {
        self.spells.iter().chain(&self.worn)
    }

    /// What works on an item: the spells that someone cast on it, and those that it has itself.
    pub(crate) fn of_item(cast: Vec<Enchantment>, own: Vec<Enchantment>) -> Self {
        Self {
            vitae: 0,
            spells: cast,
            worn: own,
            cooldowns: Vec::new(),
        }
    }

    /// Those that someone cast.
    pub(crate) fn cast(&self) -> &[Enchantment] {
        &self.spells
    }

    pub(crate) fn worn(&self) -> &[Enchantment] {
        &self.worn
    }

    /// Replace the spells of items by these.
    pub(crate) fn set_worn(&mut self, worn: Vec<Enchantment>) {
        self.worn = worn;
    }

    /// Begin a spell. Returns it with its layer, and how it gets along with the others.
    ///
    /// It replaces the same spell, whoever cast that, but not one of an item, and gets the next
    /// layer. In the captures, clients were never told that the older one ran out, and the lists
    /// of spells at login hardly ever had two casts of one. ACE keeps one for each caster.
    ///
    /// The same spell is refreshed then, even if a stronger one works: 602 of 603 times.
    pub(crate) fn add(&mut self, mut new: Enchantment) -> (Enchantment, Standing) {
        let is_same = |it: &Enchantment| it.spell == new.spell;
        let standing = match self.spells().any(is_same) {
            true => Standing::Refreshes,
            false => self.standing(&new),
        };
        new.layer = self.next_layer(new.spell);
        self.spells.retain(|it| it.spell != new.spell);
        self.spells.push(new.clone());
        (new, standing)
    }

    /// Begin a spell on an item or a lock. Returns how it gets along with the others.
    ///
    /// Unlike for spells on characters, the captures mostly say about items that a stronger one
    /// surpasses the new one, even if the same is there: 380 of 449 times.
    pub(crate) fn add_to_thing(&mut self, new: Enchantment) -> Standing {
        let standing = self.standing(&new);
        self.add(new);
        standing
    }

    pub(crate) fn cooldowns(&self) -> &[Enchantment] {
        &self.cooldowns
    }

    /// Begin a cooldown.
    pub(crate) fn cool_down(&mut self, new: Enchantment) {
        self.cooldowns.retain(|it| it.spell != new.spell);
        self.cooldowns.push(new);
    }

    /// How long the character will have been played when the cooldown with this number is over,
    /// in seconds.
    pub(crate) fn cooldown_end(&self, number: u16) -> Option<f64> {
        let mut cooldowns = self.cooldowns.iter();
        let cooldown = cooldowns.find(|it| it.spell == COOLDOWN | number)?;
        Some(cooldown.end())
    }

    /// Begin a spell of an item that the character puts on. Returns the same as `add`.
    pub(crate) fn wear(&mut self, mut new: Enchantment) -> (Enchantment, Standing) {
        new.layer = self.next_layer(new.spell);
        let standing = self.standing(&new);
        self.worn.push(new.clone());
        (new, standing)
    }

    /// End the spells of items for which this is false. Returns them.
    pub(crate) fn keep_worn(&mut self, works: impl Fn(u32) -> bool) -> Vec<Enchantment> {
        self.worn.extract_if(.., |it| !works(it.caster)).collect()
    }

    /// How a new spell gets along with those that are there, also if the same one is. In the
    /// captures, the same spell from someone or something else was refreshed too, 7,197 of 7,203
    /// times, although it got a layer of its own.
    fn standing(&self, new: &Enchantment) -> Standing {
        match self.working(|it| it.category == new.category).next() {
            Some(other) if other.spell == new.spell => Standing::Refreshes,
            Some(other) if other.power > new.power => Standing::SurpassedBy(other.spell),
            Some(other) => Standing::Surpasses(other.spell),
            None => Standing::Alone,
        }
    }

    /// The layer for another spell with this number.
    fn next_layer(&self, spell: u16) -> u16 {
        let same = self.spells().filter(|it| it.spell == spell);
        let top = same.map(|it| it.layer).max().unwrap_or(0);
        top.saturating_add(1)
    }

    /// End spells that someone cast, out of those for which `can_go` is true: as many as `count`
    /// says, or all. Returns them in the order in which clients list them: first those that
    /// multiply something, then the others, and the newest first. If some stay, both the choice and
    /// the order are random, as in the captures. `roll` is from 0 to 1.
    pub(crate) fn dispel(
        &mut self,
        can_go: impl Fn(&Enchantment) -> bool,
        count: Option<usize>,
        roll: impl Fn() -> f64,
    ) -> Vec<Enchantment> {
        let all = self.spells.iter().rev().filter(|it| can_go(it)).cloned();
        let (mut all, others): (Vec<_>, Vec<_>) = all.partition(|it| it.change.is_factor());
        all.extend(others);
        if let Some(count) = count.filter(|count| *count < all.len()) {
            for index in 0..count {
                let left = all.len() - index;
                let chosen = (roll() * left as f64) as usize;
                all.swap(index, index + chosen.min(left - 1));
            }
            all.truncate(count);
        }
        self.spells.retain(|it| !all.contains(it));
        all
    }

    /// Take away the spells and cooldowns that ran out by the time that the character has been played
    /// for `age` seconds. Returns them.
    pub(crate) fn expire(&mut self, age: u32) -> Vec<Enchantment> {
        self.end(age, |curse| curse.end() <= f64::from(age))
    }

    fn end(&mut self, age: u32, is_over: impl Fn(&Enchantment) -> bool) -> Vec<Enchantment> {
        let has_ended = |it: &mut Enchantment| match it.change.is_curse() {
            true => is_over(it),
            false => it.until.is_some_and(|until| until <= age),
        };
        let spells = self.spells.extract_if(.., has_ended);
        spells
            .chain(self.cooldowns.extract_if(.., has_ended))
            .collect()
    }

    /// The same, but curses stay until the first beat of the character at or after their end. The
    /// last one was at the age of `beat`. In the captures, clients heard right after the last tick
    /// that a curse ended: 3,575 of 3,576 times.
    pub(crate) fn expire_by(&mut self, age: u32, beat: f64) -> Vec<Enchantment> {
        self.end(age, |curse| curse.end() <= beat)
    }

    /// What the curses that work take at a tick at the age of `beat`, and who cast them. Hosts can
    /// be late, so the tick can have been due before some of them began.
    pub(crate) fn curses(&self, beat: f64) -> Vec<(u32, f32)> {
        // It's stored in milliseconds.
        let has_begun = |it: &Enchantment| it.end() - f64::from(it.duration) <= beat + 0.001;
        let last = beat - BEAT;
        let working = self.working(|it| it.change.is_curse() && it.end() > last && has_begun(it));
        working.map(|it| (it.caster, it.change.points)).collect()
    }

    /// This curse begins now, at this age. Returns it.
    pub(crate) fn begin_curse(&mut self, new: &Enchantment, age: f64) -> Enchantment {
        let (begun, early) = whole(age);
        let begins = Enchantment {
            until: Some(begun.saturating_add(new.duration)),
            early,
            ..new.clone()
        };
        for it in self.spells.iter_mut().filter(|it| *it == new) {
            *it = begins.clone();
        }
        begins
    }

    /// The curses that were `known` already end no sooner than they did there: see `begin_curse`.
    pub(crate) fn keep_ends(&mut self, known: &[Enchantment]) {
        for it in self.spells.iter_mut().filter(|it| it.change.is_curse()) {
            let is_same = |other: &&Enchantment| {
                (other.spell, other.layer, other.caster) == (it.spell, it.layer, it.caster)
            };
            if let Some(known) = known.iter().find(is_same)
                && known.end() > it.end()
            {
                (it.until, it.early) = (known.until, known.early);
            }
        }
    }

    /// When the first curse ends. There can be a tick after that.
    pub(crate) fn next_curse_end(&self) -> Option<f64> {
        let curses = self.spells.iter().filter(|it| it.change.is_curse());
        curses.map(Enchantment::end).min_by(f64::total_cmp)
    }

    /// Only those for which `Enchantment::is_there` is true then.
    pub(crate) fn at(&self, age: u32) -> Self {
        let is_there = |it: &&Enchantment| it.is_there(age);
        Self {
            vitae: self.vitae,
            spells: self.spells.iter().filter(is_there).cloned().collect(),
            worn: self.worn.clone(),
            cooldowns: self.cooldowns.iter().filter(is_there).cloned().collect(),
        }
    }

    /// When the next spell or cooldown runs out, as in `Enchantment::until`, other than curses.
    pub(crate) fn next_end(&self) -> Option<u32> {
        let spells = self.spells.iter().filter(|it| !it.change.is_curse());
        let all = spells.chain(&self.cooldowns);
        all.filter_map(|it| it.until).min()
    }

    /// The character dies, which ends all spells that would have ended some time, or only those that
    /// do it no good if it `keeps_good` ones. It
    /// leaves the vitae, the spells of items and the cooldowns. Retail's client did the same by itself, and
    /// in the captures, those of items weren't sent again until someone put these on again.
    /// Returns whether it ended any.
    pub(crate) fn purge(&mut self, keeps_good: bool) -> bool {
        let ends =
            |it: &mut Enchantment| it.until.is_some() && !(keeps_good && it.change.is_beneficial());
        let ended = self.spells.extract_if(.., ends);
        ended.count() > 0
    }

    /// How high an attribute is, by its place in `CharacterStats::attributes`, that has
    /// this many points without enchantments. As in ACE (`CreatureAttribute.GetCurrent`),
    /// spells don't lower it below 10, or 1 if it was lower before. Vitae doesn't change
    /// attributes.
    pub(crate) fn attribute(&self, index: usize, points: u32) -> u32 {
        let is_it = |it: &Change| it.is_of_attribute() && it.key as usize == index + 1;
        let least = if points >= 10 { 10 } else { points.min(1) };
        let level = i64::from(points) + self.sum(is_it);
        u32::try_from(level.max(least.into())).unwrap_or(u32::MAX)
    }

    /// How good someone is at a skill who has this many points without enchantments.
    pub(crate) fn skill(&self, id: u32, points: u32) -> u32 {
        let more = self.sum(|it| it.is_of_skill() && it.key == id || it.is_of_all_skills());
        let level = i64::from(self.after_vitae(points)) + more;
        u32::try_from(level.max(0)).unwrap_or(u32::MAX)
    }

    /// What they change about the character's weapons.
    pub(crate) fn weapon_aura(&self) -> WeaponAura {
        WeaponAura {
            damage: self.total(|it| it.is_of_number(PropertyInt::WeaponAuraDamage)),
            attack: self.total(|it| it.is_of_factor(PropertyFloat::WeaponAuraOffense)),
            defense: self.total(|it| it.is_of_factor(PropertyFloat::WeaponAuraDefense)),
            haste: self.total(|it| it.is_of_number(PropertyInt::WeaponAuraSpeed)),
            mana_conversion: self.factor(|it| it.multiplies(PropertyFloat::WeaponAuraManaConv)),
            spell_damage: self.total(|it| it.is_of_factor(PropertyFloat::WeaponAuraElemental)),
        }
    }

    /// How hard a lock with them is to pick that has this resistance without them. As in ACE, that's
    /// never below 0. ACE doesn't change those of 9,999 and more (`GetResistLockpick` in
    /// `Lock.cs`), but in the captures, one had 9,749 after a spell that takes 250.
    pub(crate) fn lock(&self, resistance: u32) -> u32 {
        let changed = i64::from(resistance).saturating_add(self.sum(Change::is_of_lock));
        u32::try_from(changed.max(0)).unwrap_or(u32::MAX)
    }

    /// What they add to the level of an item's armor, or take from it.
    pub(crate) fn item_armor(&self) -> i64 {
        self.sum(Change::is_of_item_armor)
    }

    /// The same for what that's multiplied by against damage of this kind.
    pub(crate) fn item_factor(&self, kind: DamageType) -> f32 {
        self.total(|it| it.is_of_item_factor(kind))
    }

    /// What they add to the most damage that a weapon does, or take from it.
    pub(crate) fn item_damage(&self) -> f32 {
        self.total(Change::is_of_item_damage)
    }

    /// The same for what it multiplies the Melee Defense of its holder by.
    pub(crate) fn item_defense(&self) -> f32 {
        self.total(Change::is_of_item_defense)
    }

    /// The numbers of the spells that work, and aren't surpassed.
    pub(crate) fn working_spells(&self) -> Vec<u16> {
        self.working(|_| true).map(|it| it.spell).collect()
    }

    /// What they add to the armor everywhere, or take from it.
    pub(crate) fn armor(&self) -> f32 {
        self.sum(Change::is_of_armor) as f32
    }

    /// What's left of damage of this kind to someone who takes this part of it without
    /// enchantments. As in ACE (`GetResistanceMod` in `Creature_Properties.cs`), spells that
    /// protect only count if they do more than that, and those that make it worse come on
    /// top.
    ///
    /// The curses that work make all of it worse, by a percent for each 8 points of a tick
    /// (`GetNetherDotDamageRating` in ACE's `EnchantmentManager.cs`). In the captures, that fits
    /// the ticks of several curses at once on players. For hits, it's only from ACE.
    pub(crate) fn resistance(&self, kind: DamageType, own: f32) -> f32 {
        let of_kind = |it: &Change| it.is_of_resistance(kind);
        let less = self.factor(|it| of_kind(it) && it.points < 1.0);
        let more = self.factor(|it| of_kind(it) && it.points > 1.0);
        let rating = (self.total(Change::is_curse) / 8.0).round();
        less.min(own) * more * (1.0 + rating / 100.0)
    }

    /// How much faster health comes back.
    pub(crate) fn healing(&self) -> f32 {
        self.factor(Change::is_of_healing)
    }

    /// What's left of this much health that a kit, a spell or a drain would give back. No capture
    /// shows it, so it's rounded as in ACE (`GetHealAmount` in `Healer.cs`).
    ///
    /// Two stamina potions still gave everything in the captures, so this isn't for the other
    /// vitals. In ACE it is.
    pub(crate) fn healed(&self, health: u32) -> u32 {
        let whole = 100 + self.healing_resistance();
        let part = (u64::from(health) * 200 + whole) / (2 * whole);
        u32::try_from(part).unwrap_or(u32::MAX)
    }

    /// The same for food and potions. In the captures, Festering Curse did that to all 12 health
    /// potions and rations that players had meanwhile, and it was rounded down. ACE rounds to the
    /// nearest number here too (`Food.cs`).
    pub(crate) fn healed_by_food(&self, health: u32) -> u32 {
        let part = u64::from(health) * 100 / (100 + self.healing_resistance());
        u32::try_from(part).unwrap_or(u32::MAX)
    }

    fn healing_resistance(&self) -> u64 {
        let rating = self.sum(|it| it.is_of_number(PropertyInt::HealingResistRating));
        rating.max(0) as u64
    }

    /// What spells take off the damage rating of someone's hits and bolts (`GetDamageRating` in
    /// ACE's `Creature_Rating.cs`).
    pub(crate) fn weakness(&self) -> i32 {
        let rating = self.total(|it| it.is_of_number(PropertyInt::WeaknessRating));
        rating.max(0.0) as i32
    }

    /// What a character gets for experience that a kill or an NPC gives. In the captures, the
    /// fraction was always cut off, and the factor had the precision of an `f32`: 4% more than
    /// 125,000 was 129,999. ACE rounds instead (`EarnXP` in `Player_Xp.cs`).
    pub(crate) fn experience(&self, amount: u64) -> u64 {
        let more = self.total(Change::is_of_experience);
        if more == 0.0 {
            return amount;
        }
        (amount as f64 * f64::from(1.0 + more)) as u64
    }

    /// What all changes like this that work multiply by.
    fn factor(&self, is_one: impl Fn(&Change) -> bool) -> f32 {
        let working = self.working(|it| is_one(&it.change));
        working.map(|it| it.change.points).product()
    }

    /// What all changes like this that work add to a factor or a number.
    fn total(&self, is_one: impl Fn(&Change) -> bool) -> f32 {
        let working = self.working(|it| is_one(&it.change));
        // Adding to -0.0, as `sum` does, would show in the client.
        working.fold(0.0, |total, it| total + it.change.points)
    }

    /// The points of all changes like this that work.
    fn sum(&self, is_one: impl Fn(&Change) -> bool) -> i64 {
        let working = self.working(|it| is_one(&it.change));
        working.map(|it| it.change.points.round() as i64).sum()
    }

    /// The one that works in each category, of the spells like this.
    fn working(&self, is_one: impl Fn(&Enchantment) -> bool) -> impl Iterator<Item = &Enchantment> {
        let mut working = BTreeMap::new();
        // The newest come last.
        for it in self.spells().filter(|it| is_one(it)) {
            let best = working.entry(it.category).or_insert(it);
            if it.power >= best.power {
                *best = it;
            }
        }
        working.into_values()
    }

    /// The highest that a vital can be which has this many points without enchantments.
    pub(crate) fn max_vital(&self, points: u32) -> u32 {
        let least = if points >= 5 { 5 } else { points.min(1) };
        self.after_vitae(points).max(least)
    }

    /// What vitae leaves, rounded to the nearest number.
    fn after_vitae(&self, points: u32) -> u32 {
        let left = u64::from(100 - self.vitae.min(100));
        let points = (u64::from(points) * left + 50) / 100;
        u32::try_from(points).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::MELEE_DEFENSE;
    use crate::spells::temporary;

    fn invulnerability() -> SpellRecord {
        temporary().into_iter().find(|it| it.id == 18).unwrap()
    }

    fn cast(spell: &SpellRecord, caster: u32, age: u32) -> Enchantment {
        Enchantment::cast(spell, caster, age)
    }

    /// Focus Self with this number and power, which adds as many points as that.
    fn focus(id: u16, power: u32) -> SpellRecord {
        let spell = temporary().into_iter().find(|it| it.id == 1421).unwrap();
        SpellRecord {
            id,
            power,
            points: power as f32,
            ..spell
        }
    }

    #[test]
    fn curses_of_players_are_stronger_than_those_of_monsters() {
        let spell = temporary().into_iter().find(|it| it.id == 5339).unwrap();
        let points = |caster| Enchantment::curse(&spell, caster, 0.0).change.points;
        assert_eq!(points(FIRST_CHARACTER_ID), 8.4);
        assert_eq!(points(0x7A9B_4001), 8.0);
    }

    /// That of damage is ACE's.
    #[test]
    fn ratings_leave_less_of_healing_and_of_the_damage_rating() {
        let mut enchantments = Enchantments::default();
        assert_eq!(enchantments.weakness(), 0);
        assert_eq!(enchantments.healed(25), 25);
        for (id, points) in [(5371, 5.0), (5379, 1.0)] {
            let spell = temporary().into_iter().find(|it| it.id == id).unwrap();
            assert_eq!(spell.points, points);
            enchantments.add(cast(&spell, 1, 0));
        }
        assert_eq!(enchantments.healed_by_food(25), 23);
        // 23.8, 0.95 and 42.9 to the nearest number
        assert_eq!([25, 1, 45].map(|it| enchantments.healed(it)), [24, 1, 43]);
        assert_eq!(enchantments.weakness(), 1);
    }

    /// Two that the captures had for level VII and VIII, less what those players had that made their
    /// potions stronger. They gave 100 and 120 points without either.
    #[test]
    fn what_is_left_of_potions_is_rounded_down() {
        let spell = temporary().into_iter().find(|it| it.id == 5371).unwrap();
        for (points, whole, expected) in [(35.0 - 14.0, 100, 82), (45.0 - 7.0, 120, 86)] {
            let mut enchantments = Enchantments::default();
            let spell = SpellRecord {
                points,
                ..spell.clone()
            };
            enchantments.add(cast(&spell, 1, 0));
            assert_eq!(enchantments.healed_by_food(whole), expected);
        }
    }

    #[test]
    fn only_the_strongest_spell_of_a_category_works() {
        const FOCUS: usize = 4;
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&focus(10, 10), 1, 0));
        let (weaker, standing) = enchantments.add(cast(&focus(5, 5), 1, 100));
        assert_eq!((weaker.layer, standing), (1, Standing::SurpassedBy(10)));
        assert_eq!(enchantments.attribute(FOCUS, 100), 110);
        let (_, standing) = enchantments.add(cast(&focus(20, 20), 1, 200));
        assert_eq!(standing, Standing::Surpasses(10));
        assert_eq!(enchantments.attribute(FOCUS, 100), 120);
        let (again, standing) = enchantments.add(cast(&focus(10, 10), 1, 300));
        assert_eq!((again.layer, standing), (2, Standing::Refreshes));
        assert_eq!(enchantments.attribute(FOCUS, 100), 120);
        // Others still add up.
        enchantments.add(cast(&invulnerability(), 1, 300));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);

        // The next one works when it ends.
        assert_eq!(enchantments.expire(1900).len(), 1);
        assert_eq!(enchantments.expire(2000).len(), 1);
        assert_eq!(enchantments.attribute(FOCUS, 100), 110);
    }

    /// The numbers are from retail captures. The spell of level III gives 6%.
    #[test]
    fn spells_give_more_experience() {
        let spell = temporary().into_iter().find(|it| it.id == 5154).unwrap();
        let better = SpellRecord {
            id: 5137,
            power: 3,
            points: 0.06,
            ..spell.clone()
        };
        let mut enchantments = Enchantments::default();
        assert_eq!(enchantments.experience(125_000), 125_000);
        enchantments.wear(Enchantment::worn(&spell, 1));
        for (amount, expected) in [
            (0, 0),
            (1_000, 1_039),
            (4_500, 4_679),
            (32_173, 33_459),
            (125_000, 129_999),
            (100_000_000, 103_999_996),
            (527_039_333, 548_120_886),
        ] {
            assert_eq!(enchantments.experience(amount), expected);
        }
        // Only the better one works.
        enchantments.wear(Enchantment::worn(&better, 2));
        assert_eq!(enchantments.experience(375_000), 397_499);
        assert_eq!(enchantments.experience(100_000_000), 105_999_994);
    }

    /// The operator can make a spell weaker while an older cast of it still works.
    #[test]
    fn a_spell_on_a_thing_is_never_surpassed_by_itself() {
        let mut enchantments = Enchantments::default();
        let mut add = |power| enchantments.add_to_thing(cast(&focus(10, power), 1, 0));
        assert_eq!(add(10), Standing::Alone);
        assert_eq!(add(5), Standing::Refreshes);
        assert_eq!(enchantments.spells().count(), 1);
    }

    #[test]
    fn a_new_cast_replaces_the_same_spell_of_anyone() {
        let mut enchantments = Enchantments::default();
        let mut add = |caster, age| {
            let (new, standing) = enchantments.add(cast(&focus(10, 10), caster, age));
            let there: Vec<_> = enchantments.spells().map(|it| it.layer).collect();
            (new.layer, standing, there)
        };
        assert_eq!(add(1, 0), (1, Standing::Alone, vec![1]));
        assert_eq!(add(1, 10), (2, Standing::Refreshes, vec![2]));
        assert_eq!(add(2, 20), (3, Standing::Refreshes, vec![3]));
        assert_eq!(add(1, 30), (4, Standing::Refreshes, vec![4]));
        assert_eq!(enchantments.attribute(4, 100), 110);
        assert_eq!(enchantments.expire(1829), []);
        assert_eq!(enchantments.expire(1830).len(), 1);
        let (next, standing) = enchantments.add(cast(&focus(10, 10), 1, 1900));
        assert_eq!((next.layer, standing), (1, Standing::Alone));
    }

    #[test]
    fn a_cast_spell_does_not_replace_that_of_an_item() {
        const HELM: u32 = 0x8000_0001;
        const ROBE: u32 = 0x8000_0002;
        let layers = |it: &Enchantments| -> Vec<_> { it.spells().map(|it| it.layer).collect() };
        let mut enchantments = Enchantments::default();
        enchantments.wear(Enchantment::worn(&focus(10, 10), HELM));
        for layer in [2, 3] {
            let (new, standing) = enchantments.add(cast(&focus(10, 10), 1, 0));
            assert_eq!((new.layer, standing), (layer, Standing::Refreshes));
            assert_eq!(layers(&enchantments), [layer, 1]);
        }
        // Nor the other way round
        let (robe, _) = enchantments.wear(Enchantment::worn(&focus(10, 10), ROBE));
        assert_eq!(robe.layer, 4);
        assert_eq!(layers(&enchantments), [3, 1, 4]);
        assert_eq!(enchantments.expire(1800).len(), 1);
        assert_eq!(layers(&enchantments), [1, 4]);
    }

    /// Until December 2026, each caster had a spell of its own.
    #[test]
    fn characters_can_still_have_a_spell_twice_from_before() {
        let both = [1, 2].map(|layer| Enchantment {
            layer,
            ..cast(&focus(10, 10), layer.into(), 0)
        });
        let stored = serde_json::json!({ "vitae": 0, "spells": both });
        let mut stored: Enchantments = serde_json::from_value(stored).unwrap();
        assert_eq!(stored.spells().count(), 2);
        assert_eq!(stored.attribute(4, 100), 110);
        assert_eq!(stored.clone().expire(1800).len(), 2);
        let (new, standing) = stored.add(cast(&focus(10, 10), 3, 10));
        assert_eq!((new.layer, standing), (3, Standing::Refreshes));
        assert_eq!(stored.spells().collect::<Vec<_>>(), [&new]);
    }

    #[test]
    fn spells_of_items_get_along_with_the_others() {
        const FOCUS: usize = 4;
        const HELM: u32 = 0x8000_0001;
        const ROBE: u32 = 0x8000_0002;
        let worn = |id, power, item| Enchantment::worn(&focus(id, power), item);
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&focus(10, 10), 1, 0));
        let (helm, standing) = enchantments.wear(worn(20, 20, HELM));
        assert_eq!((helm.layer, standing), (1, Standing::Surpasses(10)));
        let (robe, standing) = enchantments.wear(worn(20, 20, ROBE));
        assert_eq!((robe.layer, standing), (2, Standing::Refreshes));
        assert_eq!(enchantments.attribute(FOCUS, 100), 120);
        // The other way round
        let (_, standing) = enchantments.add(cast(&focus(10, 10), 1, 0));
        assert_eq!(standing, Standing::Refreshes);
        let (_, standing) = enchantments.add(cast(&focus(15, 15), 1, 0));
        assert_eq!(standing, Standing::SurpassedBy(20));
        let (own, standing) = enchantments.add(cast(&focus(30, 30), 1, 0));
        assert_eq!((own.layer, standing), (1, Standing::Surpasses(20)));
        let (_, standing) = enchantments.wear(worn(5, 5, ROBE));
        assert_eq!(standing, Standing::SurpassedBy(30));

        assert!(enchantments.purge(false));
        assert_eq!(
            enchantments.attribute(FOCUS, 100),
            120,
            "not those of items"
        );
        let ended = enchantments.keep_worn(|item| item == HELM);
        let ended: Vec<_> = ended.iter().map(|it| (it.spell, it.layer)).collect();
        assert_eq!(ended, [(20, 2), (5, 1)]);
        assert_eq!(enchantments.attribute(FOCUS, 100), 120);
        assert_eq!(enchantments.keep_worn(|_| false), [helm]);
        assert_eq!(enchantments, Enchantments::default());
    }

    /// These were cast in this order.
    fn weakened() -> Enchantments {
        let mut enchantments = Enchantments::default();
        for id in [171, 3, 24, 21, 280, 25] {
            let spell = temporary().into_iter().find(|it| it.id == id).unwrap();
            enchantments.add(cast(&spell, 1, 0));
        }
        enchantments
    }

    fn ids(spells: &[Enchantment]) -> Vec<u16> {
        spells.iter().map(|it| it.spell).collect()
    }

    #[test]
    fn dispels_end_spells_in_the_order_of_the_clients_lists() {
        let harms = |it: &Enchantment| !it.change.is_beneficial();
        for count in [None, Some(5), Some(6)] {
            let mut enchantments = weakened();
            let ended = enchantments.dispel(harms, count, || panic!("no need to choose"));
            assert_eq!(ids(&ended), [21, 171, 25, 280, 3]);
            assert_eq!(ids(enchantments.cast()), [24]);
            assert_eq!(enchantments.dispel(harms, count, || 0.0), []);
        }
    }

    #[test]
    fn dispels_choose_at_random_if_there_are_too_many() {
        for (roll, expected, left) in [
            (0.0, [21, 171, 25], vec![3, 280]),
            (0.5, [25, 280, 171], vec![3, 21]),
            (0.999, [3, 21, 171], vec![280, 25]),
        ] {
            let mut enchantments = weakened();
            let ended = enchantments.dispel(|it| it.spell != 24, Some(3), || roll);
            assert_eq!(ids(&ended), expected, "{roll}");
            enchantments.dispel(|it| it.spell == 24, None, || roll);
            assert_eq!(ids(enchantments.cast()), left, "{roll}");
        }
    }

    #[test]
    fn dispels_leave_vitae_and_the_spells_of_items() {
        let mut enchantments = Enchantments::default();
        enchantments.set_vitae(5);
        enchantments.wear(Enchantment::worn(&focus(10, 10), 0x8000_0001));
        assert_eq!(enchantments.dispel(|_| true, None, || 0.0), []);
        assert_eq!((enchantments.vitae(), enchantments.worn().len()), (5, 1));
    }

    #[test]
    fn spells_of_items_are_not_stored() {
        let mut enchantments = Enchantments::default();
        enchantments.wear(Enchantment::worn(&focus(10, 10), 0x8000_0001));
        let stored = serde_json::to_string(&enchantments).unwrap();
        let stored: Enchantments = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored, Enchantments::default());
    }

    #[test]
    fn attributes_do_not_go_below_ten() {
        let mut spell = focus(10, 10);
        spell.points = -50.0;
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&spell, 1, 0));
        let focus = [0, 5, 10, 55, 100].map(|points| enchantments.attribute(4, points));
        assert_eq!(focus, [0, 1, 10, 10, 50]);
        assert_eq!(enchantments.attribute(5, 100), 100);
    }

    #[test]
    fn some_spells_have_no_end() {
        let mut enchantments = Enchantments::default();
        enchantments.add(Enchantment {
            until: None,
            ..cast(&focus(10, 10), 0x8000_0001, 0)
        });
        assert_eq!(enchantments.next_end(), None);
        assert!(enchantments.expire(u32::MAX).is_empty());
        assert!(!enchantments.purge(false));
        assert_eq!(enchantments.attribute(4, 100), 110);
    }

    #[test]
    fn a_spell_raises_only_its_skill() {
        let mut enchantments = Enchantments::default();
        let (first, standing) = enchantments.add(cast(&invulnerability(), 1, 0));
        assert_eq!((first.layer, standing), (1, Standing::Alone));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);
        assert_eq!(enchantments.skill(MELEE_DEFENSE + 1, 100), 100);
        let (again, standing) = enchantments.add(cast(&invulnerability(), 1, 50));
        assert_eq!((again.layer, standing), (2, Standing::Refreshes));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110, "only once");
        assert_eq!(enchantments.next_end(), Some(1850));
    }

    #[test]
    fn auras_only_change_weapons() {
        let aura = |id| temporary().into_iter().find(|it| it.id == id).unwrap();
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&invulnerability(), 1, 0));
        assert_eq!(enchantments.weapon_aura(), WeaponAura::default());
        for (id, change) in [
            (35, |it: &mut WeaponAura| it.damage = 2.0),
            (1587, |it: &mut WeaponAura| it.attack = 0.03),
            (1599, |it: &mut WeaponAura| it.defense = 0.03),
            (49, |it: &mut WeaponAura| it.haste = 10.0),
            (1475, |it: &mut WeaponAura| it.mana_conversion = 1.1),
            (3253, |it: &mut WeaponAura| it.spell_damage = 0.01),
        ] as [(u16, fn(&mut WeaponAura)); 6]
        {
            let mut expected = enchantments.weapon_aura();
            change(&mut expected);
            enchantments.add(cast(&aura(id), 1, 0));
            assert_eq!(enchantments.weapon_aura(), expected, "{id}");
            // There's no such skill, but a store could have anything.
            assert_eq!(enchantments.skill(aura(id).stat_key, 100), 100);
        }
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);
        assert_eq!(enchantments.experience(1_000), 1_000);
        // Of the same kind, only the strongest works.
        enchantments.add(cast(&aura(1612), 1, 0));
        assert_eq!(enchantments.weapon_aura().damage, 4.0);
    }

    #[test]
    fn a_weapon_takes_no_less_time_than_none() {
        let time = |haste, time| {
            let aura = WeaponAura {
                haste,
                ..WeaponAura::default()
            };
            aura.time(time)
        };
        assert_eq!([0, 5, 10, 35].map(|it| time(10.0, it)), [0, 0, 0, 25]);
        assert_eq!(time(-10.0, 35), 45);
        assert_eq!(time(0.0, u32::MAX), u32::MAX);
        assert_eq!(time(f32::MIN, 1), u32::MAX);
    }

    #[test]
    fn spells_on_a_weapon_count_together_with_auras() {
        let spell = |id| {
            cast(
                &temporary().into_iter().find(|it| it.id == id).unwrap(),
                1,
                0,
            )
        };
        let aura = WeaponAura {
            damage: 4.0,
            defense: 0.03,
            haste: 10.0,
            ..WeaponAura::default()
        };
        // Blood Loather and Lure Blade
        let on_weapon = Enchantments::of_item(vec![spell(36), spell(1606)], Vec::new());
        let both = WeaponAura {
            damage: 2.0,
            defense: 0.0,
            ..aura
        };
        assert_eq!(aura.and(&on_weapon), both);
        assert_eq!(aura.and(&Enchantments::default()), aura);
    }

    #[test]
    fn spells_on_a_lock_do_not_take_more_than_there_is() {
        let spell = |id| temporary().into_iter().find(|it| it.id == id).unwrap();
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&invulnerability(), 1, 0));
        assert_eq!(enchantments.lock(122), 122);
        // Weaken Lock I and VI: only the stronger one works.
        for (id, left) in [(1581, 112), (1586, 0)] {
            enchantments.add(cast(&spell(id), 1, 0));
            assert_eq!(enchantments.lock(122), left);
        }
        assert_eq!(enchantments.lock(9999), 9849);
        enchantments.add(cast(&spell(1575), 1, 0));
        assert_eq!(enchantments.lock(150), 10);
        assert_eq!(
            enchantments.skill(PropertyInt::ResistLockpick as u32, 100),
            100
        );
        let mut hardest = spell(1575);
        hardest.points = f32::MAX;
        enchantments.add(cast(&hardest, 2, 0));
        assert_eq!(enchantments.lock(u32::MAX), u32::MAX);
    }

    /// In the captures, it added to what other spells did.
    #[test]
    fn a_cloak_can_make_all_skills_better() {
        let skills = temporary().into_iter().find(|it| it.id == 5753).unwrap();
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&invulnerability(), 1, 0));
        enchantments.add(cast(&skills, 1, 0));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 130);
        assert_eq!(enchantments.skill(MELEE_DEFENSE + 1, 100), 120);
        // In the captures, it began anew as the second layer, and ended only once.
        let (again, _) = enchantments.add(cast(&skills, 1, 5));
        assert_eq!((again.layer, again.until), (2, Some(25)));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 130, "only once");
        let ended = enchantments.expire_by(25, 25.0);
        assert_eq!(ended.len(), 1);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);
    }

    #[test]
    fn skills_do_not_go_below_nothing() {
        let mut spell = invulnerability();
        spell.points = -20.0;
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&spell, 1, 0));
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 15), 0);
    }

    #[test]
    fn spells_change_armor_resistances_and_healing() {
        let mut enchantments = Enchantments::default();
        assert_eq!((enchantments.armor(), enchantments.healing()), (0.0, 1.0));
        assert_eq!(enchantments.resistance(DamageType::FIRE, 0.95), 0.95);
        for id in [24, 25, 20, 165, 171] {
            let spell = temporary().into_iter().find(|it| it.id == id).unwrap();
            enchantments.add(cast(&spell, 1, 0));
        }
        assert_eq!(enchantments.armor(), 0.0, "20 more and 20 less");
        let healing = enchantments.healing();
        assert!((healing - 1.1 * 0.91).abs() < 1e-6, "{healing}");
        // Either the spell or the player's own resistance counts, not both.
        let resistance = |kind, own| enchantments.resistance(kind, own);
        assert_eq!(resistance(DamageType::FIRE, 0.95), 0.91);
        assert_eq!(resistance(DamageType::FIRE, 0.5), 0.5);
        assert_eq!(resistance(DamageType::COLD, 0.95), 0.95);

        // What makes someone weaker comes on top.
        let spell = temporary().into_iter().find(|it| it.id == 21).unwrap();
        enchantments.add(cast(&spell, 1, 0));
        let fire = enchantments.resistance(DamageType::FIRE, 0.5);
        assert!((fire - 0.55).abs() < 1e-6, "{fire}");
    }

    #[test]
    fn spells_run_out() {
        let mut enchantments = Enchantments::default();
        enchantments.add(cast(&invulnerability(), 1, 10));
        assert!(enchantments.expire(1809).is_empty());
        let ended = enchantments.expire(1810);
        assert_eq!(ended.iter().map(|it| it.spell).collect::<Vec<_>>(), [18]);
        assert_eq!(enchantments, Enchantments::default());
        assert_eq!(enchantments.next_end(), None);
    }

    /// As in ACE, spells add to what vitae leaves.
    #[test]
    fn vitae_takes_a_part_of_skills_and_vitals() {
        let mut enchantments = Enchantments::default();
        assert_eq!(enchantments.max_vital(0), 0);
        enchantments.add(cast(&invulnerability(), 1, 0));
        enchantments.set_vitae(5);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 105);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 10), 20, "9.5 is 10");
        assert_eq!(enchantments.max_vital(101), 96, "95.95");
        enchantments.set_vitae(200);
        assert_eq!(enchantments.vitae(), 100);
        assert_eq!(enchantments.max_vital(100), 5);
        assert_eq!(enchantments.max_vital(4), 1);
    }

    #[test]
    fn a_cooldown_is_over_after_its_time_but_not_by_dying() {
        let mut enchantments = Enchantments::default();
        enchantments.cool_down(Enchantment::cooldown(3, 30, 1, 100.0));
        enchantments.cool_down(Enchantment::cooldown(2, 60, 1, 100.0));
        let ends = |it: &Enchantments| [3, 2, 1].map(|number| it.cooldown_end(number));
        assert_eq!(ends(&enchantments), [Some(130.0), Some(160.0), None]);
        // It isn't a spell.
        assert_eq!(enchantments.spells().count(), 0);
        assert!(!enchantments.purge(false));
        enchantments.cool_down(Enchantment::cooldown(3, 30, 1, 109.25));
        assert_eq!(ends(&enchantments), [Some(139.25), Some(160.0), None]);
        assert_eq!(enchantments.next_end(), Some(140));
        assert_eq!(ends(&enchantments.at(140)), [None, Some(160.0), None]);
        assert!(enchantments.expire(139).is_empty());
        let ended = enchantments.expire(140);
        let ended: Vec<_> = ended.iter().map(|it| (it.spell, it.layer)).collect();
        assert_eq!(ended, [(0x8003, 1)]);
        assert_eq!(ends(&enchantments), [None, Some(160.0), None]);
    }

    #[test]
    fn dying_can_leave_good_spells() {
        let good = cast(&invulnerability(), 1, 0);
        let bad = |spell, until| {
            let mut bad = cast(&focus(spell, 10), 1, 0);
            bad.change.kind &= !EnchantmentTypeFlags::BENEFICIAL.bits();
            Enchantment { until, ..bad }
        };
        let endless = bad(11, None);
        let mut enchantments = Enchantments::default();
        for spell in [&good, &bad(10, Some(1800)), &endless] {
            enchantments.add(spell.clone());
        }
        enchantments.cool_down(Enchantment::cooldown(3, 30, 1, 100.0));
        assert!(enchantments.purge(true));
        let left: Vec<_> = enchantments.spells().map(|it| it.spell).collect();
        assert_eq!(left, [good.spell, endless.spell]);
        assert_eq!(enchantments.cooldowns().len(), 1);
        assert!(!enchantments.purge(true), "there's nothing bad left");
        assert!(enchantments.purge(false));
        let left: Vec<_> = enchantments.spells().map(|it| it.spell).collect();
        assert_eq!(left, [endless.spell]);
    }

    #[test]
    fn dying_ends_spells_but_not_vitae() {
        let mut enchantments = Enchantments::default();
        enchantments.set_vitae(5);
        assert!(!enchantments.purge(false));
        enchantments.add(cast(&invulnerability(), 1, 0));
        assert!(enchantments.purge(false));
        assert_eq!(
            (enchantments.spells().count(), enchantments.vitae()),
            (0, 5)
        );
    }
}
