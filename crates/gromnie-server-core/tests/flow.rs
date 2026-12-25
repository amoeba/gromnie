//! Integration tests for the AC login + game flow against the core
//! `Connection`. Each test gets a fresh in-memory `MemoryStore`, so tests
//! stay isolated and never depend on process-wide state.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::moderation::{Record, Report, Role, Sanctions};
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, Charter, FriendRecord,
    MemberRecord, MemoryStore, Store, StoreError, WorldInfo,
};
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
    frag.extend_from_slice(&0x0Au16.to_le_bytes()); // group = SmartBox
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

/// One fragment of a message, header included.
fn fragment(sequence: u32, count: u16, index: u16, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&sequence.to_le_bytes());
    v.extend_from_slice(&0x8000_0000u32.to_le_bytes()); // id
    v.extend_from_slice(&count.to_le_bytes());
    v.extend_from_slice(&((16 + data.len()) as u16).to_le_bytes()); // size
    v.extend_from_slice(&index.to_le_bytes());
    v.extend_from_slice(&3u16.to_le_bytes()); // group = Weenie
    v.extend_from_slice(data);
    v
}

/// A packet with `body` after its header. `flags` must match `body`.
fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&2u32.to_le_bytes()); // sequence
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&[0; 8]); // checksum, id, time
    v.extend_from_slice(&(body.len() as u16).to_le_bytes()); // size
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

/// A whole Communication_Talk message, opcode included.
fn talk_message(text: &str) -> Vec<u8> {
    let mut v = 0xF7B1u32.to_le_bytes().to_vec();
    v.extend_from_slice(&ordered_game_action_payload(0x0015, string_bytes(text)));
    v
}

fn ordered_game_action_payload(action_opcode: u32, action_data: Vec<u8>) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&0u32.to_le_bytes()); // sequence
    v.extend_from_slice(&action_opcode.to_le_bytes());
    v.extend_from_slice(&action_data);
    v
}

fn chargen_payload_with_setup(
    account: &str,
    name: &str,
    heritage_group: u32,
    gender: u32,
) -> Vec<u8> {
    // ACE-format payload with an explicit heritage/gender selection.
    let mut payload = string_bytes(account);
    payload.extend_from_slice(&1u32.to_le_bytes()); // one
    payload.extend_from_slice(&heritage_group.to_le_bytes());
    payload.extend_from_slice(&gender.to_le_bytes());
    for _ in 0..14 {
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
    store: Arc<dyn Store>,
    logs: Arc<Mutex<Vec<String>>>,
}

impl TestConn {
    fn new() -> Self {
        Self::with_store(Arc::new(MemoryStore::new()))
    }

    fn with_store(store: Arc<dyn Store>) -> Self {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let logs2 = logs.clone();
        Self {
            conn: Connection::new(
                || 1_700_000_000.0,
                move |msg| logs2.lock().unwrap().push(msg.to_string()),
                store.clone(),
            ),
            store,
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

/// Add a character to an account that exists, and return its ID.
async fn add_character(store: &dyn Store, account: &str, name: &str) -> u32 {
    let setup = CharacterSetup::default();
    match store.add_character(account, name, setup, 0.0).await {
        Ok(AddCharacter::Added(id)) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

/// Log in to an account that has a character.
async fn log_in(conn: &mut TestConn, account: &str) -> Vec<Vec<u8>> {
    let replies = conn.handle(&login_request_datagram(account, "pw")).await;
    let characters = conn.store.list_characters(account).await.unwrap();
    if characters.is_empty() {
        add_character(&*conn.store, account, "Hero").await;
    }
    replies
}

/// Perform the full handshake: login request -> connect request ->
/// connect response -> initial TimeSync + DDD interrogation -> DDD response.
/// The account has a character called Hero, unless it already had others.
async fn complete_handshake(conn: &mut TestConn, account: &str) {
    log_in(conn, account).await;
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
        19,
        "expected world-entry events + player object + position + experience updates"
    );
}

// ---------- tests ----------

#[tokio::test]
async fn full_login_flow() {
    let mut t = TestConn::new();
    let replies = log_in(&mut t, "flow-alice").await;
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
        "both roster fragments are UIQueue (0x9)"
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
        vec![
            0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0,
            0xF7B0, 0xF7E0, 0x2CD, 0xF746, 0xF745, 0xF748, 0x2CF, 0x2CF
        ],
        "character info + chat + CreatePlayer/Object + Position + experience"
    );
}

#[tokio::test]
async fn login_messages_keep_their_group_wire_values() {
    let mut t = TestConn::new();
    log_in(&mut t, "flow-groups").await;
    let mut replies = t.handle(&connect_response_datagram(1)).await.split_off(1); // skip TimeSync
    replies.extend(t.handle(&c2s_fragment(0xF7E6, &[])).await.split_off(1)); // skip ACK
    replies.extend(t.handle(&c2s_fragment(0xF7C8, &[])).await);
    replies.extend(
        t.handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(1, "flow-groups"),
        ))
        .await,
    );

    let mut groups: Vec<(u32, u16)> = replies
        .iter()
        .flat_map(|datagram| fragment_summaries(datagram))
        .map(|(_, opcode, _, _, group)| (opcode, group))
        .collect();
    groups.dedup();
    assert_eq!(
        groups,
        vec![
            (0xF7E5, 0x5), // DDDInterrogation
            (0xF658, 0x9), // CharacterList
            (0xF7E1, 0x9), // LoginWorldInfo
            (0xF7EA, 0x5), // DDDOnEndDDD
            (0xF7DF, 0x9), // EnterGameServerReady
            (0xF7B0, 0x9), // OrderedGameEvent
            (0xF7E0, 0x9), // TextboxString
            (0x02CD, 0x9), // PrivateUpdateInt
            (0xF746, 0xA), // CreatePlayer
            (0xF745, 0xA), // ItemCreateObject
            (0xF748, 0xA), // PositionEvent
            (0x02CF, 0xA), // PrivateUpdateInt64
        ]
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

    let movement_packet = replies
        .iter()
        .find(|d| {
            protocol::parse_fragment(d)
                .map(|(_, op, _)| op == 0xF619)
                .unwrap_or(false)
        })
        .expect("PositionAndMovementEvent reply");
    let payload = protocol::parse_fragment(movement_packet).unwrap().2;
    assert_eq!(payload.len(), 64);
    assert_eq!(
        u16::from_le_bytes(payload[40..42].try_into().unwrap()),
        1,
        "teleport PositionPack instance sequence"
    );
    assert_eq!(&payload[54..56], &[0, 0], "movement type + option flags");
    assert_eq!(&payload[56..58], &0x3Du16.to_le_bytes(), "NonCombat stance");
    assert_eq!(&payload[58..62], &0u32.to_le_bytes(), "empty motion state");
    assert_eq!(&payload[62..64], &[0, 0], "DWORD alignment padding");

    // The manually encoded tail must round-trip through the protocol reader
    // (the pinned asheron-rs writer emits a u32 MovementType and is malformed).
    let mut cursor = std::io::Cursor::new(&payload[48..]);
    let movement = asheron_rs::types::MovementData::read(&mut cursor).unwrap();
    assert_eq!(cursor.position(), 16);
    match movement {
        asheron_rs::types::MovementData::Type0(movement) => {
            assert_eq!(movement.object_movement_sequence, 1);
            assert_eq!(movement.object_server_control_sequence, 1);
            assert_eq!(movement.autonomous, 0);
            assert_eq!(movement.stance, asheron_rs::enums::StanceMode::NonCombat);
            assert_eq!(movement.state.flags, 0);
            assert!(movement.state.commands.is_empty());
        }
        other => panic!("expected Type0 movement, got {other:?}"),
    }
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
        .await; // creates account
    t.handle(&connect_response_datagram(1)).await; // -> roster + DDD interrogation
    t.handle(&c2s_fragment(0xF7E6, &[])).await; // DDD response

    let replies = t
        .handle(&c2s_fragment(
            0xF656,
            &chargen_payload("flow-created", "Testling"),
        ))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![0xF643, 0xF658],
        "verification response + roster re-sent"
    );

    t.handle(&c2s_fragment(0xF7C8, &[])).await; // EnterWorldRequest -> ready

    // Entering the world as the new character resolves its name.
    let replies = t
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(1, "flow-created"),
        ))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![
            0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0,
            0xF7B0, 0xF7E0, 0x2CD, 0xF746, 0xF745, 0xF748, 0x2CF, 0x2CF
        ]
    );
}

#[tokio::test]
async fn character_creation_setup_reaches_world_entry() {
    let mut t = TestConn::new();
    let account = "flow-appearance";
    t.handle(&login_request_datagram(account, "pw")).await;
    t.handle(&connect_response_datagram(1)).await;
    t.handle(&c2s_fragment(0xF7E6, &[])).await;

    // Create a Shadowbound female: setup 0x02001970 instead of the default.
    let replies = t
        .handle(&c2s_fragment(
            0xF656,
            &chargen_payload_with_setup(account, "Shade", 5, 2),
        ))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![0xF643, 0xF658],
        "verification response + roster re-sent"
    );
    assert!(t.log_contains("setup=0x02001970"));

    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let replies = t
        .handle(&c2s_fragment(0xF657, &enter_world_payload(1, account)))
        .await;

    use asheron_rs::readers::ACDataType;
    let create_obj = replies
        .iter()
        .find_map(|datagram| {
            protocol::parse_fragment(datagram)
                .and_then(|(_, opcode, payload)| (opcode == 0xF745).then_some(payload))
        })
        .expect("player ItemCreateObject at world entry");
    let mut cursor = std::io::Cursor::new(create_obj);
    let obj = asheron_rs::messages::s2c::ItemCreateObject::read(&mut cursor).unwrap();
    assert_eq!(obj.object_id.0, 1);
    assert_eq!(obj.weenie_description.name, "Shade");
    assert_eq!(
        obj.physics_description.setup_id,
        Some(asheron_rs::types::DataId(0x0200_1970)),
        "world object setup must match character creation heritage/gender"
    );

    let desc_payload = replies
        .iter()
        .find_map(|datagram| {
            let (_, opcode, payload) = protocol::parse_fragment(datagram)?;
            if opcode != 0xF7B0 || payload.len() < 12 {
                return None;
            }
            let event = u32::from_le_bytes(payload[8..12].try_into().ok()?);
            (event == 0x13).then_some(payload)
        })
        .expect("Login_PlayerDescription at world entry");
    let mut wire = 0xF7B0u32.to_le_bytes().to_vec();
    wire.extend_from_slice(&desc_payload);
    let mut cursor = std::io::Cursor::new(wire);
    match asheron_rs::message::S2CMessage::read(&mut cursor).unwrap() {
        asheron_rs::message::S2CMessage::OrderedGameEvent { event, .. } => match *event {
            asheron_rs::message::GameEventMessage::LoginPlayerDescription(desc) => {
                use asheron_rs::enums::PropertyInt;
                let ints = desc.base_qualities.int_properties.unwrap();
                assert_eq!(ints.table.get(&PropertyInt::HeritageGroup), Some(&5));
                assert_eq!(ints.table.get(&PropertyInt::Gender), Some(&2));
            }
            other => panic!("expected PlayerDescription, got {other:?}"),
        },
        other => panic!("expected OrderedGameEvent, got {other:?}"),
    }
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
    log_in(&mut t, "flow-early").await;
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
        vec![
            0xF7E1, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0,
            0xF7B0, 0xF7B0, 0xF7E0, 0x2CD, 0xF746, 0xF745, 0xF748, 0x2CF, 0x2CF
        ],
        "deferred WorldInfo + world-entry events + CreatePlayer/Object + Position + experience"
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

    let replies = t.handle(&c2s_fragment(0xF7E3, &[])).await; // DDD_RequestDataMessage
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

/// A login request of a type that doesn't come with a password.
fn login_without_password(login_type: u32, account: &str) -> Vec<u8> {
    let mut body = string_bytes("1802");
    body.extend_from_slice(&0u32.to_le_bytes()); // length
    body.extend_from_slice(&login_type.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // flags
    body.extend_from_slice(&0u32.to_le_bytes()); // timestamp
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&string_bytes("")); // account to log in as
    packet(0x0001_0000, &body)
}

#[tokio::test]
async fn logins_without_a_password_are_refused() {
    use asheron_rs::enums::CharacterErrorType::{self, AccountInvalid, ServerCrash};

    // Launchers and server lists check that servers are up by logging in as
    // this account. Some use login type 0, and others 1.
    let ping = "acservertracker:jj9h26hcsggc";
    for (login_type, account, reason) in [
        (0, ping, ServerCrash),
        (1, ping, ServerCrash),
        (1, "flow-no-password", AccountInvalid),
    ] {
        let store = Arc::new(MemoryStore::new());
        let mut t = TestConn::with_store(store.clone());
        let replies = t.handle(&login_without_password(login_type, account)).await;
        assert_eq!(replies.len(), 2, "ConnectRequest and the error");
        let flags = u32::from_le_bytes(replies[0][4..8].try_into().unwrap());
        assert_eq!(flags, 0x0004_0000, "ConnectRequest");
        let (_, opcode, payload) = protocol::parse_fragment(&replies[1]).expect("an error");
        assert_eq!(opcode, 0xF659, "Character_CharacterError");
        let sent = u32::from_le_bytes(payload[..4].try_into().unwrap());
        assert_eq!(
            CharacterErrorType::try_from(sent).unwrap(),
            reason,
            "{account}"
        );

        assert!(store.get_account(account).await.unwrap().is_none());
        let replies = t.handle(&connect_response_datagram(1)).await;
        assert!(replies.is_empty(), "not logged in");
    }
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

#[tokio::test]
async fn world_entry_sends_character_info_chat_channels_and_player_object() {
    use asheron_rs::messages::s2c::LoginLoginCharacterSet;
    use asheron_rs::readers::ACDataType;
    let mut t = TestConn::new();
    log_in(&mut t, "flow-world").await;
    t.handle(&connect_response_datagram(1)).await;
    let login = t.handle(&c2s_fragment(0xF7E6, &[])).await;
    // After the packet, fragment and opcode, up to the next fragment.
    let size = usize::from(u16::from_le_bytes([login[1][30], login[1][31]]));
    let mut roster = std::io::Cursor::new(&login[1][40..20 + size]);
    let roster = LoginLoginCharacterSet::read(&mut roster).unwrap();
    assert!(roster.use_turbine_chat, "chat channels are on");
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let replies = t
        .handle(&c2s_fragment(0xF657, &enter_world_payload(1, "flow-world")))
        .await;

    let fragments: Vec<(u32, Vec<u8>)> = replies
        .iter()
        .filter_map(|d| protocol::parse_fragment(d))
        .map(|(_, opcode, payload)| (opcode, payload))
        .collect();

    // OrderedGameEvent payloads: object_id, sequence, event opcode, body.
    let mut events: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    for (opcode, payload) in &fragments {
        if *opcode != 0xF7B0 {
            continue;
        }
        let object_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
        let sequence = u32::from_le_bytes(payload[4..8].try_into().unwrap());
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        assert_eq!(object_id, 1);
        events.push((event, sequence, payload[12..].to_vec()));
    }
    let event_opcodes: Vec<u32> = events.iter().map(|(op, _, _)| *op).collect();
    assert_eq!(
        event_opcodes,
        vec![
            0x13, 0x29, 0x21, 0x28A, 0x28B, 0x295, 0x28B, 0x295, 0x28B, 0x295, 0x28B, 0x295
        ],
        "PlayerDescription, title table, friends, chat enabled + channel joins"
    );
    assert_eq!(
        events.iter().map(|(_, seq, _)| *seq).collect::<Vec<_>>(),
        (1..=12).collect::<Vec<_>>()
    );

    // Retail GameEventCharacterTitle payload carries a version prefix (pcap).
    assert_eq!(
        events[1].2,
        [1u32, 1, 1, 1].map(u32::to_le_bytes).concat(),
        "CharacterTitleTable version=1, display title=1, count=1, title 1"
    );

    // WeenieError(TurbineChatIsEnabled) and channel tracker payloads.
    assert_eq!(events[3].2, 0x051Du32.to_le_bytes());
    for (i, channel) in ["General", "Trade", "LFG", "Roleplay"].iter().enumerate() {
        let (_, _, joined) = &events[4 + i * 2];
        assert_eq!(&joined[..4], &0x051Bu32.to_le_bytes());
        assert!(
            joined[4..]
                .windows(channel.len())
                .any(|w| w == channel.as_bytes()),
            "channel join mentions {channel}"
        );
        let (_, _, tracker) = &events[5 + i * 2];
        let ids: Vec<u32> = tracker
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        assert_eq!(ids, vec![0, 2, 3, 4, 5, 10, 0, 7, 8, 9]);
    }

    // PlayerDescription parses through asheron-rs and carries the character.
    use asheron_rs::message::{GameEventMessage, S2CMessage};
    let desc_payload = &events[0].2;
    let mut wire = 0xF7B0u32.to_le_bytes().to_vec();
    wire.extend_from_slice(&1u32.to_le_bytes()); // object_id
    wire.extend_from_slice(&1u32.to_le_bytes()); // sequence
    wire.extend_from_slice(&0x0013u32.to_le_bytes());
    wire.extend_from_slice(desc_payload);
    let mut cursor = std::io::Cursor::new(wire);
    match S2CMessage::read(&mut cursor).unwrap() {
        S2CMessage::OrderedGameEvent { event, .. } => match *event {
            GameEventMessage::LoginPlayerDescription(desc) => {
                use asheron_rs::enums::{PropertyInt, PropertyString, WeenieType};
                assert_eq!(desc.base_qualities.weenie_type, WeenieType::Creature);
                let strings = desc.base_qualities.string_properties.unwrap();
                assert_eq!(
                    strings.table.get(&PropertyString::Name).map(String::as_str),
                    Some("Hero")
                );
                let ints = desc.base_qualities.int_properties.unwrap();
                assert_eq!(ints.table.get(&PropertyInt::Level), Some(&2));
                let attributes = desc.qualities.attributes.unwrap();
                assert_eq!(attributes.flags, 0x1ff);
                assert_eq!(attributes.strength.unwrap().innate_points, 10);
                assert_eq!(attributes.health.unwrap().current, 50);
                assert_eq!(
                    desc.player_module.option_flags,
                    Some(0xF00),
                    "listens to General, Trade, LFG and Roleplay"
                );
            }
            other => panic!("expected PlayerDescription, got {other:?}"),
        },
        other => panic!("expected OrderedGameEvent, got {other:?}"),
    }

    // Player create object parses through asheron-rs.
    let create_obj = fragments
        .iter()
        .find(|(op, _)| *op == 0xF745)
        .expect("ItemCreateObject reply");
    let mut cursor = std::io::Cursor::new(create_obj.1.as_slice());
    let obj: asheron_rs::messages::s2c::ItemCreateObject =
        asheron_rs::messages::s2c::ItemCreateObject::read(&mut cursor).unwrap();
    assert_eq!(cursor.position() as usize, create_obj.1.len());
    assert_eq!(obj.object_id.0, 1);
    assert_eq!(obj.weenie_description.name, "Hero");
    assert!(
        obj.weenie_description
            .behavior
            .contains(asheron_rs::enums::ObjectDescriptionFlag::PLAYER)
    );
    assert_eq!(
        obj.physics_description.position.unwrap().landcell.0,
        0xEDEE_0025
    );
    assert_eq!(obj.physics_description.object_instance_sequence, 1);

    // Movement position packet carries the same valid landcell in PositionPack.
    let position_packet = replies
        .iter()
        .find(|d| {
            protocol::parse_fragment(d)
                .map(|(_, op, _)| op == 0xF748)
                .unwrap_or(false)
        })
        .expect("MovementPositionEvent reply");
    let payload = protocol::parse_fragment(position_packet).unwrap().2;
    assert_eq!(&payload[4..8], &0x4u32.to_le_bytes(), "grounded flag");
    assert_eq!(&payload[8..12], &0xEDEE_0025u32.to_le_bytes());
    assert_eq!(
        u16::from_le_bytes(payload[40..42].try_into().unwrap()),
        obj.physics_description.object_instance_sequence,
        "PositionPack instance sequence must match ItemCreateObject"
    );
}

// ---------- fragments ----------

const BLOB_FRAGMENTS: u32 = 0x4;
const TIME_SYNC: u32 = 0x0100_0000;

/// Whether each reply echoes the matching text, with none left over.
fn echoes(replies: &[Vec<u8>], texts: &[&str]) -> bool {
    replies.len() == texts.len()
        && replies.iter().zip(texts).all(|(reply, text)| {
            reply
                .windows(text.len())
                .any(|window| window == text.as_bytes())
        })
}

/// Retail clients split long messages, and often sent the pieces out of order.
#[tokio::test]
async fn split_message_is_handled_once_all_of_it_arrives() {
    let mut conn = TestConn::new();
    enter_world_ready(&mut conn, "split", 1).await;
    let text = "x".repeat(1000);
    let message = talk_message(&text);
    let pieces: Vec<&[u8]> = message.chunks(448).collect();
    assert_eq!(pieces.len(), 3);

    for index in [2, 0, 0] {
        let datagram = packet(
            BLOB_FRAGMENTS,
            &fragment(9, 3, index, pieces[index as usize]),
        );
        assert!(conn.handle(&datagram).await.is_empty());
    }
    let replies = conn
        .handle(&packet(BLOB_FRAGMENTS, &fragment(9, 3, 1, pieces[1])))
        .await;

    // The reply is just as long, so it's split too.
    assert_eq!(replies.len(), 3);
    assert!(replies.iter().all(|reply| reply.len() <= 20 + 464));
    let layout: Vec<_> = replies
        .iter()
        .flat_map(|reply| fragment_summaries(reply))
        .map(|(sequence, _, count, index, _)| (sequence, count, index))
        .collect();
    let sequence = layout[0].0;
    assert_eq!(
        layout,
        [(sequence, 3, 0), (sequence, 3, 1), (sequence, 3, 2)]
    );
    let echoed: Vec<u8> = replies.iter().flat_map(|r| r[36..].to_vec()).collect();
    assert!(echoes(&[echoed], &[&text]));
}

/// Retail clients put several messages in one packet when they had them.
#[tokio::test]
async fn every_message_in_a_packet_is_handled() {
    let mut conn = TestConn::new();
    enter_world_ready(&mut conn, "bundle", 1).await;
    let mut body = fragment(9, 1, 0, &talk_message("first words"));
    body.extend_from_slice(&fragment(10, 1, 0, &talk_message("second words")));

    let replies = conn.handle(&packet(BLOB_FRAGMENTS, &body)).await;

    assert!(echoes(&replies, &["first words", "second words"]));
}

#[tokio::test]
async fn message_in_a_time_sync_packet_is_handled() {
    let mut conn = TestConn::new();
    enter_world_ready(&mut conn, "timesync", 1).await;
    let mut body = 1234.5f64.to_le_bytes().to_vec();
    body.extend_from_slice(&fragment(9, 1, 0, &talk_message("on time")));

    let replies = conn
        .handle(&packet(BLOB_FRAGMENTS | TIME_SYNC, &body))
        .await;

    assert!(echoes(&replies, &["on time"]));
}

#[tokio::test]
async fn cannot_enter_the_world_as_another_accounts_character() {
    let store = Arc::new(MemoryStore::new());
    store.create_account("flow-owner", "pw", 0.0).await.unwrap();
    let theirs = add_character(&*store, "flow-owner", "Theirs").await;

    let mut t = TestConn::with_store(store.clone());
    complete_handshake(&mut t, "flow-thief").await;
    t.handle(&c2s_fragment(0xF7C8, &[])).await; // Login_SendEnterWorldRequest
    let replies = t
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(theirs, "flow-owner"),
        ))
        .await;
    assert_eq!(t.codes(&replies), vec![0xF659], "Character_CharacterError");
    assert!(store.get_stats(theirs).await.unwrap().is_none());

    // The client can still pick one of its own.
    let own = store.list_characters("flow-thief").await.unwrap()[0].id;
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    t.handle(&c2s_fragment(
        0xF657,
        &enter_world_payload(own, "flow-thief"),
    ))
    .await;
    assert!(store.get_stats(own).await.unwrap().is_some());
}

#[tokio::test]
async fn cannot_create_characters_on_another_account() {
    let store = Arc::new(MemoryStore::new());
    store.create_account("flow-owner", "pw", 0.0).await.unwrap();
    let create = c2s_fragment(0xF656, &chargen_payload("flow-owner", "Intruder"));

    let mut without_login = TestConn::with_store(store.clone());
    assert!(without_login.handle(&create).await.is_empty());

    let mut other_account = TestConn::with_store(store.clone());
    complete_handshake(&mut other_account, "flow-other").await;
    other_account.handle(&create).await;

    // Naming the other account when entering the world doesn't help.
    let own = store.list_characters("flow-other").await.unwrap()[0].id;
    let enter = enter_world_payload(own, "flow-owner");
    other_account.handle(&c2s_fragment(0xF7C8, &[])).await;
    other_account.handle(&c2s_fragment(0xF657, &enter)).await;
    other_account.handle(&create).await;

    let characters = store.list_characters("flow-owner").await.unwrap();
    assert!(characters.is_empty(), "{characters:?}");
}

type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

/// A store that can be made to fail when loading stats or finding someone.
#[derive(Default)]
struct FlakyStore {
    inner: MemoryStore,
    failing: AtomicBool,
}

impl Store for FlakyStore {
    fn get_stats(&self, id: u32) -> StoreFuture<'_, Option<CharacterStats>> {
        if self.failing.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.inner.get_stats(id)
    }

    fn save_stats<'a>(&'a self, id: u32, stats: &'a CharacterStats) -> StoreFuture<'a, ()> {
        self.inner.save_stats(id, stats)
    }

    fn replace_stats<'a>(
        &'a self,
        id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> StoreFuture<'a, bool> {
        self.inner.replace_stats(id, old, new)
    }

    fn get_account<'a>(&'a self, name: &'a str) -> StoreFuture<'a, Option<AccountRecord>> {
        self.inner.get_account(name)
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password: &'a str,
        created_at: f64,
    ) -> StoreFuture<'a, ()> {
        self.inner.create_account(name, password, created_at)
    }

    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
    ) -> StoreFuture<'a, AddCharacter> {
        self.inner.add_character(account, name, setup, created_at)
    }

    fn list_characters<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Vec<CharacterRecord>> {
        self.inner.list_characters(account)
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> StoreFuture<'a, Option<CharacterRecord>> {
        if self.failing.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.inner.find_character(key)
    }

    fn add_time_played(&self, id: u32, seconds: u32) -> StoreFuture<'_, u32> {
        self.inner.add_time_played(id, seconds)
    }

    fn list_friends(&self, id: u32) -> StoreFuture<'_, Vec<FriendRecord>> {
        self.inner.list_friends(id)
    }

    fn add_friend<'a>(
        &'a self,
        id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> StoreFuture<'a, AddFriend> {
        self.inner.add_friend(id, friend, limit)
    }

    fn remove_friend(&self, id: u32, friend: u32) -> StoreFuture<'_, ()> {
        self.inner.remove_friend(id, friend)
    }

    fn clear_friends(&self, id: u32) -> StoreFuture<'_, ()> {
        self.inner.clear_friends(id)
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        delete_at: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.delete_character(account, id, delete_at)
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        now: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.restore_character(account, id, now)
    }

    fn remove_deleted(&self, now: f64) -> StoreFuture<'_, Vec<u32>> {
        self.inner.remove_deleted(now)
    }

    fn allegiance_members(&self) -> StoreFuture<'_, Vec<MemberRecord>> {
        self.inner.allegiance_members()
    }

    fn swear(&self, vassal: u32, patron: u32, now: f64) -> StoreFuture<'_, bool> {
        self.inner.swear(vassal, patron, now)
    }

    fn allegiance_charters(&self) -> StoreFuture<'_, Vec<(u32, Charter)>> {
        self.inner.allegiance_charters()
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> StoreFuture<'a, bool> {
        self.inner.change_allegiance(monarch, charter, ended)
    }

    fn break_oath(&self, vassal: u32, patron: u32) -> StoreFuture<'_, bool> {
        self.inner.break_oath(vassal, patron)
    }

    fn world_info(&self) -> StoreFuture<'_, WorldInfo> {
        self.inner.world_info()
    }

    fn get_role<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Role> {
        self.inner.get_role(account)
    }

    fn get_sanctions<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Sanctions> {
        self.inner.get_sanctions(account)
    }

    fn moderate<'a>(&'a self, record: &'a Record) -> StoreFuture<'a, ()> {
        self.inner.moderate(record)
    }

    fn add_report<'a>(&'a self, report: &'a Report) -> StoreFuture<'a, ()> {
        self.inner.add_report(report)
    }

    fn recent_reports(&self) -> StoreFuture<'_, Vec<Report>> {
        self.inner.recent_reports()
    }
}

#[tokio::test]
async fn failing_to_load_stats_does_not_overwrite_them() {
    let store = Arc::new(FlakyStore::default());
    let mut t = TestConn::with_store(store.clone());
    enter_world_ready(&mut t, "flow-flaky", 1).await;
    let saved = store.inner.get_stats(1).await.unwrap();
    assert!(saved.is_some());

    store.failing.store(true, Ordering::Relaxed);

    // Training an attribute (0x45) and a vital (0x44).
    let mut train = 1u32.to_le_bytes().to_vec();
    train.extend_from_slice(&100u32.to_le_bytes());
    for action in [0x45, 0x44] {
        let payload = ordered_game_action_payload(action, train.clone());
        let replies = t.handle(&c2s_fragment(0xF7B1, &payload)).await;
        assert!(replies.is_empty());
        assert_eq!(store.inner.get_stats(1).await.unwrap(), saved);
    }

    // Squelching someone who isn't here gets an answer.
    let mut squelch = [1u32, 99].map(u32::to_le_bytes).concat();
    squelch.extend_from_slice(&[0; 4]); // No name
    squelch.extend_from_slice(&1u32.to_le_bytes());
    let payload = ordered_game_action_payload(0x58, squelch);
    let replies = t.handle(&c2s_fragment(0xF7B1, &payload)).await;
    assert_eq!(t.codes(&replies), vec![0xF7E0]);
    assert_eq!(store.inner.get_stats(1).await.unwrap(), saved);

    // Entering the world.
    let mut t = TestConn::with_store(store.clone());
    complete_handshake(&mut t, "flow-flaky").await;
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let enter = c2s_fragment(0xF657, &enter_world_payload(1, "flow-flaky"));
    let replies = t.handle(&enter).await;
    assert_eq!(t.codes(&replies), vec![0xF659], "Character_CharacterError");
    assert_eq!(store.inner.get_stats(1).await.unwrap(), saved);

    // The client can try again.
    store.failing.store(false, Ordering::Relaxed);
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    assert_eq!(t.handle(&enter).await.len(), 19);
}

#[tokio::test]
async fn host_with_one_port_does_not_wait_for_the_connect_response() {
    let mut t = TestConn::new();
    t.conn = t.conn.without_world_port();

    let replies = t.handle(&login_request_datagram("flow-one", "pw")).await;
    assert_eq!(
        t.codes(&replies),
        vec![0, 0, 0xF7E5],
        "ConnectRequest + TimeSync + DDD interrogation"
    );
    let replies = t.handle(&c2s_fragment(0xF7E6, &[])).await;
    assert_eq!(replies.len(), 3, "ACK + roster/world + DDD_EndDDD");
}

/// Ask for a character and return the code that answers it.
async fn create_character(t: &mut TestConn, account: &str, name: &str) -> u32 {
    let create = c2s_fragment(0xF656, &chargen_payload(account, name));
    let replies = t.handle(&create).await;
    assert_eq!(t.codes(&replies)[0], 0xF643);
    let payload = t.payload_of(&replies[0]);
    u32::from_le_bytes(payload[..4].try_into().unwrap())
}

#[tokio::test]
async fn new_accounts_have_no_characters() {
    let store = Arc::new(MemoryStore::new());
    let mut t = TestConn::with_store(store.clone());
    t.handle(&login_request_datagram("flow-new", "pw")).await;
    assert!(store.get_account("flow-new").await.unwrap().is_some());
    assert_eq!(store.list_characters("flow-new").await.unwrap(), []);
}

#[tokio::test]
async fn characters_need_a_permitted_name_that_nobody_has() {
    const OK: u32 = 1;
    const NAME_IN_USE: u32 = 3;
    const NAME_BANNED: u32 = 4;
    let store = Arc::new(MemoryStore::new());
    let mut t = TestConn::with_store(store.clone());
    t.handle(&login_request_datagram("flow-names", "pw")).await;
    let mut other = TestConn::with_store(store.clone());
    other
        .handle(&login_request_datagram("flow-rival", "pw"))
        .await;

    for name in ["", "R2-D2", "+Admin", "Bob  Bold"] {
        assert_eq!(
            create_character(&mut t, "flow-names", name).await,
            NAME_BANNED,
            "{name:?}"
        );
    }
    assert_eq!(create_character(&mut t, "flow-names", "bob").await, OK);
    for (conn, account) in [(&mut t, "flow-names"), (&mut other, "flow-rival")] {
        assert_eq!(create_character(conn, account, "BOB").await, NAME_IN_USE);
    }

    let characters = store.list_characters("flow-names").await.unwrap();
    assert_eq!(characters.len(), 1);
    assert_eq!(characters[0].name, "Bob");
    assert_eq!(store.list_characters("flow-rival").await.unwrap(), []);
}

/// The players that appear and disappear in `replies`.
fn sightings(t: &TestConn, replies: &[Vec<u8>]) -> Vec<(u32, Option<String>)> {
    use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject};
    use asheron_rs::readers::ACDataType;
    let mut seen = Vec::new();
    for (datagram, opcode) in replies.iter().zip(t.codes(replies)) {
        let payload = t.payload_of(datagram);
        let mut cursor = std::io::Cursor::new(&payload[..]);
        if opcode == 0xF745 {
            let object = ItemCreateObject::read(&mut cursor).unwrap();
            seen.push((object.object_id.0, Some(object.weenie_description.name)));
        } else if opcode == 0xF747 {
            let object = ItemDeleteObject::read(&mut cursor).unwrap();
            assert_eq!(object.object_instance_sequence, 1, "as it was created");
            assert_eq!(cursor.position(), payload.len() as u64);
            seen.push((object.object_id.0, None));
        }
    }
    seen
}

#[tokio::test]
async fn players_see_who_enters_and_leaves_the_world() {
    let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
    let world = Arc::new(gromnie_server_core::world::World::new());
    let connect = || {
        let TestConn { conn, store, logs } = TestConn::with_store(store.clone());
        let conn = conn.with_world(world.clone());
        TestConn { conn, store, logs }
    };
    for (account, name) in [("flow-one", "Ari"), ("flow-two", "Bo")] {
        store.create_account(account, "pw", 0.0).await.unwrap();
        add_character(&*store, account, name).await;
    }
    let ari = (1, Some("Ari".to_string()));
    let bo = (2, Some("Bo".to_string()));

    let enter = async |t: &mut TestConn, account: &str, id: u32| {
        complete_handshake(t, account).await;
        t.handle(&c2s_fragment(0xF7C8, &[])).await;
        let enter = c2s_fragment(0xF657, &enter_world_payload(id, account));
        let replies = t.handle(&enter).await;
        sightings(t, &replies)
    };
    let (mut first, mut second) = (connect(), connect());
    assert_eq!(
        enter(&mut first, "flow-one", 1).await,
        std::slice::from_ref(&ari)
    );
    // First oneself, and then the others.
    assert_eq!(enter(&mut second, "flow-two", 2).await, [bo.clone(), ari]);
    let pushed = first.conn.next_push().await;
    assert_eq!(sightings(&first, &pushed), [bo]);

    drop(second);
    let pushed = first.conn.next_push().await;
    assert_eq!(sightings(&first, &pushed), [(2, None)]);
}
