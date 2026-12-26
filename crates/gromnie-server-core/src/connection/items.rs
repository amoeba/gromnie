//! Telling the client about the items that its character has.

use asheron_rs::enums::{ContainerProperties, GameMessageGroup, ItemType, PhysicsState};
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::{
    ContentProfile, DataId, ObjDesc, ObjectId, PackableList, PackedDWORD, PhysicsDesc,
    PublicWeenieDesc,
};

use super::Connection;
use crate::items::Item;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol;

// Which fields a PhysicsDesc has. asheron-rs has no names for them. These are
// from ACE's PhysicsDescriptionFlag.cs.
const SETUP: u32 = 0x1;
const SOUND_TABLE: u32 = 0x800;
const EFFECT_TABLE: u32 = 0x1000;
const ANIMATION_FRAME: u32 = 0x2_0000;

// Which fields a PublicWeenieDesc has. asheron-rs has no names for them either.
// These are from ACProtocol's protocol.xml, and ACE's WeenieHeaderFlag has the same.
const PLURAL_NAME: u32 = 0x1;
const VALUE: u32 = 0x8;
const USABLE: u32 = 0x10;
const STACK_SIZE: u32 = 0x1000;
const MAX_STACK_SIZE: u32 = 0x2000;
const CONTAINER: u32 = 0x4000;
const BURDEN: u32 = 0x20_0000;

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

/// How much all of it weighs, in burden units.
pub(super) fn total_burden(items: &[Item]) -> u32 {
    items.iter().map(|item| item.stack.burden()).sum()
}

/// How much all of the coins are worth. The client shows it next to a stack of
/// them.
pub(super) fn total_coins(items: &[Item]) -> u32 {
    let coins = items
        .iter()
        .filter(|item| item.stack.template.kind == ItemType::MONEY);
    coins.map(|item| item.stack.value()).sum()
}

/// What the client needs to know about an item in the pack of `owner`. The
/// fields are those that retail servers sent.
fn describe(item: &Item, owner: u32) -> ItemCreateObject {
    let stack = item.stack;
    let template = stack.template;
    let burden = Some(stack.burden() as u16).filter(|burden| *burden > 0);

    let mut physics_flags = SETUP | ANIMATION_FRAME;
    if template.sounds_and_effects.is_some() {
        physics_flags |= SOUND_TABLE | EFFECT_TABLE;
    }
    let mut header = VALUE | USABLE | STACK_SIZE | MAX_STACK_SIZE | CONTAINER;
    if template.plural.is_some() {
        header |= PLURAL_NAME;
    }
    if burden.is_some() {
        header |= BURDEN;
    }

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
            sound_id: template
                .sounds_and_effects
                .map(|(sounds, _)| DataId(sounds)),
            physics_script_id: template
                .sounds_and_effects
                .map(|(_, effects)| DataId(effects)),
            setup_id: Some(DataId(template.setup_id)),
            parent_id: None,
            parent_location: None,
            children: None,
            scale: None,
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
            name: template.name.to_string(),
            weenie_class_id: PackedDWORD(template.class),
            icon: PackedDWORD(template.icon),
            type_: template.kind,
            behavior: template.behavior,
            header2: None,
            plural_name: template.plural.map(str::to_string),
            items_capacity: None,
            container_capacity: None,
            ammunition_type: None,
            value: Some(stack.value()),
            useability: Some(template.usable),
            use_radius: None,
            target_type: None,
            effects: None,
            combat_use: None,
            structure: None,
            max_structure: None,
            stack_size: Some(stack.amount),
            max_stack_size: Some(template.max_stack),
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
            icon_overlay: None,
            icon_underlay: None,
            material: None,
            cooldown_id: None,
            cooldown_duration: None,
            pet_owner_id: None,
        },
    }
}

impl Connection {
    /// What a character has, or `None` if that can't be read. Leaves out what
    /// doesn't exist, so that a mistake by the operator doesn't lock anyone out.
    pub(super) async fn load_items(&self, character_id: u32) -> Option<Vec<Item>> {
        let records = match self.store.list_items(character_id).await {
            Ok(records) => records,
            Err(err) => {
                self.log(&format!("STORE_ERROR list_items({character_id}): {err}"));
                return None;
            }
        };
        let items = records.into_iter().filter_map(|record| {
            let item = record.item();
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
