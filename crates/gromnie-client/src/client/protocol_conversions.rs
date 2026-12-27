//! Conversion implementations from acprotocol types to ProtocolEvent types
//!
//! This module contains helper functions that convert acprotocol message
//! types into our strongly-typed ProtocolEvent wrapper types. These are here
//! (instead of gromnie-events) to avoid circular dependencies, since only
//! gromnie-client depends on acprotocol.

use gromnie_events::{GameEventMsg, S2CEvent};

/// Helper trait for converting acprotocol S2C message types to ProtocolEvent-compatible types
pub trait ToProtocolEvent {
    fn to_protocol_event(&self) -> S2CEvent;
}

impl ToProtocolEvent for asheron_rs::messages::s2c::LoginCreatePlayer {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::LoginCreatePlayer {
            character_id: self.character_id.0,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::LoginLoginCharacterSet {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::LoginCharacterSet {
            status: self.status,
            account: self.account.clone(),
            characters: self.characters.list.clone(),
            deleted_characters: self.deleted_characters.list.clone(),
            num_slots: self.num_allowed_characters,
            use_turbine_chat: self.use_turbine_chat,
            has_throneof_destiny: self.has_throneof_destiny,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::ItemCreateObject {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::ItemCreateObject {
            object_id: self.object_id.0,
            name: self.weenie_description.name.clone(),
            item_type: format!("{:?}", self.weenie_description.type_),
            container_id: self.weenie_description.container_id.map(|id| id.0),
            burden: self.weenie_description.burden.unwrap_or(0) as u32,
            value: self.weenie_description.value.unwrap_or(0),
            items_capacity: self.weenie_description.items_capacity.map(|c| c as u32),
            container_capacity: self.weenie_description.container_capacity.map(|c| c as u32),
            plural_name: self.weenie_description.plural_name.clone(),
            stack_size: self.weenie_description.stack_size,
            max_stack_size: self.weenie_description.max_stack_size,
            cooldown_id: self.weenie_description.cooldown_id,
            cooldown_duration: self.weenie_description.cooldown_duration,
            obj_desc: Some(Box::new(self.object_description.clone())),
            physics_desc: Some(Box::new(self.physics_description.clone())),
            weenie_desc: Some(Box::new(self.weenie_description.clone())),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CharacterCharacterError {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::CharacterError {
            error_code: self.reason.clone() as u32,
            error_message: format!("{}", self.reason),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CommunicationHearSpeech {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::HearSpeech {
            sender_name: self.sender_name.clone(),
            sender_id: self.sender_id.0,
            message: self.message.clone(),
            message_type: self.type_.clone() as u32,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CommunicationHearRangedSpeech {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::HearRangedSpeech {
            sender_name: self.sender_name.clone(),
            sender_id: self.sender_id.0,
            range: self.range,
            message: self.message.clone(),
            message_type: self.type_.clone() as u32,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::DDDInterrogationMessage {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::DDDInterrogation {
            language: self.name_rule_language.to_string(),
            region: self.servers_region.to_string(),
            product: self.product_id.to_string(),
            supported_languages: self.supported_languages.list.clone(),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CharacterCharGenVerificationResponse {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::CharGenVerificationResponse
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::ItemSetState {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::ItemSetState {
            object_id: self.object_id.0,
            state: format!("{:?}", self.new_state),
            object_instance_sequence: self.object_instance_sequence,
            object_state_sequence: self.object_state_sequence,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::QualitiesPrivateUpdateInt {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::QualitiesPrivateUpdateInt {
            sequence: self.sequence,
            property: format!("{:?}", self.key),
            value: self.value,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::ItemDeleteObject {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::ItemDeleteObject {
            object_id: self.object_id.0,
        }
    }
}

type PositionPackFields = (
    u32,
    f32,
    f32,
    f32,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    Option<f32>,
    u32,
    Option<asheron_rs::types::Vector3>,
    Option<u32>,
    u16,
    u16,
    u16,
    u16,
);

/// Extract position fields from an acprotocol PositionPack
fn position_pack_fields(pos: &asheron_rs::types::PositionPack) -> PositionPackFields {
    (
        pos.origin.landcell.0,
        pos.origin.location.x,
        pos.origin.location.y,
        pos.origin.location.z,
        pos.w_quat,
        pos.x_quat,
        pos.y_quat,
        pos.z_quat,
        pos.flags.bits(),
        pos.velocity.clone(),
        pos.placement_id,
        pos.object_instance_sequence,
        pos.object_position_sequence,
        pos.object_teleport_sequence,
        pos.object_force_position_sequence,
    )
}

impl ToProtocolEvent for asheron_rs::messages::s2c::MovementPositionEvent {
    fn to_protocol_event(&self) -> S2CEvent {
        let (
            landcell,
            x,
            y,
            z,
            quat_w,
            quat_x,
            quat_y,
            quat_z,
            flags,
            velocity,
            placement_id,
            object_instance_sequence,
            object_position_sequence,
            object_teleport_sequence,
            object_force_position_sequence,
        ) = position_pack_fields(&self.position);
        S2CEvent::MovementPositionEvent {
            object_id: self.object_id.0,
            landcell,
            x,
            y,
            z,
            quat_w,
            quat_x,
            quat_y,
            quat_z,
            flags,
            velocity,
            placement_id,
            object_instance_sequence,
            object_position_sequence,
            object_teleport_sequence,
            object_force_position_sequence,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::MovementPositionAndMovementEvent {
    fn to_protocol_event(&self) -> S2CEvent {
        let (
            landcell,
            x,
            y,
            z,
            quat_w,
            quat_x,
            quat_y,
            quat_z,
            flags,
            velocity,
            placement_id,
            object_instance_sequence,
            object_position_sequence,
            object_teleport_sequence,
            object_force_position_sequence,
        ) = position_pack_fields(&self.position);
        S2CEvent::MovementPositionAndMovementEvent {
            object_id: self.object_id.0,
            landcell,
            x,
            y,
            z,
            quat_w,
            quat_x,
            quat_y,
            quat_z,
            flags,
            velocity,
            placement_id,
            object_instance_sequence,
            object_position_sequence,
            object_teleport_sequence,
            object_force_position_sequence,
            movement_data: self.movement_data.clone(),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::MovementSetObjectMovement {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::MovementSetObjectMovement {
            object_id: self.object_id.0,
            object_instance_sequence: self.object_instance_sequence,
            movement_data: self.movement_data.clone(),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::EffectsPlayerTeleport {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::EffectsPlayerTeleport {
            object_teleport_sequence: self.object_teleport_sequence,
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CommunicationHearEmote {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::HearEmote {
            sender_name: self.sender_name.clone(),
            message: self.text.clone(),
        }
    }
}

impl ToProtocolEvent for asheron_rs::messages::s2c::CommunicationHearSoulEmote {
    fn to_protocol_event(&self) -> S2CEvent {
        S2CEvent::HearSoulEmote {
            sender_name: self.sender_name.clone(),
            message: self.text.clone(),
        }
    }
}

// ============================================================================
// Conversion from game event types to GameEventMsg
// ============================================================================
//
// These conversions are used by the game event dispatcher to create protocol events.
// They're implemented as standalone functions to avoid orphan rule issues.

/// Convert acprotocol CommunicationHearDirectSpeech to GameEventMsg
pub fn hear_direct_speech_to_game_event_msg(
    event: asheron_rs::gameevents::CommunicationHearDirectSpeech,
) -> GameEventMsg {
    GameEventMsg::HearDirectSpeech {
        message: event.message,
        sender_name: event.sender_name,
        sender_id: event.sender_id.0,
        target_id: event.target_id.0,
        message_type: event.type_ as u32,
        secret_flags: event.secret_flags,
    }
}

/// Convert acprotocol CommunicationTransientString to GameEventMsg
pub fn transient_string_to_game_event_msg(
    event: asheron_rs::gameevents::CommunicationTransientString,
) -> GameEventMsg {
    GameEventMsg::TransientString {
        message: event.message,
    }
}

/// Convert Communication_PopUpString to GameEventMsg.
pub fn communication_pop_up_string_to_game_event_msg(
    event: asheron_rs::gameevents::CommunicationPopUpString,
) -> GameEventMsg {
    GameEventMsg::PopUpString {
        message: event.message,
    }
}

// ============================================================================
// Trade game event conversions
// ============================================================================

pub fn trade_register_trade_to_game_event_msg(
    event: asheron_rs::gameevents::TradeRegisterTrade,
) -> GameEventMsg {
    GameEventMsg::TradeRegistered {
        initiator_id: event.initiator_id.0,
        partner_id: event.partner_id.0,
        stamp: event.stamp,
    }
}

pub fn trade_open_trade_to_game_event_msg(
    event: asheron_rs::gameevents::TradeOpenTrade,
) -> GameEventMsg {
    GameEventMsg::TradeOpened {
        object_id: event.object_id.0,
    }
}

pub fn trade_close_trade_to_game_event_msg(
    _event: asheron_rs::gameevents::TradeCloseTrade,
) -> GameEventMsg {
    GameEventMsg::TradeClosed
}

pub fn trade_add_to_trade_to_game_event_msg(
    event: asheron_rs::gameevents::TradeAddToTrade,
) -> GameEventMsg {
    GameEventMsg::TradeItemAdded {
        item_id: event.object_id.0,
        side: event.side as u32,
    }
}

pub fn trade_remove_from_trade_to_game_event_msg(
    event: asheron_rs::gameevents::TradeRemoveFromTrade,
) -> GameEventMsg {
    GameEventMsg::TradeItemRemoved {
        item_id: event.object_id.0,
    }
}

pub fn trade_accept_trade_event_to_game_event_msg(
    event: asheron_rs::gameevents::TradeAcceptTrade,
) -> GameEventMsg {
    GameEventMsg::TradeAccepted {
        object_id: event.object_id.0,
    }
}

pub fn trade_decline_trade_event_to_game_event_msg(
    event: asheron_rs::gameevents::TradeDeclineTrade,
) -> GameEventMsg {
    GameEventMsg::TradeDeclined {
        object_id: event.object_id.0,
    }
}

pub fn trade_reset_trade_event_to_game_event_msg(
    _event: asheron_rs::gameevents::TradeResetTrade,
) -> GameEventMsg {
    GameEventMsg::TradeReset
}

pub fn trade_failure_to_game_event_msg(
    event: asheron_rs::gameevents::TradeTradeFailure,
) -> GameEventMsg {
    GameEventMsg::TradeFailure {
        item_id: event.object_id.0,
        reason: event.reason,
    }
}

// ============================================================================
// Spell / enchantment game event conversions
// ============================================================================

pub fn magic_update_enchantment_to_game_event_msg(
    event: asheron_rs::gameevents::MagicUpdateEnchantment,
) -> GameEventMsg {
    let enc = &event.enchantment;
    GameEventMsg::EnchantmentUpdated {
        spell_id: enc.id.id.0 as u32,
        duration: enc.duration,
        caster_id: enc.caster_id.0,
        power_level: enc.power_level,
    }
}

pub fn magic_remove_enchantment_to_game_event_msg(
    event: asheron_rs::gameevents::MagicRemoveEnchantment,
) -> GameEventMsg {
    GameEventMsg::EnchantmentRemoved {
        spell_id: event.spell_id.id.0 as u32,
    }
}

#[cfg(test)]
mod tests {
    use gromnie_events::{GameEventMsg, S2CEvent};

    use super::{
        ToProtocolEvent, hear_direct_speech_to_game_event_msg,
        trade_add_to_trade_to_game_event_msg, transient_string_to_game_event_msg,
    };

    /// Test LoginCreatePlayer conversion extracts character_id correctly
    #[test]
    fn test_login_create_player_conversion() {
        let msg = asheron_rs::messages::s2c::LoginCreatePlayer {
            character_id: asheron_rs::types::ObjectId(0x12345678),
        };

        let result = msg.to_protocol_event();

        match result {
            S2CEvent::LoginCreatePlayer { character_id } => {
                assert_eq!(character_id, 0x12345678);
            }
            _ => panic!("Expected LoginCreatePlayer variant"),
        }
    }

    /// Test CharacterError conversion includes both code and message
    #[test]
    fn test_character_error_conversion() {
        use asheron_rs::enums::CharacterErrorType;
        use asheron_rs::messages::s2c::CharacterCharacterError;

        let msg = CharacterCharacterError {
            reason: CharacterErrorType::LogonServerFull,
        };

        let result = msg.to_protocol_event();

        match result {
            S2CEvent::CharacterError {
                error_code,
                error_message,
            } => {
                assert_eq!(error_code, CharacterErrorType::LogonServerFull as u32);
                assert!(!error_message.is_empty());
            }
            _ => panic!("Expected CharacterError variant"),
        }
    }

    /// Test HearDirectSpeech game event conversion preserves all fields
    #[test]
    fn test_hear_direct_speech_game_event_conversion() {
        use asheron_rs::enums::ChatFragmentType;
        use asheron_rs::types::ObjectId;

        let event = asheron_rs::gameevents::CommunicationHearDirectSpeech {
            message: "Secret message".to_string(),
            sender_name: "Spy".to_string(),
            sender_id: ObjectId(0x111),
            target_id: ObjectId(0x222),
            type_: ChatFragmentType::Tell,
            secret_flags: 0,
        };

        let result = hear_direct_speech_to_game_event_msg(event);

        match result {
            GameEventMsg::HearDirectSpeech {
                message,
                sender_name,
                sender_id,
                target_id,
                message_type,
                secret_flags,
            } => {
                assert_eq!(message, "Secret message");
                assert_eq!(sender_name, "Spy");
                assert_eq!(sender_id, 0x111);
                assert_eq!(target_id, 0x222);
                assert_eq!(message_type, ChatFragmentType::Tell as u32);
                assert_eq!(secret_flags, 0);
            }
            _ => panic!("Expected HearDirectSpeech variant"),
        }
    }

    /// Test TransientString game event conversion
    #[test]
    fn test_transient_string_game_event_conversion() {
        let event = asheron_rs::gameevents::CommunicationTransientString {
            message: "System notification".to_string(),
        };

        let result = transient_string_to_game_event_msg(event);

        match result {
            GameEventMsg::TransientString { message } => {
                assert_eq!(message, "System notification");
            }
            _ => panic!("Expected TransientString variant"),
        }
    }

    /// Test that full ObjDesc/PhysicsDesc/PublicWeenieDesc are preserved on the typed event
    #[test]
    fn test_item_create_object_preserves_full_descriptors() {
        let msg: asheron_rs::messages::s2c::ItemCreateObject =
            serde_json::from_value(serde_json::json!({
                "ObjectId": 0x5000_0001,
                "ObjectDescription": {
                    "Version": 1,
                    "PaletteCount": 2,
                    "TextureCount": 3,
                    "ModelCount": 4,
                    "Subpalettes": [],
                    "TMChanges": [],
                    "APChanges": []
                },
                "PhysicsDescription": {
                    "Flags": 5,
                    "State": "STATIC",
                    "Autonomous": false,
                    "AnimationFrame": 7,
                    "MotionId": 100,
                    "SoundId": 200,
                    "PhysicsScriptId": 300,
                    "SetupId": 400,
                    "ParentId": 0x5000_0002,
                    "Scale": 1.5,
                    "Friction": 0.5,
                    "ObjectPositionSequence": 1,
                    "ObjectMovementSequence": 2,
                    "ObjectStateSequence": 3,
                    "ObjectVectorSequence": 4,
                    "ObjectTeleportSequence": 5,
                    "ObjectServerControlSequence": 6,
                    "ObjectForcePositionSequence": 7,
                    "ObjectVisualDescSequence": 8,
                    "ObjectInstanceSequence": 9
                },
                "WeenieDescription": {
                    "Header": 0xDEAD,
                    "Name": "Magic Sword",
                    "WeenieClassId": 1,
                    "Icon": 0,
                    "Type": "ARMOR",
                    "Behavior": "PLAYER"
                }
            }))
            .expect("fixture should parse");

        let event = msg.to_protocol_event();
        match event {
            S2CEvent::ItemCreateObject {
                object_id,
                name,
                obj_desc,
                physics_desc,
                weenie_desc,
                ..
            } => {
                assert_eq!(object_id, 0x5000_0001);
                assert_eq!(name, "Magic Sword");

                let obj_desc = obj_desc.expect("obj_desc should be preserved");
                assert_eq!(obj_desc.version, 1);
                assert_eq!(obj_desc.texture_count, 3);
                assert_eq!(obj_desc.model_count, 4);

                let physics_desc = physics_desc.expect("physics_desc should be preserved");
                assert_eq!(physics_desc.flags, 5);
                assert_eq!(physics_desc.scale, Some(1.5));

                let weenie_desc = weenie_desc.expect("weenie_desc should be preserved");
                assert_eq!(weenie_desc.header, 0xDEAD);
                assert_eq!(weenie_desc.name, "Magic Sword");
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    /// Test delete_pending mapping from seconds_greyed_out
    /// This is a critical test that verifies the character deletion status mapping
    #[test]
    fn test_character_delete_pending_mapping() {
        use asheron_rs::types::{CharacterIdentity, ObjectId, PackableList};

        let characters = vec![
            CharacterIdentity {
                character_id: ObjectId(0x1),
                name: "ActiveChar".to_string(),
                seconds_greyed_out: 0,
            },
            CharacterIdentity {
                character_id: ObjectId(0x2),
                name: "DeletedChar".to_string(),
                seconds_greyed_out: 86400, // 1 day until deletion
            },
        ];

        let msg = asheron_rs::messages::s2c::LoginLoginCharacterSet {
            status: 0,
            characters: PackableList {
                count: characters.len() as u32,
                list: characters,
            },
            deleted_characters: PackableList {
                count: 0,
                list: vec![],
            },
            num_allowed_characters: 5,
            account: "TestAccount".to_string(),
            use_turbine_chat: false,
            has_throneof_destiny: false,
        };

        let result = msg.to_protocol_event();

        match result {
            S2CEvent::LoginCharacterSet {
                status,
                account,
                characters,
                num_slots,
                ..
            } => {
                assert_eq!(status, 0);
                assert_eq!(account, "TestAccount");
                assert_eq!(num_slots, 5);
                assert_eq!(characters.len(), 2);

                // Active character should have seconds_greyed_out = 0
                assert_eq!(characters[0].character_id.0, 0x1);
                assert_eq!(characters[0].name, "ActiveChar");
                assert_eq!(characters[0].seconds_greyed_out, 0);

                // Character with seconds_greyed_out > 0 should have the value preserved
                assert_eq!(characters[1].character_id.0, 0x2);
                assert_eq!(characters[1].name, "DeletedChar");
                assert_eq!(characters[1].seconds_greyed_out, 86400);
            }
            _ => panic!("Expected LoginCharacterSet variant"),
        }
    }

    #[test]
    fn login_character_set_fields_are_preserved() {
        use asheron_rs::types::{CharacterIdentity, ObjectId, PackableList};

        let msg = asheron_rs::messages::s2c::LoginLoginCharacterSet {
            status: 7,
            characters: PackableList {
                count: 1,
                list: vec![CharacterIdentity {
                    character_id: ObjectId(0x1),
                    name: "Active".to_string(),
                    seconds_greyed_out: 0,
                }],
            },
            deleted_characters: PackableList {
                count: 1,
                list: vec![CharacterIdentity {
                    character_id: ObjectId(0x2),
                    name: "PendingDelete".to_string(),
                    seconds_greyed_out: 3600,
                }],
            },
            num_allowed_characters: 8,
            account: "account".to_string(),
            use_turbine_chat: true,
            has_throneof_destiny: true,
        };

        match msg.to_protocol_event() {
            S2CEvent::LoginCharacterSet {
                status,
                deleted_characters,
                use_turbine_chat,
                has_throneof_destiny,
                ..
            } => {
                assert_eq!(status, 7);
                assert_eq!(deleted_characters.len(), 1);
                assert_eq!(deleted_characters[0].name, "PendingDelete");
                assert_eq!(deleted_characters[0].seconds_greyed_out, 3600);
                assert!(use_turbine_chat);
                assert!(has_throneof_destiny);
            }
            _ => panic!("Expected LoginCharacterSet variant"),
        }
    }

    #[test]
    fn speech_sender_and_range_are_preserved() {
        use asheron_rs::{enums::ChatFragmentType, types::ObjectId};

        let speech = asheron_rs::messages::s2c::CommunicationHearSpeech {
            message: "hello".to_string(),
            sender_name: "Alice".to_string(),
            sender_id: ObjectId(0x1111),
            type_: ChatFragmentType::Tell,
        };
        match speech.to_protocol_event() {
            S2CEvent::HearSpeech { sender_id, .. } => assert_eq!(sender_id, 0x1111),
            _ => panic!("Expected HearSpeech variant"),
        }

        let ranged = asheron_rs::messages::s2c::CommunicationHearRangedSpeech {
            message: "hello".to_string(),
            sender_name: "Bob".to_string(),
            sender_id: ObjectId(0x2222),
            range: 12.5,
            type_: ChatFragmentType::Speech,
        };
        match ranged.to_protocol_event() {
            S2CEvent::HearRangedSpeech {
                sender_id, range, ..
            } => {
                assert_eq!(sender_id, 0x2222);
                assert_eq!(range, 12.5);
            }
            _ => panic!("Expected HearRangedSpeech variant"),
        }
    }

    #[test]
    fn ddd_supported_languages_are_preserved() {
        use asheron_rs::types::PackableList;

        let msg = asheron_rs::messages::s2c::DDDInterrogationMessage {
            servers_region: 1,
            name_rule_language: 2,
            product_id: 3,
            supported_languages: PackableList {
                count: 3,
                list: vec![9, 10, 11],
            },
        };

        match msg.to_protocol_event() {
            S2CEvent::DDDInterrogation {
                supported_languages,
                ..
            } => assert_eq!(supported_languages, vec![9, 10, 11]),
            _ => panic!("Expected DDDInterrogation variant"),
        }
    }

    #[test]
    fn item_set_state_sequences_are_preserved() {
        use asheron_rs::{enums::PhysicsState, types::ObjectId};

        let msg = asheron_rs::messages::s2c::ItemSetState {
            object_id: ObjectId(0x5000_0001),
            new_state: PhysicsState::from_bits_retain(0x2),
            object_instance_sequence: 17,
            object_state_sequence: 23,
        };

        match msg.to_protocol_event() {
            S2CEvent::ItemSetState {
                object_instance_sequence,
                object_state_sequence,
                ..
            } => {
                assert_eq!(object_instance_sequence, 17);
                assert_eq!(object_state_sequence, 23);
            }
            _ => panic!("Expected ItemSetState variant"),
        }
    }

    #[test]
    fn qualities_private_update_int_sequence_is_preserved() {
        use asheron_rs::enums::PropertyInt;

        let msg = asheron_rs::messages::s2c::QualitiesPrivateUpdateInt {
            sequence: 42,
            key: PropertyInt::Value,
            value: -7,
        };

        match msg.to_protocol_event() {
            S2CEvent::QualitiesPrivateUpdateInt { sequence, .. } => assert_eq!(sequence, 42),
            _ => panic!("Expected QualitiesPrivateUpdateInt variant"),
        }
    }

    #[test]
    fn hear_direct_secret_flags_are_preserved() {
        use asheron_rs::{enums::ChatFragmentType, types::ObjectId};

        let event = asheron_rs::gameevents::CommunicationHearDirectSpeech {
            message: "secret".to_string(),
            sender_name: "Spy".to_string(),
            sender_id: ObjectId(0x111),
            target_id: ObjectId(0x222),
            type_: ChatFragmentType::Tell,
            secret_flags: 0x80,
        };

        match hear_direct_speech_to_game_event_msg(event) {
            GameEventMsg::HearDirectSpeech { secret_flags, .. } => {
                assert_eq!(secret_flags, 0x80)
            }
            _ => panic!("Expected HearDirectSpeech variant"),
        }
    }

    #[test]
    fn trade_item_added_side_is_preserved() {
        use asheron_rs::{enums::TradeSide, types::ObjectId};

        let event = asheron_rs::gameevents::TradeAddToTrade {
            object_id: ObjectId(0x999),
            side: TradeSide::Partner,
            slot: 0,
        };

        match trade_add_to_trade_to_game_event_msg(event) {
            GameEventMsg::TradeItemAdded { side, .. } => assert_eq!(side, 2),
            _ => panic!("Expected TradeItemAdded variant"),
        }
    }
}
