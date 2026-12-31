//! Essences, which summon a pet that belongs to whoever uses them, and showing those pets.
//!
//! The messages, their order, the texts and all numbers are from retail captures of January 2017,
//! where players used essences 5,722 times. Those are the numbers for essences of all kinds.

use asheron_rs::enums::{
    ChatFragmentType, ObjectDescriptionFlag, PhysicsState, RadarBehavior, WeenieError,
};
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::gems::start_cooldown;
use super::item_spells::Trouble;
use super::monsters;
use crate::enchantments::Enchantments;
use crate::experience::CharacterStats;
use crate::items::definitions::Definition;
use crate::items::is_item_id;
use crate::monsters::Monster;
use crate::movement::Sequences;
use crate::protocol;
use crate::skills;
use crate::world::examine::roll;

/// The flag in the second header for whose pet it is, as in ACE (`WeenieHeaderFlag2.PetOwner`) and
/// the captures. asheron-rs only has it as a number, in what it generates from ACProtocol.
const PET_OWNER: u32 = 0x8;

/// It's like a monster, but others walk through it, and nobody can attack it or sees it on the
/// radar.
fn describe(pet: &Monster, owner: u32) -> ItemCreateObject {
    let mut object = monsters::describe(pet, &Sequences::default());
    object.physics_description.state |= PhysicsState::ETHEREAL;
    let weenie = &mut object.weenie_description;
    weenie.behavior = ObjectDescriptionFlag::STUCK
        | ObjectDescriptionFlag::ATTACKABLE
        | ObjectDescriptionFlag::INCLUDES_SECOND_HEADER;
    weenie.radar_enum = Some(RadarBehavior::ShowNever);
    weenie.header2 = Some(PET_OWNER);
    weenie.pet_owner_id = Some(ObjectId(owner));
    object
}

/// Why someone isn't good enough to use this
enum Unable {
    Untrained(&'static str),
    Trouble(Trouble),
    /// There's no skill with this number, so it's a mistake in the definition.
    Unknown(u32),
}

fn check_skill(definition: &Definition, stats: &CharacterStats) -> Result<(), Unable> {
    let Some((skill, needed)) = definition.use_skill() else {
        return Ok(());
    };
    let Some(skill) = skills::info(skill) else {
        return Err(Unable::Unknown(skill));
    };
    match stats.skill_level(skill) {
        None => Err(Unable::Untrained(skill.name)),
        Some(level) if level < needed => Err(Unable::Trouble(Trouble::Unskilled(skill.name))),
        Some(_) => Ok(()),
    }
}

impl Connection {
    pub(super) fn build_pet(&mut self, pet: &Monster, owner: u32) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(pet, owner));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Whether the character has this essence.
    pub(super) async fn has_essence(&self, id: u32) -> bool {
        let (character_id, _) = self.actor_identity();
        let inventory = match is_item_id(id) {
            true => self.load_items(character_id).await,
            false => None,
        };
        let item = inventory.as_ref().and_then(|it| it.carried(id).ok());
        item.is_some_and(|it| it.stack.definition.pet.is_some())
    }

    /// Tell the client why an essence does nothing now. No cooldown begins.
    pub(super) fn build_essence_refusal(&mut self, reason: WeenieError) -> Vec<Vec<u8>> {
        let mut outputs = self.build_error(reason);
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    /// Use an essence: summon a pet, or send away the one that's still there. Returns `None` if it
    /// isn't an essence that the character has.
    pub(super) async fn use_essence(
        &mut self,
        id: u32,
    ) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return Ok(None);
        }
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        let Ok(item) = inventory.carried(id) else {
            return Ok(None);
        };
        let definition = &item.stack.definition;
        let Some(class) = definition.pet else {
            return Ok(None);
        };
        // The captures don't show an Olthoi or a trade, so this is as for gems.
        if let Some(outputs) = self.refuse_olthoi() {
            return Ok(Some(outputs));
        }
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let stats = self.load_stats(character_id).await?;
        if let Err(unable) = check_skill(definition, &stats) {
            let mut outputs = match unable {
                Unable::Trouble(trouble) => self.build_trouble(trouble),
                // As in ACE (`CheckUseRequirements` in `WorldObject_Use.cs`): no capture has it.
                Unable::Untrained(skill) => {
                    let text = format!("You must have {skill} trained to use that item's magic");
                    self.build_status(&text)
                }
                Unable::Unknown(skill) => {
                    let class = definition.class;
                    self.log(&format!("UNUSABLE_SKILL {skill} of item {class}"));
                    return Err(failed);
                }
            };
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.build_wait(definition) {
            return Ok(Some(outputs));
        }
        if self.is_busy() {
            return Ok(Some(self.build_essence_refusal(WeenieError::YoureTooBusy)));
        }

        let begin = |enchantments: &mut Enchantments, age| {
            start_cooldown(definition, character_id, enchantments, age)
        };
        let locks = self.lock_items(None).await.ok_or(failed.clone())?;
        let now = (self.now_fn)();
        let has_pet = self.presence.as_ref().is_some_and(|it| it.has_pet(now));
        let is_empty = item.stack.uses().is_some_and(|(left, _)| left == 0);
        if has_pet || is_empty {
            // Both cost no charge, but it has to cool down.
            let cooldown = self.change_enchantments(&locks, begin).await;
            let cooldown = cooldown.ok_or(failed)?;
            let mut outputs = Vec::new();
            if let Some(presence) = self.presence.as_ref().filter(|_| has_pet) {
                presence.dismiss_pet();
                outputs = self.drain_mailbox();
            }
            if let Some(cooldown) = cooldown {
                outputs.extend(self.build_enchantment(&cooldown));
            }
            if !has_pet {
                let text = "Your summoning device does not have enough charges to function!";
                outputs.extend(self.build_typed_textbox_string(text, ChatFragmentType::Default));
            }
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(Some(outputs));
        }
        let presence = self.presence.as_ref();
        if !presence.is_some_and(|it| it.knows_pet(class)) {
            self.log(&format!("UNUSABLE_PET {class}"));
            return Err(failed);
        }
        let used = self.use_up_and_change(&locks, id, &inventory, None, begin);
        let (used, cooldown) = used.await.ok_or(failed)?;
        let mut outputs = used.outputs;
        for item in &used.items {
            outputs.extend(self.build_uses(item));
        }
        if let Some(presence) = &self.presence {
            presence.summon_pet((self.now_fn)(), class, roll());
        }
        outputs.extend(self.drain_mailbox());
        if let Some(cooldown) = cooldown {
            outputs.extend(self.build_enchantment(&cooldown));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        Ok(Some(outputs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(WeenieError::Dead as u32, 0x3A);
        assert_eq!(WeenieError::YoureTooBusy as u32, 0x1D);
        assert_eq!(ChatFragmentType::Default as u32, 0);
        assert_eq!(RadarBehavior::ShowNever as u8, 1);
    }
}
