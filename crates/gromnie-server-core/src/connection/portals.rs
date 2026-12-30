//! Showing portals to the client, and going through them.
//!
//! All of this is what retail servers sent in January 2017.

use asheron_rs::enums::{
    ItemType, ObjectDescriptionFlag, PhysicsState, RadarBehavior, StanceMode, Usable, WeenieError,
};
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::{PackableList, PhysicsDesc, PublicWeenieDesc};

use super::Connection;
use super::npcs::{
    Creature, MOTION_TABLE, POSITION, RADAR_BEHAVIOR, SETUP, USABLE, USE_RADIUS, describe_creature,
};
use super::world_entry::{EVENT_COMMUNICATION_WEENIE_ERROR, encode_weenie_error};
use crate::looks::tables::plain_description;
use crate::portals::Portal;
use crate::protocol;
use crate::world::Passage;

/// Which field a PhysicsDesc has, from ACE's PhysicsDescriptionFlag.cs. See those
/// for NPCs.
pub(super) const MOVEMENT: u32 = 0x1_0000;
/// How portals move: all of them had the same table.
const MOTIONS: u32 = 0x0900_0003;
/// They only stand there. This is how that's written: the kind of movement and
/// its options, `StanceMode::NonCombat`, and no motions.
const STANDS: [u8; 8] = [0, 0, StanceMode::NonCombat as u8, 0, 0, 0, 0, 0];
/// Without the 0x06000000 that such IDs start with.
const ICON: u32 = 0x106B;

/// The movement of something that only stands there.
pub(super) fn stands() -> PackableList<u8> {
    PackableList {
        count: STANDS.len() as u32,
        list: STANDS.to_vec(),
    }
}

fn describe(portal: &Portal) -> ItemCreateObject {
    let object = describe_creature(Creature {
        id: portal.id,
        class: portal.class,
        name: &portal.name,
        icon: ICON,
        looks: plain_description(),
        setup: portal.setup,
        motions: MOTIONS,
        sounds: 0,
        effects: None,
        scale: None,
        position: &portal.position,
        motions_before: 0,
        positions_before: 0,
        state: if portal.is_gateway() {
            // The client doesn't tell anyone who touches it.
            PhysicsState::ETHEREAL | PhysicsState::LIGHTING_ON
        } else {
            PhysicsState::ETHEREAL
                | PhysicsState::REPORT_COLLISION
                | PhysicsState::GRAVITY
                | PhysicsState::LIGHTING_ON
        },
        behavior: ObjectDescriptionFlag::STUCK
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::PORTAL,
        useability: Usable::SOURCE_REMOTE,
        use_radius: Some(portal.use_radius()),
        radar: RadarBehavior::ShowAlways,
        radar_color: None,
    });
    ItemCreateObject {
        physics_description: PhysicsDesc {
            flags: SETUP | MOTION_TABLE | MOVEMENT | POSITION,
            movement_buffer: Some(stands()),
            autonomous: Some(false),
            sound_id: None,
            ..object.physics_description
        },
        weenie_description: PublicWeenieDesc {
            header: USABLE | USE_RADIUS | RADAR_BEHAVIOR,
            type_: ItemType::PORTAL,
            items_capacity: None,
            container_capacity: None,
            ..object.weenie_description
        },
        ..object
    }
}

impl Connection {
    /// Have the world know its portals. As with NPCs, the next player to enter
    /// tries again if that fails.
    pub(super) async fn load_portals(&self) {
        match self.world.load_portals(&*self.store).await {
            Ok(problems) => problems.iter().for_each(|problem| self.log(problem)),
            Err(err) => self.log(&format!("STORE_ERROR portals: {err}")),
        }
    }

    pub(super) fn build_portal(&mut self, portal: &Portal) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(portal));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Tell the client what came of getting into a portal.
    pub(super) fn build_passage(&mut self, passage: Passage) -> Vec<Vec<u8>> {
        match passage {
            Ok(correction) => {
                let (id, name) = self.actor_identity();
                self.log(&format!("PORTAL_PASSED {name} ({id})"));
                self.build_correction(correction)
            }
            Err(reason) => self.build_weenie_error(reason),
        }
    }

    /// The same for someone who used it, and who has to be told that this is done. A gateway
    /// says nothing else: in 1,283 captured uses, nothing came between the teleport and that.
    pub(super) async fn build_portal_used(
        &mut self,
        passage: Option<Passage>,
        is_gateway: bool,
    ) -> Vec<Vec<u8>> {
        let went = matches!(passage, Some(Ok(_)));
        let passage = passage.map(|passage| self.build_passage(passage));
        let mut outputs = passage.unwrap_or_default();
        self.load_rooms().await;
        if is_gateway {
            // They stopped in front of it.
        } else if went {
            // Retail only said this to those who didn't walk in.
            outputs.extend(self.build_weenie_error(WeenieError::ITeleported));
        } else if self.presence.as_ref().is_some_and(|it| it.walks_on()) {
            // In the captures, this came 1.45 and 1.8 seconds after the reason. The client
            // doesn't stop by itself: it's told to go nearer than it ever gets, and would
            // walk in and out of the portal.
            outputs.extend(self.halt());
            outputs.extend(self.build_weenie_error(WeenieError::ActionCancelled));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs.extend(self.drain_mailbox());
        outputs
    }

    fn build_weenie_error(&mut self, error: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = encode_weenie_error(error as u32);
        self.build_ordered_game_event(id, EVENT_COMMUNICATION_WEENIE_ERROR, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(WeenieError::ITeleported as u32, 0x3C);
        assert_eq!(WeenieError::YouHaveBeenTeleportedTooRecently as u32, 0x4A7);
        assert_eq!(
            WeenieError::YouAreNotPowerfulEnoughToUsePortal as u32,
            0x4AB
        );
        assert_eq!(WeenieError::YouMustCompleteQuestToUsePortal as u32, 0x474);
        // This one is from ACE's WeenieError.cs.
        assert_eq!(WeenieError::YouAreTooPowerfulToUsePortal as u32, 0x4AC);
    }
}
