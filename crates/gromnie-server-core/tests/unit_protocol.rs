//! Unit tests for the pure parsing/serialization mechanics in `protocol.rs`.
//! These tests only touch the pure API surface — datagram framing, headers
//! and the outer login flow stay covered by the integration tests.

use gromnie_server_core::protocol;

#[test]
fn parse_login_request_rejects_garbage_and_empty() {
    assert!(protocol::ParsedLoginRequest::parse(&[]).is_none());
    assert!(protocol::ParsedLoginRequest::parse(&[0xFF; 32]).is_none());
}

#[test]
fn is_login_request_agrees_with_parse_login_request() {
    assert!(!protocol::is_login_request(&[]));
    assert!(!protocol::is_login_request(&[0xFF; 32]));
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
