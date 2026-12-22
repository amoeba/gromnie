//! Shared decoders for retail wire details that the pinned asheron-rs revision
//! gets wrong. Used by gromnie-client and gromnie-server-test-client so both
//! decode the same server packets identically.

use std::io::Cursor;

use asheron_rs::enums::PositionFlags;
use asheron_rs::messages::s2c::{MovementPositionAndMovementEvent, MovementPositionEvent};
use asheron_rs::readers::{ACDataType, ACReader, read_f32, read_packable_list, read_u16, read_u32};
use asheron_rs::types::{MovementData, ObjectId, Origin, PackableList, PositionPack, Vector3};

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

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::enums::StanceMode;
    use asheron_rs::types::MovementDataType0;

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
}
