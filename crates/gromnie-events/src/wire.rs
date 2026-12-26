//! Shared decoders for retail wire details that the pinned asheron-rs revision
//! gets wrong. Used by gromnie-client and gromnie-server-test-client so both
//! decode the same server packets identically.

use std::io::Cursor;

use asheron_rs::enums::{GameEvent, PositionFlags};
use asheron_rs::gameevents::{
    CommunicationChannelBroadcast, FellowshipDismiss, FellowshipFullUpdate, FellowshipQuit,
    FellowshipUpdateFellow,
};
use asheron_rs::messages::s2c::{MovementPositionAndMovementEvent, MovementPositionEvent};
use asheron_rs::readers::{
    ACDataType, ACReader, read_f32, read_packable_list, read_string, read_u16, read_u32,
};
use asheron_rs::types::{
    Fellow, Fellowship, MovementData, ObjectId, Origin, PackableList, PositionPack, Vector3,
};

use crate::protocol_events::{FellowInfo, FellowshipInfo, GameEventMsg};

const POSITION_ORIENTATION_XOR: u32 = 0x0000_0078;
const FLAG_HAS_VELOCITY: u32 = 0x0000_0001;
const FLAG_HAS_PLACEMENT_ID: u32 = 0x0000_0002;

fn parse_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Decode a retail `PositionPack`. The orientation presence bits are inverted
/// (`PositionFlags` stores `OrientationHasNoW/X/Y/Z`; a clear bit means the
/// float is on the wire), unlike the pinned asheron-rs generated reader.
fn read_position_pack(reader: &mut dyn ACReader) -> Result<PositionPack, String> {
    let flags_raw = read_u32(reader).map_err(parse_error)?;
    let flags = PositionFlags::from_bits_retain(flags_raw);
    let origin = Origin::read(reader).map_err(parse_error)?;

    let orientation_bits = flags_raw ^ POSITION_ORIENTATION_XOR;
    let w_quat = if orientation_bits & 0x08 != 0 {
        Some(read_f32(reader).map_err(parse_error)?)
    } else {
        None
    };
    let x_quat = if orientation_bits & 0x10 != 0 {
        Some(read_f32(reader).map_err(parse_error)?)
    } else {
        None
    };
    let y_quat = if orientation_bits & 0x20 != 0 {
        Some(read_f32(reader).map_err(parse_error)?)
    } else {
        None
    };
    let z_quat = if orientation_bits & 0x40 != 0 {
        Some(read_f32(reader).map_err(parse_error)?)
    } else {
        None
    };
    let velocity = if flags_raw & FLAG_HAS_VELOCITY != 0 {
        Some(Vector3::read(reader).map_err(parse_error)?)
    } else {
        None
    };
    let placement_id = if flags_raw & FLAG_HAS_PLACEMENT_ID != 0 {
        Some(read_u32(reader).map_err(parse_error)?)
    } else {
        None
    };

    Ok(PositionPack {
        flags,
        origin,
        w_quat,
        x_quat,
        y_quat,
        z_quat,
        velocity,
        placement_id,
        object_instance_sequence: read_u16(reader).map_err(parse_error)?,
        object_position_sequence: read_u16(reader).map_err(parse_error)?,
        object_teleport_sequence: read_u16(reader).map_err(parse_error)?,
        object_force_position_sequence: read_u16(reader).map_err(parse_error)?,
    })
}

pub fn parse_movement_position_event(data: &[u8]) -> Result<MovementPositionEvent, String> {
    let payload = data
        .get(4..)
        .ok_or_else(|| "short S2C message".to_string())?;
    let mut cursor = Cursor::new(payload);
    let object_id = ObjectId(read_u32(&mut cursor).map_err(parse_error)?);
    let position = read_position_pack(&mut cursor)?;
    Ok(MovementPositionEvent {
        object_id,
        position,
    })
}

pub fn parse_movement_position_and_movement_event(
    data: &[u8],
) -> Result<MovementPositionAndMovementEvent, String> {
    let payload = data
        .get(4..)
        .ok_or_else(|| "short S2C message".to_string())?;
    let mut cursor = Cursor::new(payload);
    let object_id = ObjectId(read_u32(&mut cursor).map_err(parse_error)?);
    let position = read_position_pack(&mut cursor)?;
    let movement_data = MovementData::read(&mut cursor).map_err(parse_error)?;
    Ok(MovementPositionAndMovementEvent {
        object_id,
        position,
        movement_data,
    })
}

/// Retail `Social_CharacterTitleTable` payload (after the event opcode):
/// `version` (1), `display_title`, then a PackableList of titles. The pinned
/// asheron-rs schema omits the version prefix, which shifts every field.
#[derive(Clone, Debug, PartialEq)]
pub struct SocialCharacterTitleTable {
    pub version: u32,
    pub display_title: u32,
    pub titles: PackableList<u32>,
}

pub fn parse_social_character_title_table(
    payload: &[u8],
) -> Result<SocialCharacterTitleTable, String> {
    let mut cursor = Cursor::new(payload);
    let version = read_u32(&mut cursor).map_err(parse_error)?;
    let display_title = read_u32(&mut cursor).map_err(parse_error)?;
    let titles = read_packable_list::<u32>(&mut cursor).map_err(parse_error)?;
    Ok(SocialCharacterTitleTable {
        version,
        display_title,
        titles,
    })
}

fn read_payload<T: ACDataType>(cursor: &mut Cursor<&[u8]>) -> Result<T, String> {
    T::read(cursor).map_err(parse_error)
}

fn fellow_info(id: ObjectId, fellow: Fellow) -> FellowInfo {
    FellowInfo {
        id: id.0,
        name: fellow.name,
        level: fellow.level,
        xp_cached: fellow.xp_cached,
        lum_cached: fellow.lum_cached,
        max_health: fellow.max_health,
        max_stamina: fellow.max_stamina,
        max_mana: fellow.max_mana,
        current_health: fellow.current_health,
        current_stamina: fellow.current_stamina,
        current_mana: fellow.current_mana,
        share_loot: fellow.share_loot,
    }
}

fn fellowship_info(fellowship: Fellowship) -> FellowshipInfo {
    let members = fellowship.members.table.into_iter();
    let mut members: Vec<FellowInfo> = members.map(|(id, f)| fellow_info(id, f)).collect();
    members.sort_by_key(|member| member.id);
    let departed = fellowship.recently_departed.table.into_iter();
    FellowshipInfo {
        name: fellowship.name,
        leader_id: fellowship.leader_id.0,
        open: fellowship.open,
        locked: fellowship.locked,
        share_xp: fellowship.share_xp,
        even_xp_split: fellowship.even_xp_split,
        members,
        recently_departed: departed.map(|(id, value)| (id.0, value)).collect(),
        locks: fellowship.locks.table.into_iter().collect(),
    }
}

/// Decode the payload (after the event opcode) of a fellowship, confirmation,
/// or status code event.
///
/// Types and codes of confirmations and statuses stay plain integers, so values
/// that asheron-rs doesn't know still decode.
pub fn parse_game_event_msg(event: GameEvent, payload: &[u8]) -> Result<GameEventMsg, String> {
    let mut cursor = Cursor::new(payload);
    let cursor = &mut cursor;
    Ok(match event {
        GameEvent::FellowshipFullUpdate => GameEventMsg::FellowshipUpdated {
            fellowship: fellowship_info(read_payload::<FellowshipFullUpdate>(cursor)?.fellowship),
        },
        GameEvent::FellowshipUpdateFellow => {
            let update = read_payload::<FellowshipUpdateFellow>(cursor)?;
            GameEventMsg::FellowshipMemberUpdated {
                member: fellow_info(update.object_id, update.fellow),
                update_type: update.update_type as u32,
            }
        }
        GameEvent::FellowshipQuit => GameEventMsg::FellowshipMemberQuit {
            member_id: read_payload::<FellowshipQuit>(cursor)?.object_id.0,
        },
        GameEvent::FellowshipDismiss => GameEventMsg::FellowshipMemberDismissed {
            member_id: read_payload::<FellowshipDismiss>(cursor)?.object_id.0,
        },
        GameEvent::FellowshipDisband => GameEventMsg::FellowshipDisbanded,
        GameEvent::CharacterConfirmationRequest => GameEventMsg::ConfirmationRequested {
            confirmation_type: read_u32(cursor).map_err(parse_error)?,
            context_id: read_u32(cursor).map_err(parse_error)?,
            text: read_string(cursor).map_err(parse_error)?,
        },
        GameEvent::CharacterConfirmationDone => GameEventMsg::ConfirmationDone {
            confirmation_type: read_u32(cursor).map_err(parse_error)?,
            context_id: read_u32(cursor).map_err(parse_error)?,
        },
        GameEvent::CommunicationWeenieError => GameEventMsg::WeenieError {
            code: read_u32(cursor).map_err(parse_error)?,
        },
        GameEvent::CommunicationWeenieErrorWithString => GameEventMsg::WeenieErrorWithString {
            code: read_u32(cursor).map_err(parse_error)?,
            text: read_string(cursor).map_err(parse_error)?,
        },
        GameEvent::CommunicationChannelBroadcast => {
            let chat = read_payload::<CommunicationChannelBroadcast>(cursor)?;
            GameEventMsg::ChannelBroadcast {
                channel: chat.channel.bits(),
                sender_name: chat.sender_name,
                message: chat.message,
            }
        }
        other => return Err(format!("no decoder for {other:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::enums::StanceMode;
    use asheron_rs::types::MovementDataType0;
    use std::collections::BTreeMap;

    // Server world-entry PositionPack: IsGrounded, all quaternion components,
    // and nonzero orientation values that would be misread as sequences by the
    // pinned asheron-rs reader.
    fn spawn_position_pack(teleport_sequence: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x04u32.to_le_bytes());
        out.extend_from_slice(&0xEDEE_0025u32.to_le_bytes());
        for value in [108.0f32, 108.0, 0.005, 0.945327, 0.0, 0.0, 0.326123] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0u16, 0, teleport_sequence, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn movement_type0_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        for value in [1u16, 1, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(0); // MovementType::InterpretedMotionState
        out.push(0); // MovementOption::None
        out.extend_from_slice(&0x3Du16.to_le_bytes()); // NonCombat
        out.extend_from_slice(&0u32.to_le_bytes()); // empty InterpretedMotionState
        out.extend_from_slice(&[0, 0]); // DWORD alignment
        out
    }

    #[test]
    fn decodes_server_position_event_quaternions_and_sequences() {
        let mut data = 0xF748u32.to_le_bytes().to_vec();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&spawn_position_pack(0));

        let parsed = parse_movement_position_event(&data).expect("position parses");
        assert_eq!(parsed.object_id.0, 1);
        assert_eq!(parsed.position.origin.landcell.0, 0xEDEE_0025);
        assert_eq!(parsed.position.origin.location.x, 108.0);
        assert_eq!(parsed.position.w_quat, Some(0.945327));
        assert_eq!(parsed.position.x_quat, Some(0.0));
        assert_eq!(parsed.position.y_quat, Some(0.0));
        assert_eq!(parsed.position.z_quat, Some(0.326123));
        assert_eq!(parsed.position.object_instance_sequence, 0);
        assert_eq!(parsed.position.object_position_sequence, 0);
        assert_eq!(parsed.position.object_teleport_sequence, 0);
        assert_eq!(parsed.position.object_force_position_sequence, 0);
    }

    #[test]
    fn decodes_server_position_and_movement_event() {
        let mut data = 0xF619u32.to_le_bytes().to_vec();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&spawn_position_pack(1));
        data.extend_from_slice(&movement_type0_bytes());

        let parsed = parse_movement_position_and_movement_event(&data).expect("event parses");
        assert_eq!(parsed.object_id.0, 1);
        assert_eq!(parsed.position.origin.landcell.0, 0xEDEE_0025);
        assert_eq!(parsed.position.w_quat, Some(0.945327));
        assert_eq!(parsed.position.object_teleport_sequence, 1);
        match parsed.movement_data {
            MovementData::Type0(MovementDataType0 {
                object_movement_sequence,
                object_server_control_sequence,
                autonomous,
                option_flags,
                stance,
                state,
                sticky_object,
            }) => {
                assert_eq!(object_movement_sequence, 1);
                assert_eq!(object_server_control_sequence, 1);
                assert_eq!(autonomous, 0);
                assert_eq!(option_flags as u8, 0);
                assert_eq!(stance, StanceMode::NonCombat);
                assert_eq!(state.flags, 0);
                assert!(state.commands.is_empty());
                assert!(sticky_object.is_none());
            }
            other => panic!("expected Type0 movement, got {other:?}"),
        }
    }

    #[test]
    fn decodes_retail_versioned_character_title_table() {
        // Exact payload from entergameworld.pcap: version 1, display title 14,
        // one title (14).
        let payload = [
            1u32.to_le_bytes(),
            14u32.to_le_bytes(),
            1u32.to_le_bytes(),
            14u32.to_le_bytes(),
        ]
        .concat();
        let table = parse_social_character_title_table(&payload).expect("title table parses");
        assert_eq!(table.version, 1);
        assert_eq!(table.display_title, 14);
        assert_eq!(table.titles.count, 1);
        assert_eq!(table.titles.list, vec![14]);

        // Current server payload: version 1, no display title, no titles.
        let payload = [1u32.to_le_bytes(), 0u32.to_le_bytes(), 0u32.to_le_bytes()].concat();
        let table = parse_social_character_title_table(&payload).expect("empty title table parses");
        assert_eq!(table.version, 1);
        assert_eq!(table.display_title, 0);
        assert_eq!(table.titles.count, 0);
        assert!(table.titles.list.is_empty());
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn string(text: &[u8]) -> Vec<u8> {
        let mut out = (text.len() as u16).to_le_bytes().to_vec();
        out.extend_from_slice(text);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    /// A payload like ACE's, with `share_loot` 0x10 and members out of order.
    fn fellowship_payload() -> Vec<u8> {
        let member = |id: u32, level: u32, name: &[u8]| {
            let stats = words(&[id, 1, 2, level, 103, 104, 105, 6, 7, 8, 0x10]);
            [stats, string(name)].concat()
        };
        [
            words(&[2 | 16 << 16]),
            member(0x5000_0002, 12, b"Zo\xEB"),
            member(0x5000_0001, 80, b"Ari"),
            string(b"Roadhouse"),
            words(&[0x5000_0002, 1, 0, 1, 0]),
            words(&[1 | 16 << 16, 0x5000_0003, 7]),
            words(&[16 << 16]),
        ]
        .concat()
    }

    fn parse(event: GameEvent, payload: &[u8]) -> Result<String, String> {
        parse_game_event_msg(event, payload).map(|event| format!("{event:?}"))
    }

    fn debug(event: GameEventMsg) -> Result<String, String> {
        Ok(format!("{event:?}"))
    }

    #[test]
    fn decodes_a_fellowship_with_nonstandard_booleans() {
        let event = parse_game_event_msg(GameEvent::FellowshipFullUpdate, &fellowship_payload());
        let Ok(GameEventMsg::FellowshipUpdated { fellowship }) = event else {
            panic!("expected a fellowship, got {event:?}");
        };
        let member = |id, name: &str, level| FellowInfo {
            id,
            name: name.to_string(),
            level,
            xp_cached: 1,
            lum_cached: 2,
            max_health: 103,
            max_stamina: 104,
            max_mana: 105,
            current_health: 6,
            current_stamina: 7,
            current_mana: 8,
            share_loot: true,
        };
        assert_eq!(
            fellowship,
            FellowshipInfo {
                name: "Roadhouse".to_string(),
                leader_id: 0x5000_0002,
                open: true,
                locked: false,
                share_xp: true,
                even_xp_split: false,
                members: vec![
                    member(0x5000_0001, "Ari", 80),
                    member(0x5000_0002, "Zoë", 12)
                ],
                recently_departed: BTreeMap::from([(0x5000_0003, 7)]),
                locks: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn rejects_truncated_and_hostile_fellowships() {
        let payload = fellowship_payload();
        for len in 0..payload.len() {
            assert!(
                parse(GameEvent::FellowshipFullUpdate, &payload[..len]).is_err(),
                "{len} bytes"
            );
        }

        // Counts and lengths that are far larger than the payload, wherever
        // there is one.
        let stats = words(&[1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 0]);
        let to_member_name = [words(&[1 | 16 << 16]), stats].concat();
        let to_name = [to_member_name.clone(), string(b"Ari")].concat();
        let to_departed = [to_name.clone(), string(b"Road"), words(&[1; 5])].concat();
        let to_locks = [to_departed.clone(), words(&[32 << 16])].concat();
        let to_lock_name = [to_locks.clone(), words(&[1 | 32 << 16])].concat();
        let end = [to_locks.clone(), words(&[32 << 16])].concat();
        assert!(parse(GameEvent::FellowshipFullUpdate, &end).is_ok());
        let counts = [words(&[0x7FFF]), words(&[0xFFFF])];
        let lengths = [
            words(&[0x7FFF]),
            words(&[0x8000]),
            vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], // A 32-bit length of -1
            vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F], // i32::MAX
        ];
        for (before, hostile) in [
            (vec![], &counts[..]),
            (to_departed, &counts),
            (to_locks, &counts),
            (to_member_name, &lengths),
            (to_name, &lengths),
            (to_lock_name, &lengths),
        ] {
            for value in hostile {
                let payload = [&before[..], value, &[0; 8]].concat();
                assert!(
                    parse(GameEvent::FellowshipFullUpdate, &payload).is_err(),
                    "{value:x?} after {} bytes",
                    before.len()
                );
            }
        }
    }

    #[test]
    fn rejects_hostile_text() {
        for (event, before) in [
            (GameEvent::CharacterConfirmationRequest, &[4, 77][..]),
            (GameEvent::CommunicationWeenieErrorWithString, &[0x51B]),
            (GameEvent::CommunicationChannelBroadcast, &[0x800]),
            (GameEvent::CommunicationChannelBroadcast, &[0x800, 0]),
        ] {
            for text in [
                &b"\xFF\xFF\xFF\xFF\xFF\xFF"[..],
                b"\xFF\xFF\xFF\xFF\xFF\x7F",
                b"\xFE\xFF",
                b"\xFF\x7FHi",
                b"\x03\0Hi",
            ] {
                let payload = [&words(before), text].concat();
                assert!(
                    parse(event.clone(), &payload).is_err(),
                    "{event:?} {text:x?}"
                );
            }
        }
    }

    #[test]
    fn decodes_channel_chat() {
        let payload = [words(&[0x800]), string(b"Bob"), string(b"Hi")].concat();
        let event = GameEvent::CommunicationChannelBroadcast;
        assert_eq!(
            parse(event.clone(), &payload),
            debug(GameEventMsg::ChannelBroadcast {
                channel: 0x800,
                sender_name: "Bob".to_string(),
                message: "Hi".to_string(),
            })
        );
        for len in 0..payload.len() {
            assert!(
                parse(event.clone(), &payload[..len]).is_err(),
                "{len} bytes"
            );
        }
    }

    #[test]
    fn decodes_an_update_about_one_member() {
        let stats = words(&[0x5000_0001, 1, 2, 80, 103, 104, 105, 6, 7, 8, 2]);
        let payload = [stats, string(b"Ari"), words(&[3])].concat();
        let event = GameEvent::FellowshipUpdateFellow;
        let member = FellowInfo {
            id: 0x5000_0001,
            name: "Ari".to_string(),
            level: 80,
            xp_cached: 1,
            lum_cached: 2,
            max_health: 103,
            max_stamina: 104,
            max_mana: 105,
            current_health: 6,
            current_stamina: 7,
            current_mana: 8,
            share_loot: true,
        };
        let update_type = 3;
        assert_eq!(
            parse(event.clone(), &payload),
            debug(GameEventMsg::FellowshipMemberUpdated {
                member,
                update_type
            })
        );
        for len in 0..payload.len() {
            assert!(parse(event.clone(), &payload[..len]).is_err());
        }
    }

    #[test]
    fn decodes_fellowship_departures() {
        let member_id = 0x5000_0001;
        let payload = words(&[member_id]);
        assert_eq!(
            parse(GameEvent::FellowshipQuit, &payload),
            debug(GameEventMsg::FellowshipMemberQuit { member_id })
        );
        assert_eq!(
            parse(GameEvent::FellowshipDismiss, &payload),
            debug(GameEventMsg::FellowshipMemberDismissed { member_id })
        );
        assert_eq!(
            parse(GameEvent::FellowshipDisband, &[]),
            debug(GameEventMsg::FellowshipDisbanded)
        );
        assert!(parse(GameEvent::FellowshipQuit, &payload[..3]).is_err());
        assert!(parse(GameEvent::FellowshipDismiss, &[]).is_err());
    }

    #[test]
    fn decodes_confirmations() {
        let payload = [words(&[4, 77]), string(b"Bob")].concat();
        assert_eq!(
            parse(GameEvent::CharacterConfirmationRequest, &payload),
            debug(GameEventMsg::ConfirmationRequested {
                confirmation_type: 4,
                context_id: 77,
                text: "Bob".to_string(),
            })
        );
        assert_eq!(
            parse(GameEvent::CharacterConfirmationDone, &words(&[4, 77])),
            debug(GameEventMsg::ConfirmationDone {
                confirmation_type: 4,
                context_id: 77,
            })
        );
        for len in 0..payload.len() {
            assert!(parse(GameEvent::CharacterConfirmationRequest, &payload[..len]).is_err());
        }
        assert!(parse(GameEvent::CharacterConfirmationDone, &words(&[4])).is_err());
    }

    #[test]
    fn decodes_known_and_unknown_status_codes() {
        for code in [0x41D, 0xDEAD_BEEF] {
            assert_eq!(
                parse(GameEvent::CommunicationWeenieError, &words(&[code])),
                debug(GameEventMsg::WeenieError { code })
            );
            let payload = [words(&[code]), string(b"Bob")].concat();
            assert_eq!(
                parse(GameEvent::CommunicationWeenieErrorWithString, &payload),
                debug(GameEventMsg::WeenieErrorWithString {
                    code,
                    text: "Bob".to_string(),
                })
            );
        }
        assert!(parse(GameEvent::CommunicationWeenieError, &[0x1D, 4]).is_err());
        assert!(
            parse(
                GameEvent::CommunicationWeenieErrorWithString,
                &words(&[0x41D])
            )
            .is_err()
        );
    }
}
