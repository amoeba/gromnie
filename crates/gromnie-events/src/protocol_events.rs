//! Protocol event types - strongly-typed wrappers for acprotocol events
//!
//! This module defines Rust types that mirror the WIT protocol event types,
//! providing full access to the acprotocol event stream with type safety.

use std::collections::BTreeMap;

use asheron_rs::enums::{
    Channel, ChatFragmentType, ConfirmationType, WeenieError, WeenieErrorWithString,
};
use asheron_rs::types::FellowshipLockData;
use serde::{Deserialize, Serialize};

/// Protocol event - mirrors WIT structure
///
/// This is the unified wrapper for all protocol events from the server,
/// both top-level S2C messages and nested game events.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ProtocolEvent {
    S2C(S2CEvent),
    GameEvent(OrderedGameEvent),
    /// A protocol message that was parsed successfully but does not have a
    /// dedicated typed `S2CEvent` / `GameEventMsg` representation yet.
    ///
    /// This keeps every protocol.xml message observable without inventing a
    /// lossy typed variant. The full parsed payload is preserved as JSON, so
    /// consumers can handle fields that WIT/scripting does not mirror yet.
    Parsed(ParsedProtocolMessage),
    /// A message that arrived on the wire but could not be represented as a
    /// typed `S2CEvent`. This is not a protocol.xml message; it exists so
    /// unhandled traffic is visible and loggable instead of silently dropped.
    Unhandled(UnhandledMessage),
}

/// A successfully parsed protocol message without a dedicated typed event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedProtocolMessage {
    /// The outer wire opcode (`S2CMessage::*` for top-level messages and
    /// `S2CMessage::OrderedGameEvent` for nested game events).
    pub opcode: u32,
    /// Name of the parsed message variant, e.g. `Item_UpdateStackSize`.
    pub message_type: String,
    /// Network sequence of the containing wire message.
    pub sequence: u32,
    /// `OrderedGameEvent` wrapper metadata, present for nested game events.
    pub game_event: Option<ParsedGameEventContext>,
    /// The complete parsed payload, including fields that typed events may
    /// not expose yet.
    pub fields: serde_json::Value,
}

/// Metadata from the `OrderedGameEvent` wrapper around a parsed game event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedGameEventContext {
    pub object_id: u32,
    pub sequence: u32,
}

/// A wire message that the client did not map to a typed protocol event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnhandledMessage {
    pub opcode: u32,
    pub message_type: String,
    pub sequence: u32,
    pub data: Vec<u8>,
    pub reason: String,
}

/// Top-level S2C message events
///
/// These correspond directly to acprotocol server-to-client message types.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum S2CEvent {
    LoginCreatePlayer {
        character_id: u32,
    },
    LoginCharacterSet {
        status: u32,
        account: String,
        characters: Vec<asheron_rs::types::CharacterIdentity>,
        deleted_characters: Vec<asheron_rs::types::CharacterIdentity>,
        num_slots: u32,
        use_turbine_chat: bool,
        has_throneof_destiny: bool,
    },
    ItemCreateObject {
        object_id: u32,
        name: String,
        item_type: String,
        container_id: Option<u32>,
        burden: u32,
        value: u32,
        items_capacity: Option<u32>,
        container_capacity: Option<u32>,
        plural_name: Option<String>,
        stack_size: Option<u16>,
        max_stack_size: Option<u16>,
        cooldown_id: Option<u32>,
        cooldown_duration: Option<u64>,
        /// Full `ObjDesc` preserved for hosts that need the complete struct.
        obj_desc: Option<Box<asheron_rs::types::ObjDesc>>,
        /// Full `PhysicsDesc` preserved for hosts that need the complete struct.
        physics_desc: Option<Box<asheron_rs::types::PhysicsDesc>>,
        /// Full `PublicWeenieDesc` preserved for hosts that need the complete struct.
        weenie_desc: Option<Box<asheron_rs::types::PublicWeenieDesc>>,
    },
    ItemDeleteObject {
        object_id: u32,
    },
    ItemOnViewContents {
        container_id: u32,
        items: Vec<u32>,
    },
    PlayerContainersReceived {
        player_id: u32,
        containers: Vec<u32>,
    },
    CharacterError {
        error_code: u32,
        error_message: String,
    },
    HearSpeech {
        sender_name: String,
        sender_id: u32,
        message: String,
        message_type: u32,
    },
    HearRangedSpeech {
        sender_name: String,
        sender_id: u32,
        range: f32,
        message: String,
        message_type: u32,
    },
    DDDInterrogation {
        language: String,
        region: String,
        product: String,
        supported_languages: Vec<u32>,
    },
    CharGenVerificationResponse,
    /// The server refused to create a character. `reason` is a
    /// `CharGenResponseType`.
    CharacterCreationFailed {
        reason: u32,
    },
    ItemSetState {
        object_id: u32,
        state: String,
        object_instance_sequence: u16,
        object_state_sequence: u16,
    },
    QualitiesPrivateUpdateInt {
        sequence: u8,
        property: String,
        value: i32,
    },
    /// Communication_TextboxString - server chat/system text with a message type.
    ///
    /// This message carries text verbatim (no sender), unlike `HearSpeech`.
    TextboxChatMessage {
        message: String,
        message_type: u32,
    },
    /// Movement_PositionEvent (0xF748) - position/motion update for an object
    MovementPositionEvent {
        object_id: u32,
        landcell: u32,
        x: f32,
        y: f32,
        z: f32,
        quat_w: Option<f32>,
        quat_x: Option<f32>,
        quat_y: Option<f32>,
        quat_z: Option<f32>,
        /// PositionPack flags (bitfield; see asheron_rs::enums::PositionFlags)
        flags: u32,
        /// Velocity vector when PositionFlags::HAS_VELOCITY is set
        velocity: Option<asheron_rs::types::Vector3>,
        /// Placement id when PositionFlags::HAS_PLACEMENT_ID is set
        placement_id: Option<u32>,
        object_instance_sequence: u16,
        object_position_sequence: u16,
        object_teleport_sequence: u16,
        object_force_position_sequence: u16,
    },
    /// Movement_PositionAndMovementEvent (0xF619) - position + movement (e.g. lifestone recall)
    MovementPositionAndMovementEvent {
        object_id: u32,
        landcell: u32,
        x: f32,
        y: f32,
        z: f32,
        quat_w: Option<f32>,
        quat_x: Option<f32>,
        quat_y: Option<f32>,
        quat_z: Option<f32>,
        /// PositionPack flags (bitfield; see asheron_rs::enums::PositionFlags)
        flags: u32,
        /// Velocity vector when PositionFlags::HAS_VELOCITY is set
        velocity: Option<asheron_rs::types::Vector3>,
        /// Placement id when PositionFlags::HAS_PLACEMENT_ID is set
        placement_id: Option<u32>,
        object_instance_sequence: u16,
        object_position_sequence: u16,
        object_teleport_sequence: u16,
        object_force_position_sequence: u16,
        /// Movement data (sequenced animation/movement state)
        movement_data: asheron_rs::types::MovementData,
    },
    /// Movement_SetObjectMovement (0xF74C) - animation/movement state for an object
    MovementSetObjectMovement {
        object_id: u32,
        object_instance_sequence: u16,
        /// Movement data (sequenced animation/movement state)
        movement_data: asheron_rs::types::MovementData,
    },
    /// Effects_PlayerTeleport (0xF751) - server signals a teleport occurred
    EffectsPlayerTeleport {
        object_teleport_sequence: u16,
    },
    /// Communication_TurbineChat (0xF7DE) - General/Trade/LFG/Roleplay/Allegiance channel line.
    /// chat_type: 1=Allegiance 2=General 3=Trade 4=LFG 5=Roleplay 6..10=Society/Olthoi.
    TurbineChat {
        room_id: u32,
        sender_name: String,
        message: String,
        speaker_id: u32,
        chat_type: u32,
        extra_data_size: u32,
        h_result: i32,
    },
    /// Communication_HearEmote - indirect `/e` text from another character.
    HearEmote {
        sender_name: String,
        message: String,
    },
    /// Communication_HearSoulEmote - text from a soul emote.
    HearSoulEmote {
        sender_name: String,
        message: String,
    },
    /// Character_LogOff (0xF653) from the server: the character has left the world
    /// and the session is back at character select.
    CharacterLogOff,
}

/// Nested game events with OrderedGameEvent metadata
///
/// These are events contained within the OrderedGameEvent wrapper (0xF7B0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderedGameEvent {
    pub object_id: u32,
    pub sequence: u32,
    /// Network sequence of the wire message that contained the event.
    pub message_sequence: u32,
    pub event: GameEventMsg,
}

/// Game event messages (nested within OrderedGameEvent)
///
/// These correspond to the individual game event types from acprotocol.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum GameEventMsg {
    HearDirectSpeech {
        message: String,
        sender_name: String,
        sender_id: u32,
        target_id: u32,
        message_type: u32,
        secret_flags: u32,
    },
    TransientString {
        message: String,
    },

    // ===== Trading Events =====
    /// Server confirmed trade registration (both players notified)
    TradeRegistered {
        initiator_id: u32,
        partner_id: u32,
        stamp: f64,
    },
    /// Trade window was opened on this character's side
    TradeOpened {
        object_id: u32,
    },
    /// Trade was closed (window closed)
    TradeClosed,
    /// An item was added to the trade window (by either side)
    TradeItemAdded {
        item_id: u32,
        side: u32,
    },
    /// An item was removed from the trade window
    TradeItemRemoved {
        item_id: u32,
    },
    /// A trade participant accepted the trade
    TradeAccepted {
        /// Who accepted. 0 if the player's own accept is withdrawn, as the retail
        /// client reads it
        object_id: u32,
    },
    /// A trade participant declined the trade
    TradeDeclined {
        /// Who declined
        object_id: u32,
    },
    /// Trade was reset (items removed, acceptance cleared)
    TradeReset,
    /// Trade failed for some reason
    TradeFailure {
        /// The item that couldn't be offered
        item_id: u32,
        reason: u32,
    },

    // ===== Spell / Enchantment Events =====
    /// An enchantment (buff/debuff) was applied or refreshed on this character
    EnchantmentUpdated {
        spell_id: u32,
        duration: f64,
        caster_id: u32,
        power_level: u32,
    },
    /// An enchantment was removed from this character
    EnchantmentRemoved {
        spell_id: u32,
    },

    // ===== Text / notification events =====
    /// Communication_PopUpString - a message the server asks the client to show.
    PopUpString {
        message: String,
    },

    // ===== Fellowship events =====
    /// The complete, current state of the fellowship this character is in.
    FellowshipUpdated {
        fellowship: FellowshipInfo,
    },
    /// A member joined the fellowship or changed. Joining isn't about this
    /// character, which gets `FellowshipUpdated` for that.
    FellowshipMemberUpdated {
        member: FellowInfo,
        /// What changed: 1 is everything, 2 the level and 3 the vitals.
        update_type: u32,
    },
    /// A member left the fellowship. It may be this character.
    FellowshipMemberQuit {
        member_id: u32,
    },
    /// The leader removed a member. It may be this character.
    FellowshipMemberDismissed {
        member_id: u32,
    },
    /// The fellowship that this character was in no longer exists.
    FellowshipDisbanded,

    // ===== Channel chat =====
    /// Communication_ChannelBroadcast - chat on a channel such as
    /// [`CHANNEL_FELLOW`]. The sender gets it too, with no `sender_name`.
    ChannelBroadcast {
        channel: u32,
        sender_name: String,
        message: String,
    },

    // ===== Confirmation events =====
    /// The server asks the player to accept or decline something. For
    /// [`CONFIRMATION_TYPE_FELLOWSHIP`], `text` is the inviter's name.
    ConfirmationRequested {
        confirmation_type: u32,
        context_id: u32,
        text: String,
    },
    /// A confirmation is no longer pending.
    ConfirmationDone {
        confirmation_type: u32,
        context_id: u32,
    },

    // ===== Status codes =====
    /// Communication_WeenieError - a status or error code.
    WeenieError {
        code: u32,
    },
    /// Communication_WeenieErrorWithString - a code and the name it's about.
    WeenieErrorWithString {
        code: u32,
        text: String,
    },
}

/// `ConfirmationType::Fellowship` on the wire.
pub const CONFIRMATION_TYPE_FELLOWSHIP: u32 = ConfirmationType::Fellowship as u32;

/// `Channel::FELLOW` on the wire.
pub const CHANNEL_FELLOW: u32 = Channel::FELLOW.bits();

/// A fellowship as the server last described it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FellowshipInfo {
    pub name: String,
    pub leader_id: u32,
    /// Whether every member can recruit, rather than only the leader.
    pub open: bool,
    pub locked: bool,
    pub share_xp: bool,
    pub even_xp_split: bool,
    /// Sorted by ID.
    pub members: Vec<FellowInfo>,
    /// By the ID of the member who left.
    pub recently_departed: BTreeMap<u32, i32>,
    /// By name.
    pub locks: BTreeMap<String, FellowshipLockData>,
}

/// One member of a [`FellowshipInfo`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FellowInfo {
    pub id: u32,
    pub name: String,
    pub level: u32,
    pub xp_cached: u32,
    pub lum_cached: u32,
    pub max_health: u32,
    pub max_stamina: u32,
    pub max_mana: u32,
    pub current_health: u32,
    pub current_stamina: u32,
    pub current_mana: u32,
    pub share_loot: bool,
}

// ============================================================================
// Chat normalization
// ============================================================================

/// A chat line rendered into a display string plus its message type.
///
/// The server splits chat across several message types: some carry a sender,
/// some carry raw text, and one carries a channel rather than a sender. UIs and
/// log consumers want the same rendered form from all of them, so this
/// normalization lives next to the types themselves.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    /// Fully rendered text, e.g. `Bob says, "hi"` or `You have 3 new items`.
    pub text: String,
    pub message_type: ChatType,
}

/// What kind of chat a line is.
///
/// This isn't a number, so that code has to name the type it means. Only
/// numbers that a server sent should go through [`ChatType::from_wire`].
#[derive(Debug, Clone, PartialEq)]
pub enum ChatType {
    Fragment(ChatFragmentType),
    /// A TurbineChat channel's `chat_type`; see [`turbine_channel_name`].
    TurbineChannel(u32),
    /// A type from the server that isn't a [`ChatFragmentType`].
    Unknown(u32),
}

impl ChatType {
    /// The type that a server sent as `code`.
    pub fn from_wire(code: u32) -> Self {
        ChatFragmentType::try_from(code).map_or(Self::Unknown(code), Self::Fragment)
    }

    /// The type as a number, for logs and for apps that aren't in Rust.
    /// TurbineChat channels start at 0x1000, clear of the server's types.
    pub fn code(&self) -> u32 {
        match self {
            Self::Fragment(fragment_type) => fragment_type.clone() as u32,
            Self::TurbineChannel(channel) => 0x1000 + channel,
            Self::Unknown(code) => *code,
        }
    }
}

impl From<ChatFragmentType> for ChatType {
    fn from(fragment_type: ChatFragmentType) -> Self {
        Self::Fragment(fragment_type)
    }
}

impl std::fmt::Display for ChatType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.code().fmt(f)
    }
}

impl ProtocolEvent {
    /// Render this event as a chat line, if it carries player-visible text.
    ///
    /// Returns `None` for every non-chat event. This covers both top-level S2C
    /// messages and nested game events.
    pub fn as_chat_message(&self) -> Option<ChatMessage> {
        match self {
            ProtocolEvent::S2C(s2c) => s2c.as_chat_message(),
            ProtocolEvent::GameEvent(ordered) => ordered.event.as_chat_message(),
            // Parsed events have no typed chat representation. Chat-bearing
            // messages that need normalization get a typed variant instead.
            ProtocolEvent::Parsed(_) | ProtocolEvent::Unhandled(_) => None,
        }
    }
}

impl S2CEvent {
    /// Render this event as a chat line, if it carries player-visible text.
    pub fn as_chat_message(&self) -> Option<ChatMessage> {
        match self {
            S2CEvent::HearSpeech {
                sender_name,
                message,
                message_type,
                ..
            }
            | S2CEvent::HearRangedSpeech {
                sender_name,
                message,
                message_type,
                ..
            } => Some(ChatMessage {
                text: format!("{} says, \"{}\"", sender_name, message),
                message_type: ChatType::from_wire(*message_type),
            }),
            S2CEvent::TextboxChatMessage {
                message,
                message_type,
            } => Some(ChatMessage {
                text: message.clone(),
                message_type: ChatType::from_wire(*message_type),
            }),
            S2CEvent::TurbineChat {
                sender_name,
                message,
                chat_type,
                ..
            } => Some(ChatMessage {
                text: format!(
                    "[{}] {} says, \"{}\"",
                    turbine_channel_name(*chat_type),
                    sender_name,
                    message
                ),
                message_type: ChatType::TurbineChannel(*chat_type),
            }),
            S2CEvent::HearEmote {
                sender_name,
                message,
            }
            | S2CEvent::HearSoulEmote {
                sender_name,
                message,
            } => Some(ChatMessage {
                text: format!("{} {}", sender_name, message),
                message_type: ChatFragmentType::Emote.into(),
            }),
            _ => None,
        }
    }
}

/// Human name for a TurbineChat `chat_type`.
pub fn turbine_channel_name(chat_type: u32) -> &'static str {
    match chat_type {
        1 => "Allegiance",
        2 => "General",
        3 => "Trade",
        4 => "LFG",
        5 => "Roleplay",
        6 => "Society",
        7 => "Celestial Hand",
        8 => "Eldrytch Web",
        9 => "Radiant Blood",
        10 => "Olthoi",
        _ => "Channel",
    }
}

impl GameEventMsg {
    /// Render this event as a chat line, if it carries player-visible text.
    pub fn as_chat_message(&self) -> Option<ChatMessage> {
        match self {
            GameEventMsg::HearDirectSpeech {
                message,
                sender_name,
                message_type,
                ..
            } => Some(ChatMessage {
                text: format!("{} tells you, \"{}\"", sender_name, message),
                message_type: ChatType::from_wire(*message_type),
            }),
            GameEventMsg::TransientString { message } => Some(ChatMessage {
                text: message.clone(),
                message_type: ChatFragmentType::System.into(),
            }),
            GameEventMsg::PopUpString { message } => Some(ChatMessage {
                text: message.clone(),
                message_type: ChatFragmentType::System.into(),
            }),
            GameEventMsg::ConfirmationRequested {
                confirmation_type: CONFIRMATION_TYPE_FELLOWSHIP,
                text,
                ..
            } => Some(ChatMessage {
                text: format!("{text} invites you to join a fellowship."),
                message_type: ChatFragmentType::System.into(),
            }),
            GameEventMsg::FellowshipDisbanded => Some(ChatMessage {
                text: "Your fellowship has been disbanded.".to_string(),
                message_type: ChatFragmentType::System.into(),
            }),
            GameEventMsg::ChannelBroadcast {
                channel: CHANNEL_FELLOW,
                sender_name,
                message,
            } => Some(ChatMessage {
                text: if sender_name.is_empty() {
                    format!("[Fellowship] You say, \"{message}\"")
                } else {
                    format!("[Fellowship] {sender_name} says, \"{message}\"")
                },
                message_type: ChatFragmentType::Fellowship.into(),
            }),
            GameEventMsg::WeenieError { code } => error_text(*code).map(|text| ChatMessage {
                text: text.to_string(),
                message_type: ChatFragmentType::System.into(),
            }),
            GameEventMsg::WeenieErrorWithString { code, text } => {
                error_with_string_text(*code, text).map(|text| ChatMessage {
                    text,
                    message_type: ChatFragmentType::System.into(),
                })
            }
            _ => None,
        }
    }
}

/// Text for the `WeenieError` codes about fellowships and tells.
fn error_text(code: u32) -> Option<&'static str> {
    Some(match WeenieError::try_from(code).ok()? {
        WeenieError::FellowshipMember => "Already a member of a fellowship.",
        WeenieError::FellowshipRecruitBusy => "That character is busy.",
        WeenieError::YouMustBeLeaderOfFellowship => {
            "You must be the leader of the fellowship to do that."
        }
        WeenieError::YourFellowshipIsFull => "The fellowship is full.",
        WeenieError::FellowshipNameIsNotPermitted => "That fellowship name is not permitted.",
        WeenieError::FellowshipDeclined => "The fellowship invitation was declined.",
        WeenieError::FellowshipTimeout => "The fellowship invitation expired.",
        WeenieError::YouDoNotBelongToAFellowship => "You do not belong to a fellowship.",
        WeenieError::CharacterNotAvailable => "That character is not available.",
        _ => return None,
    })
}

/// Text for the `WeenieErrorWithString` codes about fellowships and tells.
fn error_with_string_text(code: u32, text: &str) -> Option<String> {
    Some(match WeenieErrorWithString::try_from(code).ok()? {
        WeenieErrorWithString::IsNowOpenFellowship => format!("{text} is now an open fellowship."),
        WeenieErrorWithString::IsNowClosedFellowship => {
            format!("{text} is now a closed fellowship.")
        }
        WeenieErrorWithString::IsNowLeaderOfFellowship => {
            format!("{text} is now the leader of the fellowship.")
        }
        WeenieErrorWithString::YouHavePassedFellowshipLeadershipTo => {
            format!("You have passed fellowship leadership to {text}.")
        }
        WeenieErrorWithString::MessageBlocked => format!("Message blocked: {text}"),
        WeenieErrorWithString::AFK => text.to_string(),
        _ => return None,
    })
}

// ============================================================================
// Conversion from game event handler types
// ============================================================================

/// Convert from CommunicationHearDirectSpeech game event handler type
///
/// This type is defined in gromnie-client's game_event_handlers module.
pub trait IntoGameEventMsg {
    fn into_game_event_msg(self) -> GameEventMsg;
}

// Note: The actual From implementations for acprotocol types are in
// gromnie-client/src/client/protocol_conversions.rs to avoid circular
// dependencies, since gromnie-events doesn't depend on acprotocol.

#[cfg(test)]
mod tests {
    use super::*;

    fn text(event: GameEventMsg) -> Option<String> {
        event.as_chat_message().map(|chat| chat.text)
    }

    #[test]
    fn emotes_have_the_emote_type() {
        let (sender_name, message) = ("Bob".to_string(), "waves".to_string());
        for event in [
            S2CEvent::HearEmote {
                sender_name: sender_name.clone(),
                message: message.clone(),
            },
            S2CEvent::HearSoulEmote {
                sender_name,
                message,
            },
        ] {
            let chat = event.as_chat_message().unwrap();
            assert_eq!(chat.text, "Bob waves");
            assert_eq!(chat.message_type, ChatFragmentType::Emote.into());
        }
    }

    #[test]
    fn chat_types_keep_the_servers_number() {
        for (code, expected) in [
            (0x05, ChatType::Fragment(ChatFragmentType::System)),
            (0x01, ChatType::Unknown(0x01)),
        ] {
            let chat_type = ChatType::from_wire(code);
            assert_eq!(chat_type, expected);
            assert_eq!(chat_type.code(), code);
        }
        assert_eq!(ChatType::TurbineChannel(2).code(), 0x1002);
    }

    #[test]
    fn replies_to_tells_are_shown() {
        assert_eq!(
            text(GameEventMsg::WeenieError { code: 0x52B }).as_deref(),
            Some("That character is not available.")
        );
        let with_string = |code, text: &str| GameEventMsg::WeenieErrorWithString {
            code,
            text: text.to_string(),
        };
        assert_eq!(
            text(with_string(0x51F, "Bob has you squelched.")).as_deref(),
            Some("Message blocked: Bob has you squelched.")
        );
        assert_eq!(
            text(with_string(0x55E, "Bob is away: Back soon")).as_deref(),
            Some("Bob is away: Back soon")
        );
    }

    #[test]
    fn fellowship_invitations_and_disbanding_are_shown() {
        let request = |confirmation_type| GameEventMsg::ConfirmationRequested {
            confirmation_type,
            context_id: 1,
            text: "Bob".to_string(),
        };
        assert_eq!(
            text(request(CONFIRMATION_TYPE_FELLOWSHIP)).as_deref(),
            Some("Bob invites you to join a fellowship.")
        );
        assert_eq!(text(request(1)), None);
        assert_eq!(
            text(GameEventMsg::FellowshipDisbanded).as_deref(),
            Some("Your fellowship has been disbanded.")
        );
    }

    #[test]
    fn fellowship_chat_is_shown() {
        let said = |channel, sender: &str| {
            text(GameEventMsg::ChannelBroadcast {
                channel,
                sender_name: sender.to_string(),
                message: "Hi".to_string(),
            })
        };
        assert_eq!(
            said(CHANNEL_FELLOW, "Bob").as_deref(),
            Some("[Fellowship] Bob says, \"Hi\"")
        );
        assert_eq!(
            said(CHANNEL_FELLOW, "").as_deref(),
            Some("[Fellowship] You say, \"Hi\"")
        );
        assert_eq!(said(0x1000, "Bob"), None);
    }

    #[test]
    fn fellowship_status_codes_are_shown() {
        for code in [0x41A, 0x41C, 0x41D, 0x41E, 0x41F, 0x4DB, 0x4DC, 0x50F] {
            assert!(
                text(GameEventMsg::WeenieError { code }).is_some(),
                "0x{code:X}"
            );
        }
        assert_eq!(
            text(GameEventMsg::WeenieError { code: 0x41D }).as_deref(),
            Some("You must be the leader of the fellowship to do that.")
        );
        assert_eq!(text(GameEventMsg::WeenieError { code: 0x1D }), None);

        for (code, expected) in [
            (0x50B, Some("Bob is now an open fellowship.")),
            (0x50C, Some("Bob is now a closed fellowship.")),
            (0x50D, Some("Bob is now the leader of the fellowship.")),
            (0x50E, Some("You have passed fellowship leadership to Bob.")),
            (0x1E, None),
        ] {
            let event = GameEventMsg::WeenieErrorWithString {
                code,
                text: "Bob".to_string(),
            };
            assert_eq!(text(event).as_deref(), expected);
        }
    }
}
