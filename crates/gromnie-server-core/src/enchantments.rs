//! What spells do to a character for some time, and what it lost by dying.
//!
//! `connection::enchantments` begins and ends them. What they add up to is ACE's
//! `CreatureSkill.Current` and `CreatureVital.GetMaxValue`: vitae takes its part of the
//! character's own points, and spells come on top of what's left.
//!
//! TODO: Several spells of the same category at once, of which only the strongest one
//! works. No two of the spells so far share one.

use asheron_rs::enums::{EnchantmentTypeFlags, PropertyInt};
use serde::{Deserialize, Serialize};

use crate::spells::SpellRecord;

/// What an enchantment changes, as in `StatMod`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The bits of `EnchantmentTypeFlags`.
    pub kind: u32,
    /// For a skill, its number. For a number of an item, that of `PropertyInt`.
    pub key: u32,
    pub points: i32,
}

impl Change {
    /// Whether it adds points to a skill, or takes some.
    pub(crate) fn is_of_skill(&self) -> bool {
        const SKILL: EnchantmentTypeFlags = EnchantmentTypeFlags::SKILL
            .union(EnchantmentTypeFlags::SINGLE_STAT)
            .union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(SKILL)
    }

    /// The same for the armor of the whole body.
    pub(crate) fn is_of_armor(&self) -> bool {
        const ARMOR: EnchantmentTypeFlags =
            EnchantmentTypeFlags::BODY_ARMOR_VALUE.union(EnchantmentTypeFlags::ADDITIVE);
        self.kind().contains(ARMOR)
    }

    /// The same for the damage of the character's weapon.
    pub(crate) fn is_of_weapon(&self) -> bool {
        self.is_of_number(PropertyInt::WeaponAuraDamage)
    }

    /// The same for the armor of the item that has the spell.
    pub(crate) fn is_of_item_armor(&self) -> bool {
        self.is_of_number(PropertyInt::ArmorLevel)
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

/// A spell that lasts for some time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enchantment {
    pub(crate) spell: u16,
    pub(crate) category: u16,
    pub(crate) power: u32,
    pub(crate) caster: u32,
    /// How long it lasts, in seconds.
    pub(crate) duration: u32,
    /// How long the character will have been played when it runs out, in seconds. As in
    /// ACE, it only runs out while the character is in the world.
    pub(crate) until: u32,
    pub(crate) change: Change,
}

/// Everything that changes a character for some time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enchantments {
    /// How many percent of its skills and vitals the character lost by dying.
    #[serde(default)]
    vitae: u8,
    #[serde(default)]
    spells: Vec<Enchantment>,
}

impl Enchantments {
    pub fn vitae(&self) -> u8 {
        self.vitae
    }

    /// At most 100. Whoever calls this knows the limits for the character's level.
    pub fn set_vitae(&mut self, percent: u8) {
        self.vitae = percent.min(100);
    }

    pub(crate) fn spells(&self) -> &[Enchantment] {
        &self.spells
    }

    /// Begin a spell, for a character that has been played for `age` seconds. Returns
    /// it, and whether the character had it already. Then it begins again.
    pub(crate) fn add(
        &mut self,
        spell: &SpellRecord,
        caster: u32,
        age: u32,
    ) -> (Enchantment, bool) {
        let enchantment = Enchantment {
            spell: spell.id,
            category: spell.category,
            power: spell.power,
            caster,
            duration: spell.lasts,
            until: age.saturating_add(spell.lasts),
            change: spell.change(),
        };
        let had = self.spells.len();
        self.spells.retain(|it| it.spell != spell.id);
        let is_refreshed = self.spells.len() < had;
        self.spells.push(enchantment.clone());
        (enchantment, is_refreshed)
    }

    /// Take away the spells that ran out by the time that the character has been played
    /// for `age` seconds. Returns their numbers.
    pub(crate) fn expire(&mut self, age: u32) -> Vec<u16> {
        let expired = self.spells.extract_if(.., |it| it.until <= age);
        expired.map(|it| it.spell).collect()
    }

    /// When the next spell runs out, as in `Enchantment::until`.
    pub(crate) fn next_end(&self) -> Option<u32> {
        self.spells.iter().map(|it| it.until).min()
    }

    /// The character dies, which ends all spells but leaves the vitae. Returns whether
    /// there were any.
    pub(crate) fn purge(&mut self) -> bool {
        let had_any = !self.spells.is_empty();
        self.spells.clear();
        had_any
    }

    /// How good someone is at a skill who has this many points without enchantments.
    pub(crate) fn skill(&self, id: u32, points: u32) -> u32 {
        let more = self.sum(|it| it.is_of_skill() && it.key == id);
        let level = i64::from(self.after_vitae(points)) + more;
        u32::try_from(level.max(0)).unwrap_or(u32::MAX)
    }

    /// What they add to the most damage that the character's weapon can do.
    pub(crate) fn weapon_damage(&self) -> f32 {
        self.sum(Change::is_of_weapon) as f32
    }

    /// The points of all changes like this.
    fn sum(&self, is_one: impl Fn(&Change) -> bool) -> i64 {
        let changes = self.spells.iter().map(|it| it.change);
        let changes = changes.filter(|it| is_one(it));
        changes.map(|it| i64::from(it.points)).sum()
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

    #[test]
    fn a_spell_raises_only_its_skill() {
        let mut enchantments = Enchantments::default();
        assert!(!enchantments.add(&invulnerability(), 1, 0).1);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);
        assert_eq!(enchantments.skill(MELEE_DEFENSE + 1, 100), 100);
        assert!(enchantments.add(&invulnerability(), 1, 50).1);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110, "only once");
        assert_eq!(enchantments.next_end(), Some(1850));
    }

    #[test]
    fn an_aura_only_changes_weapons() {
        let aura = temporary().into_iter().find(|it| it.id == 35).unwrap();
        let mut enchantments = Enchantments::default();
        enchantments.add(&invulnerability(), 1, 0);
        assert_eq!(enchantments.weapon_damage(), 0.0);
        enchantments.add(&aura, 1, 0);
        assert_eq!(enchantments.weapon_damage(), 2.0);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 100), 110);
        // There's no such skill, but a store could have anything.
        assert_eq!(enchantments.skill(aura.stat_key, 100), 100);
    }

    #[test]
    fn skills_do_not_go_below_nothing() {
        let mut spell = invulnerability();
        spell.points = -20.0;
        let mut enchantments = Enchantments::default();
        enchantments.add(&spell, 1, 0);
        assert_eq!(enchantments.skill(MELEE_DEFENSE, 15), 0);
    }

    #[test]
    fn spells_run_out() {
        let mut enchantments = Enchantments::default();
        enchantments.add(&invulnerability(), 1, 10);
        assert!(enchantments.expire(1809).is_empty());
        assert_eq!(enchantments.expire(1810), [18]);
        assert_eq!(enchantments, Enchantments::default());
        assert_eq!(enchantments.next_end(), None);
    }

    /// As in ACE, spells add to what vitae leaves.
    #[test]
    fn vitae_takes_a_part_of_skills_and_vitals() {
        let mut enchantments = Enchantments::default();
        assert_eq!(enchantments.max_vital(0), 0);
        enchantments.add(&invulnerability(), 1, 0);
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
    fn dying_ends_spells_but_not_vitae() {
        let mut enchantments = Enchantments::default();
        enchantments.set_vitae(5);
        assert!(!enchantments.purge());
        enchantments.add(&invulnerability(), 1, 0);
        assert!(enchantments.purge());
        assert_eq!((enchantments.spells(), enchantments.vitae()), (&[][..], 5));
    }
}
