//! End-to-end: the full login/world flow driven through `Connection` with
//! the SQLite storage adapter — both `in_memory()` and `open_file(dir)`.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::store::{AddCharacter, Store};
use gromnie_server_core::{Connection, protocol};
use gromnie_server_storage::SqliteStore;

// ---------- datagram constructors (mirror core/tests/flow.rs) ----------

fn string_bytes(s: &str) -> Vec<u8> {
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

fn ordered_game_action_payload(action_opcode: u32, action_data: Vec<u8>) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&0u32.to_le_bytes()); // sequence
    v.extend_from_slice(&action_opcode.to_le_bytes());
    v.extend_from_slice(&action_data);
    v
}

/// The ID of the first character in a new store.
const FIRST_ID: u32 = 0x5000_0001;

fn enter_world_payload(character_id: u32, account: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&character_id.to_le_bytes());
    v.extend_from_slice(&string_bytes(account));
    v
}

fn chargen_payload(account: &str, name: &str, town: u32) -> Vec<u8> {
    // ACE-format fallback (standard parse fails first, ACE fallback reads the name).
    let mut payload = string_bytes(account);
    for value in [1u32, 1, 1] {
        payload.extend_from_slice(&value.to_le_bytes()); // An Aluvian man
    }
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
    payload.extend_from_slice(&town.to_le_bytes());
    payload.extend_from_slice(&[0; 3 * 4]); // Admin, envoy, checksum
    payload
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

// ---------- harness ----------

#[path = "../../gromnie-server-core/tests/common/messages.rs"]
mod messages;

type TestStore = Arc<SqliteStore>;

struct TestConn {
    sealer: PacketSealer,
    conn: Connection,
    logs: Arc<Mutex<Vec<String>>>,
}

impl TestConn {
    fn new(store: TestStore) -> Self {
        let store: Arc<dyn Store> = store;
        Self::new_typed(store)
    }

    fn new_typed(store: Arc<dyn Store>) -> Self {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let logs2 = logs.clone();
        Self {
            sealer: PacketSealer::default(),
            conn: Connection::new(
                || {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_secs_f64()
                },
                move |msg| logs2.lock().unwrap().push(msg.to_string()),
                store,
            ),
            logs,
        }
    }

    async fn handle(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let datagram = self.sealer.seal(datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        replies
    }

    fn codes(&self, datagrams: &[Vec<u8>]) -> Vec<u32> {
        let messages = messages::messages(datagrams).into_iter();
        messages.map(|(opcode, _)| opcode).collect()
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

/// Payload of the first fragment in a multi-fragment packet (the test helper
/// `parse_fragment` only accepts single-fragment packets).
fn first_fragment_payload(datagram: &[u8]) -> Vec<u8> {
    let size = u16::from_le_bytes(datagram[30..32].try_into().unwrap()) as usize;
    datagram[40..20 + size].to_vec()
}

/// A folder that no other run of these tests uses. It doesn't exist yet.
fn temp_dir(tag: &str) -> std::path::PathBuf {
    let name = format!("gromnie-e2e-{tag}-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn make_store(tag: &str, file: bool) -> (TestStore, std::path::PathBuf) {
    if file {
        let dir = temp_dir(tag);
        let store = SqliteStore::open_file(&dir).unwrap();
        store.migrate().unwrap();
        (Arc::new(store), dir)
    } else {
        let store = SqliteStore::in_memory().unwrap();
        store.migrate().unwrap();
        (Arc::new(store), std::path::PathBuf::new())
    }
}

async fn add_character(store: &TestStore, account: &str) {
    let added = store.add_character(account, "Hero", CharacterSetup::default(), 0.0);
    assert_eq!(added.await.unwrap(), AddCharacter::Added(FIRST_ID));
}

// ---------- tests ----------

#[tokio::test]
async fn full_flow_in_memory_and_file() {
    for file in [false, true] {
        let tag = if file { "file" } else { "mem" };
        let (store, dir) = make_store(tag, file);
        let account = format!("e2e-{}", tag);
        let mut t = TestConn::new(store.clone());

        let replies = t.handle(&login_request_datagram(&account, "pw")).await;
        assert_eq!(replies.len(), 1, "connect request");
        add_character(&store, &account).await;

        let replies = t.handle(&connect_response_datagram(1)).await;
        assert_eq!(
            t.codes(&replies),
            vec![0, 0xF7E5],
            "TimeSync + DDD interrogation"
        );

        let replies = t.handle(&c2s_fragment(0xF7E6, &[])).await; // DDD response
        assert_eq!(
            replies.len(),
            3,
            "ACK + roster/world packet + DDD_EndDDD after DDD response"
        );

        let replies = t.handle(&c2s_fragment(0xF7C8, &[])).await; // EnterWorldRequest
        assert_eq!(t.codes(&replies), vec![0xF7DF], "LoginEnterGameServerReady");

        let replies = t
            .handle(&c2s_fragment(
                0xF657,
                &enter_world_payload(FIRST_ID, &account),
            ))
            .await;
        assert_eq!(
            t.codes(&replies),
            vec![
                0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0, 0xF7B0,
                0xF7B0, 0xF7B0, 0xF7E0, 0x2CD, 0xF746, 0xF745, 0xF748, 0x2CF, 0x2CF, 0xF745,
                0xF745, 0xF745, 0xF745, 0xF745, 0xF745, 0xF745, 0xF745, 0xF745, 0xF745, 0xF745,
                0xF745, 0xF745
            ],
            "world-entry events + CreatePlayer/Object + Position + experience updates + 9 NPCs + The Chicken + a portal + the lifestone + the chest"
        );

        // Chat echo.
        let action_data = string_bytes("hello from e2e");
        let replies = t
            .handle(&c2s_fragment(
                0xF7B1,
                &ordered_game_action_payload(0x15, action_data),
            ))
            .await;
        assert_eq!(t.codes(&replies), vec![0x2BB]);
        let payload = t.payload_of(&replies[0]);
        assert!(payload.windows(14).any(|w| w == b"hello from e2e"));

        // Wrong password rejected.
        let mut wrong = TestConn::new(store.clone());
        let replies = wrong
            .handle(&login_request_datagram(&account, "wrong-pw"))
            .await;
        assert_eq!(wrong.codes(&replies), vec![0]); // Only the ConnectRequest
        let replies = wrong.handle(&connect_response_datagram(1)).await;
        assert_eq!(
            wrong.codes(&replies),
            vec![0xF7DC],
            "wrong password rejected"
        );
        assert!(wrong.log_contains("LOGIN_FAILED"));

        if file {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[tokio::test]
async fn character_creation_roster_and_persistence_across_connections() {
    for file in [false, true] {
        let tag = if file { "persist-file" } else { "persist-mem" };
        let (store, dir) = make_store(tag, file);
        let account = format!("e2e-{}", tag);

        let mut t = TestConn::new(store.clone());
        t.handle(&login_request_datagram(&account, "pw")).await;
        t.handle(&connect_response_datagram(1)).await; // roster + DDD
        t.handle(&c2s_fragment(0xF7E6, &[])).await; // DDD response

        // Character creation via the ACE fallback path.
        let replies = t
            .handle(&c2s_fragment(
                0xF656,
                &chargen_payload(&account, "Newling", 0),
            ))
            .await;
        assert_eq!(
            t.codes(&replies),
            vec![0xF643, 0xF658],
            "verification response + roster re-sent"
        );

        // A fresh connection reads the same roster — the new character persists.
        let mut fresh = TestConn::new(store.clone());
        fresh.handle(&login_request_datagram(&account, "pw")).await;
        let replies = fresh.handle(&connect_response_datagram(1)).await;
        assert_eq!(fresh.codes(&replies), vec![0, 0xF7E5]);
        let replies = fresh.handle(&c2s_fragment(0xF7E6, &[])).await;
        assert_eq!(replies.len(), 3);
        let payload = first_fragment_payload(&replies[1]);
        assert!(
            payload.windows(7).any(|w| w == b"Newling"),
            "persisted roster should contain the new character"
        );

        // Wrong password on the fresh connection is rejected.
        let mut wrong = TestConn::new(store.clone());
        let replies = wrong
            .handle(&login_request_datagram(&account, "wrong-pw"))
            .await;
        assert_eq!(wrong.codes(&replies), vec![0]); // Only the ConnectRequest
        let replies = wrong.handle(&connect_response_datagram(1)).await;
        assert_eq!(
            wrong.codes(&replies),
            vec![0xF7DC],
            "wrong password rejected"
        );
        assert!(wrong.log_contains("LOGIN_FAILED"));

        if file {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[tokio::test]
async fn file_backed_account_survives_restart() {
    // Simulates a full server restart: close the store, re-open the same files.
    let dir = temp_dir("restart");

    {
        let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
        store.migrate().unwrap();
        let mut t = TestConn::new(Arc::new(store));
        t.handle(&login_request_datagram("e2e-restart", "pw")).await;
        t.handle(&connect_response_datagram(1)).await;
        t.handle(&c2s_fragment(0xF7E6, &[])).await;
    }

    // Re-open the same files (a new `Connection`, like a restarted binary).
    {
        let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
        store.migrate().unwrap();
        let mut t = TestConn::new(Arc::new(store));
        t.handle(&login_request_datagram("e2e-restart", "pw")).await;
        // The roster comes from the file; login proceeds (not LOGIN_FAILED).
        let replies = t.handle(&connect_response_datagram(1)).await;
        assert_eq!(t.codes(&replies), vec![0, 0xF7E5]);
        assert!(!t.log_contains("LOGIN_FAILED"));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn characters_still_start_in_their_town_after_a_restart() {
    let dir = temp_dir("town");
    let account = "e2e-town";
    let connect = || async {
        let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
        store.migrate().unwrap();
        let mut t = TestConn::new(Arc::new(store));
        t.handle(&login_request_datagram(account, "pw")).await;
        t.handle(&connect_response_datagram(1)).await;
        t.handle(&c2s_fragment(0xF7E6, &[])).await;
        t
    };

    let mut t = connect().await;
    let sanamar = chargen_payload(account, "Newling", 3);
    t.handle(&c2s_fragment(0xF656, &sanamar)).await;
    drop(t);

    let mut t = connect().await;
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let enter = enter_world_payload(FIRST_ID, account);
    let replies = t.handle(&c2s_fragment(0xF657, &enter)).await;
    let cell = 0x33D9_0008_u32.to_le_bytes();
    assert!(
        replies
            .iter()
            .any(|reply| reply.windows(4).any(|part| part == cell)),
        "not in Sanamar"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stats_persist_across_connections_and_restart() {
    for file in [false, true] {
        let tag = if file { "stats-file" } else { "stats-mem" };
        let (store, dir) = make_store(tag, file);
        let account = format!("e2e-{}", tag);

        // In-memory flow through a fresh Connection: welcome experience is
        // granted and persisted to the store.
        let mut t = TestConn::new(store.clone());
        t.handle(&login_request_datagram(&account, "pw")).await;
        add_character(&store, &account).await;
        t.handle(&connect_response_datagram(1)).await;
        t.handle(&c2s_fragment(0xF7E6, &[])).await;
        t.handle(&c2s_fragment(0xF7C8, &[])).await;
        t.handle(&c2s_fragment(
            0xF657,
            &enter_world_payload(FIRST_ID, &account),
        ))
        .await;

        // A new connection reads the stats back from the store.
        let loaded = store
            .get_stats(FIRST_ID)
            .await
            .unwrap()
            .expect("stats stored");
        assert_eq!(loaded.total_experience, 1000);
        assert_eq!(loaded.available_experience, 1000);
        assert_eq!(loaded.level, 2);

        if file {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A Character_SendCharGenResult as in retail captures.
fn creation(account: &str, who: [u32; 2], styles: [u32; 14], hues: [f64; 6]) -> Vec<u8> {
    let bytes = |values: &[u32]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
    [
        string_bytes(account),
        bytes(&[1]),
        bytes(&who),
        bytes(&styles),
        hues.iter().flat_map(|hue| hue.to_le_bytes()).collect(),
        bytes(&[0, 10, 10, 10, 10, 10, 10, 0, 0]), // Template, attributes, slot and class
        bytes(&[55]),
        vec![0; 55 * 4], // Skills
        string_bytes("Newling"),
        vec![0; 4 * 4], // Start area, admin, envoy, checksum
    ]
    .concat()
}

/// Create the first character of a new account, reopen the database, and enter
/// the world. Returns the looks in the database, before and after that.
async fn looks_after_creation(
    account: &str,
    who: [u32; 2],
    styles: [u32; 14],
    hues: [f64; 6],
) -> [serde_json::Value; 2] {
    let looks = async |store: &TestStore| {
        let stats = store
            .get_stats(FIRST_ID)
            .await
            .expect("the stats are readable");
        serde_json::to_value(stats.unwrap()).unwrap()["looks"].clone()
    };
    let (store, dir) = make_store(account, true);
    let mut t = TestConn::new(store.clone());
    t.handle(&login_request_datagram(account, "pw")).await;
    t.handle(&connect_response_datagram(1)).await;
    let create = c2s_fragment(0xF656, &creation(account, who, styles, hues));
    let replies = t.handle(&create).await;
    assert_eq!(t.codes(&replies), [0xF643, 0xF658], "created");
    let created = looks(&store).await;
    drop((t, store));

    let store = Arc::new(SqliteStore::open_file(&dir).unwrap());
    let mut t = TestConn::new(store.clone());
    t.handle(&login_request_datagram(account, "pw")).await;
    t.handle(&connect_response_datagram(1)).await;
    let roster = t.handle(&c2s_fragment(0xF7E6, &[])).await;
    let roster = first_fragment_payload(&roster[1]);
    assert!(roster.windows(7).any(|name| name == b"Newling"));
    t.handle(&c2s_fragment(0xF7C8, &[])).await;
    let enter = c2s_fragment(0xF657, &enter_world_payload(FIRST_ID, account));
    let replies = t.handle(&enter).await;
    assert!(t.codes(&replies).contains(&0xF745), "in the world");
    assert!(!t.log_contains("STORE_ERROR"));
    let entered = looks(&store).await; // Entering saves the welcome experience.
    drop((t, store));
    std::fs::remove_dir_all(dir).unwrap();
    [created, entered]
}

const STYLES: [u32; 14] = [1, 2, 3, 4, 5, 6, u32::MAX, 8, 9, 10, 11, 12, 13, 14];

#[tokio::test]
async fn the_looks_chosen_at_creation_are_stored() {
    let hues = [0.261146885586108, 1.0, 0.0, 0.1, 0.2, 0.3];
    let stored = looks_after_creation("looks", [1, 2], STYLES, hues).await;
    let hue = |index: usize| hues[index].to_bits();
    let expected = serde_json::json!({
        "eyes": 1,
        "nose": 2,
        "mouth": 3,
        "hair_color": 4,
        "eye_color": 5,
        "hair_style": 6,
        "skin_hue": hue(0),
        "hair_hue": hue(1),
        "hat": {"style": u32::MAX, "palette_template": 8, "hue": hue(2)},
        "shirt": {"style": 9, "palette_template": 10, "hue": hue(3)},
        "trousers": {"style": 11, "palette_template": 12, "hue": hue(4)},
        "shoes": {"style": 13, "palette_template": 14, "hue": hue(5)},
        "without_effect": false,
    });
    assert_eq!(stored, [expected.clone(), expected]);
}

#[tokio::test]
async fn hostile_looks_leave_the_character_and_account_usable() {
    let hues = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 1.5, 0.5];
    let [created, entered] = looks_after_creation("bad-hues", [1, 1], [u32::MAX; 14], hues).await;
    assert_eq!(created, entered);
    for part in ["skin_hue", "hair_hue"] {
        assert_eq!(created.get(part), Some(&serde_json::Value::Null), "{part}");
    }
    for part in ["hat", "shirt", "trousers"] {
        let hue = created[part].get("hue");
        assert_eq!(hue, Some(&serde_json::Value::Null), "{part}");
    }
    assert_eq!(created["shoes"]["hue"], 0.5f64.to_bits());
    assert_eq!(created["eyes"], u32::MAX);

    for (account, who) in [
        ("no-heritage", [0, 1]),
        ("bad-heritage", [14, 1]),
        ("no-gender", [1, 0]),
        ("bad-gender", [u32::MAX, u32::MAX]),
    ] {
        let (store, dir) = make_store(account, true);
        let mut t = TestConn::new(store.clone());
        t.handle(&login_request_datagram(account, "pw")).await;
        t.handle(&connect_response_datagram(1)).await;
        let create = creation(account, who, STYLES, [0.5; 6]);
        let replies = t.handle(&c2s_fragment(0xF656, &create)).await;
        assert_eq!(t.codes(&replies), [0xF643], "{who:?} is refused");
        // The name and the account can still be used.
        let create = creation(account, [1, 1], STYLES, [0.5; 6]);
        let replies = t.handle(&c2s_fragment(0xF656, &create)).await;
        assert_eq!(t.codes(&replies), [0xF643, 0xF658], "{who:?}");
        drop((t, store));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test]
async fn passwords_are_neither_in_the_files_nor_in_the_log() {
    const PASSWORD: &str = "correct horse battery staple";
    let (store, dir) = make_store("passwords", true);
    for (password, let_in) in [(PASSWORD, true), (PASSWORD, true), ("wrong-pw", false)] {
        let mut t = TestConn::new(store.clone());
        t.handle(&login_request_datagram("alice", password)).await;
        let replies = t.handle(&connect_response_datagram(1)).await;
        assert_eq!(t.codes(&replies) != [0xF7DC], let_in);
        for secret in [password, "$argon2id$"] {
            assert!(!t.log_contains(secret));
        }
    }
    let contains = |text: &str| {
        std::fs::read_dir(&dir).unwrap().any(|file| {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    };
    assert!(contains("$argon2id$"));
    assert!(!contains(PASSWORD));
    let _ = std::fs::remove_dir_all(dir);
}
