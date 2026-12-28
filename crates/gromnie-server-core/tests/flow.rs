//! Integration tests for the AC login + game flow against the core
//! `Connection`. Each test gets a fresh in-memory `MemoryStore`, so tests
//! stay isolated and never depend on process-wide state.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use asheron_rs::enums::{
    HeritageGroup, NetAuthType, PacketHeaderFlags, SkillAdvancementClass, SkillId,
};
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::contracts::{ContractRecord, Tracked};
use gromnie_server_core::corpses::CorpseRecord;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::FixtureRecord;
use gromnie_server_core::hand_ins::HandIn;
use gromnie_server_core::items::books::{Page, PageChange};
use gromnie_server_core::items::deals::Deal;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::placements::PlacementRecord;
use gromnie_server_core::items::store::Moved;
use gromnie_server_core::items::{Definition, GroundRow, ItemRecord, Move, NewItem};
use gromnie_server_core::looks::clothing::ClothingTables;
use gromnie_server_core::looks::tables::LookTable;
use gromnie_server_core::moderation::{Record, Report, Role, Sanctions};
use gromnie_server_core::monsters::MonsterRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::ownership::{Access, OwnedHouse, Purchase, Rent, RentPayment};
use gromnie_server_core::passwords::Passwords;
use gromnie_server_core::portals::PortalRecord;
use gromnie_server_core::recipes::RecipeRecord;
use gromnie_server_core::rooms::Rooms;
use gromnie_server_core::spells::SpellRecord;
use gromnie_server_core::stamps::Stamp;
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, Charter, FriendRecord,
    MemberRecord, MemoryStore, Oath, PassedUp, Played, Store, StoreError, WorldInfo,
};
use gromnie_server_core::{Connection, protocol};

#[path = "common/messages.rs"]
mod messages;
use messages::messages;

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
    // Template, attributes, slot and class
    for value in [0u32, 10, 10, 10, 10, 10, 10, 0, 0] {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    payload.extend_from_slice(&55u32.to_le_bytes());
    payload.extend_from_slice(&[0; 55 * 4]); // No skills
    payload.extend_from_slice(&string_bytes(name));
    payload.extend_from_slice(&[0; 4 * 4]); // Town, admin, envoy, checksum
    payload
}

/// The ID of the first character on a new server.
const FIRST_ID: u32 = 0x5000_0001;

fn enter_world_payload(character_id: u32, account: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&character_id.to_le_bytes());
    v.extend_from_slice(&string_bytes(account));
    v
}

/// An Aluvian man.
fn chargen_payload(account: &str, name: &str) -> Vec<u8> {
    chargen_payload_with_setup(account, name, 1, 1)
}

// ---------- test harness ----------

struct TestConn {
    sealer: PacketSealer,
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
            sealer: PacketSealer::default(),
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
        let datagram = self.sealer.seal(datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        replies
    }

    /// Like `handle`, but with a plain checksum, as retail clients sent some.
    async fn handle_plain(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let datagram = PacketSealer::default().seal(datagram);
        self.conn.handle_datagram(&datagram).await
    }

    fn codes(&self, datagrams: &[Vec<u8>]) -> Vec<u32> {
        messages(datagrams)
            .into_iter()
            .map(|(opcode, _)| opcode)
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
        messages(&replies).len(),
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
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(FIRST_ID, "flow-alice"),
        ))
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
            &enter_world_payload(FIRST_ID, "flow-groups"),
        ))
        .await,
    );

    let mut groups: Vec<(u32, u16)> = replies
        .iter()
        .flat_map(|datagram| fragment_summaries(datagram))
        .filter(|(_, _, _, index, _)| *index == 0) // Only these have the opcode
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
            (0x02CF, 0x9), // PrivateUpdateInt64
        ]
    );
}

#[tokio::test]
async fn chat_echo_as_hearing_speech() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-chat", FIRST_ID).await;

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
    enter_world_ready(&mut t, "flow-emote", FIRST_ID).await;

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
    enter_world_ready(&mut t, "flow-souleemote", FIRST_ID).await;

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
    enter_world_ready(&mut t, "flow-teleport", FIRST_ID).await;

    let replies = t
        .handle(&c2s_fragment(
            0xF7B1,
            &ordered_game_action_payload(0x27, vec![]),
        ))
        .await;
    assert_eq!(t.codes(&replies), vec![0xF751, 0xF74B, 0xF748]);
    let teleport = t.payload_of(&replies[0]);
    assert_eq!(teleport, [1, 0, 0, 0], "teleport sequence");
    let state = t.payload_of(&replies[1]);
    assert_eq!(state[4..], [0x10, 0x44, 0x40, 0, 1, 0, 1, 0], "hidden");
    let position = t.payload_of(&replies[2]);
    let sequences: Vec<u16> = position[40..]
        .chunks(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect();
    assert_eq!(
        sequences,
        [1, 1, 1, 0],
        "instance, position, teleport and force position"
    );
}

#[tokio::test]
async fn unknown_game_action_is_logged() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-unknown", FIRST_ID).await;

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
            &enter_world_payload(FIRST_ID, "flow-created"),
        ))
        .await;
    assert_eq!(
        t.codes(&replies),
        vec![
            0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0,
            0xF7B0, 0xF7E0, 0x2CD, 0xF746, 0xF745, 0xF748, 0xF745, 0xF745, 0xF745, 0xF745, 0x2CF,
            0x2CF
        ]
    );
    let has_token = messages(&replies).iter().any(|(opcode, payload)| {
        *opcode == asheron_rs::enums::S2CMessage::ItemCreateObject as u32
            && payload.windows(16).any(|name| name == b"Pathwarden Token")
    });
    assert!(has_token, "one of the starting items");
}

/// Create a character of this heritage with these skills. Returns the class and amount of
/// what it has besides what everyone starts with.
async fn starting_gear(heritage: u32, skills: &[SkillId]) -> Vec<(u32, u32)> {
    let store = Arc::new(MemoryStore::new());
    let mut t = TestConn::with_store(store.clone());
    t.handle(&login_request_datagram("flow-gear", "pw")).await;
    t.handle(&connect_response_datagram(1)).await;
    let name = "Novice";
    let mut payload = chargen_payload_with_setup("flow-gear", name, heritage, 1);
    let first = payload.len() - string_bytes(name).len() - 4 * 4 - 55 * 4;
    for skill in skills {
        let at = first + 4 * skill.clone() as usize;
        let trained = SkillAdvancementClass::Trained as u32;
        payload[at..at + 4].copy_from_slice(&trained.to_le_bytes());
    }
    let replies = t.handle(&c2s_fragment(0xF656, &payload)).await;
    assert_eq!(t.codes(&replies), [0xF643, 0xF658]);
    let items = store.list_items(FIRST_ID).await.unwrap();
    let mut items: Vec<_> = items.iter().map(|it| (it.class, it.amount)).collect();
    let everyones = [(258, 5), (259, 5), (273, 100), (33613, 1)];
    assert_eq!(items[..4], everyones);
    items.split_off(4)
}

/// As in ACE's `starterGear.json`. Retail's new characters had as many scarabs and tapers
/// for one school.
#[tokio::test]
async fn new_mages_start_with_what_their_spells_need() {
    let gear = starting_gear(1, &[SkillId::LifeMagic, SkillId::WarMagic]).await;
    // A wand, both foci, scarabs and tapers
    let expected = [(12748, 1), (15270, 1), (691, 10), (20631, 50), (15271, 1)];
    assert_eq!(gear, expected);
}

/// As in ACE's `starterGear.json`. In the captures, 75 characters of nine heritages had a
/// training weapon, and always this one. None was Umbraen (`Shadowbound`) or Penumbraen.
#[tokio::test]
async fn new_archers_start_with_the_weapon_of_their_heritage() {
    let bow = vec![(12741, 1), (31717, 250)];
    let crossbow = vec![(12749, 1), (31716, 250)];
    let atlatl = vec![(12746, 1), (31715, 250)];
    let archer = [SkillId::MissleWeapons];
    for (heritage, gear) in [
        (HeritageGroup::Aluvian, bow.clone()),
        (HeritageGroup::Sho, bow.clone()),
        (HeritageGroup::Empyrean, bow),
        (HeritageGroup::Viamontian, crossbow.clone()),
        (HeritageGroup::Shadowbound, crossbow.clone()),
        (HeritageGroup::Gearknight, crossbow.clone()),
        (HeritageGroup::Penumbraen, crossbow),
        (HeritageGroup::Gharundim, atlatl.clone()),
        (HeritageGroup::Tumerok, atlatl.clone()),
        (HeritageGroup::Lugian, atlatl.clone()),
        (HeritageGroup::Undead, atlatl),
    ] {
        assert_eq!(starting_gear(heritage as u32, &archer).await, gear);
    }
    assert_eq!(starting_gear(1, &[]).await, []);
}

/// As in ACE's `starterGear.json`: a Training Spadone, whatever the heritage.
#[tokio::test]
async fn those_who_fight_with_two_hands_start_with_a_weapon_for_that() {
    for heritage in [HeritageGroup::Aluvian, HeritageGroup::Undead] {
        let gear = starting_gear(heritage as u32, &[SkillId::TwoHandedCombat]).await;
        assert_eq!(gear, [(41512, 1)]);
    }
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
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(FIRST_ID, account),
        ))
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
    assert_eq!(obj.object_id.0, FIRST_ID);
    assert_eq!(obj.weenie_description.name, "Shade");
    assert_eq!(
        obj.physics_description.setup_id,
        Some(asheron_rs::types::DataId(0x0200_1970)),
        "world object setup must match character creation heritage/gender"
    );

    let desc_payload = messages(&replies)
        .into_iter()
        .find_map(|(opcode, payload)| {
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
    assert_eq!(ack.ack_sequence, Some(3), "ack carries the client sequence");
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
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(FIRST_ID, "flow-early"),
        ))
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
async fn ack_pings_get_no_reply() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-ack-ping", FIRST_ID).await;

    // ACK_SEQUENCE (0x4000), no fragments, with acked sequence in the body.
    let mut ping = plain_header(4, 0x0000_4000, 4);
    ping.extend_from_slice(&3u32.to_le_bytes());
    assert!(t.handle_plain(&ping).await.is_empty());
    assert!(!t.log_contains("ACK received"), "anyone can send those");
    assert!(t.handle(&ping).await.is_empty());
    assert!(t.log_contains("ACK received"));
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
    assert!(!t.log_contains("DROPPED"));
}

#[tokio::test]
async fn disconnects_are_logged_and_get_no_reply() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-disconnect", FIRST_ID).await;

    let datagram = plain_header(4, 0x0000_8000, 0); // DISCONNECT
    assert!(t.handle_plain(&datagram).await.is_empty());
    assert!(t.log_contains("DISCONNECT received, but it isn't encrypted"));
    assert!(!t.conn.is_over());
    assert!(t.handle(&datagram).await.is_empty());
    let logs = t.logs.lock().unwrap().clone();
    assert!(logs.iter().any(|line| line == "DISCONNECT received"));
    assert!(t.conn.is_over());
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
}

/// The client harness waits for this before it types anything.
#[tokio::test]
async fn a_client_that_has_loaded_the_world_is_logged() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-loaded", FIRST_ID).await;
    assert!(!t.log_contains("WORLD_LOADED"));

    let loaded = asheron_rs::enums::GameAction::CharacterLoginCompleteNotification as u32;
    let action = [1u32.to_le_bytes(), loaded.to_le_bytes()].concat();
    t.handle(&c2s_fragment(0xF7B1, &action)).await;
    assert!(t.log_contains("WORLD_LOADED account=flow-loaded "));
}

#[tokio::test]
async fn unhandled_c2s_is_logged_not_crashing() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-unhandled", FIRST_ID).await;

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

    // A fresh connection with a wrong password doesn't get into a session.
    let mut b = TestConn::with_store(store.clone());
    b.handle(&login_request_datagram("flow-pw", "wrong-pw"))
        .await;
    assert!(b.log_contains("LOGIN_FAILED"));
    assert!(!b.log_contains("LOGIN_REQUEST"));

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
    enter_world_ready(&mut t, "flow-welcome", FIRST_ID).await;
    assert!(t.log_contains("WELCOME_EXPERIENCE"));
    assert!(t.log_contains("total=1000"));
    assert!(t.log_contains("level=2"), "1000 welcome XP -> level 2");
}

/// Ask to put experience into an attribute (0x45) or a vital (0x44). Returns
/// the opcodes and payloads of the replies.
async fn raise(t: &mut TestConn, action: u32, id: u32, amount: u32) -> Vec<(u32, Vec<u8>)> {
    let data = [id, amount].map(u32::to_le_bytes).concat();
    let payload = ordered_game_action_payload(action, data);
    let replies = t.handle(&c2s_fragment(0xF7B1, &payload)).await;
    let codes = t.codes(&replies);
    let payloads = replies.iter().map(|reply| t.payload_of(reply));
    codes.into_iter().zip(payloads).collect()
}

/// QualitiesPrivateUpdateInt64 with the experience that's left.
fn experience_left(sequence: u8, left: i64) -> (u32, Vec<u8>) {
    let payload = [&[sequence][..], &2u32.to_le_bytes(), &left.to_le_bytes()].concat();
    (0x2CF, payload)
}

/// An update of an attribute or a vital, with its number, ranks, innate points,
/// experience, and what a vital is at now.
fn raised(opcode: u32, sequence: u8, values: &[u32]) -> (u32, Vec<u8>) {
    let values = values.iter().flat_map(|value| value.to_le_bytes());
    (opcode, [sequence].into_iter().chain(values).collect())
}

/// The sound of an advancement, by the player's character.
fn raise_sound() -> (u32, Vec<u8>) {
    let values = [FIRST_ID, 0x8B, 1f32.to_bits()];
    (0xF750, values.map(u32::to_le_bytes).concat())
}

/// The text of a line in the chat window about an advancement.
fn advancement((opcode, payload): &(u32, Vec<u8>)) -> &str {
    assert_eq!(*opcode, 0xF7E0);
    let length = usize::from(u16::from_le_bytes([payload[0], payload[1]]));
    assert_eq!(payload[payload.len() - 4..], 13u32.to_le_bytes());
    std::str::from_utf8(&payload[2..2 + length]).unwrap()
}

/// The amounts are those that the retail client asks for.
#[tokio::test]
async fn raising_an_attribute_costs_what_the_client_shows() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-attr", FIRST_ID).await;
    let seen = raise(&mut t, 0x45, 1, 110).await;
    assert_eq!(seen[0], experience_left(2, 890));
    assert_eq!(seen[1], raised(0x2E3, 1, &[1, 1, 10, 110]));
    assert_eq!(seen[2], raise_sound());
    assert_eq!(advancement(&seen[3]), "Your base Strength is now 11!");
    assert_eq!(seen.len(), 4);

    let seen = raise(&mut t, 0x45, 1, 167).await;
    assert_eq!(seen[0], experience_left(3, 723));
    assert_eq!(seen[1], raised(0x2E3, 2, &[1, 2, 10, 277]));
}

#[tokio::test]
async fn raising_a_vital_costs_what_the_client_shows() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-vital", FIRST_ID).await;
    let seen = raise(&mut t, 0x44, 1, 73).await;
    assert_eq!(seen[0], experience_left(2, 927));
    // Only the maximum is higher.
    assert_eq!(seen[1], raised(0x2E7, 1, &[1, 1, 50, 73, 50]));
    assert_eq!(seen[2], raise_sound());
    // Endurance adds 5.
    assert_eq!(advancement(&seen[3]), "Your base Maximum Health is now 56!");
    assert_eq!(seen.len(), 4);
}

/// The retail client asks for 10 ranks even if there's only enough for one.
#[tokio::test]
async fn nothing_is_raised_without_enough_experience() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-denied", FIRST_ID).await;
    let seen = raise(&mut t, 0x44, 1, 2472).await;
    let same = raised(0x2E7, 1, &[1, 0, 50, 0, 50]);
    assert_eq!(seen, [experience_left(2, 1000), same]);
    let seen = raise(&mut t, 0x45, 2, u32::MAX).await;
    let same = raised(0x2E3, 1, &[2, 0, 10, 0]);
    assert_eq!(seen, [experience_left(3, 1000), same]);
    assert!(t.log_contains("NotEnoughExperience"));
}

#[tokio::test]
async fn training_with_unknown_attribute_id_logs_invalid() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-invalid", FIRST_ID).await;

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

/// A login request of a type that doesn't come with a password. Only
/// `NetAuthType::GlsTicket` comes with a ticket.
fn login_without_password(login_type: NetAuthType, account: &str) -> Vec<u8> {
    let mut body = string_bytes("1802");
    body.extend_from_slice(&0u32.to_le_bytes()); // length
    body.extend_from_slice(&(login_type.clone() as u32).to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // flags
    body.extend_from_slice(&0u32.to_le_bytes()); // timestamp
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&string_bytes("")); // account to log in as
    if login_type == NetAuthType::GlsTicket {
        body.extend_from_slice(&7u32.to_le_bytes()); // length of the rest
        body.push(6); // length of the ticket
        body.extend_from_slice(b"ticket");
        body.push(0); // padding
    }
    packet(0x0001_0000, &body)
}

#[tokio::test]
async fn logins_without_a_password_are_refused() {
    use asheron_rs::enums::CharacterErrorType::{self, AccountInvalid, ServerCrash};

    // Launchers and server lists check that servers are up by logging in as
    // this account. Some use login type 0, and others 1.
    let ping = "acservertracker:jj9h26hcsggc";
    for (login_type, account, reason) in [
        (NetAuthType::Undef, ping, ServerCrash),
        (NetAuthType::Account, ping, ServerCrash),
        (NetAuthType::Account, "flow-no-password", AccountInvalid),
        (NetAuthType::GlsTicket, "flow-ticket", AccountInvalid),
    ] {
        let store = Arc::new(MemoryStore::new());
        let mut t = TestConn::with_store(store.clone());
        let mut replies = t.handle(&login_without_password(login_type, account)).await;
        // Launchers want an answer at once. Others get the reason once they
        // show that they're really at their address.
        if account != ping {
            assert_eq!(replies.len(), 1, "only the ConnectRequest");
            replies.extend(t.handle(&connect_response_datagram(1)).await);
        }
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

/// Clients repeat it every third of a second until the server's answer arrives.
#[tokio::test]
async fn repeated_connect_responses_are_ignored() {
    let mut t = TestConn::new();
    log_in(&mut t, "flow-repeats").await;
    let replies = t.handle(&connect_response_datagram(1)).await;
    assert_eq!(t.codes(&replies), vec![0, 0xF7E5]);
    for _ in 0..60 {
        let replies = t.handle(&connect_response_datagram(1)).await;
        assert!(replies.is_empty(), "already connected");
    }
    assert!(!t.log_contains("DROPPED"), "it's nothing suspicious");

    let replies = t.handle(&c2s_fragment(0xF7E6, &[])).await;
    assert!(!replies.is_empty(), "the login goes on");
}

#[tokio::test]
async fn time_sync_ping_is_ignored_silently() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-time-sync", FIRST_ID).await;
    let before = t.logs.lock().unwrap().len();

    let replies = t.handle(&packet(TIME_SYNC, &1234.5f64.to_le_bytes())).await;

    assert!(replies.is_empty(), "TimeSync pings get no reply");
    let logs = t.logs.lock().unwrap()[before..].to_vec();
    assert!(
        matches!(&logs[..], [line] if line.starts_with("INBOUND")),
        "{logs:?}"
    );
}

/// Many packets of retail clients held only this. They sent some of them again.
#[tokio::test]
async fn reports_of_received_bytes_are_ignored_silently() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-report", FIRST_ID).await;

    // From a real client: it got 296 bytes by interval 0x86fe
    let report = [0x28, 0x01, 0x00, 0x00, 0xfe, 0x86];
    for flags in [FLOW, FLOW | RETRANSMISSION] {
        let before = t.logs.lock().unwrap().len();
        let replies = t.handle(&packet(flags, &report)).await;

        assert!(replies.is_empty(), "these get no reply");
        let logs = t.logs.lock().unwrap()[before..].to_vec();
        assert!(
            matches!(&logs[..], [line] if line.starts_with("INBOUND")),
            "{flags:#x}: {logs:?}"
        );
    }
}

#[tokio::test]
async fn an_echo_request_with_a_report_of_received_bytes_is_answered() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-report-echo", FIRST_ID).await;

    let body = [&1.5f32.to_le_bytes()[..], &[0x28, 1, 0, 0, 0xfe, 0x86]].concat();
    let replies = t.handle(&packet(FLOW | ECHO_REQUEST, &body)).await;

    assert_eq!(replies.len(), 1);
    assert!(!t.log_contains("UNHANDLED_MESSAGE"));
}

#[tokio::test]
async fn reports_of_received_bytes_that_make_no_sense_are_logged() {
    for (flags, body) in [
        (FLOW, &[0x28, 1, 0][..]),
        (FLOW, &[0x28, 1, 0, 0, 0xfe, 0x86, 0][..]),
        // This also asks for packet 3 again, which isn't supported yet
        (
            FLOW | REQUEST_RETRANSMIT,
            &[1, 0, 0, 0, 3, 0, 0, 0, 0x28, 1, 0, 0, 0xfe, 0x86][..],
        ),
    ] {
        let mut t = TestConn::new();
        enter_world_ready(&mut t, "flow-odd-report", FIRST_ID).await;
        assert!(t.handle(&packet(flags, body)).await.is_empty());
        assert!(t.log_contains("UNHANDLED_MESSAGE"), "{flags:#x} {body:?}");
    }
}

#[tokio::test]
async fn unknown_vital_id_in_training_is_logged_and_rejected() {
    let mut t = TestConn::new();
    enter_world_ready(&mut t, "flow-invalid-vital", FIRST_ID).await;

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
        .handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(FIRST_ID, "flow-world"),
        ))
        .await;

    let fragments = messages(&replies);

    // OrderedGameEvent payloads: object_id, sequence, event opcode, body.
    let mut events: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    for (opcode, payload) in &fragments {
        if *opcode != 0xF7B0 {
            continue;
        }
        let object_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
        let sequence = u32::from_le_bytes(payload[4..8].try_into().unwrap());
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        assert_eq!(object_id, FIRST_ID);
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
                    // Retail's, and Roleplay
                    Some(0x0294_8F00),
                    "listens to General, Trade, LFG, Roleplay and deaths of Player Killers"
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
    assert_eq!(obj.object_id.0, FIRST_ID);
    assert_eq!(obj.weenie_description.name, "Hero");
    assert!(
        obj.weenie_description
            .behavior
            .contains(asheron_rs::enums::ObjectDescriptionFlag::PLAYER)
    );
    assert_eq!(
        obj.physics_description.position.unwrap().landcell.0,
        0xA9B4_0019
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
    assert_eq!(&payload[8..12], &0xA9B4_0019u32.to_le_bytes());
    assert_eq!(
        u16::from_le_bytes(payload[40..42].try_into().unwrap()),
        obj.physics_description.object_instance_sequence,
        "PositionPack instance sequence must match ItemCreateObject"
    );
}

// ---------- fragments ----------

const BLOB_FRAGMENTS: u32 = 0x4;
const TIME_SYNC: u32 = 0x0100_0000;
const FLOW: u32 = PacketHeaderFlags::FLOW.bits();
const ECHO_REQUEST: u32 = PacketHeaderFlags::ECHO_REQUEST.bits();
const RETRANSMISSION: u32 = PacketHeaderFlags::RETRANSMISSION.bits();
const REQUEST_RETRANSMIT: u32 = PacketHeaderFlags::REQUEST_RETRANSMIT.bits();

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
    enter_world_ready(&mut conn, "split", FIRST_ID).await;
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
    enter_world_ready(&mut conn, "bundle", FIRST_ID).await;
    let mut body = fragment(9, 1, 0, &talk_message("first words"));
    body.extend_from_slice(&fragment(10, 1, 0, &talk_message("second words")));

    let replies = conn.handle(&packet(BLOB_FRAGMENTS, &body)).await;

    assert!(echoes(&replies, &["first words", "second words"]));
}

#[tokio::test]
async fn message_in_a_time_sync_packet_is_handled() {
    let mut conn = TestConn::new();
    enter_world_ready(&mut conn, "timesync", FIRST_ID).await;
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
    register(&*store, "flow-owner").await;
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
    register(&*store, "flow-owner").await;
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

/// Add an account with the password that logins here use.
async fn register(store: &dyn Store, account: &str) {
    let hash = Passwords::inline().hash("pw").await.unwrap();
    store.create_account(account, &hash, 0.0).await.unwrap();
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
        hash: &'a str,
        created_at: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.create_account(name, hash, created_at)
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> StoreFuture<'a, AddCharacter> {
        self.inner
            .create_character(account, name, setup, created_at, stats, items)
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

    fn save_played(&self, id: u32, progress: Played) -> StoreFuture<'_, Played> {
        self.inner.save_played(id, progress)
    }

    fn list_items(&self, id: u32) -> StoreFuture<'_, Vec<ItemRecord>> {
        self.inner.list_items(id)
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> StoreFuture<'a, Vec<(u32, ItemRecord)>> {
        self.inner.list_items_of(containers)
    }

    fn item_definitions<'a>(&'a self, classes: &'a [u32]) -> StoreFuture<'a, Vec<Definition>> {
        self.inner.item_definitions(classes)
    }

    fn book_pages(&self, class: u32) -> StoreFuture<'_, Vec<Page>> {
        self.inner.book_pages(class)
    }

    fn ground_items(&self) -> StoreFuture<'_, Vec<GroundRow>> {
        self.inner.ground_items()
    }

    fn remove_ground_items<'a>(&'a self, ids: &'a [u32]) -> StoreFuture<'a, ()> {
        self.inner.remove_ground_items(ids)
    }

    fn inscription(&self, item: u32) -> StoreFuture<'_, Option<Inscription>> {
        self.inner.inscription(item)
    }

    fn inscribe<'a>(&'a self, item: u32, inscription: &'a Inscription) -> StoreFuture<'a, bool> {
        self.inner.inscribe(item, inscription)
    }

    fn item_pages(&self, item: u32) -> StoreFuture<'_, Vec<Page>> {
        self.inner.item_pages(item)
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> StoreFuture<'a, bool> {
        self.inner.change_page(owner, item, page, change)
    }

    fn move_items<'a>(&'a self, id: u32, planned: &'a Move) -> StoreFuture<'a, Option<Moved>> {
        self.inner.move_items(id, planned)
    }

    fn make_deal<'a>(&'a self, id: u32, deal: &'a Deal) -> StoreFuture<'a, Option<Moved>> {
        self.inner.make_deal(id, deal)
    }

    fn item_placements(&self) -> StoreFuture<'_, Vec<PlacementRecord>> {
        self.inner.item_placements()
    }

    fn contracts(&self) -> StoreFuture<'_, Vec<ContractRecord>> {
        self.inner.contracts()
    }
    fn tracked(&self, id: u32) -> StoreFuture<'_, Tracked> {
        self.inner.tracked(id)
    }
    fn abandon_contract(&self, id: u32, contract: u32) -> StoreFuture<'_, ()> {
        self.inner.abandon_contract(id, contract)
    }
    fn stamp<'a>(&'a self, id: u32, quest: &'a str) -> StoreFuture<'a, Option<Stamp>> {
        self.inner.stamp(id, quest)
    }

    fn count_kill<'a>(
        &'a self,
        id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> StoreFuture<'a, Option<u32>> {
        self.inner.count_kill(id, quest, goal, begins, now)
    }

    fn hand_in<'a>(&'a self, id: u32, hand_in: &'a HandIn) -> StoreFuture<'a, Option<Moved>> {
        self.inner.hand_in(id, hand_in)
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

    fn swear(&self, vassal: u32, oath: Oath) -> StoreFuture<'_, Option<u32>> {
        self.inner.swear(vassal, oath)
    }

    fn waiting_experience(&self, id: u32) -> StoreFuture<'_, u32> {
        self.inner.waiting_experience(id)
    }

    fn collect_experience<'a>(
        &'a self,
        id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> StoreFuture<'a, bool> {
        self.inner.collect_experience(id, old, new, experience)
    }

    fn pass_up<'a>(&'a self, passed: &'a [PassedUp]) -> StoreFuture<'a, ()> {
        self.inner.pass_up(passed)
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

    fn recipes(&self) -> StoreFuture<'_, Vec<RecipeRecord>> {
        self.inner.recipes()
    }

    fn spells(&self) -> StoreFuture<'_, Vec<SpellRecord>> {
        self.inner.spells()
    }

    fn npcs(&self) -> StoreFuture<'_, Vec<NpcRecord>> {
        self.inner.npcs()
    }

    fn monsters(&self) -> StoreFuture<'_, Vec<MonsterRecord>> {
        self.inner.monsters()
    }

    fn fixtures(&self) -> StoreFuture<'_, Vec<FixtureRecord>> {
        self.inner.fixtures()
    }

    fn owned_houses(&self) -> StoreFuture<'_, Vec<OwnedHouse>> {
        self.inner.owned_houses()
    }

    fn last_house_purchase<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Option<u32>> {
        self.inner.last_house_purchase(account)
    }

    fn buy_house<'a>(&'a self, id: u32, purchase: &'a Purchase) -> StoreFuture<'a, bool> {
        self.inner.buy_house(id, purchase)
    }

    fn abandon_house(&self, id: u32) -> StoreFuture<'_, Option<u32>> {
        self.inner.abandon_house(id)
    }

    fn pay_rent<'a>(&'a self, payer: u32, payment: &'a RentPayment) -> StoreFuture<'a, bool> {
        self.inner.pay_rent(payer, payment)
    }

    fn collect_rent<'a>(&'a self, rent: &'a Rent, next: u32) -> StoreFuture<'a, bool> {
        self.inner.collect_rent(rent, next)
    }

    fn lose_house<'a>(&'a self, rent: &'a Rent) -> StoreFuture<'a, bool> {
        self.inner.lose_house(rent)
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> StoreFuture<'a, bool> {
        self.inner.set_house_access(house, owner, before, after)
    }

    fn forget_loss(&self, id: u32) -> StoreFuture<'_, bool> {
        self.inner.forget_loss(id)
    }

    fn corpses(&self) -> StoreFuture<'_, Vec<CorpseRecord>> {
        self.inner.corpses()
    }

    fn add_corpse<'a>(&'a self, corpse: &'a CorpseRecord) -> StoreFuture<'a, ()> {
        self.inner.add_corpse(corpse)
    }

    fn remove_corpse(&self, id: u32) -> StoreFuture<'_, ()> {
        self.inner.remove_corpse(id)
    }

    fn portals(&self) -> StoreFuture<'_, Vec<PortalRecord>> {
        self.inner.portals()
    }

    fn clothing(&self, ids: Vec<u32>) -> StoreFuture<'_, ClothingTables> {
        self.inner.clothing(ids)
    }

    fn look_table(
        &self,
        heritage: u32,
        gender: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LookTable>, StoreError>> + Send + '_>> {
        self.inner.look_table(heritage, gender)
    }

    fn rooms(&self, landblock: u16) -> StoreFuture<'_, Option<Rooms>> {
        self.inner.rooms(landblock)
    }

    fn has_rooms(&self) -> StoreFuture<'_, bool> {
        self.inner.has_rooms()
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

    fn moderate<'a>(&'a self, role: Role, record: &'a Record) -> StoreFuture<'a, bool> {
        self.inner.moderate(role, record)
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
    enter_world_ready(&mut t, "flow-flaky", FIRST_ID).await;
    let saved = store.inner.get_stats(FIRST_ID).await.unwrap();
    assert!(saved.is_some());

    store.failing.store(true, Ordering::Relaxed);

    // Training an attribute (0x45) and a vital (0x44).
    let mut train = 1u32.to_le_bytes().to_vec();
    train.extend_from_slice(&100u32.to_le_bytes());
    for action in [0x45, 0x44] {
        let payload = ordered_game_action_payload(action, train.clone());
        let replies = t.handle(&c2s_fragment(0xF7B1, &payload)).await;
        assert!(replies.is_empty());
        assert_eq!(store.inner.get_stats(FIRST_ID).await.unwrap(), saved);
    }

    // Squelching someone who isn't here gets an answer.
    let mut squelch = [1u32, 99].map(u32::to_le_bytes).concat();
    squelch.extend_from_slice(&[0; 4]); // No name
    squelch.extend_from_slice(&1u32.to_le_bytes());
    let payload = ordered_game_action_payload(0x58, squelch);
    let replies = t.handle(&c2s_fragment(0xF7B1, &payload)).await;
    let replies = messages(&replies);
    let [(0xF7E0, body)] = &replies[..] else {
        panic!("not one line of text: {replies:x?}");
    };
    let answer = string_bytes("Couldn't look up that player. Try again.");
    assert!(body.starts_with(&answer), "{body:x?}");
    assert_eq!(store.inner.get_stats(FIRST_ID).await.unwrap(), saved);

    // Entering the world.
    let mut t = TestConn::with_store(store.clone());
    complete_handshake(&mut t, "flow-flaky").await;
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let enter = c2s_fragment(0xF657, &enter_world_payload(FIRST_ID, "flow-flaky"));
    let replies = t.handle(&enter).await;
    assert_eq!(t.codes(&replies), vec![0xF659], "Character_CharacterError");
    assert_eq!(store.inner.get_stats(FIRST_ID).await.unwrap(), saved);

    // The client can try again.
    store.failing.store(false, Ordering::Relaxed);
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    assert_eq!(messages(&t.handle(&enter).await).len(), 19);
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
    let mut other = TestConn::with_store(store.clone());
    for (conn, account) in [(&mut t, "flow-names"), (&mut other, "flow-rival")] {
        conn.handle(&login_request_datagram(account, "pw")).await;
        conn.handle(&connect_response_datagram(1)).await;
    }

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
fn sightings(replies: &[Vec<u8>]) -> Vec<(u32, Option<String>)> {
    use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject};
    use asheron_rs::readers::ACDataType;
    let mut seen = Vec::new();
    for (opcode, payload) in messages(replies) {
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
        let TestConn {
            conn,
            store,
            logs,
            sealer,
        } = TestConn::with_store(store.clone());
        let conn = conn.with_world(world.clone());
        TestConn {
            conn,
            store,
            logs,
            sealer,
        }
    };
    for (account, name) in [("flow-one", "Ari"), ("flow-two", "Bo")] {
        register(&*store, account).await;
        add_character(&*store, account, name).await;
    }
    let ari = (FIRST_ID, Some("Ari".to_string()));
    let bo = (FIRST_ID + 1, Some("Bo".to_string()));

    let enter = async |t: &mut TestConn, account: &str, id: u32| {
        complete_handshake(t, account).await;
        t.handle(&c2s_fragment(0xF7C8, &[])).await;
        let enter = c2s_fragment(0xF657, &enter_world_payload(id, account));
        let replies = t.handle(&enter).await;
        sightings(&replies)
    };
    let (mut first, mut second) = (connect(), connect());
    assert_eq!(
        enter(&mut first, "flow-one", FIRST_ID).await,
        std::slice::from_ref(&ari)
    );
    // First oneself, and then the others.
    assert_eq!(
        enter(&mut second, "flow-two", FIRST_ID + 1).await,
        [bo.clone(), ari]
    );
    let pushed = first.conn.next_push().await;
    assert_eq!(sightings(&pushed), [bo]);

    drop(second);
    let pushed = first.conn.next_push().await;
    assert_eq!(sightings(&pushed), [(FIRST_ID + 1, None)]);
}

/// The setup, motion, sound and physics tables, and scale of a character.
type Look = ([Option<u32>; 4], Option<f32>);

/// What the character `id` looks like in `replies`.
fn look_of(id: u32, replies: &[Vec<u8>]) -> Look {
    use asheron_rs::messages::s2c::ItemCreateObject;
    use asheron_rs::readers::ACDataType;
    let mut looks = messages(replies)
        .into_iter()
        .filter_map(|(opcode, payload)| {
            if opcode != 0xF745 {
                return None;
            }
            let mut cursor = std::io::Cursor::new(&payload[..]);
            let object = ItemCreateObject::read(&mut cursor).unwrap();
            assert_eq!(cursor.position(), payload.len() as u64);
            let body = object.physics_description;
            let ids = [
                body.setup_id,
                body.motion_id,
                body.sound_id,
                body.physics_script_id,
            ];
            (object.object_id.0 == id).then(|| (ids.map(|id| id.map(|id| id.0)), body.scale))
        });
    looks.next().expect("the character")
}

#[tokio::test]
async fn characters_move_sound_and_are_as_big_as_their_heritage() {
    for (heritage, gender, [setup, motion, sound, physics], scale) in [
        // Characters who are 100% tall have no scale.
        (
            1,
            1,
            [0x0200_0001, 0x0900_0001, 0x2000_0001, 0x3400_0004],
            None,
        ),
        (
            3,
            2,
            [0x0200_004E, 0x0900_0001, 0x2000_0002, 0x3400_0004],
            None,
        ),
        (
            8,
            1,
            [0x0200_1A18, 0x0900_0216, 0x2000_00D8, 0x3400_0004],
            Some(1.3),
        ),
        (
            13,
            2,
            [0x0200_1A20, 0x0900_0205, 0x2000_009E, 0x3400_00A6],
            Some(0.6),
        ),
    ] {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let world = Arc::new(gromnie_server_core::world::World::new());
        let connect = || {
            let mut t = TestConn::with_store(store.clone());
            t.conn = t.conn.with_world(world.clone());
            t
        };
        for (account, setup) in [
            ("flow-watcher", CharacterSetup::default()),
            ("flow-look", CharacterSetup::from_raw(heritage, gender)),
        ] {
            let hash = Passwords::inline().hash("pw").await.unwrap();
            store.create_account(account, &hash, 0.0).await.unwrap();
            let added = store.add_character(account, account, setup, 0.0).await;
            assert!(matches!(added, Ok(AddCharacter::Added(_))));
        }
        let enter = async |t: &mut TestConn, account: &str, id: u32| {
            complete_handshake(t, account).await;
            t.handle(&c2s_fragment(0xF7C8, &[])).await;
            t.handle(&c2s_fragment(0xF657, &enter_world_payload(id, account)))
                .await
        };
        let (mut watcher, mut player) = (connect(), connect());
        enter(&mut watcher, "flow-watcher", FIRST_ID).await;
        let own = enter(&mut player, "flow-look", FIRST_ID + 1).await;
        let pushed = watcher.conn.next_push().await;

        let expected = ([setup, motion, sound, physics].map(Some), scale);
        assert_eq!(look_of(FIRST_ID + 1, &own), expected, "to the player");
        assert_eq!(look_of(FIRST_ID + 1, &pushed), expected, "to others");
    }
}

/// The keep-alive that the retail client sends: ACK + TimeSync + EchoRequest.
fn echo_request_datagram(client_time: f32) -> Vec<u8> {
    let mut body = 5u32.to_le_bytes().to_vec();
    body.extend_from_slice(&1_000.0f64.to_le_bytes());
    body.extend_from_slice(&client_time.to_le_bytes());
    packet(0x0300_4002, &body)
}

fn read_s2c(datagram: &[u8]) -> asheron_rs::packets::s2c_packet::S2CPacket {
    use asheron_rs::readers::ACDataType;
    asheron_rs::packets::s2c_packet::S2CPacket::read(&mut std::io::Cursor::new(datagram)).unwrap()
}

#[tokio::test]
async fn echo_request_is_answered_with_the_clients_time() {
    let mut t = TestConn::new();
    complete_handshake(&mut t, "echo-alice").await;

    let first = t.handle(&echo_request_datagram(26.25)).await;
    let second = t.handle(&echo_request_datagram(28.5)).await;

    assert_eq!((first.len(), second.len()), (1, 1));
    let (first, second) = (read_s2c(&first[0]), read_s2c(&second[0]));
    // EchoResponse with an encrypted checksum, as in entergameworld.pcap.
    assert_eq!(first.flags.bits(), 0x0400_0002);
    let echo = first.echo_response.unwrap();
    // The client subtracts the holding time from the round trip. It's how long
    // we had the request.
    assert_eq!((echo.local_time, echo.holding_time), (26.25, 0.0));
    assert_eq!(second.echo_response.unwrap().local_time, 28.5);
    assert_eq!(second.sequence, first.sequence + 1);
}

#[tokio::test]
async fn echo_request_with_a_message_answers_both() {
    let mut t = TestConn::new();
    complete_handshake(&mut t, "echo-bob").await;

    let mut body = 26.25f32.to_le_bytes().to_vec();
    body.extend_from_slice(&fragment(1, 1, 0, &0xF7C8u32.to_le_bytes()));
    let replies = t.handle(&packet(0x0200_0006, &body)).await;

    assert_eq!(replies.len(), 2);
    assert!(read_s2c(&replies[0]).echo_response.is_some());
    assert_eq!(t.codes(&replies[1..]), vec![0xF7DF]);
}

#[tokio::test]
async fn echo_request_before_the_session_starts_is_ignored() {
    let mut t = TestConn::new();
    assert!(t.handle(&echo_request_datagram(1.0)).await.is_empty());
    log_in(&mut t, "echo-carol").await;
    assert!(t.handle(&echo_request_datagram(2.0)).await.is_empty());
}

/// Otherwise anyone could make us send packets to a player.
#[tokio::test]
async fn only_the_clients_own_echo_requests_are_answered() {
    let mut t = TestConn::new();
    complete_handshake(&mut t, "echo-dora").await;
    let forged = PacketSealer::default().seal(&echo_request_datagram(1.0));
    assert!(t.conn.handle_datagram(&forged).await.is_empty());
    let sealed = t.sealer.seal(&packet(0x0200_0000, &2.0f32.to_le_bytes()));
    assert_eq!(t.conn.handle_datagram(&sealed).await.len(), 1);
    // Someone sends it again.
    assert!(t.conn.handle_datagram(&sealed).await.is_empty());
    assert!(!t.log_contains("UNHANDLED"));
}

#[tokio::test]
async fn ping_request_is_answered_with_a_ping_response() {
    let mut t = TestConn::new();
    log_in(&mut t, "ping-alice").await;
    let id = t.store.list_characters("ping-alice").await.unwrap()[0].id;
    enter_world_ready(&mut t, "ping-alice", id).await;

    let ping = ordered_game_action_payload(0x01E9, Vec::new());
    let replies = t.handle(&c2s_fragment(0xF7B1, &ping)).await;

    assert_eq!(t.codes(&replies), vec![0xF7B0]);
    let payload = t.payload_of(&replies[0]);
    // Character, sequence, event. It has no content.
    assert_eq!(payload[..4], id.to_le_bytes());
    assert_eq!(payload[8..], 0x01EAu32.to_le_bytes());
    // UIQueue, like ACE
    assert_eq!(fragment_summaries(&replies[0])[0].4, 9);
}
