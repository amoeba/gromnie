//! Verify the encrypted-checksum packets against a real retail capture.
//!
//! The captured ServerSequence3 packet (pkt_2017-1-29_1485716588_log.pcap,
//! packets 2/3/9/10) is taken from Mag-nus/Mag-ACClient's RetailPacketTests
//! and is known-good: the retail client accepts it. If our ISAAC port and
//! checksum construction are right, this packet verifies with the same
//! check the retail client runs.

use asheron_rs::enums::PacketHeaderFlags;
use gromnie_server_core::crypto::ISAAC;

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

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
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

/// The key a sender takes for packet `sequence`, starting at sequence 2.
fn key_at(seed: u32, sequence: u32) -> u32 {
    let mut isaac = ISAAC::new(seed);
    for _ in 0..sequence - 2 {
        let _ = isaac.next_key();
    }
    isaac.next_key()
}

#[test]
fn retail_capture_verifies_against_our_isaac() {
    let packet =
        bytes("0300000006000000089d7f4f0b000300140002000700000008000b030100140000000500eaf70000");
    assert_eq!(packet.len(), 40);

    let sequence = u32::from_le_bytes(packet[0..4].try_into().unwrap());
    let flags = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());

    assert_eq!(
        flags,
        (PacketHeaderFlags::BLOB_FRAGMENTS | PacketHeaderFlags::ENCRYPTED_CHECKSUM).bits()
    );
    assert_eq!(sequence, 3);

    // The capture's server seed (from the accompanying connect request).
    let server_seed = 0x540D82BA;
    let key = key_at(server_seed, sequence);

    // Retail check: the key is (checksum - header) ^ payload.
    assert_eq!(
        (checksum.wrapping_sub(header_checksum(&packet))) ^ payload_checksum(&packet),
        key,
        "captured packet must verify with our ISAAC port"
    );
}

#[test]
fn our_encrypted_packet_verifies_like_retail_expects() {
    // Build a packet the way the server does: single-fragment, encrypted.
    let key = 0xBEEF_CAFE;
    let packet = gromnie_server_core::protocol::build_s2c_fragment_packet(
        2, // sequence: first encrypted packet
        1, // iteration / table
        0xB,
        0, // header time
        asheron_rs::enums::FragmentGroup::Object,
        1,      // fragment sequence
        0xF7E5, // opcode
        &[0x01, 0x02, 0x03, 0x04],
        Some(key),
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
    let packet = gromnie_server_core::protocol::build_s2c_fragment_packet(
        0,
        1,
        0xB,
        0,
        asheron_rs::enums::FragmentGroup::Object,
        1,
        0xF7E5,
        &[0x01, 0x02],
        None,
    );
    let checksum = u32::from_le_bytes(packet[8..12].try_into().unwrap());
    let plain = header_checksum(&packet).wrapping_add(payload_checksum(&packet));
    assert_eq!(checksum, plain);
    let flags = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    assert_eq!(flags, PacketHeaderFlags::BLOB_FRAGMENTS.bits());
}

#[test]
fn isaac_is_deterministic_and_walks_256_keys() {
    let mut a = ISAAC::new(0x540D82BA);
    let mut b = ISAAC::new(0x540D82BA);
    for _ in 0..512 {
        assert_eq!(a.next_key(), b.next_key());
    }
}
