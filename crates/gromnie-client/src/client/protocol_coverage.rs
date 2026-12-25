//! Exhaustive protocol coverage registry.
//!
//! Every protocol opcode exposed by `asheron-rs` must have an explicit entry
//! here. The match functions are intentionally exhaustive: bumping the protocol
//! dependency fails to compile until a new variant is classified.

use std::io::Cursor;

use asheron_rs::enums::{C2SMessage, CharGenResponseType, GameEvent, S2CMessage};
use asheron_rs::message::{GameEventMessage, S2CMessage as S2CMessageData};
use asheron_rs::network::RawMessage;
use asheron_rs::readers::ACDataType;
use gromnie_events::{
    OrderedGameEvent, ParsedGameEventContext, ParsedProtocolMessage, ProtocolEvent, S2CEvent,
};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::client::Client;
use crate::client::ClientEvent;
use crate::client::game_event_handler::dispatch_game_event;
use crate::client::message_handler::{MessageHandler, dispatch_message};
use crate::client::protocol_conversions::{
    communication_pop_up_string_to_game_event_msg, hear_direct_speech_to_game_event_msg,
    magic_remove_enchantment_to_game_event_msg, magic_update_enchantment_to_game_event_msg,
    trade_accept_trade_event_to_game_event_msg, trade_add_to_trade_to_game_event_msg,
    trade_close_trade_to_game_event_msg, trade_decline_trade_event_to_game_event_msg,
    trade_failure_to_game_event_msg, trade_open_trade_to_game_event_msg,
    trade_register_trade_to_game_event_msg, trade_remove_from_trade_to_game_event_msg,
    trade_reset_trade_event_to_game_event_msg, transient_string_to_game_event_msg,
};

use tracing::debug;

pub type S2cHandler = fn(&mut Client, RawMessage);
pub type GameEventHandlerFn = fn(&mut Client, &RawMessage, u32, u32, &mpsc::Sender<ClientEvent>);

/// How an incoming S2C message is handled.
#[derive(Clone, Copy, Debug)]
pub enum S2cCoverage {
    /// Parsed through `MessageHandler` and emitted as a typed event.
    Typed(S2cHandler),
    /// Parsed by a purpose-built handler (state machine or tolerant parser).
    Custom(S2cHandler),
    /// Parsed with the generated `asheron_rs` message enum and emitted as a
    /// full-fidelity `ProtocolEvent::Parsed` payload.
    Parsed(S2cHandler),
    /// Explicitly not implemented yet. The reason is required.
    Ignored(&'static str),
}

impl S2cCoverage {
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            S2cCoverage::Ignored(reason) => Some(reason),
            _ => None,
        }
    }
}

/// How a nested game event is handled.
#[derive(Clone, Copy, Debug)]
pub enum GameEventCoverage {
    Typed(GameEventHandlerFn),
    /// Parsed with the generated `asheron_rs` game-event enum and emitted as a
    /// full-fidelity `ProtocolEvent::Parsed` payload.
    Parsed(GameEventHandlerFn),
    Ignored(&'static str),
}

impl GameEventCoverage {
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            GameEventCoverage::Ignored(reason) => Some(reason),
            _ => None,
        }
    }
}

/// How an outgoing top-level C2S message is sent.
#[derive(Clone, Copy, Debug)]
pub enum C2sCoverage {
    /// Supported by the generic `C2SMessage` sender.
    Typed,
    /// Supported through a documented special case.
    Custom(&'static str),
    /// Explicitly not implemented yet. The reason is required.
    Unsupported(&'static str),
}

impl C2sCoverage {
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            C2sCoverage::Custom(reason) | C2sCoverage::Unsupported(reason) => Some(reason),
            C2sCoverage::Typed => None,
        }
    }
}

fn emit_parse_failure(client: &mut Client, message: &RawMessage, reason: String) {
    debug!(target: "net", "Unhandled message: {}", reason);
    client.emit_unhandled(message, reason);
}

/// Serialize a parsed generated message with full field fidelity.
///
/// Generated messages implement `Serialize`, so consumers can read fields that
/// have not been mapped to a typed event (or to WIT) yet. If serialization
/// fails (for example, a non-finite float), keep a debug representation rather
/// than dropping the message.
fn parsed_fields<T: Serialize + std::fmt::Debug>(value: &T) -> serde_json::Value {
    serde_json::to_value(value)
        .unwrap_or_else(|_| serde_json::Value::String(format!("{:?}", value)))
}

/// Parse any top-level S2C message that has no dedicated typed handler.
fn parse_s2c_message(client: &mut Client, message: RawMessage) {
    if message.data.len() < 4 {
        emit_parse_failure(client, &message, "short S2C message header".to_string());
        return;
    }

    let mut cursor = Cursor::new(&message.data[..]);
    match S2CMessageData::read(&mut cursor) {
        Ok(parsed) => client.emit_parsed(ParsedProtocolMessage {
            opcode: message.opcode,
            message_type: message.message_type.clone(),
            sequence: message.sequence,
            game_event: None,
            fields: parsed_fields(&parsed),
        }),
        Err(e) => emit_parse_failure(client, &message, format!("S2C parse error: {}", e)),
    }
}

/// Parse any nested game event that has no dedicated typed handler.
fn parse_game_event_message(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    _tx: &mpsc::Sender<ClientEvent>,
) {
    if message.data.len() < 16 {
        emit_parse_failure(client, message, "short OrderedGameEvent header".to_string());
        return;
    }

    let event_opcode = u32::from_le_bytes(message.data[12..16].try_into().expect("4 bytes"));
    if event_opcode == GameEvent::SocialCharacterTitleTable as u32 {
        match gromnie_events::wire::parse_social_character_title_table(&message.data[16..]) {
            Ok(title_table) => {
                let fields = serde_json::json!({
                    "SocialCharacterTitleTable": {
                        "Version": title_table.version,
                        "DisplayTitle": title_table.display_title,
                        "Titles": title_table.titles,
                    }
                });
                client.emit_parsed(ParsedProtocolMessage {
                    opcode: message.opcode,
                    message_type: message.message_type.clone(),
                    sequence: message.sequence,
                    game_event: Some(ParsedGameEventContext {
                        object_id,
                        sequence,
                    }),
                    fields,
                });
            }
            Err(e) => emit_parse_failure(
                client,
                message,
                format!("Social_CharacterTitleTable parse error: {e}"),
            ),
        }
        return;
    }

    // The nested event opcode starts at byte 12; `GameEventMessage::read`
    // consumes it along with the payload.
    let mut cursor = Cursor::new(&message.data[12..]);
    match GameEventMessage::read(&mut cursor) {
        Ok(parsed) => client.emit_parsed(ParsedProtocolMessage {
            opcode: message.opcode,
            message_type: message.message_type.clone(),
            sequence: message.sequence,
            game_event: Some(ParsedGameEventContext {
                object_id,
                sequence,
            }),
            fields: parsed_fields(&parsed),
        }),
        Err(e) => emit_parse_failure(client, message, format!("game event parse error: {}", e)),
    }
}

fn dispatch_s2c<T>(client: &mut Client, message: RawMessage)
where
    T: ACDataType,
    Client: crate::client::message_handler::MessageHandler<T>,
{
    let raw = message.clone();
    if let Err(e) = dispatch_message::<T, Client>(client, message) {
        emit_parse_failure(client, &raw, format!("S2C parse error: {}", e));
    }
}

fn character_char_gen_verification_response_handler(client: &mut Client, message: RawMessage) {
    // asheron-rs only reads the message for success. The others are just a
    // reason.
    if let Some(reason) = message.data.get(4..8) {
        let reason = u32::from_le_bytes(reason.try_into().expect("four bytes"));
        if reason != CharGenResponseType::OK as u32 {
            tracing::info!(target: "net", "Character creation refused: {reason}");
            client.emit_protocol(S2CEvent::CharacterCreationFailed { reason });
            return;
        }
    }
    dispatch_s2c::<asheron_rs::messages::s2c::CharacterCharGenVerificationResponse>(
        client, message,
    );
}

fn character_character_error_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::CharacterCharacterError>(client, message);
}

fn communication_hear_ranged_speech_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::CommunicationHearRangedSpeech>(client, message);
}

fn communication_hear_speech_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::CommunicationHearSpeech>(client, message);
}

fn communication_hear_emote_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::CommunicationHearEmote>(client, message);
}

fn communication_hear_soul_emote_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::CommunicationHearSoulEmote>(client, message);
}

fn d_d_d_interrogation_message_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::DDDInterrogationMessage>(client, message);
}

fn effects_player_teleport_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::EffectsPlayerTeleport>(client, message);
}

fn item_create_object_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::ItemCreateObject>(client, message);
}

fn item_delete_object_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::ItemDeleteObject>(client, message);
}

fn item_set_state_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::ItemSetState>(client, message);
}

fn login_create_player_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::LoginCreatePlayer>(client, message);
}

fn login_login_character_set_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::LoginLoginCharacterSet>(client, message);
}

fn movement_position_and_movement_event_handler(client: &mut Client, message: RawMessage) {
    match gromnie_events::wire::parse_movement_position_and_movement_event(&message.data) {
        Ok(parsed) => client.handle(parsed),
        Err(e) => emit_parse_failure(client, &message, format!("S2C parse error: {e}")),
    }
}

fn movement_position_event_handler(client: &mut Client, message: RawMessage) {
    match gromnie_events::wire::parse_movement_position_event(&message.data) {
        Ok(parsed) => client.handle(parsed),
        Err(e) => emit_parse_failure(client, &message, format!("S2C parse error: {e}")),
    }
}

fn movement_set_object_movement_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::MovementSetObjectMovement>(client, message);
}

fn qualities_private_update_int_handler(client: &mut Client, message: RawMessage) {
    dispatch_s2c::<asheron_rs::messages::s2c::QualitiesPrivateUpdateInt>(client, message);
}

fn dispatch_game<T, F>(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
    convert: F,
) where
    T: ACDataType + Clone,
    Client: crate::client::game_event_handler::GameEventHandler<T>,
    F: FnOnce(T) -> gromnie_events::GameEventMsg,
{
    let mut cursor = Cursor::new(&message.data[16..]);
    if let Err(e) = dispatch_game_event::<T, Client, F>(
        client,
        &mut cursor,
        tx,
        object_id,
        sequence,
        message.sequence,
        convert,
    ) {
        emit_parse_failure(client, message, format!("game event parse error: {}", e));
    }
}

fn communication_hear_direct_speech_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::CommunicationHearDirectSpeech, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        hear_direct_speech_to_game_event_msg,
    );
}

fn communication_transient_string_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::CommunicationTransientString, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        transient_string_to_game_event_msg,
    );
}

fn communication_pop_up_string_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::CommunicationPopUpString, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        communication_pop_up_string_to_game_event_msg,
    );
}

fn magic_remove_enchantment_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::MagicRemoveEnchantment, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        magic_remove_enchantment_to_game_event_msg,
    );
}

fn magic_update_enchantment_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::MagicUpdateEnchantment, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        magic_update_enchantment_to_game_event_msg,
    );
}

fn trade_accept_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeAcceptTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_accept_trade_event_to_game_event_msg,
    );
}

fn trade_add_to_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeAddToTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_add_to_trade_to_game_event_msg,
    );
}

fn trade_close_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeCloseTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_close_trade_to_game_event_msg,
    );
}

fn trade_decline_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeDeclineTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_decline_trade_event_to_game_event_msg,
    );
}

fn trade_open_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeOpenTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_open_trade_to_game_event_msg,
    );
}

fn trade_register_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeRegisterTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_register_trade_to_game_event_msg,
    );
}

fn trade_remove_from_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeRemoveFromTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_remove_from_trade_to_game_event_msg,
    );
}

fn trade_reset_trade_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeResetTrade, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_reset_trade_event_to_game_event_msg,
    );
}

fn trade_trade_failure_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    dispatch_game::<asheron_rs::gameevents::TradeTradeFailure, _>(
        client,
        message,
        object_id,
        sequence,
        tx,
        trade_failure_to_game_event_msg,
    );
}

/// Decode a game event with gromnie's own decoder, because asheron-rs rejects
/// payloads that real servers send, and emit it as a typed event.
fn wire_decoded_game_handler(
    client: &mut Client,
    message: &RawMessage,
    object_id: u32,
    sequence: u32,
    tx: &mpsc::Sender<ClientEvent>,
) {
    let mut cursor = Cursor::new(&message.data[12..]);
    let decoded = GameEvent::read(&mut cursor)
        .map_err(|e| e.to_string())
        .and_then(|event| gromnie_events::wire::parse_game_event_msg(event, &message.data[16..]));
    match decoded {
        Ok(event) => {
            debug!(target: "net", "Game event: {:?}", event);
            let _ = tx.try_send(ClientEvent::Protocol(ProtocolEvent::GameEvent(
                OrderedGameEvent {
                    object_id,
                    sequence,
                    message_sequence: message.sequence,
                    event,
                },
            )));
        }
        Err(e) => emit_parse_failure(client, message, format!("game event parse error: {}", e)),
    }
}

fn handle_ordered_game_event(client: &mut Client, message: RawMessage) {
    if message.data.len() < 16 {
        emit_parse_failure(
            client,
            &message,
            "OrderedGameEvent header too short".to_string(),
        );
        return;
    }
    let mut cursor = Cursor::new(&message.data[12..]);
    match u32::read(&mut cursor) {
        Ok(event_opcode) => match asheron_rs::enums::GameEvent::try_from(event_opcode) {
            Ok(event_type) => client.handle_game_event(event_type, message),
            Err(_) => emit_parse_failure(
                client,
                &message,
                format!("unknown game event opcode: 0x{:04X}", event_opcode),
            ),
        },
        Err(e) => emit_parse_failure(
            client,
            &message,
            format!("game event opcode read error: {}", e),
        ),
    }
}

fn handle_character_logoff(client: &mut Client, _message: RawMessage) {
    // The server doesn't send a TradeCloseTrade to a player who logs off.
    client.pending_trade = None;
    client.emit_protocol(gromnie_events::S2CEvent::CharacterLogOff);
}

pub const ALL_S2C_OPCODES: &[S2CMessage] = &[
    S2CMessage::ItemServerSaysRemove,
    S2CMessage::CharacterServerSaysAttemptFailed,
    S2CMessage::ItemUpdateStackSize,
    S2CMessage::CombatHandlePlayerDeathEvent,
    S2CMessage::QualitiesPrivateRemoveIntEvent,
    S2CMessage::QualitiesRemoveIntEvent,
    S2CMessage::QualitiesPrivateRemoveBoolEvent,
    S2CMessage::QualitiesRemoveBoolEvent,
    S2CMessage::QualitiesPrivateRemoveFloatEvent,
    S2CMessage::QualitiesRemoveFloatEvent,
    S2CMessage::QualitiesPrivateRemoveStringEvent,
    S2CMessage::QualitiesRemoveStringEvent,
    S2CMessage::QualitiesPrivateRemoveDataIdEvent,
    S2CMessage::QualitiesRemoveDataIdEvent,
    S2CMessage::QualitiesPrivateRemoveInstanceIdEvent,
    S2CMessage::QualitiesRemoveInstanceIdEvent,
    S2CMessage::QualitiesPrivateRemovePositionEvent,
    S2CMessage::QualitiesRemovePositionEvent,
    S2CMessage::CommunicationHearEmote,
    S2CMessage::CommunicationHearSoulEmote,
    S2CMessage::QualitiesPrivateRemoveInt64Event,
    S2CMessage::QualitiesRemoveInt64Event,
    S2CMessage::CommunicationHearSpeech,
    S2CMessage::CommunicationHearRangedSpeech,
    S2CMessage::QualitiesPrivateUpdateInt,
    S2CMessage::QualitiesUpdateInt,
    S2CMessage::QualitiesPrivateUpdateInt64,
    S2CMessage::QualitiesUpdateInt64,
    S2CMessage::QualitiesPrivateUpdateBool,
    S2CMessage::QualitiesUpdateBool,
    S2CMessage::QualitiesPrivateUpdateFloat,
    S2CMessage::QualitiesUpdateFloat,
    S2CMessage::QualitiesPrivateUpdateString,
    S2CMessage::QualitiesUpdateString,
    S2CMessage::QualitiesPrivateUpdateDataId,
    S2CMessage::QualitiesUpdateDataId,
    S2CMessage::QualitiesPrivateUpdateInstanceId,
    S2CMessage::QualitiesUpdateInstanceId,
    S2CMessage::QualitiesPrivateUpdatePosition,
    S2CMessage::QualitiesUpdatePosition,
    S2CMessage::QualitiesPrivateUpdateSkill,
    S2CMessage::QualitiesUpdateSkill,
    S2CMessage::QualitiesPrivateUpdateSkillLevel,
    S2CMessage::QualitiesUpdateSkillLevel,
    S2CMessage::QualitiesPrivateUpdateSkillAC,
    S2CMessage::QualitiesUpdateSkillAC,
    S2CMessage::QualitiesPrivateUpdateAttribute,
    S2CMessage::QualitiesUpdateAttribute,
    S2CMessage::QualitiesPrivateUpdateAttributeLevel,
    S2CMessage::QualitiesUpdateAttributeLevel,
    S2CMessage::QualitiesPrivateUpdateAttribute2nd,
    S2CMessage::QualitiesUpdateAttribute2nd,
    S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel,
    S2CMessage::QualitiesUpdateAttribute2ndLevel,
    S2CMessage::AdminEnvirons,
    S2CMessage::MovementPositionAndMovementEvent,
    S2CMessage::ItemObjDescEvent,
    S2CMessage::CharacterSetPlayerVisualDesc,
    S2CMessage::CharacterCharGenVerificationResponse,
    S2CMessage::LoginAwaitingSubscriptionExpiration,
    S2CMessage::LoginLogOffCharacter,
    S2CMessage::CharacterCharacterDelete,
    S2CMessage::LoginLoginCharacterSet,
    S2CMessage::CharacterCharacterError,
    S2CMessage::ItemCreateObject,
    S2CMessage::LoginCreatePlayer,
    S2CMessage::ItemDeleteObject,
    S2CMessage::MovementPositionEvent,
    S2CMessage::ItemParentEvent,
    S2CMessage::InventoryPickupEvent,
    S2CMessage::ItemSetState,
    S2CMessage::MovementSetObjectMovement,
    S2CMessage::MovementVectorUpdate,
    S2CMessage::EffectsSoundEvent,
    S2CMessage::EffectsPlayerTeleport,
    S2CMessage::EffectsPlayScriptId,
    S2CMessage::EffectsPlayScriptType,
    S2CMessage::LoginAccountBanned,
    S2CMessage::AdminUnknownF7C2,
    S2CMessage::AdminReceiveAccountData,
    S2CMessage::AdminReceivePlayerData,
    S2CMessage::ItemUpdateObject,
    S2CMessage::LoginAccountBooted,
    S2CMessage::CommunicationTurbineChat,
    S2CMessage::LoginEnterGameServerReady,
    S2CMessage::CommunicationTextboxString,
    S2CMessage::LoginWorldInfo,
    S2CMessage::DDDDataMessage,
    S2CMessage::DDDErrorMessage,
    S2CMessage::DDDInterrogationMessage,
    S2CMessage::DDDBeginDDDMessage,
    S2CMessage::DDDOnEndDDD,
    S2CMessage::OrderedGameEvent,
];

pub fn s2c_coverage(opcode: S2CMessage) -> S2cCoverage {
    match opcode {
        S2CMessage::ItemServerSaysRemove => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CharacterServerSaysAttemptFailed => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::ItemUpdateStackSize => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CombatHandlePlayerDeathEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveIntEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveIntEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveBoolEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveBoolEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveFloatEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveFloatEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveStringEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveStringEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveDataIdEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveDataIdEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemoveInstanceIdEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveInstanceIdEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateRemovePositionEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemovePositionEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CommunicationHearEmote => S2cCoverage::Typed(communication_hear_emote_handler),

        S2CMessage::CommunicationHearSoulEmote => {
            S2cCoverage::Typed(communication_hear_soul_emote_handler)
        }

        S2CMessage::QualitiesPrivateRemoveInt64Event => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesRemoveInt64Event => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CommunicationHearSpeech => {
            S2cCoverage::Typed(communication_hear_speech_handler)
        }

        S2CMessage::CommunicationHearRangedSpeech => {
            S2cCoverage::Typed(communication_hear_ranged_speech_handler)
        }

        S2CMessage::QualitiesPrivateUpdateInt => {
            S2cCoverage::Typed(qualities_private_update_int_handler)
        }

        S2CMessage::QualitiesUpdateInt => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateInt64 => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateInt64 => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateBool => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateBool => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateFloat => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateFloat => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateString => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateString => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateDataId => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateDataId => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateInstanceId => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateInstanceId => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdatePosition => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdatePosition => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateSkill => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateSkill => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateSkillLevel => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateSkillLevel => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateSkillAC => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateSkillAC => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateAttribute => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateAttribute => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateAttributeLevel => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateAttributeLevel => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateAttribute2nd => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesUpdateAttribute2nd => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel => {
            S2cCoverage::Parsed(parse_s2c_message)
        }

        S2CMessage::QualitiesUpdateAttribute2ndLevel => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::AdminEnvirons => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::MovementPositionAndMovementEvent => {
            S2cCoverage::Typed(movement_position_and_movement_event_handler)
        }

        S2CMessage::ItemObjDescEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CharacterSetPlayerVisualDesc => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::CharacterCharGenVerificationResponse => {
            S2cCoverage::Typed(character_char_gen_verification_response_handler)
        }

        S2CMessage::LoginAwaitingSubscriptionExpiration => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::LoginLogOffCharacter => S2cCoverage::Custom(handle_character_logoff),

        S2CMessage::CharacterCharacterDelete => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::LoginLoginCharacterSet => S2cCoverage::Typed(login_login_character_set_handler),

        S2CMessage::CharacterCharacterError => {
            S2cCoverage::Typed(character_character_error_handler)
        }

        S2CMessage::ItemCreateObject => S2cCoverage::Typed(item_create_object_handler),

        S2CMessage::LoginCreatePlayer => S2cCoverage::Typed(login_create_player_handler),

        S2CMessage::ItemDeleteObject => S2cCoverage::Typed(item_delete_object_handler),

        S2CMessage::MovementPositionEvent => S2cCoverage::Typed(movement_position_event_handler),

        S2CMessage::ItemParentEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::InventoryPickupEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::ItemSetState => S2cCoverage::Typed(item_set_state_handler),

        S2CMessage::MovementSetObjectMovement => {
            S2cCoverage::Typed(movement_set_object_movement_handler)
        }

        S2CMessage::MovementVectorUpdate => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::EffectsSoundEvent => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::EffectsPlayerTeleport => S2cCoverage::Typed(effects_player_teleport_handler),

        S2CMessage::EffectsPlayScriptId => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::EffectsPlayScriptType => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::LoginAccountBanned => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::AdminUnknownF7C2 => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::AdminReceiveAccountData => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::AdminReceivePlayerData => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::ItemUpdateObject => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::LoginAccountBooted => S2cCoverage::Custom(Client::handle_login_account_booted),

        S2CMessage::CommunicationTurbineChat => S2cCoverage::Custom(Client::handle_turbine_chat),

        S2CMessage::LoginEnterGameServerReady => {
            S2cCoverage::Custom(Client::handle_enter_game_server_ready)
        }

        S2CMessage::CommunicationTextboxString => S2cCoverage::Custom(Client::handle_chat_message),

        S2CMessage::LoginWorldInfo => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::DDDDataMessage => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::DDDErrorMessage => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::DDDInterrogationMessage => {
            S2cCoverage::Typed(d_d_d_interrogation_message_handler)
        }

        S2CMessage::DDDBeginDDDMessage => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::DDDOnEndDDD => S2cCoverage::Parsed(parse_s2c_message),

        S2CMessage::OrderedGameEvent => S2cCoverage::Custom(handle_ordered_game_event),
    }
}

pub const ALL_GAME_EVENT_OPCODES: &[GameEvent] = &[
    GameEvent::AllegianceAllegianceUpdateAborted,
    GameEvent::CommunicationPopUpString,
    GameEvent::LoginPlayerDescription,
    GameEvent::AllegianceAllegianceUpdate,
    GameEvent::SocialFriendsUpdate,
    GameEvent::ItemServerSaysContainId,
    GameEvent::ItemWearItem,
    GameEvent::SocialCharacterTitleTable,
    GameEvent::SocialAddOrSetCharacterTitle,
    GameEvent::ItemStopViewingObjectContents,
    GameEvent::VendorVendorInfo,
    GameEvent::CharacterStartBarber,
    GameEvent::FellowshipQuit,
    GameEvent::FellowshipDismiss,
    GameEvent::WritingBookOpen,
    GameEvent::WritingBookAddPageResponse,
    GameEvent::WritingBookDeletePageResponse,
    GameEvent::WritingBookPageDataResponse,
    GameEvent::ItemGetInscriptionResponse,
    GameEvent::ItemSetAppraiseInfo,
    GameEvent::CommunicationChannelBroadcast,
    GameEvent::CommunicationChannelList,
    GameEvent::CommunicationChannelIndex,
    GameEvent::ItemOnViewContents,
    GameEvent::ItemServerSaysMoveItem,
    GameEvent::CombatHandleAttackDoneEvent,
    GameEvent::MagicRemoveSpell,
    GameEvent::CombatHandleVictimNotificationEventSelf,
    GameEvent::CombatHandleVictimNotificationEventOther,
    GameEvent::CombatHandleAttackerNotificationEvent,
    GameEvent::CombatHandleDefenderNotificationEvent,
    GameEvent::CombatHandleEvasionAttackerNotificationEvent,
    GameEvent::CombatHandleEvasionDefenderNotificationEvent,
    GameEvent::CombatHandleCommenceAttackEvent,
    GameEvent::CombatQueryHealthResponse,
    GameEvent::CharacterQueryAgeResponse,
    GameEvent::ItemUseDone,
    GameEvent::AllegianceAllegianceUpdateDone,
    GameEvent::FellowshipFellowUpdateDone,
    GameEvent::FellowshipFellowStatsDone,
    GameEvent::ItemAppraiseDone,
    GameEvent::CharacterReturnPing,
    GameEvent::CommunicationSetSquelchDB,
    GameEvent::TradeRegisterTrade,
    GameEvent::TradeOpenTrade,
    GameEvent::TradeCloseTrade,
    GameEvent::TradeAddToTrade,
    GameEvent::TradeRemoveFromTrade,
    GameEvent::TradeAcceptTrade,
    GameEvent::TradeDeclineTrade,
    GameEvent::TradeResetTrade,
    GameEvent::TradeTradeFailure,
    GameEvent::TradeClearTradeAcceptance,
    GameEvent::HouseHouseProfile,
    GameEvent::HouseHouseData,
    GameEvent::HouseHouseStatus,
    GameEvent::HouseUpdateRentTime,
    GameEvent::HouseUpdateRentPayment,
    GameEvent::HouseUpdateRestrictions,
    GameEvent::HouseUpdateHAR,
    GameEvent::HouseHouseTransaction,
    GameEvent::ItemQueryItemManaResponse,
    GameEvent::HouseAvailableHouses,
    GameEvent::CharacterConfirmationRequest,
    GameEvent::CharacterConfirmationDone,
    GameEvent::AllegianceAllegianceLoginNotificationEvent,
    GameEvent::AllegianceAllegianceInfoResponseEvent,
    GameEvent::GameJoinGameResponse,
    GameEvent::GameStartGame,
    GameEvent::GameMoveResponse,
    GameEvent::GameOpponentTurn,
    GameEvent::GameOpponentStalemateState,
    GameEvent::CommunicationWeenieError,
    GameEvent::CommunicationWeenieErrorWithString,
    GameEvent::GameGameOver,
    GameEvent::CommunicationChatRoomTracker,
    GameEvent::AdminQueryPluginList,
    GameEvent::AdminQueryPlugin,
    GameEvent::AdminQueryPluginResponse2,
    GameEvent::InventorySalvageOperationsResultData,
    GameEvent::CommunicationHearDirectSpeech,
    GameEvent::FellowshipFullUpdate,
    GameEvent::FellowshipDisband,
    GameEvent::FellowshipUpdateFellow,
    GameEvent::MagicUpdateSpell,
    GameEvent::MagicUpdateEnchantment,
    GameEvent::MagicRemoveEnchantment,
    GameEvent::MagicUpdateMultipleEnchantments,
    GameEvent::MagicRemoveMultipleEnchantments,
    GameEvent::MagicPurgeEnchantments,
    GameEvent::MagicDispelEnchantment,
    GameEvent::MagicDispelMultipleEnchantments,
    GameEvent::MiscPortalStormBrewing,
    GameEvent::MiscPortalStormImminent,
    GameEvent::MiscPortalStorm,
    GameEvent::MiscPortalStormSubsided,
    GameEvent::CommunicationTransientString,
    GameEvent::MagicPurgeBadEnchantments,
    GameEvent::SocialSendClientContractTrackerTable,
    GameEvent::SocialSendClientContractTracker,
];

pub fn game_event_coverage(opcode: GameEvent) -> GameEventCoverage {
    match opcode {
        GameEvent::AllegianceAllegianceUpdateAborted => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CommunicationPopUpString => {
            GameEventCoverage::Typed(communication_pop_up_string_game_handler)
        }

        GameEvent::LoginPlayerDescription => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::AllegianceAllegianceUpdate => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::SocialFriendsUpdate => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemServerSaysContainId => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemWearItem => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::SocialCharacterTitleTable => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::SocialAddOrSetCharacterTitle => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::ItemStopViewingObjectContents => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::VendorVendorInfo => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CharacterStartBarber => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::FellowshipQuit => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::FellowshipDismiss => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::WritingBookOpen => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::WritingBookAddPageResponse => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::WritingBookDeletePageResponse => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::WritingBookPageDataResponse => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::ItemGetInscriptionResponse => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::ItemSetAppraiseInfo => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CommunicationChannelBroadcast => {
            GameEventCoverage::Typed(wire_decoded_game_handler)
        }

        GameEvent::CommunicationChannelList => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CommunicationChannelIndex => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemOnViewContents => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemServerSaysMoveItem => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CombatHandleAttackDoneEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::MagicRemoveSpell => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CombatHandleVictimNotificationEventSelf => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleVictimNotificationEventOther => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleAttackerNotificationEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleDefenderNotificationEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleEvasionAttackerNotificationEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleEvasionDefenderNotificationEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatHandleCommenceAttackEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CombatQueryHealthResponse => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CharacterQueryAgeResponse => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemUseDone => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::AllegianceAllegianceUpdateDone => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::FellowshipFellowUpdateDone => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::FellowshipFellowStatsDone => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemAppraiseDone => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CharacterReturnPing => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CommunicationSetSquelchDB => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::TradeRegisterTrade => {
            GameEventCoverage::Typed(trade_register_trade_game_handler)
        }

        GameEvent::TradeOpenTrade => GameEventCoverage::Typed(trade_open_trade_game_handler),

        GameEvent::TradeCloseTrade => GameEventCoverage::Typed(trade_close_trade_game_handler),

        GameEvent::TradeAddToTrade => GameEventCoverage::Typed(trade_add_to_trade_game_handler),

        GameEvent::TradeRemoveFromTrade => {
            GameEventCoverage::Typed(trade_remove_from_trade_game_handler)
        }

        GameEvent::TradeAcceptTrade => GameEventCoverage::Typed(trade_accept_trade_game_handler),

        GameEvent::TradeDeclineTrade => GameEventCoverage::Typed(trade_decline_trade_game_handler),

        GameEvent::TradeResetTrade => GameEventCoverage::Typed(trade_reset_trade_game_handler),

        GameEvent::TradeTradeFailure => GameEventCoverage::Typed(trade_trade_failure_game_handler),

        GameEvent::TradeClearTradeAcceptance => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseHouseProfile => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseHouseData => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseHouseStatus => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseUpdateRentTime => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseUpdateRentPayment => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseUpdateRestrictions => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseUpdateHAR => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseHouseTransaction => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::ItemQueryItemManaResponse => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::HouseAvailableHouses => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CharacterConfirmationRequest => {
            GameEventCoverage::Typed(wire_decoded_game_handler)
        }

        GameEvent::CharacterConfirmationDone => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::AllegianceAllegianceLoginNotificationEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::AllegianceAllegianceInfoResponseEvent => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::GameJoinGameResponse => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::GameStartGame => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::GameMoveResponse => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::GameOpponentTurn => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::GameOpponentStalemateState => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CommunicationWeenieError => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::CommunicationWeenieErrorWithString => {
            GameEventCoverage::Typed(wire_decoded_game_handler)
        }

        GameEvent::GameGameOver => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CommunicationChatRoomTracker => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::AdminQueryPluginList => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::AdminQueryPlugin => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::AdminQueryPluginResponse2 => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::InventorySalvageOperationsResultData => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::CommunicationHearDirectSpeech => {
            GameEventCoverage::Typed(communication_hear_direct_speech_game_handler)
        }

        GameEvent::FellowshipFullUpdate => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::FellowshipDisband => GameEventCoverage::Typed(wire_decoded_game_handler),

        GameEvent::FellowshipUpdateFellow => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MagicUpdateSpell => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MagicUpdateEnchantment => {
            GameEventCoverage::Typed(magic_update_enchantment_game_handler)
        }

        GameEvent::MagicRemoveEnchantment => {
            GameEventCoverage::Typed(magic_remove_enchantment_game_handler)
        }

        GameEvent::MagicUpdateMultipleEnchantments => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::MagicRemoveMultipleEnchantments => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::MagicPurgeEnchantments => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MagicDispelEnchantment => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MagicDispelMultipleEnchantments => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::MiscPortalStormBrewing => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MiscPortalStormImminent => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MiscPortalStorm => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::MiscPortalStormSubsided => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::CommunicationTransientString => {
            GameEventCoverage::Typed(communication_transient_string_game_handler)
        }

        GameEvent::MagicPurgeBadEnchantments => GameEventCoverage::Parsed(parse_game_event_message),

        GameEvent::SocialSendClientContractTrackerTable => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }

        GameEvent::SocialSendClientContractTracker => {
            GameEventCoverage::Parsed(parse_game_event_message)
        }
    }
}

pub const ALL_C2S_OPCODES: &[C2SMessage] = &[
    C2SMessage::LoginLogOffCharacter,
    C2SMessage::CharacterCharacterDelete,
    C2SMessage::CharacterSendCharGenResult,
    C2SMessage::LoginSendEnterWorld,
    C2SMessage::ObjectSendForceObjdesc,
    C2SMessage::LoginSendEnterWorldRequest,
    C2SMessage::AdminSendAdminGetServerVersion,
    C2SMessage::SocialSendFriendsCommand,
    C2SMessage::AdminSendAdminRestoreCharacter,
    C2SMessage::CommunicationTurbineChat,
    C2SMessage::DDDRequestDataMessage,
    C2SMessage::DDDInterrogationResponseMessage,
    C2SMessage::DDDOnEndDDD,
    C2SMessage::DDDEndDDDMessage,
    C2SMessage::OrderedGameAction,
];

pub fn c2s_coverage(opcode: C2SMessage) -> C2sCoverage {
    match opcode {
        C2SMessage::LoginLogOffCharacter => C2sCoverage::Typed,

        C2SMessage::CharacterCharacterDelete => C2sCoverage::Typed,

        C2SMessage::CharacterSendCharGenResult => {
            C2sCoverage::Custom("ACE character creation uses a hand-built payload")
        }

        C2SMessage::LoginSendEnterWorld => C2sCoverage::Typed,

        C2SMessage::ObjectSendForceObjdesc => C2sCoverage::Typed,

        C2SMessage::LoginSendEnterWorldRequest => C2sCoverage::Typed,

        C2SMessage::AdminSendAdminGetServerVersion => C2sCoverage::Typed,

        C2SMessage::SocialSendFriendsCommand => C2sCoverage::Typed,

        C2SMessage::AdminSendAdminRestoreCharacter => C2sCoverage::Typed,

        C2SMessage::CommunicationTurbineChat => C2sCoverage::Typed,

        C2SMessage::DDDRequestDataMessage => C2sCoverage::Typed,

        C2SMessage::DDDInterrogationResponseMessage => {
            C2sCoverage::Custom("raw up-to-date DDD response bytes")
        }

        C2SMessage::DDDOnEndDDD => C2sCoverage::Typed,

        C2SMessage::DDDEndDDDMessage => C2sCoverage::Typed,

        C2SMessage::OrderedGameAction => C2sCoverage::Typed,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use asheron_rs::message::C2SMessage as C2sMessageData;
    use asheron_rs::messages::c2s::{
        LoginLogOffCharacter, LoginSendEnterWorld, LoginSendEnterWorldRequest,
    };
    use asheron_rs::types::ObjectId;
    use asheron_rs::writers::ACWritable;

    use super::*;

    #[test]
    fn registry_covers_every_opcode_exactly_once() {
        let assert_complete = |name: &str, opcodes: &[u32]| {
            let unique: HashSet<u32> = opcodes.iter().copied().collect();
            assert_eq!(
                unique.len(),
                opcodes.len(),
                "{name} registry contains a duplicate opcode"
            );
        };

        let s2c: Vec<u32> = ALL_S2C_OPCODES
            .iter()
            .map(|opcode| opcode.clone() as u32)
            .collect();
        let game: Vec<u32> = ALL_GAME_EVENT_OPCODES
            .iter()
            .map(|opcode| opcode.clone() as u32)
            .collect();
        let c2s: Vec<u32> = ALL_C2S_OPCODES
            .iter()
            .map(|opcode| opcode.clone() as u32)
            .collect();

        assert_complete("S2C", &s2c);
        assert_complete("game event", &game);
        assert_complete("C2S", &c2s);

        assert_eq!(s2c.len(), 93, "expected all protocol.xml S2C opcodes");
        assert_eq!(game.len(), 100, "expected all protocol.xml game events");
        assert_eq!(c2s.len(), 15, "expected all protocol.xml C2S opcodes");
    }

    #[test]
    fn classification_counts_are_the_current_ratchet() {
        let s2c_typed = ALL_S2C_OPCODES
            .iter()
            .filter(|opcode| matches!(s2c_coverage((*opcode).clone()), S2cCoverage::Typed(_)))
            .count();
        let s2c_custom = ALL_S2C_OPCODES
            .iter()
            .filter(|opcode| matches!(s2c_coverage((*opcode).clone()), S2cCoverage::Custom(_)))
            .count();
        let s2c_parsed = ALL_S2C_OPCODES
            .iter()
            .filter(|opcode| matches!(s2c_coverage((*opcode).clone()), S2cCoverage::Parsed(_)))
            .count();
        let s2c_ignored = ALL_S2C_OPCODES
            .iter()
            .filter(|opcode| matches!(s2c_coverage((*opcode).clone()), S2cCoverage::Ignored(_)))
            .count();
        assert_eq!(
            (s2c_typed, s2c_custom, s2c_parsed, s2c_ignored),
            (17, 6, 70, 0)
        );

        let game_typed = ALL_GAME_EVENT_OPCODES
            .iter()
            .filter(|opcode| {
                matches!(
                    game_event_coverage((*opcode).clone()),
                    GameEventCoverage::Typed(_)
                )
            })
            .count();
        let game_parsed = ALL_GAME_EVENT_OPCODES
            .iter()
            .filter(|opcode| {
                matches!(
                    game_event_coverage((*opcode).clone()),
                    GameEventCoverage::Parsed(_)
                )
            })
            .count();
        let game_ignored = ALL_GAME_EVENT_OPCODES
            .iter()
            .filter(|opcode| {
                matches!(
                    game_event_coverage((*opcode).clone()),
                    GameEventCoverage::Ignored(_)
                )
            })
            .count();
        assert_eq!((game_typed, game_parsed, game_ignored), (23, 77, 0));

        let c2s_typed = ALL_C2S_OPCODES
            .iter()
            .filter(|opcode| matches!(c2s_coverage((*opcode).clone()), C2sCoverage::Typed))
            .count();
        let c2s_custom = ALL_C2S_OPCODES
            .iter()
            .filter(|opcode| matches!(c2s_coverage((*opcode).clone()), C2sCoverage::Custom(_)))
            .count();
        let c2s_unsupported = ALL_C2S_OPCODES
            .iter()
            .filter(|opcode| matches!(c2s_coverage((*opcode).clone()), C2sCoverage::Unsupported(_)))
            .count();
        assert_eq!((c2s_typed, c2s_custom, c2s_unsupported), (13, 2, 0));
    }

    #[test]
    fn no_opcode_is_left_ignored_or_unsupported() {
        for opcode in ALL_S2C_OPCODES {
            assert!(
                !matches!(s2c_coverage(opcode.clone()), S2cCoverage::Ignored(_)),
                "S2C {:?} is still ignored",
                opcode
            );
        }
        for opcode in ALL_GAME_EVENT_OPCODES {
            assert!(
                !matches!(
                    game_event_coverage(opcode.clone()),
                    GameEventCoverage::Ignored(_)
                ),
                "game event {:?} is still ignored",
                opcode
            );
        }
        for opcode in ALL_C2S_OPCODES {
            assert!(
                !matches!(c2s_coverage(opcode.clone()), C2sCoverage::Unsupported(_)),
                "C2S {:?} is still unsupported",
                opcode
            );
        }
    }

    #[test]
    fn every_explicit_gap_has_a_reason() {
        for opcode in ALL_S2C_OPCODES {
            if let S2cCoverage::Ignored(reason) = s2c_coverage(opcode.clone()) {
                assert!(
                    !reason.trim().is_empty(),
                    "S2C {:?} has an empty ignored reason",
                    opcode
                );
            }
        }
        for opcode in ALL_GAME_EVENT_OPCODES {
            if let GameEventCoverage::Ignored(reason) = game_event_coverage(opcode.clone()) {
                assert!(
                    !reason.trim().is_empty(),
                    "game event {:?} has an empty ignored reason",
                    opcode
                );
            }
        }
        for opcode in ALL_C2S_OPCODES {
            if let Some(reason) = c2s_coverage(opcode.clone()).reason() {
                assert!(
                    !reason.trim().is_empty(),
                    "C2S {:?} has an empty reason",
                    opcode
                );
            }
        }
    }

    #[test]
    fn generic_c2s_sender_writes_the_declared_opcode() {
        fn assert_opcode(message: C2sMessageData, expected: C2SMessage) {
            let mut bytes = Vec::new();
            message.write(&mut Cursor::new(&mut bytes)).unwrap();
            assert!(bytes.len() >= 4, "C2S message must start with an opcode");
            let written = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            assert_eq!(written, expected as u32);
        }

        assert_opcode(
            C2sMessageData::LoginLogOffCharacter(LoginLogOffCharacter {}),
            C2SMessage::LoginLogOffCharacter,
        );
        assert_opcode(
            C2sMessageData::LoginSendEnterWorldRequest(LoginSendEnterWorldRequest {}),
            C2SMessage::LoginSendEnterWorldRequest,
        );
        assert_opcode(
            C2sMessageData::LoginSendEnterWorld(LoginSendEnterWorld {
                character_id: ObjectId(0x5000_0001),
                account: "acct".to_string(),
            }),
            C2SMessage::LoginSendEnterWorld,
        );

        // Every C2S opcode now goes through the generic serializer except the
        // two documented custom byte formats.
        assert!(matches!(
            c2s_coverage(C2SMessage::CharacterCharacterDelete),
            C2sCoverage::Typed
        ));
        assert!(matches!(
            c2s_coverage(C2SMessage::DDDInterrogationResponseMessage),
            C2sCoverage::Custom(_)
        ));
    }
}
