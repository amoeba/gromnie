//! Telling the client about the items that its character has.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::{
    ContainerProperties, GameMessageGroup, ItemType, ObjectDescriptionFlag, PhysicsState, Usable,
};
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::{
    ContentProfile, DataId, ObjDesc, ObjectId, PackableList, PackedDWORD, PhysicsDesc,
    PublicWeenieDesc,
};

use super::Connection;
use crate::items::{Definition, Item};
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol;

// Which fields a PhysicsDesc has. asheron-rs has no names for them. These are
// from ACE's PhysicsDescriptionFlag.cs.
const SETUP: u32 = 0x1;
const SCALE: u32 = 0x80;
const SOUND_TABLE: u32 = 0x800;
const EFFECT_TABLE: u32 = 0x1000;
const ANIMATION_FRAME: u32 = 0x2_0000;

// Which fields a PublicWeenieDesc has. asheron-rs has no names for them either.
// These are from ACProtocol's protocol.xml, and ACE's WeenieHeaderFlag has the same.
const PLURAL_NAME: u32 = 0x1;
const VALUE: u32 = 0x8;
const USABLE: u32 = 0x10;
const USE_RADIUS: u32 = 0x20;
const STACK_SIZE: u32 = 0x1000;
const MAX_STACK_SIZE: u32 = 0x2000;
const CONTAINER: u32 = 0x4000;
const TARGET_TYPE: u32 = 0x8_0000;
const BURDEN: u32 = 0x20_0000;
const ICON_OVERLAY: u32 = 0x4000_0000;
/// In the second header, which `ObjectDescriptionFlag` says whether there is.
const ICON_UNDERLAY: u32 = 0x1;

/// How an item that nobody holds lies: ACE's `Placement.Resting`.
const RESTING: u32 = 101;

/// The list of what a player has, as in Login_PlayerDescription.
pub(super) fn content_profile(items: &[Item]) -> PackableList<ContentProfile> {
    let items = items.iter().map(|item| ContentProfile {
        object_id: ObjectId(item.id),
        container_type: ContainerProperties::None,
    });
    let list: Vec<_> = items.collect();
    PackableList {
        count: list.len() as u32,
        list,
    }
}

/// The client gets totals as signed numbers.
fn total(numbers: impl Iterator<Item = u32>) -> i32 {
    let total = numbers.fold(0, u32::saturating_add);
    i32::try_from(total).unwrap_or(i32::MAX)
}

/// How much all of it weighs, in burden units.
pub(super) fn total_burden(items: &[Item]) -> i32 {
    total(items.iter().map(|item| item.stack.burden()))
}

/// How much all of the coins are worth. The client shows it next to a stack of
/// them.
pub(super) fn total_coins(items: &[Item]) -> i32 {
    let coins = items
        .iter()
        .filter(|item| item.stack.definition.kind == ItemType::MONEY.bits());
    total(coins.map(|item| item.stack.value()))
}

/// What the client needs to know about an item in the pack of `owner`. The
/// fields are those that retail servers sent.
fn describe(item: &Item, owner: u32) -> ItemCreateObject {
    let stack = &item.stack;
    let definition = &*stack.definition;
    // The message has no room for more.
    let burden = u16::try_from(stack.burden()).unwrap_or(u16::MAX);
    let burden = Some(burden).filter(|burden| *burden > 0);

    let when = |there: bool, flag: u32| if there { flag } else { 0 };
    let physics_flags = SETUP
        | ANIMATION_FRAME
        | when(definition.sounds.is_some(), SOUND_TABLE)
        | when(definition.effects.is_some(), EFFECT_TABLE)
        | when(definition.scale.is_some(), SCALE);
    let header = VALUE
        | STACK_SIZE
        | MAX_STACK_SIZE
        | CONTAINER
        | when(definition.plural.is_some(), PLURAL_NAME)
        | when(definition.usable.is_some(), USABLE)
        | when(definition.use_radius.is_some(), USE_RADIUS)
        | when(definition.target_kind.is_some(), TARGET_TYPE)
        | when(definition.icon_overlay.is_some(), ICON_OVERLAY)
        | when(burden.is_some(), BURDEN);
    let mut behavior = ObjectDescriptionFlag::from_bits_retain(definition.behavior);
    let has_header2 = definition.icon_underlay.is_some();
    behavior.set(ObjectDescriptionFlag::INCLUDES_SECOND_HEADER, has_header2);

    ItemCreateObject {
        object_id: ObjectId(item.id),
        object_description: ObjDesc {
            version: 0x11,
            palette_count: 0,
            texture_count: 0,
            model_count: 0,
            palette: None,
            subpalettes: Vec::new(),
            tm_changes: Vec::new(),
            ap_changes: Vec::new(),
        },
        physics_description: PhysicsDesc {
            flags: physics_flags,
            state: PhysicsState::ETHEREAL | PhysicsState::IGNORE_COLLISION | PhysicsState::GRAVITY,
            movement_buffer: None,
            autonomous: None,
            animation_frame: Some(RESTING),
            position: None,
            motion_id: None,
            sound_id: definition.sounds.map(DataId),
            physics_script_id: definition.effects.map(DataId),
            setup_id: Some(DataId(definition.setup_id)),
            parent_id: None,
            parent_location: None,
            children: None,
            scale: definition.scale,
            friction: None,
            elasticity: None,
            translucency: None,
            velocity: None,
            acceleration: None,
            omega: None,
            default_script: None,
            default_script_intensity: None,
            object_position_sequence: 0,
            object_movement_sequence: 0,
            object_state_sequence: 0,
            object_vector_sequence: 0,
            object_teleport_sequence: 0,
            object_server_control_sequence: 0,
            object_force_position_sequence: 0,
            object_visual_desc_sequence: 0,
            object_instance_sequence: INSTANCE_SEQUENCE,
        },
        weenie_description: PublicWeenieDesc {
            header,
            name: definition.name.clone(),
            weenie_class_id: PackedDWORD(definition.class),
            icon: PackedDWORD(definition.icon),
            type_: ItemType::from_bits_retain(definition.kind),
            behavior,
            header2: has_header2.then_some(ICON_UNDERLAY),
            plural_name: definition.plural.clone(),
            items_capacity: None,
            container_capacity: None,
            ammunition_type: None,
            value: Some(stack.value()),
            useability: definition.usable.map(Usable::from_bits_retain),
            use_radius: definition.use_radius,
            target_type: definition.target_kind.map(ItemType::from_bits_retain),
            effects: None,
            combat_use: None,
            structure: None,
            max_structure: None,
            stack_size: Some(stack.amount),
            max_stack_size: Some(definition.max_stack),
            container_id: Some(ObjectId(owner)),
            wielder_id: None,
            valid_slots: None,
            slot: None,
            priority: None,
            blip_color: None,
            radar_enum: None,
            physics_script: None,
            workmanship: None,
            burden,
            spell_id: None,
            owner_id: None,
            restrictions: None,
            hook_item_types: None,
            monarch_id: None,
            hook_type: None,
            icon_overlay: definition.icon_overlay.map(PackedDWORD),
            icon_underlay: definition.icon_underlay.map(PackedDWORD),
            material: None,
            cooldown_id: None,
            cooldown_duration: None,
            pet_owner_id: None,
        },
    }
}

impl Connection {
    /// What a character has, or `None` if that can't be read. Leaves out items
    /// without a definition, so that they don't lock anyone out. They stay in
    /// the store, and come back with their definition.
    pub(super) async fn load_items(&self, character_id: u32) -> Option<Vec<Item>> {
        let records = match self.store.list_items(character_id).await {
            Ok(records) => records,
            Err(err) => {
                self.log(&format!("STORE_ERROR list_items({character_id}): {err}"));
                return None;
            }
        };
        let mut classes: Vec<u32> = records.iter().map(|record| record.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = match self.store.item_definitions(&classes).await {
            Ok(definitions) => definitions.into_iter(),
            Err(err) => {
                self.log(&format!(
                    "STORE_ERROR item_definitions({character_id}): {err}"
                ));
                return None;
            }
        };
        let definitions: HashMap<u32, Arc<Definition>> = definitions
            .map(|definition| (definition.class, Arc::new(definition)))
            .collect();
        let items = records.into_iter().filter_map(|record| {
            let item = record.item(&definitions);
            if item.is_none() {
                self.log(&format!("UNKNOWN_ITEM of {character_id}: {record:?}"));
            }
            item
        });
        Some(items.collect())
    }

    /// Tell the client about each item in the character's pack.
    pub(super) fn build_items(&mut self, character_id: u32, items: &[Item]) -> Vec<Vec<u8>> {
        let payloads: Vec<Vec<u8>> = items
            .iter()
            .map(|item| protocol::encode_message(&describe(item, character_id)))
            .collect();
        let messages: Vec<_> = payloads
            .iter()
            .map(|payload| protocol::OutgoingMessage {
                opcode: protocol::OPCODE_ITEM_CREATE_OBJECT,
                payload,
                group: GameMessageGroup::SmartBox,
            })
            .collect();
        self.build_s2c_messages(&messages)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use asheron_rs::messages::s2c::ItemCreateObject;
    use asheron_rs::readers::ACDataType;

    use super::*;
    use crate::items::Stack;
    use crate::items::definitions::temporary;

    /// The client finds the fields by the flags in both headers.
    #[test]
    fn a_client_can_read_everything_that_a_definition_has() {
        let [apple, ..] = temporary();
        let definition = Definition {
            plural: Some("Apples of Gold".into()),
            use_radius: Some(0.5),
            target_kind: Some(ItemType::FOOD.bits()),
            icon_overlay: Some(0x10),
            icon_underlay: Some(0x11),
            scale: Some(1.5),
            ..apple
        };
        let item = Item {
            id: 0x8000_0000,
            stack: Stack::new(definition.clone(), 2).unwrap(),
        };
        let sent = protocol::encode_message(&describe(&item, 7));
        let mut reader = Cursor::new(&sent);
        let read = ItemCreateObject::read(&mut reader).unwrap();
        assert_eq!(reader.position(), sent.len() as u64);

        assert_eq!(read.physics_description.scale, definition.scale);
        assert_eq!(
            read.physics_description.sound_id,
            definition.sounds.map(DataId)
        );
        let weenie = read.weenie_description;
        assert_eq!(weenie.plural_name, definition.plural);
        assert_eq!(weenie.useability.map(|u| u.bits()), definition.usable);
        assert_eq!(weenie.use_radius, definition.use_radius);
        assert_eq!(weenie.target_type, Some(ItemType::FOOD));
        assert_eq!(weenie.icon_overlay, Some(PackedDWORD(0x10)));
        assert_eq!(weenie.icon_underlay, Some(PackedDWORD(0x11)));
        assert_eq!(weenie.stack_size, Some(2));
        assert_eq!(weenie.burden, Some(100));
    }

    #[test]
    fn totals_have_a_limit() {
        assert_eq!(total([u32::MAX, u32::MAX].into_iter()), i32::MAX);
    }
}
