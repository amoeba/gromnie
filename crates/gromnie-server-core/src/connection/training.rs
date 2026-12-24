//! Experience, attribute and vital state: the game-domain half of the flow.
//!
//! Loads stats from the store, maps wire ids to indices, spends experience
//! rank by rank, and emits the private-update packets the client reads.

use super::Connection;
use crate::experience::{AttributeStat, CharacterStats, VitalStat};
use crate::fellowship::Fellow;
use crate::protocol;
use crate::protocol::{
    OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE, OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND,
    OPCODE_QUALITIES_PRIVATE_UPDATE_INT64,
};
use asheron_rs::enums::{AttributeId, PropertyInt64, VitalId};
use asheron_rs::messages::s2c::{
    QualitiesPrivateUpdateAttribute, QualitiesPrivateUpdateAttribute2nd,
    QualitiesPrivateUpdateInt64,
};
use asheron_rs::types::{AttributeInfo, SecondaryAttributeInfo};

impl Connection {
    /// Load a character's stats, or the defaults if it has none yet.
    ///
    /// Returns `None` if the store fails. Callers save the stats back, so
    /// defaults here would overwrite the real ones.
    pub(crate) async fn load_stats(&self, character_id: u32) -> Option<CharacterStats> {
        match self.store.get_stats(character_id).await {
            Ok(stats) => Some(stats.unwrap_or_else(CharacterStats::new)),
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({character_id}): {err}"));
                None
            }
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
            0 => "Health",
            1 => "Stamina",
            _ => "Mana",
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
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_INT64, &payload)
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
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE, &payload)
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
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND, &payload)
    }

    pub(crate) async fn handle_train_attribute(
        &mut self,
        index: usize,
        amount: u32,
        outputs: &mut Vec<Vec<u8>>,
    ) {
        let character_id = self.flow.character_id.unwrap_or(1);
        let Some(mut stats) = self.load_stats(character_id).await else {
            return;
        };
        let outcome = stats.train_attribute(index, amount);
        if outcome.ranks_gained > 0 {
            self.log(&format!(
                "ATTR_UP {} ranks={} spent={}",
                Self::attribute_name(index),
                stats.attributes[index].ranks,
                outcome.experience_spent
            ));
        } else {
            self.log(&format!(
                "ATTR_TRAIN_DENIED {} amount={} available={}",
                Self::attribute_name(index),
                amount,
                stats.available_experience
            ));
        }
        if let Err(err) = self.store.save_stats(character_id, &stats).await {
            self.log(&format!("STORE_ERROR save_stats({character_id}): {err}"));
        }
        outputs.extend(self.build_private_update_attribute(index, &stats.attributes[index]));
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
    }

    pub(crate) async fn handle_train_vital(
        &mut self,
        index: usize,
        amount: u32,
        outputs: &mut Vec<Vec<u8>>,
    ) {
        let character_id = self.flow.character_id.unwrap_or(1);
        let Some(mut stats) = self.load_stats(character_id).await else {
            return;
        };
        let outcome = stats.train_vital(index, amount);
        if outcome.ranks_gained > 0 {
            self.log(&format!(
                "VITAL_UP {} ranks={} spent={} current={}",
                Self::vital_name(index),
                stats.vitals[index].ranks,
                outcome.experience_spent,
                stats.vitals[index].current
            ));
        } else {
            self.log(&format!(
                "VITAL_TRAIN_DENIED {} amount={} available={}",
                Self::vital_name(index),
                amount,
                stats.available_experience
            ));
        }
        if let Err(err) = self.store.save_stats(character_id, &stats).await {
            self.log(&format!("STORE_ERROR save_stats({character_id}): {err}"));
        }
        if let Some(presence) = &self.presence {
            let (_, name) = self.actor_identity();
            presence.update(Fellow::new(character_id, &name, &stats));
        }
        outputs.extend(self.build_private_update_attribute2nd(index, &stats.vitals[index]));
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
    }
}
