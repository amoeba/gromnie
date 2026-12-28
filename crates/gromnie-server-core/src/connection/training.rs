//! Experience, attribute and vital state: the game-domain half of the flow.
//!
//! Loads stats from the store, maps wire ids to indices, spends experience,
//! and emits the private-update packets the client reads.

use super::Connection;
use crate::experience::{AttributeStat, CharacterStats, VitalStat};
use crate::fellowship::Fellow;
use crate::protocol;
use crate::protocol::{
    OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE, OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND,
    OPCODE_QUALITIES_PRIVATE_UPDATE_INT64,
};
use asheron_rs::enums::{
    AttributeId, ChatFragmentType, CurVitalId, PropertyInt64, S2CMessage, VitalId,
};
use asheron_rs::messages::s2c::{
    QualitiesPrivateUpdateAttribute, QualitiesPrivateUpdateAttribute2nd,
    QualitiesPrivateUpdateAttribute2ndLevel, QualitiesPrivateUpdateInt64,
};
use asheron_rs::types::{AttributeInfo, SecondaryAttributeInfo};

impl Connection {
    /// Change a character's stored stats. If another connection changes them
    /// at the same time, `change` runs again on the result.
    ///
    /// Returns the stats and what `change` returned, or `None` if the stats
    /// couldn't be loaded or saved. Then nothing changed.
    pub(crate) async fn update_stats<T>(
        &self,
        character_id: u32,
        change: impl Fn(&mut CharacterStats) -> T,
    ) -> Option<(CharacterStats, T)> {
        const ATTEMPTS: usize = 5;
        for _ in 0..ATTEMPTS {
            let old = match self.store.get_stats(character_id).await {
                Ok(old) => old,
                Err(err) => {
                    self.log(&format!("STORE_ERROR get_stats({character_id}): {err}"));
                    return None;
                }
            };
            let before = old.clone().unwrap_or_else(CharacterStats::new);
            let mut stats = before.clone();
            self.add_worn_spells(character_id, &mut stats);
            let outcome = change(&mut stats);
            let known = stats.clone();
            stats.enchantments.set_worn(Vec::new());
            if stats == before {
                return Some((known, outcome));
            }
            let replaced = self.store.replace_stats(character_id, old.as_ref(), &stats);
            match replaced.await {
                Ok(true) => return Some((known, outcome)),
                Ok(false) => {}
                Err(err) => {
                    self.log(&format!("STORE_ERROR replace_stats({character_id}): {err}"));
                    return None;
                }
            }
        }
        self.log(&format!("STATS_BUSY character={character_id}"));
        None
    }

    /// Whether this connection still plays its character.
    fn is_playing(&self) -> bool {
        self.presence.as_ref().is_some_and(|p| p.is_current())
    }

    /// `is_playing`, for a request to train something. Someone who was
    /// replaced or disconnected can't spend the character's experience.
    pub(crate) fn may_train(&self) -> bool {
        let playing = self.is_playing();
        if !playing {
            let (character, name) = self.actor_identity();
            self.log(&format!("TRAIN_IGNORED {name} ({character}) is gone"));
        }
        playing
    }

    /// `update_stats` for a request to train something, unless another connection
    /// plays the character by then. One that comes later waits until it's stored. If
    /// that takes so long that it doesn't wait anymore, this can still succeed, but not
    /// if the new session changed something: then the next attempt notices it here.
    pub(crate) async fn train<T>(
        &self,
        character_id: u32,
        change: impl Fn(&mut CharacterStats) -> T,
    ) -> Option<(CharacterStats, T)> {
        let _locks = self.lock_items(None).await?;
        let change = |stats: &mut CharacterStats| self.is_playing().then(|| change(stats));
        let (mut stats, outcome) = self.update_stats(character_id, change).await?;
        if let Some(presence) = &self.presence {
            if let Some(vitals) = presence.vitals() {
                stats.set_vitals(vitals);
            }
            presence.set_stats((self.now_fn)(), &stats);
        }
        Some((stats, outcome?))
    }

    /// Let others know what the character earned.
    pub(super) fn show_stats(&self, stats: &CharacterStats) {
        if let Some(presence) = &self.presence {
            let (character_id, name) = self.actor_identity();
            presence.set_stats((self.now_fn)(), stats);
            presence.update((self.now_fn)(), Fellow::new(character_id, &name, stats));
        }
    }

    /// Pure mapping: wire `AttributeId` value (1..6) -> attribute index.
    pub(crate) fn attribute_index_of(id: u32) -> Option<usize> {
        match id {
            0x1 => Some(0), // Strength
            0x2 => Some(1), // Endurance
            0x3 => Some(2), // Quickness
            0x4 => Some(3), // Coordination
            0x5 => Some(4), // Focus
            0x6 => Some(5), // Self
            _ => None,
        }
    }

    /// Pure mapping: wire `VitalId` value (1, 3, 5) -> vital index.
    pub(crate) fn vital_index_of(id: u32) -> Option<usize> {
        match id {
            0x1 => Some(0), // MaximumHealth
            0x3 => Some(1), // MaximumStamina
            0x5 => Some(2), // MaximumMana
            _ => None,
        }
    }

    pub(crate) fn attribute_key(index: usize) -> AttributeId {
        match index {
            0 => AttributeId::Strength,
            1 => AttributeId::Endurance,
            2 => AttributeId::Quickness,
            3 => AttributeId::Coordination,
            4 => AttributeId::Focus,
            _ => AttributeId::Self_,
        }
    }

    pub(crate) fn vital_key(index: usize) -> VitalId {
        match index {
            0 => VitalId::MaximumHealth,
            1 => VitalId::MaximumStamina,
            _ => VitalId::MaximumMana,
        }
    }

    pub(crate) fn attribute_name(index: usize) -> &'static str {
        match index {
            0 => "Strength",
            1 => "Endurance",
            2 => "Quickness",
            3 => "Coordination",
            4 => "Focus",
            _ => "Self",
        }
    }

    pub(crate) fn vital_name(index: usize) -> &'static str {
        match index {
            0 => "Maximum Health",
            1 => "Maximum Stamina",
            _ => "Maximum Mana",
        }
    }

    pub(crate) fn next_int64_sequence(&mut self, property: &PropertyInt64) -> u8 {
        let idx = match property {
            PropertyInt64::TotalExperience => 0,
            PropertyInt64::AvailableExperience => 1,
            _ => 0,
        };
        self.flow.int64_sequence[idx] = self.flow.int64_sequence[idx].wrapping_add(1);
        self.flow.int64_sequence[idx]
    }

    pub(crate) fn build_private_update_int64(
        &mut self,
        key: PropertyInt64,
        value: i64,
    ) -> Vec<Vec<u8>> {
        let sequence = self.next_int64_sequence(&key);
        let msg = QualitiesPrivateUpdateInt64 {
            sequence,
            key,
            value,
        };
        let payload = protocol::encode_message(&msg);
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_INT64, &payload)
    }

    pub(crate) fn build_private_update_attribute(
        &mut self,
        index: usize,
        stat: &AttributeStat,
    ) -> Vec<Vec<u8>> {
        self.flow.attribute_sequence[index] = self.flow.attribute_sequence[index].wrapping_add(1);
        let sequence = self.flow.attribute_sequence[index];
        let msg = QualitiesPrivateUpdateAttribute {
            sequence,
            key: Self::attribute_key(index),
            value: AttributeInfo {
                points_raised: stat.ranks,
                innate_points: stat.innate,
                experience_spent: stat.experience_spent,
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE, &payload)
    }

    pub(crate) fn build_private_update_attribute2nd(
        &mut self,
        index: usize,
        stat: &VitalStat,
    ) -> Vec<Vec<u8>> {
        self.flow.vital_sequence[index] = self.flow.vital_sequence[index].wrapping_add(1);
        let sequence = self.flow.vital_sequence[index];
        let msg = QualitiesPrivateUpdateAttribute2nd {
            sequence,
            key: Self::vital_key(index),
            value: SecondaryAttributeInfo {
                attribute: AttributeInfo {
                    points_raised: stat.ranks,
                    innate_points: stat.innate,
                    experience_spent: stat.experience_spent,
                },
                current: stat.current,
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND, &payload)
    }

    /// Tell the client how much its character has now of health, stamina or mana, by
    /// their places in `Traits::vitals`. Each has its own counter.
    pub(super) fn build_own_vital(&mut self, index: usize, value: u32) -> Vec<Vec<u8>> {
        let key = match index {
            0 => CurVitalId::CurrentHealth,
            1 => CurVitalId::CurrentStamina,
            _ => CurVitalId::CurrentMana,
        };
        let Some(sequence) = self.flow.level_sequences.get_mut(index) else {
            return Vec::new();
        };
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        let payload = protocol::encode_message(&QualitiesPrivateUpdateAttribute2ndLevel {
            sequence,
            key,
            value,
        });
        let opcode = S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
        self.build_ui_message(opcode, &payload)
    }

    pub(crate) async fn handle_train_attribute(
        &mut self,
        index: usize,
        amount: u32,
        outputs: &mut Vec<Vec<u8>>,
    ) {
        if !self.may_train() {
            return;
        }
        let character_id = self.flow.character_id.unwrap_or(1);
        let trained = self
            .train(character_id, |stats| stats.train_attribute(index, amount))
            .await;
        let Some((stats, result)) = trained else {
            return;
        };
        let stat = &stats.attributes[index];
        let name = Self::attribute_name(index);
        self.log(&format!(
            "ATTR_RAISE {name} amount={amount} ranks={} available={}: {result:?}",
            stat.ranks, stats.available_experience
        ));
        if let Some(presence) = &self.presence {
            let (_, name) = self.actor_identity();
            presence.update((self.now_fn)(), Fellow::new(character_id, &name, &stats));
        }
        // If this failed, the client is wrong about something, and this puts it
        // right. Retail did that too, without saying anything.
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
        outputs.extend(self.build_private_update_attribute(index, stat));
        if let Ok(1..) = result {
            outputs.extend(self.build_raised(name, stat.base(), stat.is_at_maximum()));
        }
    }

    pub(crate) async fn handle_train_vital(
        &mut self,
        index: usize,
        amount: u32,
        outputs: &mut Vec<Vec<u8>>,
    ) {
        if !self.may_train() {
            return;
        }
        let character_id = self.flow.character_id.unwrap_or(1);
        let trained = self
            .train(character_id, |stats| stats.train_vital(index, amount))
            .await;
        let Some((stats, result)) = trained else {
            return;
        };
        let stat = &stats.vitals[index];
        let name = Self::vital_name(index);
        self.log(&format!(
            "VITAL_RAISE {name} amount={amount} ranks={} available={}: {result:?}",
            stat.ranks, stats.available_experience
        ));
        if let Some(presence) = &self.presence {
            let (_, name) = self.actor_identity();
            presence.update((self.now_fn)(), Fellow::new(character_id, &name, &stats));
        }
        // If this failed, the client is wrong about something, and this puts it
        // right. Retail did that too, without saying anything.
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
        outputs.extend(self.build_private_update_attribute2nd(index, stat));
        if let Ok(1..) = result {
            outputs.extend(self.build_raised(
                name,
                stats.base_max_vital(index),
                stat.is_at_maximum(),
            ));
        }
    }

    /// Tell the player that something is higher now. If it can't get any
    /// higher, those who are near see that, too.
    pub(super) fn build_raised(
        &mut self,
        what: &str,
        value: u32,
        is_at_maximum: bool,
    ) -> Vec<Vec<u8>> {
        let end = if is_at_maximum {
            " and has reached its upper limit"
        } else {
            ""
        };
        // In the order of the retail captures.
        let mut outputs = self.build_raise_sound();
        outputs.extend(self.build_typed_textbox_string(
            &format!("Your base {what} is now {value}{end}!"),
            ChatFragmentType::Advancement,
        ));
        if is_at_maximum {
            outputs.extend(self.celebrate());
        }
        outputs
    }
}
