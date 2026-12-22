//! Integration tests for the AC login + game flow against the core
//! `Connection`. Each test gets a fresh in-memory `MemoryStore`, so tests
//! stay isolated and never depend on process-wide state.

use std::sync::{Arc, Mutex};

use gromnie_server_core::store::MemoryStore;
use gromnie_server_core::{Connection, protocol};

// ---------- datagram constructors ----------

fn string_bytes(s: &str) -> Vec<u8> {
    // Wire format: i16 length + bytes, padded to 4-byte alignment.
    let mut v = Vec::new();
    v.extend_from_slice(&(s.len() as i16).to_le_bytes());
    v.extend_from_slice(s.as_bytes());
    let padding = (4 - (v.len() % 4)) % 4;
    v.extend_from_slice(&vec![0u8; padding]);
    v
}

fn login_request_datagram(account: &str, password: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&string_bytes("1.0"));
    payload.extend_from_slice(&100u32.to_le_bytes()); // length
    payload.extend_from_slice(&2u32.to_le_bytes()); // NetAuthType::AccountPassword
    payload.extend_from_slice(&0u32.to_le_bytes()); // unknown
    payload.extend_from_slice(&0i32.to_le_bytes()); // timestamp
    payload.extend_from_slice(&string_bytes(account));
    payload.extend_from_slice(&0u32.to_le_bytes()); // account_to_login_as
    // password: u32 total_data_len + packed byte + data + padding
    let data_len = 1 + password.len();
    payload.extend_from_slice(&(data_len as u32).to_le_bytes());
    payload.push(password.len() as u8); // packed password length (<128)
    payload.extend_from_slice(password.as_bytes());
    let padding = (4 - (data_len % 4)) % 4;
    payload.extend_from_slice(&vec![0u8; padding]);

    let mut datagram = Vec::new();
    datagram.extend_from_slice(&7u32.to_le_bytes()); // sequence
    datagram.extend_from_slice(&0x00010000u32.to_le_bytes()); // FLAG_LOGIN_REQUEST
    datagram.extend_from_slice(&0u32.to_le_bytes()); // checksum placeholder
    datagram.extend_from_slice(&0u16.to_le_bytes()); // id
    datagram.extend_from_slice(&0u16.to_le_bytes()); // time
    datagram.extend_from_slice(&(payload.len() as u16).to_le_bytes()); // size
    datagram.extend_from_slice(&1u16.to_le_bytes()); // iteration
    datagram.extend_from_slice(&payload);
    datagram
}

fn connect_response_datagram(cookie: u64) -> Vec<u8> {
    let mut datagram = Vec::new();
    datagram.extend_from_slice(&0u32.to_le_bytes()); // sequence
    datagram.extend_from_slice(&0x00080000u32.to_le_bytes()); // FLAG_CONNECT_RESPONSE
    datagram.extend_from_slice(&0u32.to_le_bytes()); // checksum placeholder
    datagram.extend_from_slice(&0u16.to_le_bytes()); // id
    datagram.extend_from_slice(&0u16.to_le_bytes()); // time
    datagram.extend_from_slice(&8u16.to_le_bytes()); // size = 8
    datagram.extend_from_slice(&1u16.to_le_bytes()); // iteration
    datagram.extend_from_slice(&cookie.to_le_bytes());
    datagram
}

fn c2s_fragment(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let mut frag = Vec::new();
    frag.extend_from_slice(&1u32.to_le_bytes()); // fragment sequence
    frag.extend_from_slice(&0u32.to_le_bytes()); // client id
    frag.extend_from_slice(&1u16.to_le_bytes()); // count = 1
    frag.extend_from_slice(&((16 + 4 + payload.len()) as u16).to_le_bytes()); // size
    frag.extend_from_slice(&0u16.to_le_bytes()); // index
    frag.extend_from_slice(&0x0Au16.to_le_bytes()); // group = Object
    frag.extend_from_slice(&opcode.to_le_bytes());
    frag.extend_from_slice(payload);

    let mut datagram = Vec::new();
    datagram.extend_from_slice(&2u32.to_le_bytes()); // sequence
    datagram.extend_from_slice(&0x00000004u32.to_le_bytes()); // FLAG_BLOB_FRAGMENTS
    datagram.extend_from_slice(&0u32.to_le_bytes()); // checksum placeholder
    datagram.extend_from_slice(&0u16.to_le_bytes()); // id
    datagram.extend_from_slice(&0u16.to_le_bytes()); // time
    datagram.extend_from_slice(&(frag.len() as u16).to_le_bytes()); // size
    datagram.extend_from_slice(&1u16.to_le_bytes()); // iteration
    datagram.extend_from_slice(&frag);
    datagram
}

fn ordered_game_action_payload(action_opcode: u32, action_data: Vec<u8>) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&0u32.to_le_bytes()); // sequence
    v.extend_from_slice(&action_opcode.to_le_bytes());
    v.extend_from_slice(&action_data);
    v
}

fn enter_world_payload(character_id: u32, account: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&character_id.to_le_bytes());
    v.extend_from_slice(&string_bytes(account));
    v
}

fn chargen_payload(account: &str, name: &str) -> Vec<u8> {
    // ACE-format fallback (standard parse fails first, ACE fallback reads the name).
    let mut payload = string_bytes(account);
    for _ in 0..17 {
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    for _ in 0..6 {
        payload.extend_from_slice(&0u64.to_le_bytes());
    }
    for _ in 0..9 {
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&string_bytes(name));
    payload
}

// ---------- test harness ----------

struct TestConn {
    conn: Connection,
    logs: Arc<Mutex<Vec<String>>>,
}

impl TestConn {
    fn new() -> Self {
        Self::with_store(Arc::new(MemoryStore::new()))
    }

    fn with_store(store: Arc<MemoryStore>) -> Self {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let logs2 = logs.clone();
        Self {
            conn: Connection::new(
                || 1_700_000_000.0,
                move |msg| logs2.lock().unwrap().push(msg.to_string()),
                store,
            ),
            logs,
        }
    }

    async fn handle(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        self.conn.handle_datagram(datagram).await
    }

    fn codes(&self, datagrams: &[Vec<u8>]) -> Vec<u32> {
        datagrams
            .iter()
            .map(|d| {
                protocol::parse_fragment(d)
                    .map(|(_id, opcode, _payload)| opcode)
                    .unwrap_or(0)
            })
            .collect()
    }

    fn payload_of(&self, datagram: &[u8]) -> Vec<u8> {
        protocol::parse_fragment(datagram)
            .map(|(_id, _opcode, payload)| payload)
            .unwrap_or_default()
    }

    fn log_contains(&self, needle: &str) -> bool {
        self.logs.lock().unwrap().iter().any(|l| l.contains(needle))
    }
}

/// Summarize every fragment in an S2C BlobFragments packet:
/// (fragment sequence, opcode, count, index, group).
fn fragment_summaries(datagram: &[u8]) -> Vec<(u32, u32, u16, u16, u16)> {
    let mut out = Vec::new();
    let mut off = 20;
    while off + 16 <= datagram.len() {
        let seq = u32::from_le_bytes(datagram[off..off + 4].try_into().unwrap());
        let count = u16::from_le_bytes(datagram[off + 8..off + 10].try_into().unwrap());
        let size = u16::from_le_bytes(datagram[off + 10..off + 12].try_into().unwrap()) as usize;
        let index = u16::from_le_bytes(datagram[off + 12..off + 14].try_into().unwrap());
        let group = u16::from_le_bytes(datagram[off + 14..off + 16].try_into().unwrap());
        let opcode = u32::from_le_bytes(datagram[off + 16..off + 20].try_into().unwrap());
        out.push((seq, opcode, count, index, group));
        assert!(size >= 20, "fragment size must include header + opcode");
        off += size;
    }
    assert_eq!(off, datagram.len(), "fragments must cover packet body");
    out
}

/// Perform the full handshake: login request -> connect request ->
/// connect response -> initial TimeSync + DDD interrogation -> DDD response.
async fn complete_handshake(conn: &mut TestConn, account: &str) {
    conn.handle(&login_request_datagram(account, "pw")).await;
    conn.handle(&connect_response_datagram(1)).await; // cookie 1
    conn.handle(&c2s_fragment(0xF7E6, &[])).await; // DDD_InterrogationResponse (up to date)
}

async fn enter_world_ready(conn: &mut TestConn, account: &str, character_id: u32) {
    complete_handshake(conn, account).await;
    conn.handle(&c2s_fragment(0xF7C8, &[])).await; // Login_SendEnterWorldRequest
    let replies = conn
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(character_id, account),
        ))
        .await;
    assert_eq!(
        replies.len(),
        4,
        "expected CreatePlayer + PositionEvent + 2 experience int64 updates"
    );
}

// ---------- tests ----------

#[tokio::test]
async fn full_login_flow() {
    let mut t = TestConn::new();
    let replies = t.handle(&login_request_datagram("flow-alice", "pw")).await;
    assert_eq!(replies.len(), 1, "connect request");

    let replies = t.handle(&connect_response_datagram(1)).await;
    assert_eq!(replies.len(), 2, "initial TimeSync + DDD interrogation");
    assert_eq!(t.codes(&replies), vec![0, 0xF7E5]);

    let replies = t.handle(&c2s_fragment(0xF7E6, &[])).await;
    assert_eq!(
        replies.len(),
        3,
        "ACK + roster/world + DDD_EndDDD after DDD"
    );
    use asheron_rs::readers::ACDataType;
    let ack =
        asheron_rs::packets::s2c_packet::S2CPacket::read(&mut std::io::Cursor::new(&replies[0]))
            .expect("ack parses as s2c packet");
    assert!(
        ack.flags
            .contains(asheron_rs::enums::PacketHeaderFlags::ACK_SEQUENCE),
        "ack must carry the ACK_SEQUENCE flag"
    );
    assert_eq!(
        ack.ack_sequence,
        Some(2),
        "ack must carry the client packet sequence"
    );
    let roster = fragment_summaries(&replies[1]);
    assert_eq!(
        roster.iter().map(|f| f.1).collect::<Vec<_>>(),
        vec![0xF658, 0xF7E1],
        "roster and world info share one packet (login.pcap pkt08)"
    );
    assert_eq!(
        roster.iter().map(|f| f.4).collect::<Vec<_>>(),
        vec![9, 9],
        "both roster fragments are UIQueue/Private (0x9)"
    );
    assert!(roster.iter().all(|f| f.2 == 1 && f.3 == 0));
    assert_eq!(
        roster[1].0,
        roster[0].0 + 1,
        "consecutive fragment sequences"
    );
    assert_eq!(
        t.codes(&replies[2..]),
        vec![0xF7EA],
        "DDD_EndDDD sent after the roster bundle"
    );

    let replies = t.handle(&c2s_fragment(0xF7C8, &[])).await;
    assert_eq!(t.codes(&replies), vec![0xF7DF], "LoginEnterGameServerReady");

    let replies = t
        .handle(&c2s_fragment(0xF657, &enter_world_payload(1, "flow-alice")))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![0xF746, 0xF748, 0x2CF, 0x2CF],
        "CreatePlayer + PositionEvent + TotalExperience + AvailableExperience"
    );
}

#[tokio::test]
async fn chat_echo_as_hearing_speech() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-chat", 1).await;

    let action_data = string_bytes("hello world");
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x15, action_data),
        ))
        .await;
    assert_eq!(replies.len(), 1);
    assert_eq!(t.codes(&replies), vec![0x2BB]);
    let payload = t.payload_of(&replies[0]);
    assert!(
        payload.windows(11).any(|w| w == b"hello world"),
        "echo should contain the message, payload={payload:02x?}"
    );
}

#[tokio::test]
async fn emote_echo() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-emote", 1).await;

    let action_data = string_bytes("looks over the bridge");
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x1DF, action_data),
        ))
        .await;
    assert_eq!(replies.len(), 1);
    assert_eq!(t.codes(&replies), vec![0x1E0]);
}

#[tokio::test]
async fn soul_emote_echo() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-souleemote", 1).await;

    let action_data = string_bytes("soul tremble");
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x1E1, action_data),
        ))
        .await;
    assert_eq!(replies.len(), 1);
    assert_eq!(t.codes(&replies), vec![0x1E2]);
}

#[tokio::test]
async fn teleport_ack() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-teleport", 1).await;

    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x27, vec![]),
        ))
        .await;
    assert_eq!(t.codes(&replies), vec![0xF619, 0xF751]);
}

#[tokio::test]
async fn afk_and_squelch_are_acked_silently() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-afk", 1).await;

    for opcode in [0xF, 0x10, 0x58, 0x59] {
        let replies = t
            .handle(&c2s_fragment(
                0xF7B1,
                &ordered_game_action_payload(opcode, string_bytes("x")),
            ))
            .await;
        assert!(replies.is_empty(), "AFK/squelch sends no replies");
    }
    assert!(t.log_contains("Acking"));
}

#[tokio::test]
async fn unknown_game_action_is_logged() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-unknown", 1).await;

    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x4242, vec![1, 2, 3, 4]),
        ))
        .await;
    assert!(replies.is_empty());
    assert!(t.log_contains("UNHANDLED_ORDERED_GAME_ACTION"));
}

#[tokio::test]
async fn character_creation_sends_roster() {
    let mut t = TestConn::new();
    t.handle(&login_request_datagram("flow-created", "pw"))
        .await; // creates account + sentinel Hero
    t.handle(&connect_response_datagram(1)).await; // -> roster + DDD interrogation
    t.handle(&c2s_fragment(0xF7E6, &[])).await; // DDD response

    let replies = t
        .handle(&c2s_fragment(
            0xF656,
            &chargen_payload("flow-created", "Testling"),
        ))
        .await;
    assert_eq!(t.codes(&replies), vec![0xF658], "roster re-sent");

    t.handle(&c2s_fragment(0xF7C8, &[])).await; // EnterWorldRequest -> ready

    // Entering the world as the new character resolves its name.
    let replies = t
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(2, "flow-created"),
        ))
        .await;
    assert_eq!(t.codes(&replies), vec![0xF746, 0xF748, 0x2CF, 0x2CF]);
}

fn plain_header(sequence: u32, flags: u32, size: u16) -> Vec<u8> {
    let mut datagram = Vec::new();
    datagram.extend_from_slice(&sequence.to_le_bytes());
    datagram.extend_from_slice(&flags.to_le_bytes());
    datagram.extend_from_slice(&0u32.to_le_bytes()); // checksum placeholder
    datagram.extend_from_slice(&0u16.to_le_bytes()); // recipient
    datagram.extend_from_slice(&0u16.to_le_bytes()); // time
    datagram.extend_from_slice(&size.to_le_bytes());
    datagram.extend_from_slice(&1u16.to_le_bytes()); // iteration
    datagram
}

#[tokio::test]
async fn ddd_on_end_echo_is_acked() {
    let mut t = TestConn::new();
    complete_handshake(&mut t, "flow-ddd-echo").await;

    let replies = t.handle(&c2s_fragment(0xF7EA, &[])).await;
    assert_eq!(replies.len(), 1, "ACK for the DDD_OnEndDDD echo");
    use asheron_rs::readers::ACDataType;
    let ack =
        asheron_rs::packets::s2c_packet::S2CPacket::read(&mut std::io::Cursor::new(&replies[0]))
            .expect("ack parses as s2c packet");
    assert!(
        ack.flags
            .contains(asheron_rs::enums::PacketHeaderFlags::ACK_SEQUENCE),
        "ack must carry the ACK_SEQUENCE flag"
    );
    assert_eq!(ack.ack_sequence, Some(2), "ack carries the client sequence");
    assert!(t.log_contains("DDD_OnEndDDD received; sent ACK"));
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
}

#[tokio::test]
async fn early_enter_world_request_still_sends_world_info() {
    let mut t = TestConn::new();
    t.handle(&login_request_datagram("flow-early", "pw")).await;
    let replies = t.handle(&connect_response_datagram(1)).await;
    assert_eq!(t.codes(&replies), vec![0, 0xF7E5]);

    // EnterWorldRequest before the DDD response skips the roster bundle.
    let replies = t.handle(&c2s_fragment(0xF7C8, &[])).await;
    assert_eq!(t.codes(&replies), vec![0xF7DF]);

    let replies = t
        .handle(&c2s_fragment(0xF657, &enter_world_payload(1, "flow-early")))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![0xF7E1, 0xF746, 0xF748, 0x2CF, 0x2CF],
        "deferred WorldInfo + CreatePlayer + PositionEvent + experience updates"
    );
    assert!(t.log_contains("sent deferred LoginWorldInfo"));
}

#[tokio::test]
async fn plain_ack_ping_is_logged_and_ignored() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-ack-ping", 1).await;

    // ACK_SEQUENCE (0x4000), no fragments, with acked sequence in the body.
    let mut ping = plain_header(4, 0x0000_4000, 4);
    ping.extend_from_slice(&3u32.to_le_bytes());
    let replies = t.handle(&ping).await;
    assert!(replies.is_empty());
    assert!(t.log_contains("ACK received"));
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
}

#[tokio::test]
async fn disconnect_is_logged_and_ignored() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-disconnect", 1).await;

    let datagram = plain_header(4, 0x0000_8000, 0); // DISCONNECT
    let replies = t.handle(&datagram).await;
    assert!(replies.is_empty());
    assert!(t.log_contains("DISCONNECT received"));
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
}

#[tokio::test]
async fn unhandled_c2s_is_logged_not_crashing() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-unhandled", 1).await;

    let replies = t.handle(&c2s_fragment(0xF653, &[])).await; // Login_LogOffCharacter
    assert!(replies.is_empty());
    assert!(t.log_contains("UNHANDLED_MESSAGE"));
}

#[tokio::test]
async fn login_with_wrong_password_is_rejected() {
    let store = Arc::new(MemoryStore::new());
    // First login creates the account with password "pw".
    let mut a = TestConn::with_store(store.clone());
    a.handle(&login_request_datagram("flow-pw", "pw")).await;

    // A fresh connection with a wrong password: no reply, LOGIN_FAILED logged.
    let mut b = TestConn::with_store(store.clone());
    let replies = b
        .handle(&login_request_datagram("flow-pw", "wrong-pw"))
        .await;
    assert!(replies.is_empty(), "rejected login sends no replies");
    assert!(b.log_contains("LOGIN_FAILED"));

    // A fresh connection with the right password succeeds.
    let mut c = TestConn::with_store(store);
    let replies = c.handle(&login_request_datagram("flow-pw", "pw")).await;
    assert_eq!(replies.len(), 1, "connect request");
}

#[tokio::test]
async fn account_persists_across_connections() {
    let store = Arc::new(MemoryStore::new());
    let mut a = TestConn::with_store(store.clone());
    a.handle(&login_request_datagram("flow-persist", "pw"))
        .await;

    // A fresh connection sees the same account and roster.
    let mut b = TestConn::with_store(store.clone());
    b.handle(&login_request_datagram("flow-persist", "pw"))
        .await;
    let replies = b.handle(&connect_response_datagram(1)).await;
    assert_eq!(replies.len(), 2, "initial TimeSync + DDD interrogation");
    assert_eq!(b.codes(&replies), vec![0, 0xF7E5]);
}

#[tokio::test]
async fn world_entry_grants_welcome_experience() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-welcome", 1).await;
    assert!(t.log_contains("WELCOME_EXPERIENCE"));
    assert!(t.log_contains("total=1000"));
    assert!(t.log_contains("level=2"), "1000 welcome XP -> level 2");
}

#[tokio::test]
async fn attribute_training_spends_experience_and_replies() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-attr", 1).await;

    let mut action_data = Vec::new();
    action_data.extend_from_slice(&1u32.to_le_bytes()); // Strength
    action_data.extend_from_slice(&500u32.to_le_bytes()); // spend up to 500
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x45, action_data),
        ))
        .await;

    assert_eq!(
        t.codes(&replies),
        vec![0x2E3, 0x2CF],
        "attribute update + available int64"
    );
    assert!(t.log_contains("ATTR_UP Strength"), "strength rank gained");

    // Rank 0 costs 100, rank 1 costs 200: 2 ranks for 300; available 700.
    // The second int64 reply carries the remaining spendable experience.
    assert!(t.log_contains("total=1000"));
}

#[tokio::test]
async fn vital_training_spends_experience_and_replies() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-vital", 1).await;

    let mut action_data = Vec::new();
    action_data.extend_from_slice(&1u32.to_le_bytes()); // MaximumHealth
    action_data.extend_from_slice(&150u32.to_le_bytes()); // spend up to 150 (rank 0 = 100)
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x44, action_data),
        ))
        .await;

    assert_eq!(
        t.codes(&replies),
        vec![0x2E7, 0x2CF],
        "vital update + available int64"
    );
    assert!(t.log_contains("VITAL_UP Health"));
}

#[tokio::test]
async fn training_denied_without_experience() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-denied", 1).await;

    // Drain the welcome experience with one big training action...
    let mut drain = Vec::new();
    drain.extend_from_slice(&1u32.to_le_bytes());
    drain.extend_from_slice(&1000u32.to_le_bytes());
    t.handle(&c2s_fragment(
        0xF7B1,
        &ordered_game_action_payload(0x45, drain.clone()),
    ))
    .await;

    // ...then try again; available must be zero and nothing is gained.
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x45, drain),
        ))
        .await;
    assert!(t.log_contains("ATTR_TRAIN_DENIED"));
    let available = {
        let payload = t.payload_of(&replies[1]);
        // PrivateUpdateInt64: sequence u8, key u32, value i64
        assert!(payload.len() >= 13);
        i64::from_le_bytes(payload[5..13].try_into().unwrap())
    };
    assert_eq!(available, 0, "no experience left to spend");
}

#[tokio::test]
async fn training_with_unknown_attribute_id_logs_invalid() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-invalid", 1).await;

    let mut action_data = Vec::new();
    action_data.extend_from_slice(&0xFFu32.to_le_bytes());
    action_data.extend_from_slice(&10u32.to_le_bytes());
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x45, action_data),
        ))
        .await;
    assert!(replies.is_empty(), "no reply for invalid attribute id");
    assert!(t.log_contains("INVALID_TRAIN_ATTRIBUTE"));
}

#[tokio::test]
async fn thwarg_launcher_ping_gets_pong_and_leaves_no_state() {
    let mut t = TestConn::new();
    let replies = t
        .handle(&login_request_datagram(
            "acservertracker:jj9h26hcsggc",
            "pw",
        ))
        .await;

    assert_eq!(
        replies.len(),
        2,
        "sentinel login should answer with ConnectRequest + CharacterError Pong"
    );
    assert!(t.log_contains("launcher ping"), "logged the Pong");

    // No account was created/authenticated and the phase never advanced,
    // so a connect response is ignored.
    let replies = t.handle(&connect_response_datagram(1)).await;
    assert!(
        replies.is_empty(),
        "no account was created; nothing should happen"
    );
}

#[tokio::test]
async fn time_sync_ping_is_ignored_silently() {
    let mut t = TestConn::new();
    let mut ping = Vec::new();
    ping.extend_from_slice(&0u32.to_le_bytes()); // sequence
    ping.extend_from_slice(&0x01000000u32.to_le_bytes()); // TIME_SYNC
    ping.extend_from_slice(&0u32.to_le_bytes()); // checksum
    ping.extend_from_slice(&0u16.to_le_bytes()); // id
    ping.extend_from_slice(&0u16.to_le_bytes()); // time
    ping.extend_from_slice(&0u16.to_le_bytes()); // size
    ping.extend_from_slice(&0u16.to_le_bytes()); // iteration

    let replies = t.handle(&ping).await;

    assert!(replies.is_empty(), "TimeSync pings get no reply");
    assert!(
        !t.log_contains("UNHANDLED_MESSAGE") && !t.log_contains("LOGIN_REQUEST"),
        "TimeSync pings are ignored silently"
    );
}

#[tokio::test]
async fn unknown_vital_id_in_training_is_logged_and_rejected() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-invalid-vital", 1).await;

    let mut action_data = Vec::new();
    action_data.extend_from_slice(&0xFFu32.to_le_bytes()); // unknown vital id
    action_data.extend_from_slice(&10u32.to_le_bytes()); // experience
    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x44, action_data),
        ))
        .await;

    assert!(replies.is_empty(), "no reply for invalid vital id");
    assert!(t.log_contains("INVALID_TRAIN_VITAL"));
}
