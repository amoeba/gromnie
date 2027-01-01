//! Spells that last: storing them, ending them, and what the player's client is told.
//!
//! The order and all numbers are those of retail captures from January 2017.

use std::time::Duration;

use asheron_rs::enums::{
    EnchantmentRegistryFlags, EnchantmentTypeFlags, EquipmentSet, GameEvent, Sound, SpellCategory,
};
use asheron_rs::gameevents::{
    MagicDispelMultipleEnchantments, MagicRemoveEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::types::{
    Enchantment as EnchantmentData, EnchantmentRegistry, LayeredSpellId, ObjectId, PackableList,
    SpellId, StatMod,
};

use super::Connection;
use super::kills::RETRY_AFTER;
use super::waking::time_left;
use crate::cloaks;
use crate::enchantments::{Change, Enchantment, Enchantments, Standing};
use crate::experience::CharacterStats;
use crate::spells::SpellRecord;
use crate::world::World;
use crate::world::casting::Cast;
use crate::world::character_locks::CharacterLocks;
use crate::world::examine::roll;

/// What retail sent as the limit for spells that don't degrade.
const NO_LIMIT: f32 = -666.0;

/// Vitae is a spell of its own. These are its number and power in the client's spell
/// table (0x0E00000E in client_portal.dat).
const VITAE: u16 = 666;
const VITAE_POWER: u32 = 30;

impl Connection {
    /// How long until a spell on the character runs out.
    pub(super) fn enchantment_ends_in(&self, now: f64) -> Option<Duration> {
        let left = self.presence.as_ref()?.enchantment_left(now)?;
        if self.logging_off.is_some() {
            return None;
        }
        let left = Duration::from_secs_f64(left);
        // The store may have failed.
        Some(left.max(time_left(self.earning_waits_until, now, RETRY_AFTER)))
    }

    /// Put a spell on the player's own character, and store that. Returns what the
    /// client is told, and how the spell gets along with others. `None` if that fails.
    pub(super) async fn enchant(
        &mut self,
        spell: &SpellRecord,
    ) -> Option<(Vec<Vec<u8>>, Standing)> {
        let (id, _) = self.actor_identity();
        let locks = self.lock_items(None).await?;
        let added = self.change_enchantments(&locks, |enchantments, age| {
            enchantments.add(Enchantment::cast(spell, id, age as u32))
        });
        let (enchantment, standing) = added.await?;
        Some((self.build_enchantment(&enchantment), standing))
    }

    /// Change the enchantments of the player's own character, which has been played for as
    /// many seconds as `change` gets, and store that. `None` if that fails.
    pub(super) async fn change_enchantments<T>(
        &mut self,
        _: &CharacterLocks,
        change: impl Fn(&mut Enchantments, f64) -> T,
    ) -> Option<T> {
        let presence = self.presence.as_ref()?;
        // A death has to be stored first, as that ends all spells.
        if presence.has_unstored_death() {
            return None;
        }
        let (id, _) = self.actor_identity();
        let age = presence.exact_age((self.now_fn)())?;
        let change = |stats: &mut CharacterStats| change(&mut stats.enchantments, age);
        let (stats, outcome) = self.update_stats(id, change).await?;
        if let Some(presence) = &self.presence {
            presence.set_stats((self.now_fn)(), &stats);
        }
        Some(outcome)
    }

    /// End spells on the player's own character by casting this one, and store that. Returns what
    /// the client is told, and how the text about it goes on. `None` if that fails.
    pub(super) async fn dispel(&mut self, spell: &SpellRecord) -> Option<(Vec<Vec<u8>>, String)> {
        let (outputs, ended) = self.end_own(spell).await?;
        Some((outputs, ended.describe("dispel")))
    }

    /// The same, whoever cast it. Returns what the client is told, and what ended.
    pub(super) async fn end_own(&mut self, spell: &SpellRecord) -> Option<(Vec<Vec<u8>>, Ended)> {
        let _locks = self.lock_items(None).await?;
        let presence = self.presence.as_ref()?;
        // A death has to be stored first, as that ends all spells.
        if presence.has_unstored_death() {
            return None;
        }
        let (id, _) = self.actor_identity();
        let age = presence.age((self.now_fn)())?;
        let world = self.world.clone();
        let known = self.known_spells(&world).await?;
        let change =
            |stats: &mut CharacterStats| end_by(known, spell, &mut stats.enchantments, age);
        let (stats, ended) = self.update_stats(id, change).await?;
        // Others may have cast some of them while this waited for the lock. The client has to hear
        // first that those began.
        let mut outputs = self.drain_mailbox();
        if let Some(presence) = &self.presence {
            presence.set_stats((self.now_fn)(), &stats);
        }
        outputs.extend(self.build_dispelled(&ended.spells));
        Some((outputs, ended))
    }

    /// The same for another player's character. It's shown to everyone but the caster.
    pub(super) async fn dispel_other(&mut self, cast: &Cast) -> Option<String> {
        let target = cast.target;
        let _locks = self.lock_items(Some(target)).await?;
        let (_, name) = self.actor_identity();
        // A lot can have happened while this waited for the lock.
        let presence = self.presence.as_ref()?;
        let age = presence.age_of_target((self.now_fn)(), &cast.spell, cast.target)?;
        let world = self.world.clone();
        let known = self.known_spells(&world).await?;
        let change = |stats: &mut CharacterStats| {
            end_by(known, &cast.spell, &mut stats.enchantments, age as u32)
        };
        let (stats, ended) = self.update_stats(target, change).await?;
        let suffix = ended.describe("dispels");
        // Unlike for other spells, it's "casts" in the captures.
        let text = format!("{name} casts {} on you{suffix}", cast.spell.name);
        let presence = self.presence.as_ref()?;
        let suffix = ended.describe("dispel");
        presence.dispel_other((self.now_fn)(), cast, &stats, ended.spells, text);
        Some(suffix)
    }

    /// All spells that there are. `None` if they can't be loaded.
    pub(super) async fn known_spells<'a>(&self, world: &'a World) -> Option<&'a [SpellRecord]> {
        let known = world.spells(&*self.store).await;
        known
            .map_err(|err| self.log(&format!("STORE_ERROR spells: {err}")))
            .ok()
    }

    /// Tell the client that these spells on its character were dispelled. In the captures, this
    /// came even for a single one, 678 times.
    pub(super) fn build_dispelled(&mut self, spells: &[(u16, u16)]) -> Vec<Vec<u8>> {
        if spells.is_empty() {
            return Vec::new();
        }
        let list = spells.iter().map(|(spell, layer)| layered(*spell, *layer));
        let content = MagicDispelMultipleEnchantments {
            enchantments: PackableList {
                count: spells.len() as u32,
                list: list.collect(),
            },
        };
        self.build_event(GameEvent::MagicDispelMultipleEnchantments, &content)
    }

    /// Put a spell on another player's character, store that, and show it to everyone
    /// but the caster. Returns how it gets along with others. `None` if that fails.
    pub(super) async fn enchant_other(
        &mut self,
        spell: &SpellRecord,
        target: u32,
    ) -> Option<Standing> {
        let _locks = self.lock_items(Some(target)).await?;
        let (id, name) = self.actor_identity();
        // A lot can have happened while this waited for the lock.
        let age = self
            .presence
            .as_ref()?
            .age_of_target((self.now_fn)(), spell, target)?;
        let enchantment = match spell.change().is_curse() {
            true => Enchantment {
                caster_name: Some(name.clone()),
                ..Enchantment::curse(spell, id, age)
            },
            false => Enchantment::cast(spell, id, age as u32),
        };
        let change = |stats: &mut CharacterStats| stats.enchantments.add(enchantment.clone());
        let (stats, (enchantment, standing)) = self.update_stats(target, change).await?;
        let suffix = self.describe_standing(spell, standing).await;
        let text = format!("{name} cast {} on you{suffix}", spell.name);
        let presence = self.presence.as_ref()?;
        let now = (self.now_fn)();
        presence.enchant_other(now, (spell, target), &stats, enchantment, text);
        Some(standing)
    }

    /// Tell the client about a spell that begins on its character.
    pub(super) fn build_enchantment(&mut self, enchantment: &Enchantment) -> Vec<Vec<u8>> {
        let age = self
            .presence
            .as_ref()
            .and_then(|it| it.age((self.now_fn)()));
        let content = MagicUpdateEnchantment {
            enchantment: to_client(enchantment, age.unwrap_or_default()),
        };
        self.build_event(GameEvent::MagicUpdateEnchantment, &content)
    }

    /// End the spells that ran out. If the store fails, that's for later.
    pub(super) async fn end_enchantments(&mut self) -> Vec<Vec<u8>> {
        if self.enchantment_ends_in((self.now_fn)()) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let now = (self.now_fn)();
        let age = self.presence.as_ref().and_then(|it| it.age(now));
        let age = age.unwrap_or_default();
        let (id, _) = self.actor_identity();
        let beat = self.presence.as_ref().map(|it| it.last_beat(now));
        let beat = beat.unwrap_or(f64::NEG_INFINITY);
        let ended = self.update_stats(id, |stats| stats.enchantments.expire_by(age, beat));
        let Some((stats, ended)) = ended.await else {
            self.earning_waits_until = (self.now_fn)() + RETRY_AFTER;
            return Vec::new();
        };
        if let Some(presence) = &self.presence {
            presence.set_stats(now, &stats);
        }
        let mut outputs = Vec::new();
        for spell in ended {
            let content = MagicRemoveEnchantment {
                spell_id: layered(spell.spell, spell.layer),
            };
            outputs.extend(self.build_event(GameEvent::MagicRemoveEnchantment, &content));
            outputs.extend(self.build_sound_of(id, Sound::SpellExpire, 1.0));
        }
        outputs
    }
}

/// The spells that a dispel ended.
pub(super) struct Ended {
    /// Their numbers and layers
    pub(super) spells: Vec<(u16, u16)>,
    names: Vec<String>,
}

impl Ended {
    /// How the text about the dispel goes on. `verb` is what it does.
    pub(super) fn describe(&self, verb: &str) -> String {
        match &self.names[..] {
            [] => ", but the dispel fails.".into(),
            [only] => format!(" and {verb}: {only}."),
            [others @ .., last] => format!(" and {verb}: {}, and {last}.", others.join(", ")),
        }
    }
}

/// End spells on a character that has been played for `age` seconds by casting this one. `known`
/// are all spells.
pub(super) fn end_by(
    known: &[SpellRecord],
    spell: &SpellRecord,
    enchantments: &mut Enchantments,
    age: u32,
) -> Ended {
    let find = |id: u16| known.iter().find(|it| it.id == id);
    // The client is told about those that ran out in another way.
    let can_go = |it: &Enchantment| {
        let is_of_school = |found: &SpellRecord| [0, found.skill].contains(&spell.dispels);
        it.is_there(age)
            && (spell.ends_good == 1 || !it.change.is_beneficial())
            && it.power <= spell.dispel_limit
            && find(it.spell).is_some_and(is_of_school)
    };
    let count = (spell.most > 0).then(|| spell.points(roll()) as usize);
    let ended = enchantments.dispel(can_go, count, roll);
    let name = |it: &Enchantment| Some(find(it.spell)?.name.clone());
    Ended {
        spells: ended.iter().map(|it| (it.spell, it.layer)).collect(),
        names: ended.iter().filter_map(name).collect(),
    }
}

pub(super) fn layered(spell: u16, layer: u16) -> LayeredSpellId {
    LayeredSpellId {
        id: SpellId(spell),
        layer,
    }
}

/// For a character that has been played for `age` seconds.
pub(super) fn to_client(enchantment: &Enchantment, age: u32) -> EnchantmentData {
    let Change { key, points, .. } = enchantment.change;
    let duration = f64::from(enchantment.duration);
    // Retail sent these for a spell without an end.
    let (start_time, duration) = enchantment.until.map_or((0.0, -1.0), |until| {
        let left = f64::from(until.saturating_sub(age));
        // How long ago it began, below 0
        ((left - duration).min(0.0), duration)
    });
    EnchantmentData {
        id: layered(enchantment.spell, enchantment.layer),
        spell_category: SpellCategory::try_from(enchantment.category)
            .unwrap_or(SpellCategory::Undef),
        has_equipment_set: 1,
        power_level: enchantment.power,
        start_time,
        duration,
        caster_id: ObjectId(enchantment.caster),
        degrade_modifier: 0.0,
        degrade_limit: NO_LIMIT,
        last_time_degraded: 0.0,
        stat_mod: StatMod {
            type_: enchantment.change.kind(),
            key,
            value: points,
        },
        equipment_set: Some(cloaks::set_of(enchantment.spell)),
    }
}

pub(super) fn vitae_id() -> LayeredSpellId {
    layered(VITAE, 0)
}

/// What the client gets for a character that lost this many percent by dying.
pub(super) fn vitae_to_client(percent: u8) -> EnchantmentData {
    EnchantmentData {
        id: vitae_id(),
        spell_category: SpellCategory::Vitae,
        has_equipment_set: 1,
        power_level: VITAE_POWER,
        start_time: 0.0,
        // It has no end.
        duration: -1.0,
        caster_id: ObjectId(0),
        degrade_modifier: 0.0,
        degrade_limit: 1.0,
        last_time_degraded: 0.0,
        stat_mod: StatMod {
            type_: EnchantmentTypeFlags::SECOND_ATT
                | EnchantmentTypeFlags::SKILL
                | EnchantmentTypeFlags::MULTIPLE_STAT
                | EnchantmentTypeFlags::MULTIPLICATIVE
                | EnchantmentTypeFlags::ADDITIVE_DEGRADE
                | EnchantmentTypeFlags::VITAE,
            key: 0,
            value: 1.0 - f32::from(percent) / 100.0,
        },
        equipment_set: Some(EquipmentSet::None),
    }
}

/// All of them, for Login_PlayerDescription. `None` if there aren't any.
pub(super) fn registry(enchantments: &Enchantments, age: u32) -> Option<EnchantmentRegistry> {
    let (factors, points): (Vec<_>, Vec<_>) = enchantments
        .spells()
        .map(|it| to_client(it, age))
        .partition(|it| {
            let kind = it.stat_mod.type_;
            kind.contains(EnchantmentTypeFlags::MULTIPLICATIVE)
        });
    let cooldowns = enchantments.cooldowns().iter();
    let cooldowns: Vec<_> = cooldowns.map(|it| to_client(it, age)).collect();
    let vitae = (enchantments.vitae() > 0).then(|| vitae_to_client(enchantments.vitae()));
    // asheron-rs calls the lists those of life and creature spells, but in the 2013
    // client and in ACE's `EnchantmentMask`, the first is for enchantments that multiply
    // and the second for those that add something.
    let mut flags = EnchantmentRegistryFlags::empty();
    flags.set(EnchantmentRegistryFlags::LIFE_SPELLS, !factors.is_empty());
    flags.set(
        EnchantmentRegistryFlags::CREATURE_SPELLS,
        !points.is_empty(),
    );
    flags.set(EnchantmentRegistryFlags::VITAE, vitae.is_some());
    flags.set(EnchantmentRegistryFlags::COOLDOWNS, !cooldowns.is_empty());
    let list = |list: Vec<EnchantmentData>| {
        (!list.is_empty()).then_some(PackableList {
            count: list.len() as u32,
            list,
        })
    };
    (!flags.is_empty()).then(|| EnchantmentRegistry {
        flags,
        life_spells: list(factors),
        creature_spells: list(points),
        vitae,
        cooldowns: list(cooldowns),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Those are the bytes that retail sent after a first death.
    #[test]
    fn vitae_is_what_retail_sent() {
        let bytes = crate::protocol::encode_message(&vitae_to_client(5));
        let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
        let retail = "9A020000CC0001001E0000000000000000000000000000000000F0BF\
                      00000000000000000000803F00000000000000001260A00000000000\
                      3333733F00000000";
        assert_eq!(hex, retail);
    }

    #[test]
    fn there_is_no_registry_without_enchantments() {
        let mut enchantments = Enchantments::default();
        assert_eq!(registry(&enchantments, 0), None);
        enchantments.set_vitae(5);
        let registry = registry(&enchantments, 0).unwrap();
        assert_eq!(registry.flags, EnchantmentRegistryFlags::VITAE);
        assert_eq!(registry.vitae, Some(vitae_to_client(5)));
    }
}
