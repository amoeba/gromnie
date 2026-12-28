//! Unit tests for the pure parsing/serialization mechanics in `protocol.rs`.
//! These tests only touch the pure API surface — datagram framing, headers
//! and the outer login flow stay covered by the integration tests.

use gromnie_server_core::protocol;

#[test]
fn parsed_login_request_rejects_garbage_and_empty() {
    assert!(protocol::ParsedLoginRequest::parse(&[]).is_none());
    assert!(protocol::ParsedLoginRequest::parse(&[0xFF; 32]).is_none());
}

#[test]
fn parse_login_request_rejects_garbage_and_empty() {
    assert!(protocol::parse_login_request(&[]).is_none());
    assert!(protocol::parse_login_request(&[0xFF; 32]).is_none());
}

#[test]
fn parse_connect_response_rejects_garbage_and_empty() {
    assert!(protocol::parse_connect_response(&[]).is_none());
    assert!(protocol::parse_connect_response(&[0xFF; 32]).is_none());
}

#[test]
fn parse_fragment_rejects_garbage_and_empty() {
    assert!(protocol::parse_fragment(&[]).is_none());
    assert!(protocol::parse_fragment(&[0xFF; 64]).is_none());
}

#[test]
fn parse_fragment_accepts_retail_logon_group_after_ack_field() {
    let mut packet = Vec::new();
    packet.extend_from_slice(&1u32.to_le_bytes()); // packet sequence
    packet.extend_from_slice(&0x0000_4004u32.to_le_bytes()); // ACK + BlobFragments
    packet.extend_from_slice(&0u32.to_le_bytes()); // checksum
    packet.extend_from_slice(&0u16.to_le_bytes()); // recipient
    packet.extend_from_slice(&0u16.to_le_bytes()); // time
    packet.extend_from_slice(&24u16.to_le_bytes()); // packet payload size
    packet.extend_from_slice(&0u16.to_le_bytes()); // iteration
    packet.extend_from_slice(&5u32.to_le_bytes()); // optional ACK sequence
    packet.extend_from_slice(&2u32.to_le_bytes()); // fragment sequence
    packet.extend_from_slice(&0x1234_5678u32.to_le_bytes()); // fragment id
    packet.extend_from_slice(&1u16.to_le_bytes()); // count
    packet.extend_from_slice(&20u16.to_le_bytes()); // size including header
    packet.extend_from_slice(&0u16.to_le_bytes()); // index
    packet.extend_from_slice(&4u16.to_le_bytes()); // Logon group
    packet.extend_from_slice(&0xF7C8u32.to_le_bytes()); // Login_SendEnterWorldRequest

    assert_eq!(
        protocol::parse_fragment(&packet),
        Some((0x1234_5678, 0xF7C8, Vec::new()))
    );
}

#[test]
fn parse_send_enter_world_rejects_garbage_and_empty() {
    assert!(protocol::ParsedSendEnterWorld::parse(&[]).is_none());
    assert!(protocol::ParsedSendEnterWorld::parse(&[0xFF; 32]).is_none());
}

#[test]
fn parse_char_gen_result_rejects_garbage_and_empty() {
    assert!(protocol::ParsedCharGenResult::parse(&[]).is_none());
    assert!(protocol::ParsedCharGenResult::parse(&[0xFF; 32]).is_none());
}

#[test]
fn parse_ordered_game_action_rejects_short_and_empty() {
    // Needs at least the 8-byte envelope (sequence + action opcode).
    assert!(protocol::ParsedOrderedGameAction::parse(&[]).is_none());
    assert!(protocol::ParsedOrderedGameAction::parse(&[0u8; 7]).is_none());
}

#[test]
fn parse_ordered_game_action_reads_opcode_and_data() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0u32.to_le_bytes()); // sequence
    payload.extend_from_slice(&0x45u32.to_le_bytes()); // action opcode
    payload.extend_from_slice(&[1, 2, 3, 4, 5]);
    let action = protocol::ParsedOrderedGameAction::parse(&payload).unwrap();
    assert_eq!(action.action_opcode, 0x45);
    assert_eq!(action.action_data, vec![1, 2, 3, 4, 5]);
}

#[test]
fn parse_train_attribute_reads_valid_and_unknown_ids() {
    let mut action_data = Vec::new();
    action_data.extend_from_slice(&0x1u32.to_le_bytes()); // known attribute id
    action_data.extend_from_slice(&100u32.to_le_bytes());
    let (id, experience) = protocol::parse_train_attribute(&action_data).unwrap();
    assert_eq!((id, experience), (0x1, 100));

    // An unknown id still parses via the raw fallback, so the server logs a
    // useful diagnostic instead of dropping the action silently.
    let mut unknown = Vec::new();
    unknown.extend_from_slice(&0xFFu32.to_le_bytes());
    unknown.extend_from_slice(&42u32.to_le_bytes());
    let (id, experience) = protocol::parse_train_attribute(&unknown).unwrap();
    assert_eq!((id, experience), (0xFF, 42));
}

#[test]
fn parse_train_attribute_rejects_wrong_length() {
    assert!(protocol::parse_train_attribute(&[]).is_none());
    assert!(protocol::parse_train_attribute(&[0u8; 4]).is_none());
    // Too long, too short of a raw envelope — rejected.
    assert!(protocol::parse_train_attribute(&[0u8; 16]).is_none());
}

#[test]
fn parse_train_attribute2nd_reads_valid_and_unknown_ids() {
    let mut action_data = Vec::new();
    action_data.extend_from_slice(&0x1u32.to_le_bytes());
    action_data.extend_from_slice(&75u32.to_le_bytes());
    let (id, experience) = protocol::parse_train_attribute2nd(&action_data).unwrap();
    assert_eq!((id, experience), (0x1, 75));

    let mut unknown = Vec::new();
    unknown.extend_from_slice(&0x2u32.to_le_bytes()); // unknown vital id
    unknown.extend_from_slice(&7u32.to_le_bytes());
    let (id, experience) = protocol::parse_train_attribute2nd(&unknown).unwrap();
    assert_eq!((id, experience), (0x2, 7));
}

#[test]
fn hex_preview_renders_bytes_space_separated() {
    assert_eq!(protocol::hex_preview(&[]), "");
    assert_eq!(protocol::hex_preview(&[0x00, 0x01, 0xFF]), "00 01 ff");
}

#[test]
fn hex_preview_truncates_long_payloads_with_a_marker() {
    let payload = vec![0xABu8; 40];
    let preview = protocol::hex_preview(&payload);
    // Exactly 32 bytes are rendered, then the overflow marker.
    assert!(preview.contains("(+8 more bytes)"));
    assert_eq!(preview.matches("ab").count(), 32);
}

#[test]
fn pack_s2c_messages_combines_same_queue_messages_in_one_packet() {
    use asheron_rs::enums::GameMessageGroup;
    let messages = [
        protocol::OutgoingMessage {
            opcode: 0xF658,
            payload: &[1, 2, 3, 4],
            group: GameMessageGroup::UIQueue,
        },
        protocol::OutgoingMessage {
            opcode: 0xF7E1,
            payload: &[5, 6, 7, 8],
            group: GameMessageGroup::UIQueue,
        },
    ];
    let packets = protocol::pack_s2c_messages(&messages, 7);
    assert_eq!(packets.len(), 1, "both messages fit one packet");
    let frags = &packets[0];
    assert_eq!(frags.len(), 2);
    assert_eq!(frags[0].sequence, 7);
    assert_eq!(frags[1].sequence, 8);
    assert_eq!(frags[0].count, 1);
    assert_eq!(frags[0].index, 0);
    assert_eq!(frags[0].group, GameMessageGroup::UIQueue);
    assert_eq!(&frags[0].data[..4], &0xF658u32.to_le_bytes());
    assert_eq!(&frags[0].data[4..], &[1, 2, 3, 4]);
    assert_eq!(&frags[1].data[..4], &0xF7E1u32.to_le_bytes());
}

#[test]
fn pack_s2c_messages_respects_ace_packet_and_fragment_limits() {
    use asheron_rs::enums::GameMessageGroup;
    // Message data includes the 4-byte opcode: 4 + 500 = 504 bytes -> 2 fragments.
    let large = vec![0xAAu8; 500];
    let messages = [protocol::OutgoingMessage {
        opcode: 0xF700,
        payload: &large,
        group: GameMessageGroup::UIQueue,
    }];
    let packets = protocol::pack_s2c_messages(&messages, 1);
    assert_eq!(packets.len(), 2, "448 + 56 bytes split across two packets");
    assert_eq!(packets[0].len(), 1);
    assert_eq!(packets[1].len(), 1);
    let a = &packets[0][0];
    let b = &packets[1][0];
    assert_eq!(a.sequence, 1);
    assert_eq!(b.sequence, 1, "split fragments share one fragment sequence");
    assert_eq!((a.count, a.index), (2, 0));
    assert_eq!((b.count, b.index), (2, 1));
    assert_eq!(a.data.len(), protocol::MAX_FRAGMENT_DATA_SIZE);
    assert_eq!(b.data.len(), 4 + 500 - protocol::MAX_FRAGMENT_DATA_SIZE);
    assert!(a.size as usize <= protocol::MAX_PACKET_BODY_SIZE);
    assert!(b.size as usize <= protocol::MAX_PACKET_BODY_SIZE);
}

#[test]
fn pack_s2c_messages_never_coalesces_different_queues() {
    use asheron_rs::enums::GameMessageGroup;
    let messages = [
        protocol::OutgoingMessage {
            opcode: 0xF658,
            payload: &[1, 2, 3, 4],
            group: GameMessageGroup::UIQueue,
        },
        protocol::OutgoingMessage {
            opcode: 0xF7E5,
            payload: &[5, 6, 7, 8],
            group: GameMessageGroup::Database,
        },
    ];
    let packets = protocol::pack_s2c_messages(&messages, 1);
    assert_eq!(packets.len(), 2, "different queues are separate bundles");
    // ACE flushes queues in ascending numeric order: Database (0x5) before UIQueue (0x9).
    assert_eq!(packets[0][0].group, GameMessageGroup::Database);
    assert_eq!(packets[1][0].group, GameMessageGroup::UIQueue);
}

fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(s.len() as i16).to_le_bytes());
    v.extend_from_slice(s.as_bytes());
    let padding = (4 - (v.len() % 4)) % 4;
    v.extend_from_slice(&vec![0u8; padding]);
    v
}

#[test]
fn parse_char_gen_result_reads_the_layout_of_protocol_xml() {
    // It repeats the account, and has bytes for the heritage and gender.
    let mut payload = string_bytes("account");
    payload.extend(string_bytes("account"));
    payload.extend(1u32.to_le_bytes());
    payload.extend([5, 2]);
    payload.extend((1..=14u32).flat_map(u32::to_le_bytes)); // Styles and colors
    payload.extend(
        [0.0, 0.1, 0.2, 0.3, 0.4, 0.5f64]
            .map(f64::to_le_bytes)
            .concat(),
    );
    // Template, attributes, slot and class
    payload.extend(
        [4, 11, 12, 13, 14, 15, 16, 0, 1u32]
            .map(u32::to_le_bytes)
            .concat(),
    );
    let classes: Vec<u32> = (0..55).map(|id| id % 4).collect();
    payload.extend(55u32.to_le_bytes());
    payload.extend(classes.iter().flat_map(|class| class.to_le_bytes()));
    payload.extend(string_bytes("Shade"));
    payload.extend([0; 4 * 4]);

    let parsed = protocol::ParsedCharGenResult::parse(&payload).unwrap();
    assert_eq!(parsed.name, "Shade");
    assert_eq!((parsed.heritage_group, parsed.gender), (5, 2));
    assert_eq!(parsed.template, 4);
    // Coordination comes before quickness in the message.
    assert_eq!(parsed.attributes, [11, 12, 14, 13, 15, 16]);
    assert_eq!(parsed.skills, classes, "0 is for numbers without a skill");
    let shoes = parsed.looks.unwrap().1.shoes;
    assert_eq!((shoes.style, shoes.palette_template), (13, 14));
    assert_eq!(shoes.hue.unwrap().get(), 0.5);
}

#[test]
fn parse_char_gen_result_extracts_heritage_gender_and_setup() {
    // ACE layout: outer account, one, heritage, gender, 14 style/color fields.
    let mut payload = string_bytes("setup-account");
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&5u32.to_le_bytes()); // Shadowbound
    payload.extend_from_slice(&2u32.to_le_bytes()); // Female
    for _ in 0..14 {
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    for _ in 0..6 {
        payload.extend_from_slice(&0u64.to_le_bytes());
    }
    for _ in 0..9 {
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    payload.extend_from_slice(&0u32.to_le_bytes()); // empty skills
    payload.extend_from_slice(&string_bytes("Shade"));
    payload.extend_from_slice(&[0; 4 * 4]); // Town, admin, envoy, checksum

    let parsed = protocol::ParsedCharGenResult::parse(&payload).unwrap();
    assert_eq!(parsed.account, "setup-account");
    assert_eq!(parsed.name, "Shade");
    assert_eq!(parsed.heritage_group, 5);
    assert_eq!(parsed.gender, 2);
    assert_eq!(parsed.setup_id, 0x0200_1970);
}
