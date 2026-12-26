//! Typed game events that WIT has no variant for.
//!
//! Scripts received these as generic parsed messages before the client decoded
//! them itself, and still do. The JSON is what asheron-rs's types serialize to,
//! with these differences:
//!
//! - A fellowship's tables have no `MaxSize`.
//! - Types and codes that asheron-rs doesn't know are numbers.

use asheron_rs::enums::{
    Channel, ConfirmationType, FellowUpdateType, S2CMessage, WeenieError, WeenieErrorWithString,
};
use gromnie_events::{
    FellowInfo, FellowshipInfo, GameEventMsg, OrderedGameEvent, ParsedGameEventContext,
    ParsedProtocolMessage,
};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// The parsed message that scripts receive for a typed game event without a
/// WIT variant, or `None` for other events.
pub(crate) fn game_event_as_parsed(event: &OrderedGameEvent) -> Option<ParsedProtocolMessage> {
    let (message_type, payload) = match &event.event {
        GameEventMsg::FellowshipUpdated { fellowship } => (
            "FellowshipFullUpdate",
            json!({"Fellowship": fellowship_json(fellowship)}),
        ),
        GameEventMsg::FellowshipMemberUpdated {
            member,
            update_type,
        } => (
            "FellowshipUpdateFellow",
            json!({
                "ObjectId": member.id,
                "Fellow": fellow_json(member),
                "UpdateType": enum_json::<FellowUpdateType>(*update_type),
            }),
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
        sequence: event.message_sequence,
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

fn fellow_json(fellow: &FellowInfo) -> Value {
    json!({
        "XPCached": fellow.xp_cached,
        "LumCached": fellow.lum_cached,
        "Level": fellow.level,
        "MaxHealth": fellow.max_health,
        "MaxStamina": fellow.max_stamina,
        "MaxMana": fellow.max_mana,
        "CurrentHealth": fellow.current_health,
        "CurrentStamina": fellow.current_stamina,
        "CurrentMana": fellow.current_mana,
        "ShareLoot": fellow.share_loot,
        "Name": fellow.name,
    })
}

fn fellowship_json(fellowship: &FellowshipInfo) -> Value {
    let members = fellowship
        .members
        .iter()
        .map(|fellow| (fellow.id.to_string(), fellow_json(fellow)));
    let departed = fellowship.recently_departed.iter();
    let locks = fellowship.locks.iter();
    json!({
        "Members": table_json(members),
        "Name": fellowship.name,
        "LeaderId": fellowship.leader_id,
        "ShareXP": fellowship.share_xp,
        "EvenXPSplit": fellowship.even_xp_split,
        "Open": fellowship.open,
        "Locked": fellowship.locked,
        "RecentlyDeparted": table_json(departed.map(|(id, value)| (id.to_string(), json!(value)))),
        "Locks": table_json(locks.map(|(name, lock)| (name.clone(), json!(lock)))),
    })
}

fn table_json(entries: impl Iterator<Item = (String, Value)>) -> Value {
    let table: Map<String, Value> = entries.collect();
    json!({"Count": table.len(), "Table": table})
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::Cursor;

    use asheron_rs::enums::GameEvent;
    use asheron_rs::gameevents;
    use asheron_rs::message::GameEventMessage;
    use asheron_rs::types::{Fellow, Fellowship, FellowshipLockData, ObjectId, PackableHashTable};
    use asheron_rs::writers::ACWritable;
    use gromnie_events::wire::parse_game_event_msg;

    use super::*;

    fn parsed(event: GameEventMsg) -> ParsedProtocolMessage {
        game_event_as_parsed(&OrderedGameEvent {
            object_id: 0x5000_0001,
            sequence: 9,
            message_sequence: 3,
            event,
        })
        .expect("scripts should receive this event")
    }

    #[test]
    fn channel_chat_has_its_sender() {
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
                GameEventMsg::FellowshipMemberUpdated {
                    member: FellowInfo {
                        id,
                        name: "Bob".to_string(),
                        level: 80,
                        max_health: 5,
                        ..Default::default()
                    },
                    update_type: 3,
                },
                "FellowshipUpdateFellow",
                GameEventMessage::FellowshipUpdateFellow(gameevents::FellowshipUpdateFellow {
                    object_id: ObjectId(id),
                    fellow: Fellow {
                        xp_cached: 0,
                        lum_cached: 0,
                        level: 80,
                        max_health: 5,
                        max_stamina: 0,
                        max_mana: 0,
                        current_health: 0,
                        current_stamina: 0,
                        current_mana: 0,
                        share_loot: false,
                        name: "Bob".to_string(),
                    },
                    update_type: FellowUpdateType::UpdateVitals,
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
            assert_eq!(parsed.sequence, 3);
            let context = parsed.game_event.expect("game event metadata");
            assert_eq!((context.object_id, context.sequence), (0x5000_0001, 9));
            assert_eq!(parsed.fields, serde_json::to_value(generated).unwrap());
        }
    }

    #[test]
    fn a_fellowship_has_every_field_that_was_sent() {
        fn table<K: Eq + std::hash::Hash, V>(key: K, value: V) -> PackableHashTable<K, V> {
            PackableHashTable {
                count: 1,
                max_size: 16,
                table: HashMap::from([(key, value)]),
            }
        }
        let sent = Fellowship {
            members: table(
                ObjectId(0x5000_0002),
                Fellow {
                    xp_cached: 1,
                    lum_cached: 2,
                    level: 80,
                    max_health: 103,
                    max_stamina: 104,
                    max_mana: 105,
                    current_health: 6,
                    current_stamina: 7,
                    current_mana: 8,
                    share_loot: true,
                    name: "Bob".to_string(),
                },
            ),
            name: "Roadhouse".to_string(),
            leader_id: ObjectId(0x5000_0002),
            share_xp: true,
            even_xp_split: true,
            open: false,
            locked: true,
            recently_departed: table(ObjectId(0x5000_0003), -9),
            locks: table(
                "Quest".to_string(),
                FellowshipLockData {
                    unknown1: 1,
                    unknown2: 2,
                    unknown3: 3,
                    timestamp: 4,
                    sequence: 5,
                },
            ),
        };
        let mut payload = Vec::new();
        sent.write(&mut Cursor::new(&mut payload)).unwrap();
        let event = parse_game_event_msg(GameEvent::FellowshipFullUpdate, &payload).unwrap();

        let mut expected = serde_json::to_value(sent).unwrap();
        for table in ["Members", "RecentlyDeparted", "Locks"] {
            // Only describes how the server stores the table
            expected[table].as_object_mut().unwrap().remove("MaxSize");
        }
        assert_eq!(
            parsed(event).fields,
            json!({"FellowshipFullUpdate": {"Fellowship": expected}})
        );
    }

    #[test]
    fn quitters_and_unknown_codes_are_delivered_too() {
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
            message_sequence: 3,
            event: GameEventMsg::TradeClosed,
        };
        assert!(game_event_as_parsed(&event).is_none());
    }
}
