//! Verify that the packets we build pass the check the retail client runs.
//!
//! `ac_checksum` is written out here rather than taken from asheron-rs, so that
//! the packets are checked independently. asheron-rs tests its own checksum and
//! ISAAC keys against a retail capture.

use asheron_rs::enums::{GameMessageGroup, PacketHeaderFlags};
use gromnie_server_core::protocol::{
    OutgoingMessage, S2CFragment, S2CPacketMeta, build_s2c_fragment_packet_from_fragments,
    pack_s2c_messages,
};

fn ac_checksum(buffer: &[u8], size: usize) -> u32 {
    let mut magic = (size as u32) << 16;
    let full_words = size / 4;
    for index in 0..full_words {
        let start = index * 4;
        magic = magic.wrapping_add(u32::from_le_bytes(
            buffer[start..start + 4].try_into().unwrap(),
        ));
    }
    let mut shift = 3;
    for byte in &buffer[full_words * 4..size] {
        magic = magic.wrapping_add((*byte as u32) << (shift * 8));
        shift -= 1;
    }
    magic
}

fn header_checksum(packet: &[u8]) -> u32 {
    let mut header = packet[0..20].to_vec();
    header[8..12].copy_from_slice(&0xbadd70dd_u32.to_le_bytes());
    ac_checksum(&header, 20)
}

fn payload_checksum(packet: &[u8]) -> u32 {
    let payload = &packet[20..];
    let mut offset = 0;
    let mut sum = 0u32;
    while offset < payload.len() {
        let size = u16::from_le_bytes([payload[offset + 10], payload[offset + 11]]) as usize;
        let frag = &payload[offset..offset + size];
        sum = sum.wrapping_add(ac_checksum(&frag[0..16], 16));
        sum = sum.wrapping_add(ac_checksum(&frag[16..], size - 16));
        offset += size;
    }
    assert_eq!(offset, payload.len());
    sum
}

#[test]
fn our_encrypted_packet_verifies_like_retail_expects() {
    // Build a packet the way the server does: single-fragment, encrypted.
    let key = 0xBEEF_CAFE;
    let packet = build_s2c_fragment_packet_from_fragments(
        S2CPacketMeta {
            sequence: 2, // first encrypted packet
            table: 1,    // iteration / table
            server_id: 0xB,
            time: 0, // header time
            encrypted_key: Some(key),
        },
        &pack_s2c_messages(
            &[OutgoingMessage {
                opcode: 0xF7E5,
                payload: &[0x01, 0x02, 0x03, 0x04],
                group: GameMessageGroup::SmartBox,
            }],
            1,
        )[0],
    );

    let sequence = u32::from_le_bytes(packet[0..4].try_into().unwrap());
    let flags = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());

    assert_eq!(
        flags,
        (PacketHeaderFlags::BLOB_FRAGMENTS | PacketHeaderFlags::ENCRYPTED_CHECKSUM).bits()
    );
    assert_eq!(sequence, 2);

    // Retail-style verification, with the key this packet was built with.
    assert_eq!(
        (checksum.wrapping_sub(header_checksum(&packet))) ^ payload_checksum(&packet),
        key,
        "our encrypted packet must verify against its own key"
    );
}

#[test]
fn plain_packet_still_uses_plain_checksum() {
    let packet = build_s2c_fragment_packet_from_fragments(
        S2CPacketMeta {
            sequence: 0,
            table: 1,
            server_id: 0xB,
            time: 0,
            encrypted_key: None,
        },
        &pack_s2c_messages(
            &[OutgoingMessage {
                opcode: 0xF7E5,
                payload: &[0x01, 0x02],
                group: GameMessageGroup::SmartBox,
            }],
            1,
        )[0],
    );
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());
    let plain = header_checksum(&packet).wrapping_add(payload_checksum(&packet));
    assert_eq!(checksum, plain);
    let flags = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    assert_eq!(flags, PacketHeaderFlags::BLOB_FRAGMENTS.bits());
}

#[test]
fn multi_fragment_packet_checksum_verifies_like_retail() {
    // Two UIQueue messages in one packet (like login.pcap pkt08).
    let key = 0x1234_5678;
    let messages = [
        OutgoingMessage {
            opcode: 0xF658,
            payload: &[0x11, 0x12, 0x13, 0x14],
            group: GameMessageGroup::UIQueue,
        },
        OutgoingMessage {
            opcode: 0xF7E1,
            payload: &[0x21, 0x22, 0x23, 0x24],
            group: GameMessageGroup::UIQueue,
        },
    ];
    let mut packets = gromnie_server_core::protocol::pack_s2c_messages(&messages, 1);
    assert_eq!(packets.len(), 1);
    let fragments: Vec<S2CFragment> = packets.remove(0);
    assert_eq!(fragments.len(), 2);
    let packet = gromnie_server_core::protocol::build_s2c_fragment_packet_from_fragments(
        S2CPacketMeta {
            sequence: 3,
            table: 1,
            server_id: 0xB,
            time: 0,
            encrypted_key: Some(key),
        },
        &fragments,
    );
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());
    assert_eq!(
        (checksum.wrapping_sub(header_checksum(&packet))) ^ payload_checksum(&packet),
        key,
        "multi-fragment encrypted packet must verify with per-fragment checksums"
    );
}

#[test]
fn echo_response_checksum_verifies_like_retail() {
    let key = 0x1234_5678;
    let packet = gromnie_server_core::protocol::build_s2c_echo_response_packet(
        78, 1, 0xB, 55661, 28.9607, 0.0, key,
    );
    assert_eq!(packet.len(), 28);
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());
    assert_eq!(
        checksum.wrapping_sub(header_checksum(&packet)) ^ ac_checksum(&packet[20..], 8),
        key
    );
}
