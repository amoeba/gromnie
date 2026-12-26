//! The core/server boundary is expressed in asheron-rs packet types.

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::message::S2CMessage;
use asheron_rs::network::{Message, packet::PacketHeader};
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;
use gromnie_server_core::Connection;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};

#[path = "common/messages.rs"]
mod messages;
use messages::messages;

fn string_bytes(value: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(value.len() as i16).to_le_bytes());
    bytes.extend_from_slice(value.as_bytes());
    bytes.resize((bytes.len() + 3) & !3, 0);
    bytes
}

fn login_request(account: &str, password: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    body.extend_from_slice(&100u32.to_le_bytes());
    body.extend_from_slice(&2u32.to_le_bytes()); // NetAuthType::AccountPassword
    body.extend_from_slice(&0u32.to_le_bytes()); // AuthFlags
    body.extend_from_slice(&0u32.to_le_bytes()); // Sequence
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&0u32.to_le_bytes()); // empty AccountToLoginAs string
    let packed_length = 1 + password.len();
    body.extend_from_slice(&(packed_length as u32).to_le_bytes());
    body.push(password.len() as u8);
    body.extend_from_slice(password.as_bytes());
    body.resize((body.len() + 3) & !3, 0);

    let mut datagram = packet_header(0, 0x0001_0000, body.len() as u16, 1);
    datagram.extend(body);
    datagram
}

fn connect_response(cookie: u64) -> Vec<u8> {
    let mut datagram = packet_header(0, 0x0008_0000, 8, 1);
    datagram.extend_from_slice(&cookie.to_le_bytes());
    datagram
}

fn fragment(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&((16 + 4 + payload.len()) as u16).to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&0x000Au16.to_le_bytes());
    body.extend_from_slice(&opcode.to_le_bytes());
    body.extend_from_slice(payload);

    let mut datagram = packet_header(2, 0x0000_0004, body.len() as u16, 1);
    datagram.extend(body);
    datagram
}

fn packet_header(sequence: u32, flags: u32, size: u16, iteration: u16) -> Vec<u8> {
    let mut header = Vec::with_capacity(PacketHeader::BASE_SIZE);
    header.extend_from_slice(&sequence.to_le_bytes());
    header.extend_from_slice(&flags.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&size.to_le_bytes());
    header.extend_from_slice(&iteration.to_le_bytes());
    header
}

fn enter_world(character_id: u32, account: &str) -> Vec<u8> {
    let mut payload = character_id.to_le_bytes().to_vec();
    payload.extend_from_slice(&string_bytes(account));
    fragment(0xF657, &payload)
}

fn assert_asheron_s2c(packet: &[u8]) {
    let parsed = S2CPacket::read(&mut Cursor::new(packet)).expect("valid asheron-rs S2C packet");
    assert_eq!(parsed.size as usize, packet.len() - PacketHeader::BASE_SIZE);

    if let Some(fragment) = parsed.fragments {
        assert_eq!(fragment.data.len(), fragment.size as usize - 16);
        if fragment.count > 1 {
            return; // Its message is checked below, once it's whole
        }
        let message = Message::from_fragment(fragment.data, fragment.sequence, fragment.id)
            .expect("valid generated S2C message");
        assert_eq!(message.sequence, fragment.sequence);
    } else if parsed.connect_request.is_some() {
        // ConnectRequest is the one non-fragment S2C with a body.
    } else if parsed.ack_sequence.is_some() {
        // Plain ACK packets carry only the ACK_SEQUENCE flag + u32 payload.
        assert!(
            parsed
                .flags
                .contains(asheron_rs::enums::PacketHeaderFlags::ACK_SEQUENCE)
        );
    } else if parsed
        .flags
        .contains(asheron_rs::enums::PacketHeaderFlags::TIME_SYNC)
    {
    } else {
        panic!("non-fragment S2C must be ConnectRequest, ACK, or TimeSync");
    }
}

#[tokio::test]
async fn connection_replies_are_asheron_packets() {
    let store = Arc::new(MemoryStore::new());
    let mut connection = Connection::new(|| 1_700_000_000.0, |_| {}, store.clone());
    let mut sealer = PacketSealer::default();
    let mut replies = Vec::new();

    let datagram = sealer.seal(&login_request("boundary", "pw"));
    replies.extend(connection.handle_datagram(&datagram).await);
    replies.iter().for_each(|reply| sealer.receive(reply));
    let added = store.add_character("boundary", "Hero", CharacterSetup::default(), 0.0);
    assert_eq!(added.await.unwrap(), AddCharacter::Added(0x5000_0001));
    let datagram = sealer.seal(&connect_response(1));
    replies.extend(connection.handle_datagram(&datagram).await);
    let datagram = sealer.seal(&fragment(0xF7E6, &[]));
    replies.extend(connection.handle_datagram(&datagram).await);
    let datagram = sealer.seal(&fragment(0xF7C8, &[]));
    replies.extend(connection.handle_datagram(&datagram).await);
    let datagram = sealer.seal(&enter_world(0x5000_0001, "boundary"));
    replies.extend(connection.handle_datagram(&datagram).await);

    let mut chat_payload = string_bytes("boundary hello");
    let mut ordered = 0u32.to_le_bytes().to_vec();
    ordered.extend_from_slice(&0x15u32.to_le_bytes());
    ordered.append(&mut chat_payload);
    let datagram = sealer.seal(&fragment(0xF7B1, &ordered));
    replies.extend(connection.handle_datagram(&datagram).await);

    for reply in &replies {
        assert_asheron_s2c(reply);
    }
    // Login_PlayerDescription is the only message here that takes several.
    let is_description =
        |(opcode, payload): &(u32, Vec<u8>)| *opcode == 0xF7B0 && payload[8..12] == [0x13, 0, 0, 0];
    let description = messages(&replies).into_iter().find(is_description);
    let (opcode, payload) = description.unwrap();
    let message = [&opcode.to_le_bytes(), &payload[..]].concat();
    let mut reader = Cursor::new(&message);
    S2CMessage::read(&mut reader).expect("valid generated S2C message");
    assert_eq!(reader.position(), message.len() as u64);
    assert!(
        replies.len() >= 10,
        "handshake and chat should produce replies"
    );
}
