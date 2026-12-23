//! End-to-end tests for the local `gromnie-server` binary over real UDP
//! with the SQLite store (the default path).
//!
//! Covers the basic user/flow set:
//!   - login + roster (character select) + enter world
//!   - login failure (wrong password for an existing account)
//!   - character creation + roster re-send + entering the world as the new character
//!   - chat echo
//!   - persistence across restart (account survives a binary restart)
//!   - clients that use a separate socket for each server port
//!
//! Each test spawns the real binary with a fresh temp `DATA_DIR` and
//! drives it with the real `gromnie-client`.

use std::io::Cursor;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
use gromnie_client::api::GromnieClient;
use gromnie_client::client::Scene;
use gromnie_client::client::ace_protocol::{
    AceCharGenConfig, AceCharGenResult, RawSkillAdvancementClass,
};
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};
use gromnie_server_core::protocol::{
    OPCODE_DDD_RESPONSE_UP_TO_DATE, build_c2s_fragment_packet, build_c2s_packet,
};

/// A port for a server to use along with the one after it.
///
/// These are below the ports that operating systems hand out, so they can't
/// clash with a client's. On Windows, a client can be given the same port as a
/// server that's only bound to 127.0.0.1, and then it never gets any replies.
fn next_port() -> u16 {
    static USED: AtomicU16 = AtomicU16::new(0);
    // Keep test processes that run at the same time apart.
    let first = 20_000 + (std::process::id() % 600) as u16 * 20;
    first + USED.fetch_add(2, Ordering::Relaxed)
}

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gromnie-local-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TestServer {
    child: Child,
    port: u16,
    dir: PathBuf,
}

impl TestServer {
    fn spawn(tag: &str, data_dir: Option<PathBuf>) -> Self {
        Self::spawn_with_args(tag, data_dir, Vec::new())
    }

    fn spawn_with_args(tag: &str, data_dir: Option<PathBuf>, extra_args: Vec<String>) -> Self {
        // Something else can be using the ports, which makes the server exit.
        // Try again with others if so.
        let mut last_log = String::new();
        for _attempt in 0..5 {
            let port = next_port();
            let dir = data_dir.clone().unwrap_or_else(|| temp_data_dir(tag));
            let log_path = dir.join("server.log");
            let log = std::fs::File::create(&log_path).unwrap();
            let log2 = log.try_clone().unwrap();
            let mut child = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
                .args(["--host", "127.0.0.1", "--port", &port.to_string()])
                .args(&extra_args)
                .env("DATA_DIR", &dir)
                .env("GROMNIE_LOG_LEVEL", "info") // Its log says when it's ready
                .stdout(std::process::Stdio::from(log))
                .stderr(std::process::Stdio::from(log2))
                .spawn()
                .expect("spawn gromnie-server");
            let deadline = Instant::now() + Duration::from_secs(30);
            while child.try_wait().expect("try_wait").is_none() {
                let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                // The server logs this once both of its sockets are bound.
                if log.contains("(UDP world)") {
                    return Self { child, port, dir };
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    panic!("gromnie-server didn't start in time, log: {log}");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            last_log = std::fs::read_to_string(&log_path).unwrap_or_default();
        }
        panic!("gromnie-server exited in all 5 attempts, last log: {last_log}");
    }

    /// Kill this server without removing the temp dir. Consumes the guard,
    /// so the temp dir is not cleaned up here (the restart test cleans it at
    /// the end).
    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Prevent Drop::drop from removing the temp dir — the restart test
        // re-uses it.
        std::mem::forget(self);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.dir.join("server.log")).unwrap_or_default();
            eprintln!("gromnie-server log:\n{log}");
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn login_roster_enter_world_and_chat() {
    let server = TestServer::spawn("login", None);
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-login", "pw")
        .with_character("Hero")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");

    // Auto-login enters the world as Hero.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if matches!(client.scene(), Scene::InWorld(_)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out entering the world: {:?}",
            client.scene()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Roster lists the sentinel character.
    let characters = client.list_characters();
    assert!(
        characters.iter().any(|c| c.name == "Hero"),
        "roster should contain the Hero sentinel, got {:?}",
        characters
    );

    // Chat echo, for a short message and one that has to be split.
    let mut events = client.subscribe();
    for text in ["hello from local e2e".to_string(), "long ".repeat(200)] {
        client.say(&text).await.expect("say should queue");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
                Ok(Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSpeech {
                    message,
                    ..
                }))))
                    if message == text =>
                {
                    break;
                }
                Ok(Err(_)) => panic!("event stream closed before chat echo"),
                Ok(Ok(_)) | Err(_) => {} // keep looking until the deadline
            }
            assert!(Instant::now() < deadline, "timed out waiting for chat echo");
        }
    }
}

#[tokio::test]
async fn login_failure_rejected() {
    let server = TestServer::spawn("login-failure", None);

    // Create the account first.
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-failure", "pw")
        .with_character("Hero")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("account creation login should succeed");
    drop(client);

    // Wrong password: the server rejects, the client's connect fails.
    let result = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-failure", "wrong-pw")
        .with_login_timeout(Duration::from_secs(5))
        .connect()
        .await;
    assert!(
        result.is_err(),
        "wrong password should fail the login, got Ok({:?})",
        result.map(|c| c.scene())
    );
}

#[tokio::test]
async fn character_creation_and_world_entry() {
    let server = TestServer::spawn("char-create", None);
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-charcreate", "pw")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");

    // No character auto-selected: the roster arrives on connect.
    let characters = client.list_characters();
    assert!(characters.iter().any(|c| c.name == "Hero"));

    // Create a new character via the ACE fallback path.
    let name = "E2Eling";
    let config = AceCharGenConfig {
        heritage: asheron_rs::enums::HeritageGroup::Aluvian,
        gender: asheron_rs::enums::Gender::Male,
        eyes_strip: 0,
        nose_strip: 0,
        mouth_strip: 0,
        hair_color: 0,
        eye_color: 0,
        hair_style: 0,
        headgear_style: 0,
        headgear_color: 0,
        shirt_style: 0,
        shirt_color: 0,
        trousers_style: 0,
        trousers_color: 0,
        footwear_style: 0,
        footwear_color: 0,
        skin_shade: 0,
        hair_shade: 0,
        headgear_shade: 0,
        shirt_shade: 0,
        trousers_shade: 0,
        tootwear_shade: 0,
        template_num: 1,
        strength: 10,
        endurance: 0,
        coordination: 0,
        quickness: 0,
        focus: 0,
        self_: 0,
        slot: 0,
        class_id: 0x14,
        skills: asheron_rs::types::PackableList {
            count: 1,
            list: vec![RawSkillAdvancementClass(2)],
        },
        name: name.to_string(),
        start_area: 0,
        is_admin: 0,
        is_envoy: 0,
        validation: 0,
    };
    let char_gen = AceCharGenResult::from_generic(config);
    let mut events = client.subscribe();
    client
        .create_character_ace(char_gen)
        .expect("create request should queue");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut found = false;
    while Instant::now() < deadline {
        if let Ok(Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::LoginCharacterSet {
            characters,
            ..
        })))) = tokio::time::timeout(Duration::from_secs(5), events.recv()).await
            && characters.iter().any(|c| c.name.eq_ignore_ascii_case(name))
        {
            found = true;
            break;
        }
    }
    assert!(found, "new character should appear in the roster");

    // Enter the world as the new character.
    client
        .enter_world(name)
        .await
        .expect("enter world should succeed");
    assert!(
        matches!(client.scene(), Scene::InWorld(_)),
        "should be in the world as {name:?}"
    );
}

#[tokio::test]
async fn account_persists_across_restart() {
    let dir = temp_data_dir("restart");

    // Start the server, log in, and create the account.
    {
        let server = TestServer::spawn("restart", Some(dir.clone()));
        let port = server.port;
        let client = GromnieClient::builder()
            .with_server(format!("127.0.0.1:{}", port))
            .with_account("e2e-restart", "pw")
            .with_character("Hero")
            .with_connect_timeout(Duration::from_secs(45))
            .connect()
            .await
            .expect("initial login should succeed");
        // Let the roster arrive, then drop the client and kill the server.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(client.scene(), Scene::InWorld(_)) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop(client);
        // Stop the server — this simulates a restart boundary.
        server.kill();
    }

    // Restart the server against the same DATA_DIR.
    let server = TestServer::spawn("restart", Some(dir.clone()));
    let port_used = server.port;

    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", port_used))
        .with_account("e2e-restart", "pw")
        .with_character("Hero")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login after restart should succeed");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if matches!(client.scene(), Scene::InWorld(_)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out entering the world after restart"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let characters = client.list_characters();
    assert!(
        characters.iter().any(|c| c.name == "Hero"),
        "Hero roster should persist across the restart, got {:?}",
        characters
    );

    // The second guard cleans up the dir on drop.
    server.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn idle_connection_is_reaped_by_the_timer_child_task() {
    // Server with a 1s idle timeout. The connection task re-arms its idle
    // timer child on every inbound datagram; once the client goes quiet for
    // 1s, the child task fires and the connection task shuts down — the log
    // records it.
    let server = TestServer::spawn_with_args(
        "idle-timeout",
        None,
        vec!["--idle-timeout-secs".to_string(), "1".to_string()],
    );
    let port = server.port;

    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", port))
        .with_account("e2e-idle", "pw")
        .with_character("Hero")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");

    // Wait for the client to go quiet (past the 1s idle timeout), then
    // poll the server log for the shutdown line.
    let log_path = server.dir.join("server.log");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(log) = std::fs::read_to_string(&log_path)
            && log.contains("shutting down")
        {
            let _ = client; // keep the client alive on the happy path
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for idle-shutdown log line"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// A client with a socket for each of the server's ports, which is what
/// `gromnie-proxy` uses, so its packets come from two addresses.
struct TwoSocketClient {
    account: &'static str,
    login: tokio::net::UdpSocket,
    world: tokio::net::UdpSocket,
}

fn contains(datagram: &[u8], text: &str) -> bool {
    datagram
        .windows(text.len())
        .any(|bytes| bytes == text.as_bytes())
}

async fn recv(socket: &tokio::net::UdpSocket) -> Vec<u8> {
    let mut buf = vec![0; 2048];
    let len = tokio::time::timeout(Duration::from_secs(10), socket.recv(&mut buf))
        .await
        .expect("the server should reply")
        .unwrap();
    buf.truncate(len);
    buf
}

impl TwoSocketClient {
    async fn connect(server: &TestServer, account: &'static str) -> Self {
        let login = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        login.connect(("127.0.0.1", server.port)).await.unwrap();
        let world = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        world.connect(("127.0.0.1", server.port + 1)).await.unwrap();
        Self {
            account,
            login,
            world,
        }
    }

    /// Returns the cookie from the server's reply.
    async fn request_login(&self) -> u64 {
        let mut payload = Vec::new();
        let mut cursor = Cursor::new(&mut payload);
        write_string(&mut cursor, "1802").unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_u32(&mut cursor, 2).unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_i32(&mut cursor, 0).unwrap();
        write_string(&mut cursor, self.account).unwrap();
        write_string(&mut cursor, "").unwrap();
        write_string32l(&mut cursor, "pw", false).unwrap();
        let size = payload.len() as u16;
        let flags = PacketHeaderFlags::LOGIN_REQUEST;
        self.login
            .send(&build_c2s_packet(0, flags, 0, 0, size, 0, &payload))
            .await
            .unwrap();
        // The cookie follows the header and an 8-byte time.
        let reply = recv(&self.login).await;
        u64::from_le_bytes(reply[28..36].try_into().unwrap())
    }

    async fn respond(&self, cookie: u64) {
        let flags = PacketHeaderFlags::CONNECT_RESPONSE;
        self.world
            .send(&build_c2s_packet(
                0,
                flags,
                0,
                0,
                8,
                1,
                &cookie.to_le_bytes(),
            ))
            .await
            .unwrap();
        recv(&self.world).await;
    }

    /// Returns the packet with the character list.
    async fn roster(&self) -> Vec<u8> {
        let ddd = build_c2s_fragment_packet(2, 1, 0, 1, OPCODE_DDD_RESPONSE_UP_TO_DATE, &[0; 12]);
        self.login.send(&ddd).await.unwrap();
        loop {
            let packet = recv(&self.login).await;
            if contains(&packet, "Hero") {
                return packet;
            }
        }
    }
}

#[tokio::test]
async fn clients_can_use_a_socket_per_port() {
    let server = TestServer::spawn("two-sockets", None);
    let a = TwoSocketClient::connect(&server, "account-a").await;
    let b = TwoSocketClient::connect(&server, "account-b").await;

    let cookie_a = a.request_login().await;
    let cookie_b = b.request_login().await;
    b.respond(cookie_b).await;
    a.respond(cookie_a).await;

    for client in [&a, &b] {
        let roster = client.roster().await;
        assert!(
            contains(&roster, client.account),
            "{} should get its own character list",
            client.account
        );
    }
}
