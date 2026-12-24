//! Typed game events that WIT has no variant for.
//!
//! Scripts received these as generic parsed messages before the client decoded
//! them itself, and still do, with the same JSON.

use asheron_rs::enums::{
    Channel, ConfirmationType, S2CMessage, WeenieError, WeenieErrorWithString,
};
use gromnie_events::{
    FellowInfo, FellowshipInfo, GameEventMsg, OrderedGameEvent, ParsedGameEventContext,
    ParsedProtocolMessage,
};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// The parsed message that scripts receive for a typed game event without a
/// WIT variant, or `None` for other events.
///
/// The typed event doesn't have the network sequence of the message, so
/// `sequence` is the game event's. A fellowship only has the fields that
/// [`FellowshipInfo`] keeps.
pub(crate) fn game_event_as_parsed(event: &OrderedGameEvent) -> Option<ParsedProtocolMessage> {
    let (message_type, payload) = match &event.event {
        GameEventMsg::FellowshipUpdated { fellowship } => (
            "FellowshipFullUpdate",
            json!({"Fellowship": fellowship_json(fellowship)}),
        ),
        GameEventMsg::FellowshipMemberQuit { member_id } => {
            ("FellowshipQuit", json!({"ObjectId": member_id}))
        }
        GameEventMsg::FellowshipMemberDismissed { member_id } => {
            ("FellowshipDismiss", json!({"ObjectId": member_id}))
        }
        GameEventMsg::FellowshipDisbanded => ("FellowshipDisband", json!({})),
        GameEventMsg::ChannelBroadcast {
            channel,
            sender_name,
            message,
        } => (
            "CommunicationChannelBroadcast",
            json!({
                "Channel": Channel::from_bits_retain(*channel),
                "SenderName": sender_name,
                "Message": message,
            }),
        ),
        GameEventMsg::ConfirmationRequested {
            confirmation_type,
            context_id,
            text,
        } => (
            "CharacterConfirmationRequest",
            json!({
                "ConfirmationType": enum_json::<ConfirmationType>(*confirmation_type),
                "ContextId": context_id,
                "Text": text,
            }),
        ),
        GameEventMsg::ConfirmationDone {
            confirmation_type,
            context_id,
        } => (
            "CharacterConfirmationDone",
            json!({
                "ConfirmationType": enum_json::<ConfirmationType>(*confirmation_type),
                "ContextId": context_id,
            }),
        ),
        GameEventMsg::WeenieError { code } => (
            "CommunicationWeenieError",
            json!({"Type": enum_json::<WeenieError>(*code)}),
        ),
        GameEventMsg::WeenieErrorWithString { code, text } => (
            "CommunicationWeenieErrorWithString",
            json!({"Type": enum_json::<WeenieErrorWithString>(*code), "Text": text}),
        ),
        _ => return None,
    };
    Some(ParsedProtocolMessage {
        opcode: S2CMessage::OrderedGameEvent as u32,
        message_type: message_type.to_string(),
        sequence: event.sequence,
        game_event: Some(ParsedGameEventContext {
            object_id: event.object_id,
            sequence: event.sequence,
        }),
        fields: json!({ message_type: payload }),
    })
}

/// The JSON name of an enum's value, or the number if asheron-rs lacks it.
fn enum_json<T: TryFrom<u32> + Serialize>(value: u32) -> Value {
    T::try_from(value)
        .ok()
        .and_then(|value| serde_json::to_value(value).ok())
        .unwrap_or_else(|| value.into())
}

fn fellowship_json(fellowship: &FellowshipInfo) -> Value {
    let members: Map<String, Value> = fellowship
        .members
        .iter()
        .map(|FellowInfo { id, name, level }| {
            (id.to_string(), json!({"Level": level, "Name": name}))
        })
        .collect();
    json!({
        "Members": {"Count": members.len(), "Table": members},
        "Name": fellowship.name,
        "LeaderId": fellowship.leader_id,
        "ShareXP": fellowship.share_xp,
        "Open": fellowship.open,
        "Locked": fellowship.locked,
    })
}

#[cfg(test)]
mod tests {
    use asheron_rs::gameevents;
    use asheron_rs::message::GameEventMessage;
    use asheron_rs::types::ObjectId;

    use super::*;

    fn parsed(event: GameEventMsg) -> ParsedProtocolMessage {
        game_event_as_parsed(&OrderedGameEvent {
            object_id: 0x5000_0001,
            sequence: 9,
            event,
        })
        .expect("scripts should receive this event")
    }

    #[test]
    fn channel_chat_has_its_sender() {
        // asheron-rs's own type for this lacks the sender.
        let parsed = parsed(GameEventMsg::ChannelBroadcast {
            channel: 0x800,
            sender_name: "Bob".to_string(),
            message: "Hi".to_string(),
        });
        assert_eq!(parsed.message_type, "CommunicationChannelBroadcast");
        assert_eq!(
            parsed.fields,
            json!({"CommunicationChannelBroadcast": {
                "Channel": serde_json::to_value(Channel::FELLOW).unwrap(),
                "SenderName": "Bob",
                "Message": "Hi",
            }})
        );
    }

    #[test]
    fn json_matches_the_generated_messages() {
        let id = 0x5000_0002;
        for (event, message_type, generated) in [
            (
                GameEventMsg::FellowshipMemberDismissed { member_id: id },
                "FellowshipDismiss",
                GameEventMessage::FellowshipDismiss(gameevents::FellowshipDismiss {
                    object_id: ObjectId(id),
                }),
            ),
            (
                GameEventMsg::FellowshipDisbanded,
                "FellowshipDisband",
                GameEventMessage::FellowshipDisband(gameevents::FellowshipDisband {}),
            ),
            (
                GameEventMsg::ConfirmationRequested {
                    confirmation_type: 4,
                    context_id: 7,
                    text: "Bob".to_string(),
                },
                "CharacterConfirmationRequest",
                GameEventMessage::CharacterConfirmationRequest(
                    gameevents::CharacterConfirmationRequest {
                        confirmation_type: ConfirmationType::Fellowship,
                        context_id: 7,
                        text: "Bob".to_string(),
                    },
                ),
            ),
            (
                GameEventMsg::ConfirmationDone {
                    confirmation_type: 4,
                    context_id: 7,
                },
                "CharacterConfirmationDone",
                GameEventMessage::CharacterConfirmationDone(
                    gameevents::CharacterConfirmationDone {
                        confirmation_type: ConfirmationType::Fellowship,
                        context_id: 7,
                    },
                ),
            ),
            (
                GameEventMsg::WeenieError { code: 0x41D },
                "CommunicationWeenieError",
                GameEventMessage::CommunicationWeenieError(gameevents::CommunicationWeenieError {
                    type_: WeenieError::YouMustBeLeaderOfFellowship,
                }),
            ),
            (
                GameEventMsg::WeenieErrorWithString {
                    code: 0x50E,
                    text: "Bob".to_string(),
                },
                "CommunicationWeenieErrorWithString",
                GameEventMessage::CommunicationWeenieErrorWithString(
                    gameevents::CommunicationWeenieErrorWithString {
                        type_: WeenieErrorWithString::YouHavePassedFellowshipLeadershipTo,
                        text: "Bob".to_string(),
                    },
                ),
            ),
        ] {
            let parsed = parsed(event);
            assert_eq!(parsed.opcode, 0xF7B0);
            assert_eq!(parsed.message_type, message_type);
            let context = parsed.game_event.expect("game event metadata");
            assert_eq!((context.object_id, context.sequence), (0x5000_0001, 9));
            assert_eq!(parsed.fields, serde_json::to_value(generated).unwrap());
        }
    }

    #[test]
    fn events_that_asheron_rs_rejects_are_delivered_too() {
        let fellowship = FellowshipInfo {
            name: "Roadhouse".to_string(),
            leader_id: 1,
            open: true,
            locked: false,
            share_xp: true,
            members: vec![FellowInfo {
                id: 1,
                name: "Bob".to_string(),
                level: 80,
            }],
        };
        assert_eq!(
            parsed(GameEventMsg::FellowshipUpdated { fellowship }).fields,
            json!({"FellowshipFullUpdate": {"Fellowship": {
                "Members": {"Count": 1, "Table": {"1": {"Level": 80, "Name": "Bob"}}},
                "Name": "Roadhouse",
                "LeaderId": 1,
                "ShareXP": true,
                "Open": true,
                "Locked": false,
            }}})
        );
        assert_eq!(
            parsed(GameEventMsg::FellowshipMemberQuit { member_id: 1 }).fields,
            json!({"FellowshipQuit": {"ObjectId": 1}})
        );
        assert_eq!(
            parsed(GameEventMsg::WeenieError { code: 0xDEAD }).fields,
            json!({"CommunicationWeenieError": {"Type": 0xDEAD}})
        );
    }

    #[test]
    fn events_with_a_wit_variant_are_not_duplicated() {
        let event = OrderedGameEvent {
            object_id: 1,
            sequence: 2,
            event: GameEventMsg::TradeClosed,
        };
        assert!(game_event_as_parsed(&event).is_none());
    }
}
