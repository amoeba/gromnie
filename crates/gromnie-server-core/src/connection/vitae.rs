//! What the player's client is told about vitae. The rules are in `crate::vitae`.
//!
//! The order is that of retail captures from January 2017.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, GameEvent, PropertyInt, Sound};
use asheron_rs::gameevents::{MagicRemoveEnchantment, MagicUpdateEnchantment};

use super::Connection;
use super::enchantments::{vitae_id, vitae_to_client};
use super::waking::time_left;
use crate::experience::CharacterStats;
use crate::vitae::{Deaths, Toll};

/// How long vitae of 0 percent stays, in seconds, as in ACE. In the captures, it was
/// from 0.3 to 4.5.
const FADES_AFTER: f64 = 2.0;

impl Connection {
    /// The character died.
    pub(super) fn build_weakened(&mut self, toll: Toll) -> Vec<Vec<u8>> {
        // The store can have been faster, and it also counts what was earned before.
        if toll.deaths.count <= self.flow.toll.deaths.count {
            return Vec::new();
        }
        self.flow.toll = toll;
        self.flow.vitae_ends_at = None;
        let mut outputs = Vec::new();
        for (key, value) in properties(&toll.deaths) {
            outputs.extend(self.build_item_total(key, value));
        }
        outputs.extend(self.build_vitae(toll.vitae));
        outputs
    }

    /// Tell the client how much experience made up for the deaths, if it doesn't know.
    pub(super) fn build_recovery(&mut self, stats: &CharacterStats) -> Vec<Vec<u8>> {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|it| it.has_unstored_death()) {
            // These stats are from before that. The client hears about it when it's stored.
            return Vec::new();
        }
        let toll = Toll::of(stats);
        if toll.deaths.count > self.flow.toll.deaths.count {
            return self.build_weakened(toll);
        }
        let before = std::mem::replace(&mut self.flow.toll, toll);
        let mut outputs = Vec::new();
        let known = properties(&before.deaths);
        for (property, known) in properties(&toll.deaths).into_iter().zip(known) {
            if property != known {
                outputs.extend(self.build_item_total(property.0, property.1));
            }
        }
        if toll.vitae != before.vitae {
            outputs.extend(self.build_vitae(toll.vitae));
        }
        if toll.vitae < before.vitae {
            let text = "Your experience has reduced your Vitae penalty!";
            outputs.extend(self.build_typed_textbox_string(text, ChatFragmentType::Magic));
            if toll.vitae == 0 {
                self.flow.vitae_ends_at = Some((self.now_fn)() + FADES_AFTER);
            }
        }
        outputs
    }

    fn build_vitae(&mut self, percent: u8) -> Vec<Vec<u8>> {
        let content = MagicUpdateEnchantment {
            enchantment: vitae_to_client(percent),
        };
        self.build_event(GameEvent::MagicUpdateEnchantment, &content)
    }

    /// How long until the client is told that there's no vitae anymore.
    pub(super) fn vitae_ends_in(&self, now: f64) -> Option<Duration> {
        let ends_at = self.flow.vitae_ends_at?;
        Some(time_left(ends_at, now, FADES_AFTER))
    }

    pub(super) fn end_vitae(&mut self) -> Vec<Vec<u8>> {
        if self.vitae_ends_in((self.now_fn)()) != Some(Duration::ZERO) {
            return Vec::new();
        }
        self.flow.vitae_ends_at = None;
        if !self.is_in_world() {
            return Vec::new();
        }
        let content = MagicRemoveEnchantment {
            spell_id: vitae_id(),
        };
        let mut outputs = self.build_event(GameEvent::MagicRemoveEnchantment, &content);
        let (id, _) = self.actor_identity();
        outputs.extend(self.build_sound_of(id, Sound::SpellExpire, 1.0));
        outputs
    }
}

/// What the client gets about the character's deaths.
pub(super) fn properties(deaths: &Deaths) -> [(PropertyInt, i32); 3] {
    [
        (PropertyInt::NumDeaths, deaths.count),
        (PropertyInt::DeathLevel, deaths.level),
        (PropertyInt::VitaeCpPool, deaths.pool),
    ]
    .map(|(key, value)| (key, i32::try_from(value).unwrap_or(i32::MAX)))
}
