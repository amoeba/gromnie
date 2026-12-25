//! World-entry (post-`LoginSendEnterWorld`) messages: character info, chat
//! channel registration, and the player object the client needs to enter the
//! 3D world. Wire layouts mirror ACE/pcap (see docs/acnetworkprotocol.md and
//! etc/data/pcaps/entergameworld.pcap).

use std::io::Cursor;

use asheron_rs::enums::{
    CharacterOptions2, ChatFragmentType, GameMessageGroup, PropertyInt, PropertyInt64,
    PropertyString,
};
use asheron_rs::messages::s2c::ItemDeleteObject;
use asheron_rs::types::ObjectId;
use asheron_rs::writers::{write_packed_dword, write_string};

use super::Connection;
use super::game_actions::{OPEN_CHANNELS, listen_option};
use super::skills::write_skill_table;
use crate::appearance::CharacterSetup;
use crate::experience::{ATTRIBUTES_COUNT, CharacterStats, VITALS_COUNT};
use crate::protocol;
use crate::protocol::{
    OPCODE_COMMUNICATION_TEXTBOX_STRING, OPCODE_ORDERED_GAME_EVENT,
    OPCODE_QUALITIES_PRIVATE_UPDATE_INT,
};
use crate::skills;

const EVENT_LOGIN_PLAYER_DESCRIPTION: u32 = 0x0013;
const EVENT_SOCIAL_FRIENDS_UPDATE: u32 = 0x0021;
const EVENT_SOCIAL_CHARACTER_TITLE_TABLE: u32 = 0x0029;
pub(super) const EVENT_COMMUNICATION_WEENIE_ERROR: u32 = 0x028A;
pub(super) const EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING: u32 = 0x028B;
const EVENT_COMMUNICATION_CHAT_ROOM_TRACKER: u32 = 0x0295;

// WeenieError / WeenieErrorWithString / TurbineChatChannel values from ACE.
const WEENIE_ERROR_TURBINE_CHAT_IS_ENABLED: u32 = 0x051D;
const WEENIE_ERROR_STRING_ENTERED_CHANNEL: u32 = 0x051B;
const WEENIE_ERROR_STRING_LEFT_CHANNEL: u32 = 0x051C;

// An outdoor landcell in a flat, object-free retail landblock (`client_cell_1.dat`
// 0xEDEEFFFF: all 81 terrain cells are SandYellow with height byte 0 and
// HasObjects=0). Its 3x3 neighbours are also flat sand, so the client can
// stream and render a flat plane from its local cell/portal DATs without DDD
// patches. 0x25 is cell (4,4), so the matching landblock-local origin is
// (108, 108); height 0 maps to z=0.0 in the region height table.
const SPAWN_LANDCELL: u32 = 0xEDEE_0025;
const SPAWN_X: f32 = 108.0;
const SPAWN_Y: f32 = 108.0;
const SPAWN_Z: f32 = 0.005;
const SPAWN_QW: f32 = 0.945327;
const SPAWN_QX: f32 = 0.0;
const SPAWN_QY: f32 = 0.0;
const SPAWN_QZ: f32 = 0.326123;

const PLAYER_INSTANCE_SEQUENCE: u16 = 1;
const PLAYER_MOTION_TABLE_ID: u32 = 0x0900_0001;
const PLAYER_SOUND_TABLE_ID: u32 = 0x2000_0001;
const PLAYER_PHYSICS_SCRIPT_ID: u32 = 0x3400_0004;

fn align4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

pub(super) fn write_u32s(out: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
pub(super) fn write_string16l(out: &mut Vec<u8>, value: &str) {
    let mut cursor = Cursor::new(Vec::new());
    write_string(&mut cursor, value).expect("writing a string to Vec cannot fail");
    out.extend_from_slice(&cursor.into_inner());
}

#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
fn write_packed(out: &mut Vec<u8>, value: u32) {
    let mut cursor = Cursor::new(Vec::new());
    write_packed_dword(&mut cursor, value).expect("writing a packed dword to Vec cannot fail");
    out.extend_from_slice(&cursor.into_inner());
}

pub(super) fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn encode_login_player_description(
    name: &str,
    stats: &CharacterStats,
    setup: CharacterSetup,
) -> Vec<u8> {
    let total_credits = skills::total_credits(setup.heritage_group, stats.level);
    // Base qualities: property flags + weenie type + property hash tables.
    let int_props: [(u32, i32); 5] = [
        (PropertyInt::TotalSkillCredits as u32, total_credits as i32),
        (
            PropertyInt::AvailableSkillCredits as u32,
            stats.available_skill_credits(setup.heritage_group) as i32,
        ),
        (PropertyInt::Level as u32, stats.level.max(1) as i32),
        (
            PropertyInt::HeritageGroup as u32,
            setup.heritage_group as i32,
        ),
        (PropertyInt::Gender as u32, setup.gender as i32),
    ];
    let int64_props: [(u32, i64); 2] = [
        (
            PropertyInt64::TotalExperience as u32,
            stats.total_experience as i64,
        ),
        (
            PropertyInt64::AvailableExperience as u32,
            stats.available_experience as i64,
        ),
    ];
    let property_flags = 0x01 | 0x10 | 0x80; // Int32 | String | Int64

    let mut out = Vec::new();
    write_u32s(&mut out, &[property_flags, 10]); // WeenieType::Creature

    // Int32 property table
    push_u16(&mut out, int_props.len() as u16);
    push_u16(&mut out, 64);
    for (key, value) in int_props {
        write_u32s(&mut out, &[key, value as u32]);
    }

    // Int64 property table
    push_u16(&mut out, int64_props.len() as u16);
    push_u16(&mut out, 64);
    for (key, value) in int64_props {
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    // String property table (Name)
    push_u16(&mut out, 1);
    push_u16(&mut out, 32);
    out.extend_from_slice(&(PropertyString::Name as u32).to_le_bytes());
    write_string16l(&mut out, name);

    // Qualities: vector flags, has_health, attributes, skills.
    let vector_flags = 0x01 | 0x02; // Attribute | Skill
    write_u32s(&mut out, &[vector_flags, 1]);

    // AttributeCache.Full: six attributes + three vitals.
    write_u32s(&mut out, &[0x1FF]);
    for attr in &stats.attributes {
        write_u32s(&mut out, &[attr.ranks, attr.innate, attr.experience_spent]);
    }
    for vital in &stats.vitals {
        write_u32s(
            &mut out,
            &[
                vital.ranks,
                vital.innate,
                vital.experience_spent,
                vital.current,
            ],
        );
    }

    write_skill_table(&mut out, stats);

    // PlayerModule: option flags, CharacterOptions1, 8 empty spell lists,
    // SpellbookFilters, CharacterOptions2, inventory/equipped counts.
    let option_flags = 0x40 | 0x20 | 0x400; // CharacterOptions2 | SpellbookFilters | SpellLists8
    write_u32s(&mut out, &[option_flags, 0]);
    for _ in 0..8 {
        write_u32s(&mut out, &[0]);
    }
    let mut options = CharacterOptions2::empty();
    for (channel, _) in OPEN_CHANNELS {
        options.set(
            listen_option(channel),
            !stats.muted_channels.contains(&channel),
        );
    }
    write_u32s(&mut out, &[0, options.bits()]); // SpellbookFilters, CharacterOptions2
    write_u32s(&mut out, &[0, 0]); // inventory count, equipped count
    debug_assert_eq!(stats.attributes.len(), ATTRIBUTES_COUNT);
    debug_assert_eq!(stats.vitals.len(), VITALS_COUNT);
    out
}

pub(crate) fn encode_character_title_table() -> Vec<u8> {
    // ACE GameEventCharacterTitle: version, display title, title count, titles.
    let mut out = Vec::new();
    write_u32s(&mut out, &[1, 0, 0]);
    out
}

pub(crate) fn encode_friends_update() -> Vec<u8> {
    // Empty full friends list + FullList update type.
    let mut out = Vec::new();
    write_u32s(&mut out, &[0, 0]);
    out
}

pub(crate) fn encode_chat_room_tracker() -> Vec<u8> {
    // ACE GameEventSetTurbineChatChannels field order.
    let mut out = Vec::new();
    write_u32s(
        &mut out,
        &[
            0,  // allegiance channel (none)
            2,  // General
            3,  // Trade
            4,  // LFG
            5,  // Roleplay
            10, // Olthoi
            0,  // society
            7,  // SocietyCelestialHand
            8,  // SocietyEldrytchWeb
            9,  // SocietyRadiantBlood
        ],
    );
    out
}

pub(crate) fn encode_weenie_error(error: u32) -> Vec<u8> {
    error.to_le_bytes().to_vec()
}

pub(crate) fn encode_weenie_error_with_string(error: u32, text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&error.to_le_bytes());
    write_string16l(&mut out, text);
    out
}

pub(crate) fn encode_textbox_string(text: &str, chat_type: ChatFragmentType) -> Vec<u8> {
    let mut out = Vec::new();
    write_string16l(&mut out, text);
    write_u32s(&mut out, &[chat_type as u32]);
    out
}

/// ACE `GameMessageCreateObject` for a player, the client's own or another.
pub(crate) fn encode_player_create_object(character_id: u32, name: &str, setup_id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&character_id.to_le_bytes());

    // ObjDesc: version 0x11 with empty palette/texture/model lists.
    out.extend_from_slice(&[0x11, 0, 0, 0]);

    // PhysicsDesc: CSetup|MTable|STable|PeTable|Position.
    const PHYSICS_FLAGS: u32 = 0x0001 | 0x0002 | 0x0800 | 0x1000 | 0x8000;
    // PhysicsState: IGNORE_COLLISION | GRAVITY | EDGE_SLIDE.
    const PHYSICS_STATE: u32 = 0x10 | 0x400 | 0x40_0000;
    write_u32s(&mut out, &[PHYSICS_FLAGS, PHYSICS_STATE]);
    // Position: landcell + frame origin + orientation quaternion.
    write_u32s(&mut out, &[SPAWN_LANDCELL]);
    out.extend_from_slice(&SPAWN_X.to_le_bytes());
    out.extend_from_slice(&SPAWN_Y.to_le_bytes());
    out.extend_from_slice(&SPAWN_Z.to_le_bytes());
    out.extend_from_slice(&SPAWN_QW.to_le_bytes());
    out.extend_from_slice(&SPAWN_QX.to_le_bytes());
    out.extend_from_slice(&SPAWN_QY.to_le_bytes());
    out.extend_from_slice(&SPAWN_QZ.to_le_bytes());
    // MotionId, SoundId, PhysicsScriptId, SetupId.
    write_u32s(
        &mut out,
        &[
            PLAYER_MOTION_TABLE_ID,
            PLAYER_SOUND_TABLE_ID,
            PLAYER_PHYSICS_SCRIPT_ID,
            setup_id,
        ],
    );
    // Nine object sequences; the last is ObjectInstance.
    for _ in 0..8 {
        push_u16(&mut out, 0);
    }
    push_u16(&mut out, PLAYER_INSTANCE_SEQUENCE);
    align4(&mut out);

    // PublicWeenieDesc: ItemsCapacity | ContainersCapacity | Usable |
    // UseRadius | RadarBehavior.
    const WEENIE_FLAGS: u32 = 0x0000_0002 | 0x0000_0004 | 0x0000_0010 | 0x0000_0020 | 0x0080_0000;
    write_u32s(&mut out, &[WEENIE_FLAGS]);
    write_string16l(&mut out, name);
    write_packed(&mut out, 1); // WeenieClassId
    write_packed(&mut out, 0); // Icon
    write_u32s(&mut out, &[0x10]); // ItemType::CREATURE
    write_u32s(&mut out, &[0x04 | 0x08 | 0x10]); // STUCK|PLAYER|ATTACKABLE
    align4(&mut out);
    write_u8_into(&mut out, 102); // ItemsCapacity
    write_u8_into(&mut out, 7); // ContainersCapacity
    write_u32s(&mut out, &[0x0000_0001]); // Usable::No
    out.extend_from_slice(&0.5f32.to_le_bytes()); // UseRadius
    write_u8_into(&mut out, 4); // RadarBehavior::ShowAlways
    align4(&mut out);
    out
}

fn write_u8_into(out: &mut Vec<u8>, value: u8) {
    out.push(value);
}

#[derive(Clone, Copy)]
struct PositionPackData {
    landcell: u32,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    qx: f32,
    qy: f32,
    qz: f32,
    instance_sequence: u16,
    position_sequence: u16,
    teleport_sequence: u16,
    force_position_sequence: u16,
}

const SPAWN_POSITION: PositionPackData = PositionPackData {
    landcell: SPAWN_LANDCELL,
    x: SPAWN_X,
    y: SPAWN_Y,
    z: SPAWN_Z,
    w: SPAWN_QW,
    qx: SPAWN_QX,
    qy: SPAWN_QY,
    qz: SPAWN_QZ,
    instance_sequence: PLAYER_INSTANCE_SEQUENCE,
    position_sequence: 0,
    teleport_sequence: 0,
    force_position_sequence: 0,
};

/// PositionPack with all orientation components present. PositionFlags'
/// orientation bits are inverted (`OrientationHasNoW/X/Y/Z`), so IsGrounded
/// (`0x04`) with all four bits clear means W/X/Y/Z are present in the body.
fn encode_position_pack(position: &PositionPackData) -> Vec<u8> {
    let mut out = Vec::new();
    write_u32s(&mut out, &[0x04]); // PositionFlags::IsGrounded
    write_u32s(&mut out, &[position.landcell]);
    out.extend_from_slice(&position.x.to_le_bytes());
    out.extend_from_slice(&position.y.to_le_bytes());
    out.extend_from_slice(&position.z.to_le_bytes());
    out.extend_from_slice(&position.w.to_le_bytes());
    out.extend_from_slice(&position.qx.to_le_bytes());
    out.extend_from_slice(&position.qy.to_le_bytes());
    out.extend_from_slice(&position.qz.to_le_bytes());
    push_u16(&mut out, position.instance_sequence);
    push_u16(&mut out, position.position_sequence);
    push_u16(&mut out, position.teleport_sequence);
    push_u16(&mut out, position.force_position_sequence);
    out
}

impl Connection {
    pub(crate) fn build_ordered_game_event(
        &mut self,
        character_id: u32,
        event_opcode: u32,
        event_payload: &[u8],
    ) -> Vec<Vec<u8>> {
        self.flow.game_event_sequence += 1;
        let sequence = self.flow.game_event_sequence;
        let mut payload = Vec::with_capacity(12 + event_payload.len());
        write_u32s(&mut payload, &[character_id, sequence, event_opcode]);
        payload.extend_from_slice(event_payload);
        self.build_s2c_message_in_group(
            OPCODE_ORDERED_GAME_EVENT,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    pub(crate) fn build_character_description(
        &mut self,
        character_id: u32,
        name: &str,
        stats: &CharacterStats,
        setup: CharacterSetup,
    ) -> Vec<Vec<u8>> {
        let payload = encode_login_player_description(name, stats, setup);
        self.build_ordered_game_event(character_id, EVENT_LOGIN_PLAYER_DESCRIPTION, &payload)
    }

    pub(crate) fn build_character_title_table(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_character_title_table();
        self.build_ordered_game_event(character_id, EVENT_SOCIAL_CHARACTER_TITLE_TABLE, &payload)
    }

    pub(crate) fn build_friends_update(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_friends_update();
        self.build_ordered_game_event(character_id, EVENT_SOCIAL_FRIENDS_UPDATE, &payload)
    }

    pub(crate) fn build_turbine_chat_enabled(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error(WEENIE_ERROR_TURBINE_CHAT_IS_ENABLED);
        self.build_ordered_game_event(character_id, EVENT_COMMUNICATION_WEENIE_ERROR, &payload)
    }

    pub(crate) fn build_joined_chat_channel(
        &mut self,
        character_id: u32,
        channel: &str,
    ) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error_with_string(WEENIE_ERROR_STRING_ENTERED_CHANNEL, channel);
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
            &payload,
        )
    }

    pub(super) fn build_left_chat_channel(
        &mut self,
        character_id: u32,
        channel: &str,
    ) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error_with_string(WEENIE_ERROR_STRING_LEFT_CHANNEL, channel);
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
            &payload,
        )
    }

    pub(crate) fn build_chat_room_tracker(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_chat_room_tracker();
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_CHAT_ROOM_TRACKER,
            &payload,
        )
    }

    pub(crate) fn build_textbox_string(&mut self, text: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(text, ChatFragmentType::Default)
    }

    pub(super) fn build_typed_textbox_string(
        &mut self,
        text: &str,
        chat_type: ChatFragmentType,
    ) -> Vec<Vec<u8>> {
        let payload = encode_textbox_string(text, chat_type);
        self.build_s2c_message_in_group(
            OPCODE_COMMUNICATION_TEXTBOX_STRING,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    pub(crate) fn build_player_create_object(
        &mut self,
        character_id: u32,
        name: &str,
        setup_id: u32,
    ) -> Vec<Vec<u8>> {
        let payload = encode_player_create_object(character_id, name, setup_id);
        self.build_s2c_message_in_group(
            protocol::OPCODE_ITEM_CREATE_OBJECT,
            &payload,
            GameMessageGroup::SmartBox,
        )
    }

    pub(crate) fn build_player_delete_object(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&ItemDeleteObject {
            object_id: ObjectId(character_id),
            object_instance_sequence: PLAYER_INSTANCE_SEQUENCE,
        });
        self.build_s2c_message_in_group(
            protocol::OPCODE_ITEM_DELETE_OBJECT,
            &payload,
            GameMessageGroup::SmartBox,
        )
    }

    pub(crate) fn build_age_update(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let _ = character_id;
        let payload = {
            let mut out = Vec::new();
            out.push(0); // sequence
            write_u32s(&mut out, &[PropertyInt::Age as u32, 0]);
            out
        };
        self.build_s2c_message_in_group(
            OPCODE_QUALITIES_PRIVATE_UPDATE_INT,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    pub(crate) fn build_player_position_event(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&character_id.to_le_bytes());
        payload.extend_from_slice(&encode_position_pack(&SPAWN_POSITION));
        self.build_s2c_message(protocol::OPCODE_MOVEMENT_POSITION_EVENT, &payload)
    }

    pub(crate) fn build_player_position_and_movement_event(
        &mut self,
        character_id: u32,
    ) -> Vec<Vec<u8>> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&character_id.to_le_bytes());
        let position = PositionPackData {
            teleport_sequence: 1,
            ..SPAWN_POSITION
        };
        payload.extend_from_slice(&encode_position_pack(&position));

        // asheron-rs's MovementData writer has the header layout wrong (it
        // writes MovementType as u32 instead of u8), so encode the Type0
        // InterpretedMotionState wire format explicitly to match its reader
        // and ACE: u16 movement seq, u16 server-control seq, u16 autonomous,
        // u8 movement type, u8 option flags, u16 stance, state flags, align.
        push_u16(&mut payload, 1); // ObjectMovementSequence
        push_u16(&mut payload, 1); // ObjectServerControlSequence
        push_u16(&mut payload, 0); // Autonomous = server controlled
        payload.push(0); // MovementType::InterpretedMotionState
        payload.push(0); // MovementOption::None
        push_u16(&mut payload, 0x3D); // StanceMode::NonCombat
        payload.extend_from_slice(&0u32.to_le_bytes()); // state flags: no commands/styles
        align4(&mut payload);

        self.build_s2c_message(
            protocol::OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT,
            &payload,
        )
    }
}
