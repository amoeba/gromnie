//! End-to-end tests for the Cloudflare Worker driver with D1 storage.
//!
//! Each test boots `wrangler dev` (local D1) and drives the worker with the
//! real `gromnie-client` over UDP. They need `npx` and a built worker, so they
//! only run with `--ignored`. Build it again after each change: the tests can't
//! tell whether it's an old one. `GROMNIE_E2E_WORKER=workerd` uses workerd with
//! `workerd.capnp` instead, which is how to self-host it.

use std::io::{Cursor, Read, Write};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use asheron_rs::enums::{
    AttackHeight, C2SMessage, CombatMode, ConfirmationType, ContractId, ContractStage, GameAction,
    GameEvent, NetAuthType, PacketHeaderFlags, S2CMessage, SkillId,
};
use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
use gromnie_client::api::{ApiError, GromnieClient};
use gromnie_client::client::Scene;
use gromnie_events::{
    CONFIRMATION_TYPE_FELLOWSHIP, ClientEvent, GameEventMsg, ProtocolEvent, S2CEvent,
};
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::placements;
use gromnie_server_core::items::{ItemRecord, Move, Position, Spot, store as item_store};
use gromnie_server_core::protocol::{
    OPCODE_DDD_INTERROGATION, OPCODE_LOGIN_ACCOUNT_BOOTED, build_c2s_fragment_packet,
    build_c2s_packet, parse_fragment,
};
use gromnie_server_core::rooms::{self, Rooms};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::tickets::{MAX_SECONDS, Ticket, TicketKey};
use gromnie_server_core::{fixtures, monsters, npcs, portals, skills};

/// The ID of the first character on a new server.
const FIRST_ID: u32 = 0x5000_0001;

/// Whether to run the worker with workerd instead of `wrangler dev`.
fn uses_workerd() -> bool {
    std::env::var("GROMNIE_E2E_WORKER").is_ok_and(|runtime| runtime == "workerd")
}

/// Fail if there's nothing to test. If the tests only skipped themselves, they'd
/// look like they passed.
fn require_worker() {
    assert!(
        Path::new("build/index.js").exists(),
        "there's no worker in build/. Run `worker-build --release --panic-unwind` in crates/gromnie-server-worker first"
    );
    let npx = Command::new("npx").arg("--version").output();
    assert!(npx.is_ok(), "npx isn't installed: {npx:?}");
}

/// A port for the server. Clients use the next one for the world, so it's never the last.
fn free_udp_port() -> u16 {
    loop {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        if port < u16::MAX {
            return port;
        }
    }
}

fn free_http_port() -> u16 {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    socket.local_addr().unwrap().port()
}

struct WorkerGuard {
    child: Child,
    temp_dir: PathBuf,
    persist: PathBuf,
    pub port_http: u16,
}

impl WorkerGuard {
    fn new(tag: &str, port_udp: u16, port_http: u16, persist: &PathBuf, label: &str) -> Self {
        let worker_dir = std::fs::canonicalize(".").unwrap();
        let temp_dir = std::env::temp_dir().join(format!(
            "gromnie-worker-e2e-{tag}-{}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let config = temp_dir.join("wrangler.toml");
        let toml = format!(
            r#"name = "gromnie-server"
main = "{worker_dir}/build/index.js"
compatibility_date = "2026-12-18"
compatibility_flags = ["udp_ingress"]

[vars]
TICKET_SERVER = "here"
TICKET_KEY = "{ticket_key}"

[[connect]]
protocol = "udp"
port = {port_udp}

[[durable_objects.bindings]]
name = "WORLD_OBJECT"
class_name = "WorldObject"

[[migrations]]
tag = "v1"
new_sqlite_classes = ["WorldObject"]

[[d1_databases]]
binding = "AUTH"
database_name = "gromnie-auth"
database_id = "00000000-0000-0000-0000-000000000001"

[[d1_databases]]
binding = "SHARD"
database_name = "gromnie-shard"
database_id = "00000000-0000-0000-0000-000000000002"

[[d1_databases]]
binding = "WORLD"
database_name = "gromnie-world"
database_id = "00000000-0000-0000-0000-000000000003"
"#,
            worker_dir = worker_dir.display(),
            ticket_key = ticket_key().public()
        );
        std::fs::write(&config, &toml).unwrap();

        let log = std::fs::File::create(temp_dir.join("wrangler.log")).unwrap();
        let log2 = log.try_clone().unwrap();
        let mut cmd = Command::new("npx");
        if uses_workerd() {
            std::fs::create_dir_all(persist).unwrap();
            cmd.args(["--yes", "workerd@latest", "serve", "--experimental"])
                .args(["--verbose", "workerd.capnp"])
                .args(["--socket-addr", &format!("udp=127.0.0.1:{port_udp}")])
                .args(["--socket-addr", &format!("http=127.0.0.1:{port_http}")])
                .arg(format!("--directory-path=data={}", persist.display()));
        } else {
            cmd.arg("wrangler@latest")
                .arg("dev")
                .arg("--config")
                .arg(&config)
                .arg("--ip")
                .arg("127.0.0.1")
                .arg("--port")
                .arg(port_http.to_string())
                // Any free port for debugging. By default, wrangler looks whether
                // 9229 is free and only opens it later, so workers that start at
                // the same time can fail with "Address already in use".
                .args(["--inspector-port", "0"])
                .arg("--persist-to")
                .arg(persist);
        }
        cmd.current_dir(&worker_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log2));
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn().expect("spawn the worker");

        WorkerGuard {
            child,
            temp_dir,
            persist: persist.clone(),
            port_http,
        }
    }

    fn health_check(&self) -> Option<String> {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.port_http)).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .ok()?;
        let req = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            self.port_http
        );
        stream.write_all(req.as_bytes()).ok()?;
        let mut body = String::new();
        let _ = stream.read_to_string(&mut body);
        Some(body)
    }

    /// What it says about its storage once it's up.
    fn first_answer(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if let Some(answer) = self.health_check()
                && answer.contains("\"storage\"")
            {
                return answer;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the worker didn't answer");
    }

    fn wait_ready(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(body) = self.health_check()
                && body.contains("\"storage\":\"d1\"")
            {
                // It would say the same again.
                assert!(body.contains("\"migrated\":true"), "{body}");
                return true;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                eprintln!(
                    "the worker exited early: {status}\n{}",
                    std::fs::read_to_string(self.temp_dir.join("wrangler.log")).unwrap_or_default()
                );
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        false
    }

    /// Kill this guard without removing the temp dir or persist dir. Consumes
    /// the guard so later cleanup can re-use the persist dir (restart test).
    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        kill_tree(self.child.id());
        // Prevent Drop from removing the dirs — the restart test re-uses them.
        std::mem::forget(self);
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        kill_tree(self.child.id());
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

#[cfg(unix)]
fn kill_tree(pid: u32) {
    // Kill the workerd process group, and wait until its ports are free again.
    // After a SIGTERM, workerd can take half a minute to finish.
    for signal in ["-TERM", "-KILL"] {
        let kill = |signal: &str| {
            let group = format!("-{pid}");
            let output = Command::new("kill").args([signal, &group]).output();
            output.is_ok_and(|output| output.status.success())
        };
        kill(signal);
        let deadline = Instant::now() + Duration::from_secs(2);
        while kill("-0") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(not(unix))]
fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .arg("/PID")
        .arg(pid.to_string())
        .arg("/T")
        .arg("/F")
        .status();
}

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_flow_and_durability() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-dur",
        std::process::id()
    ));

    // First boot: fresh D1 databases.
    let mut worker = WorkerGuard::new("dur", port_udp, port_http, &persist, "first");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker did not become ready (health endpoint)"
    );

    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port_udp}"))
        .with_account("worker-e2e", "pw")
        .with_connect_timeout(Duration::from_secs(20))
        .connect()
        .await
        .expect("login should succeed");
    client.create_character("Hero").await.expect("create Hero");
    client.enter_world("Hero").await.expect("enter the world");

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
    let characters = client.list_characters();
    assert!(
        characters.iter().any(|c| c.name == "Hero"),
        "roster should contain Hero: {characters:?}"
    );

    // Kill the worker and restart with the same persist dir — the account
    // and Hero character must survive (D1 durability proof).
    let persist2 = worker.persist.clone();
    worker.kill();

    let port_udp2 = free_udp_port();
    let port_http2 = free_http_port();
    let mut worker = WorkerGuard::new("dur2", port_udp2, port_http2, &persist2, "second");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker failed to restart"
    );

    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port_udp2}"))
        .with_account("worker-e2e", "pw")
        .with_character("Hero")
        .with_connect_timeout(Duration::from_secs(20))
        .connect()
        .await
        .expect("login should succeed after restart");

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

    let persist3 = worker.persist.clone();
    let temp3 = worker.temp_dir.clone();
    worker.kill();
    let _ = std::fs::remove_dir_all(&persist3);
    let _ = std::fs::remove_dir_all(&temp3);
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_chat_echo() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-chat",
        std::process::id()
    ));

    let mut worker = WorkerGuard::new("chat", port_udp, port_http, &persist, "chat");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker did not become ready"
    );

    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port_udp}"))
        .with_account("worker-chat", "pw")
        .with_connect_timeout(Duration::from_secs(20))
        .connect()
        .await
        .expect("login should succeed");
    client.create_character("Hero").await.expect("create Hero");
    client.enter_world("Hero").await.expect("enter the world");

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

    let text = "hello from worker e2e";
    let mut events = client.subscribe();
    client.say(text).await.expect("say should queue");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_speech = false;
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSpeech {
                message: speech,
                ..
            })))) => {
                if speech.contains(text) {
                    saw_speech = true;
                    break;
                }
            }
            Ok(Ok(_)) => continue,
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }
    assert!(saw_speech, "did not see HearSpeech echo for {text:?}");

    let persist2 = worker.persist.clone();
    let temp2 = worker.temp_dir.clone();
    worker.kill();
    let _ = std::fs::remove_dir_all(&persist2);
    let _ = std::fs::remove_dir_all(&temp2);
}

fn login_request(account: &str) -> Vec<u8> {
    login_request_with(account, "pw")
}

fn login_request_with(account: &str, password: &str) -> Vec<u8> {
    login_request_of(NetAuthType::AccountPassword, account, password)
}

fn login_request_of(auth_type: NetAuthType, account: &str, secret: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut cursor = Cursor::new(&mut payload);
    write_string(&mut cursor, "1802").unwrap();
    write_u32(&mut cursor, 0).unwrap();
    write_u32(&mut cursor, auth_type as u32).unwrap();
    write_u32(&mut cursor, 0).unwrap();
    write_i32(&mut cursor, 0).unwrap();
    write_string(&mut cursor, account).unwrap();
    write_string(&mut cursor, "").unwrap();
    write_string32l(&mut cursor, secret, false).unwrap();
    let size = payload.len() as u16;
    let flags = PacketHeaderFlags::LOGIN_REQUEST;
    let packet = build_c2s_packet(0, flags, 0, 0, size, 0, &payload);
    PacketSealer::default().seal(&packet)
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_accepts_several_new_accounts() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-accounts",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("accounts", port_udp, port_http, &persist, "accounts");
    let ready = worker.wait_ready(Duration::from_secs(120));

    let replied = ["account-a", "account-b"].map(|account| {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        socket
            .send_to(&login_request(account), ("127.0.0.1", port_udp))
            .unwrap();
        socket.recv(&mut [0; 2048]).is_ok()
    });

    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
    assert!(ready, "worker did not become ready");
    assert_eq!(replied, [true, true], "both logins should get a reply");
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_registers_a_name_with_one_password() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-register",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("register", port_udp, port_http, &persist, "register");
    let ready = worker.wait_ready(Duration::from_secs(120));

    // Both look the account up before either creates it, or this proves
    // nothing. Several attempts make that likely. With more, the server would
    // ignore some.
    let logins: Vec<_> = (0..5)
        .map(|attempt| {
            let sockets = [(); 2].map(|()| UdpSocket::bind(("127.0.0.1", 0)).unwrap());
            for (socket, password) in sockets.iter().zip(["one", "two"]) {
                let request = login_request_with(&format!("race-{attempt}"), password);
                socket.send_to(&request, ("127.0.0.1", port_udp)).unwrap();
            }
            sockets
        })
        .collect();
    let let_in: Vec<usize> = logins
        .iter()
        .map(|sockets| {
            let answers = sockets
                .iter()
                .map(|socket| is_let_in(socket).expect("no answer"));
            answers.filter(|let_in| *let_in).count()
        })
        .collect();

    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
    assert!(ready, "worker did not become ready");
    assert_eq!(let_in, [1; 5], "how many got in with each name");
}

/// Whether the server lets someone in, or `None` if it doesn't answer.
fn logs_in(port: u16, account: &str, password: &str) -> Option<bool> {
    gets_in(port, &login_request_with(account, password))
}

fn gets_in(port: u16, request: &[u8]) -> Option<bool> {
    let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    socket.send_to(request, ("127.0.0.1", port)).unwrap();
    is_let_in(&socket)
}

/// Whether the answer to a login lets the client in, or says why it can't.
fn is_let_in(socket: &UdpSocket) -> Option<bool> {
    let timeout = Some(Duration::from_secs(10));
    socket.set_read_timeout(timeout).unwrap();
    let mut datagram = [0; 2048];
    loop {
        let length = socket.recv(&mut datagram).ok()?;
        match parse_fragment(&datagram[..length]) {
            Some((_, OPCODE_DDD_INTERROGATION, _)) => return Some(true),
            Some((_, OPCODE_LOGIN_ACCOUNT_BOOTED, _)) => return Some(false),
            _ => {}
        }
    }
}

/// The key that signs login tickets in these tests.
fn ticket_key() -> TicketKey {
    TicketKey::from_secret("AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE").unwrap()
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_takes_a_ticket_once() {
    if uses_workerd() {
        return; // `workerd.capnp` has no key for tickets.
    }
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-tickets",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("tickets", port_udp, port_http, &persist, "first");
    let ready = worker.wait_ready(Duration::from_secs(120));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let ticket = Ticket::new(
        "here",
        "ari",
        "did:web:ari.example.org",
        now + MAX_SECONDS - 5,
    )
    .unwrap()
    .creating();
    let ticket = ticket_key().sign(&ticket).unwrap();
    let request = login_request_of(NetAuthType::GlsTicket, "ari", &ticket);
    let first = gets_in(port_udp, &request);
    let second = gets_in(port_udp, &request);
    let new_ticket = |did| {
        let ticket = Ticket::new("here", "ari", did, now + MAX_SECONDS - 5).unwrap();
        let ticket = ticket_key().sign(&ticket).unwrap();
        login_request_of(NetAuthType::GlsTicket, "ari", &ticket)
    };
    let someone = gets_in(port_udp, &new_ticket("did:web:someone.example.org"));
    let again = gets_in(port_udp, &new_ticket("did:web:ari.example.org"));
    worker.kill();

    // The object forgets everything when it stops, but the database doesn't.
    let (port_udp, port_http) = (free_udp_port(), free_http_port());
    let mut worker = WorkerGuard::new("tickets2", port_udp, port_http, &persist, "second");
    let ready = ready && worker.wait_ready(Duration::from_secs(120));
    let third = gets_in(port_udp, &request);
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
    assert!(ready, "worker did not become ready");
    assert_eq!([first, second, third], [true, false, false].map(Some));
    let linked = [someone, again];
    assert_eq!(linked, [false, true].map(Some), "only for its owner");
}

/// The real client's login has to fail at once, and say why.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_explains_a_wrong_password() {
    require_worker();

    let port = free_udp_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-wrong",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("wrong", port, free_http_port(), &persist, "wrong");
    let ready = worker.wait_ready(Duration::from_secs(120));
    assert!(ready && logs_in(port, "ann", "pw") == Some(true));
    let login = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port}"))
        .with_account("ann", "guess")
        .with_connect_timeout(Duration::from_secs(20))
        .connect();
    let refused = login.await.err();
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
    assert!(
        matches!(&refused, Some(ApiError::Authentication(why)) if why.contains("password")),
        "{refused:?}"
    );
}

/// Open the file in which the local D1 keeps accounts.
fn auth_database(dir: &std::path::Path) -> Option<rusqlite::Connection> {
    std::fs::read_dir(dir).unwrap().find_map(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            return auth_database(&path);
        }
        if path.extension()? != "sqlite" {
            return None;
        }
        let sql = rusqlite::Connection::open(path).unwrap();
        sql.table_exists(None, "accounts").unwrap().then_some(sql)
    })
}

/// Older versions stored passwords as plain text.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_refuses_accounts_from_an_older_version() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-plain",
        std::process::id()
    ));
    let port = free_udp_port();
    let mut worker = WorkerGuard::new("plain", port, free_http_port(), &persist, "first");
    assert!(worker.wait_ready(Duration::from_secs(120)));
    assert_eq!(logs_in(port, "ann", "right"), Some(true));
    assert_eq!(logs_in(port, "ann", "wrong"), Some(false));
    drop(worker);

    let sql = auth_database(&persist).unwrap();
    let hash: String = sql
        .query_one("SELECT password_hash FROM accounts", [], |row| row.get(0))
        .unwrap();
    assert!(hash.starts_with("$argon2id$"), "{hash}");
    sql.execute_batch(
        "DROP TABLE accounts;
        CREATE TABLE accounts (name TEXT PRIMARY KEY, password TEXT NOT NULL, created_at REAL NOT NULL);
        INSERT INTO accounts VALUES ('ann', 'plain', 0);",
    )
    .unwrap();
    drop(sql);

    let port = free_udp_port();
    let worker = WorkerGuard::new("plain", port, free_http_port(), &persist, "second");
    let deadline = Instant::now() + Duration::from_secs(120);
    let health = loop {
        match worker.health_check() {
            Some(body) if body.contains("migrated") => break body,
            _ => assert!(Instant::now() < deadline, "no health endpoint"),
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(health.contains("plain text. Delete it"), "{health}");
    for account in ["ann", "bob"] {
        assert_eq!(logs_in(port, account, "plain"), None, "{account}");
    }
    let log = std::fs::read_to_string(worker.temp_dir.join("wrangler.log")).unwrap();
    assert!(log.contains("plain text. Delete it"), "{log}");
    drop(worker);

    let sql = auth_database(&persist).unwrap();
    let kept: (String, String) = sql
        .query_one("SELECT name, password FROM accounts", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(kept, ("ann".to_string(), "plain".to_string()));
    let _ = std::fs::remove_dir_all(&persist);
}

fn string_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_string(&mut Cursor::new(&mut bytes), text).unwrap();
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A client that knows about skills, which `GromnieClient` doesn't.
struct SkillClient(UdpSocket, Mutex<PacketSealer>);

impl SkillClient {
    /// Log in, and get to character select.
    fn connect(port: u16) -> Self {
        Self::connect_as(port, "worker-skills")
    }

    fn connect_as(port: u16, account: &str) -> Self {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let timeout = Some(Duration::from_secs(10));
        socket.set_read_timeout(timeout).unwrap();
        socket.connect(("127.0.0.1", port)).unwrap();
        socket.send(&login_request(account)).unwrap();
        let mut reply = [0; 2048];
        let size = socket.recv(&mut reply).unwrap();
        let mut sealer = PacketSealer::default();
        sealer.receive(&reply[..size]);
        // The cookie is after the header and the time.
        let flags = PacketHeaderFlags::CONNECT_RESPONSE;
        let answer = build_c2s_packet(0, flags, 0, 0, 8, 0, &reply[28..36]);
        socket.send(&sealer.seal(&answer)).unwrap();
        let client = Self(socket, sealer.into());
        client.send(0xF7E6, &words(&[0, 0])); // No data files
        client.wait_for(&0xF658u32.to_le_bytes()); // The list of characters
        client
    }

    fn send(&self, opcode: u32, payload: &[u8]) {
        let packet = build_c2s_fragment_packet(2, 0, 0, 1, opcode, payload);
        let packet = self.1.lock().unwrap().seal(&packet);
        self.0.send(&packet).unwrap();
    }

    /// Wait for a datagram that has these bytes. Returns all that arrived.
    fn wait_for(&self, expected: &[u8]) -> Vec<u8> {
        let mut datagram = [0; 2048];
        let mut received = Vec::new();
        loop {
            let what = String::from_utf8_lossy(expected);
            let size = self.0.recv(&mut datagram);
            let size = size.unwrap_or_else(|err| panic!("waiting for {what:?}: {err}"));
            received.extend(&datagram[..size]);
            if datagram[..size]
                .windows(expected.len())
                .any(|w| w == expected)
            {
                return received;
            }
        }
    }

    fn enter(&self, character: u32) {
        self.enter_as("worker-skills", character);
    }

    fn enter_as(&self, account: &str, character: u32) {
        self.enter_with(account, character, b"Welcome to gromnie.");
    }

    /// Enter the world, and wait for a datagram that has these bytes.
    fn enter_with(&self, account: &str, character: u32, expected: &[u8]) {
        self.send(0xF7C8, &[]);
        self.wait_for(&0xF7DFu32.to_le_bytes());
        let who = [words(&[character]), string_bytes(account)];
        self.send(0xF657, &who.concat());
        self.wait_for(expected);
    }
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_stores_skills_and_spells() {
    require_worker();

    const HEALING: usize = 21;
    const WAR_MAGIC: usize = 34;
    const COOKING: u32 = 39;
    const FLAME_BOLT: u32 = 27;
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-skills",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("skills", udp, http, &persist, label);
        let ready = worker.wait_ready(Duration::from_secs(120));
        assert!(ready, "worker did not become ready");
        (worker, udp)
    };

    let (worker, port) = start("first");
    let client = SkillClient::connect(port);
    let mut classes = [0; 55];
    classes[HEALING] = 2;
    classes[WAR_MAGIC] = 2;
    let creation = [
        string_bytes("worker-skills"),
        words(&[1, 1, 1]),
        vec![0xFF; 14 * 4 + 3 * 8], // Looks. These hues are NaN,
        0.261146885586108f64.to_le_bytes().repeat(3), // and these aren't.
        words(&[0, 10, 10, 10, 10, 10, 10, 0, 0]), // Template, attributes, slot and class
        words(&[55]),
        words(&classes),
        string_bytes("Hero"),
        words(&[0; 4]),
    ];
    client.send(0xF656, &creation.concat());
    client.wait_for(&words(&[0xF643, 1, FIRST_ID])); // Created
    client.enter(FIRST_ID);
    // 52 credits, and one for level 2. Healing was 6, War Magic 16, and Cooking is 4.
    let train = words(&[0, 0x47, COOKING, 4]);
    client.send(0xF7B1, &train);
    client.wait_for(b"Cooking trained. You now have 27 credits available.");
    // Let others give permissions to loot their corpses. The number is from ACE's
    // CharacterOption (`AcceptCorpseLootingPermissions`).
    let option = GameAction::CharacterPlayerOptionChangedEvent as u32;
    client.send(0xF7B1, &words(&[0, option, 0x10, 1]));
    // Take the first spell off the first bar.
    client.send(0xF7B1, &words(&[0, 0x1E4, FLAME_BOLT, 0]));
    // The answer to this comes after that.
    client.send(0xF7B1, &train);
    client.wait_for(b"Failed to train Cooking! You now have 27 credits available.");
    drop(worker);

    // All of it is still there after a restart. Entering gave no level this time.
    let (worker, port) = start("second");
    let client = SkillClient::connect(port);
    client.send(0xF7C8, &[]);
    client.wait_for(&0xF7DFu32.to_le_bytes());
    let who = [words(&[FIRST_ID]), string_bytes("worker-skills")];
    client.send(0xF657, &who.concat());
    // The first spell bar: Force Bolt, Frost Bolt and Shock Wave.
    client.wait_for(&words(&[3, 86, 28, 64]));
    client.wait_for(b"Welcome to gromnie.");
    client.send(0xF7B1, &train);
    client.wait_for(b"Failed to train Cooking! You now have 27 credits available.");
    drop(worker);
    let file = shard_file(&persist).expect("a shard database");
    let sql = "SELECT json_extract(stats, '$.accepts_permits') FROM character_stats";
    let shard = rusqlite::Connection::open(&file).unwrap();
    assert_eq!(shard.query_row(sql, [], |row| row.get(0)), Ok(true));
    let _ = std::fs::remove_dir_all(&persist);
}

/// Anyone can send a login that seems to come from a player's address.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn other_logins_do_not_keep_a_player_out() {
    require_worker();

    let (port_udp, port_http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-forged",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("forged", port_udp, port_http, &persist, "forged");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker did not become ready"
    );
    let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    let timeout = Some(Duration::from_secs(10));
    socket.set_read_timeout(timeout).unwrap();
    socket.connect(("127.0.0.1", port_udp)).unwrap();
    let mut reply = [0; 2048];
    let mut sealer = PacketSealer::default();
    for account in ["forged", "player"] {
        socket.send(&login_request(account)).unwrap();
        // ConnectRequest, TimeSync and the question about data files
        for _ in 0..3 {
            let size = socket.recv(&mut reply).unwrap();
            sealer.receive(&reply[..size]);
        }
    }
    let client = SkillClient(socket, sealer.into());
    client.send(0xF7E6, &words(&[0, 0])); // No data files
    client.wait_for(b"player"); // The list of characters has the account

    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

type Events = tokio::sync::broadcast::Receiver<ClientEvent>;

/// Log in to a new account and enter the world as a new character.
async fn enter(port: u16, account: &str, name: &str) -> (GromnieClient, Events, u32) {
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port}"))
        .with_account(account, "pw")
        .with_connect_timeout(Duration::from_secs(20))
        .connect()
        .await
        .expect("login should succeed");
    let events = client.subscribe();
    let character = client.create_character(name).await.expect("create");
    client.enter_world(name).await.expect("enter the world");
    (client, events, character.character_id.0)
}

/// Wait for the first game event that `pick` returns something for.
async fn game_event<T>(
    events: &mut Events,
    what: &str,
    pick: impl Fn(GameEventMsg) -> Option<T>,
) -> T {
    let found = async {
        loop {
            if let ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) =
                events.recv().await.expect("event stream")
                && let Some(found) = pick(event.event)
            {
                return found;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), found)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Wait until `client` sees exactly the players with these names.
async fn sees(client: &GromnieClient, expected: &[&str], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let players = client.nearby_players();
        let names: Vec<&str> = players.iter().map(|p| p.name.as_str()).collect();
        if names == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "nearby should be {expected:?}, not {names:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Each player has their own UDP flow, and so their own worker invocation.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn players_meet_across_worker_invocations() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-meet",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("meet", port_udp, port_http, &persist, "meet");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker did not become ready"
    );

    let (leader, mut leader_events, _) = enter(port_udp, "meet-leader", "Ari").await;
    let (friend, mut friend_events, friend_id) = enter(port_udp, "meet-friend", "Bo").await;
    let soon = Duration::from_secs(10);
    sees(&friend, &["Ari"], soon).await;
    // Nothing that this client does brings it this news, so it's pushed.
    sees(&leader, &["Bo"], soon).await;

    // Others can't invite new characters at first. Once the tell is answered, the server
    // knows about the option. The code is `WeenieError::CharacterNotAvailable`.
    friend.ignore_fellowship_requests(false).await.unwrap();
    friend.tell("Nobody", "Psst").await.unwrap();
    game_event(&mut friend_events, "an answer", |event| {
        matches!(event, GameEventMsg::WeenieError { code: 0x052B }).then_some(())
    })
    .await;

    leader.create_fellowship("Cloud", true).await.unwrap();
    leader.recruit_fellow(friend_id).await.unwrap();
    let context = game_event(&mut friend_events, "an invitation", |event| match event {
        GameEventMsg::ConfirmationRequested {
            confirmation_type: CONFIRMATION_TYPE_FELLOWSHIP,
            context_id,
            ..
        } => Some(context_id),
        _ => None,
    });
    let context = context.await;
    let answer = friend.respond_to_fellowship_invite(context, true);
    answer.await.unwrap();
    for events in [&mut leader_events, &mut friend_events] {
        game_event(events, "both members", |event| match event {
            GameEventMsg::FellowshipUpdated { fellowship } => {
                (fellowship.members.len() == 2).then_some(())
            }
            GameEventMsg::FellowshipMemberUpdated { member, .. } => {
                (member.id == friend_id).then_some(())
            }
            _ => None,
        })
        .await;
    }
    leader.say_to_fellowship("Ready?").await.unwrap();
    let sender = game_event(&mut friend_events, "chat", |event| match event {
        GameEventMsg::ChannelBroadcast {
            sender_name,
            message,
            ..
        } if message == "Ready?" => Some(sender_name),
        _ => None,
    });
    assert_eq!(sender.await, "Ari");

    // Whoever disconnects is gone.
    friend.disconnect().await.unwrap();
    sees(&leader, &[], soon).await;

    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// A client that only sends what it's told to, unlike `GromnieClient`.
struct QuietClient {
    socket: UdpSocket,
    sealer: Mutex<PacketSealer>,
    id: u32,
}

impl QuietClient {
    fn enter(port: u16, account: &str, id: u32) -> Self {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        socket.connect(("127.0.0.1", port)).unwrap();
        let timeout = Some(Duration::from_secs(4));
        socket.set_read_timeout(timeout).unwrap();
        socket.send(&login_request(account)).unwrap();
        let mut reply = [0; 2048];
        let size = socket.recv(&mut reply).unwrap();
        let mut sealer = PacketSealer::default();
        sealer.receive(&reply[..size]);
        let cookie = &reply[28..36];
        let flags = PacketHeaderFlags::CONNECT_RESPONSE;
        let response = build_c2s_packet(0, flags, 0, 0, 8, 0, cookie);
        socket.send(&sealer.seal(&response)).unwrap();

        let client = Self {
            socket,
            sealer: sealer.into(),
            id,
        };
        client.message(0xF7E6, &[]); // DDD_InterrogationResponse
        client.message(0xF7C8, &[]); // Login_SendEnterWorldRequest
        client.receive(0xF7DF).expect("EnterGameServerReady");
        let enter = [id.to_le_bytes(), [0; 4]].concat(); // No account name
        client.message(0xF657, &enter); // Login_SendEnterWorld
        client.receive(0xF746).expect("CreatePlayer");
        client
    }

    fn message(&self, opcode: u32, payload: &[u8]) {
        let packet = build_c2s_fragment_packet(2, 1, 0, 1, opcode, payload);
        let packet = self.sealer.lock().unwrap().seal(&packet);
        self.socket.send(&packet).unwrap();
        // Too many at once could get lost.
        std::thread::sleep(Duration::from_millis(3));
    }

    /// Wait for a message, unless nothing comes for a while.
    fn receive(&self, wanted: u32) -> Option<Vec<u8>> {
        let mut buf = [0; 2048];
        while let Ok(len) = self.socket.recv(&mut buf) {
            if let Some((_, opcode, payload)) = parse_fragment(&buf[..len])
                && opcode == wanted
            {
                return Some(payload);
            }
        }
        None
    }
}

#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn held_back_movement_is_told_when_nobody_sends_anything() {
    require_worker();

    let port_udp = free_udp_port();
    let port_http = free_http_port();
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-quiet",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("quiet", port_udp, port_http, &persist, "quiet");
    assert!(
        worker.wait_ready(Duration::from_secs(120)),
        "worker did not become ready"
    );

    let mut ids = Vec::new();
    for (account, name) in [("quiet-mover", "Ari"), ("quiet-watcher", "Bo")] {
        let (client, _, id) = enter(port_udp, account, name).await;
        client.disconnect().await.unwrap();
        ids.push(id);
    }
    let mover = QuietClient::enter(port_udp, "quiet-mover", ids[0]);
    let watcher = QuietClient::enter(port_udp, "quiet-watcher", ids[1]);
    // More than others are told about at once
    let recall = GameAction::CharacterTeleToMarketplace as u32; // It takes no time.
    let recall = [[0; 4], recall.to_le_bytes()].concat();
    for _ in 0..100 {
        mover.message(0xF7B1, &recall);
    }
    let mut teleports = 0;
    while teleports < 100
        && let Some(update) = watcher.receive(0xF748)
    {
        if update[..4] == mover.id.to_le_bytes() {
            teleports = u16::from_le_bytes([update[44], update[45]]);
        }
    }

    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
    assert_eq!(teleports, 100, "the last update should arrive");
}

/// The file in `dir` that has the shard database. It depends on the runtime.
fn shard_file(dir: &Path) -> Option<PathBuf> {
    file_with(dir, "characters")
}

/// The ID of what a vendor sells. The server numbers the goods of all vendors, in the
/// order of the vendors' IDs.
fn goods_id(vendor: u32, class: u32) -> u32 {
    let mut npcs = npcs::temporary();
    npcs.sort_by_key(|npc| npc.id);
    let mut goods = npcs.iter().flat_map(|npc| {
        let shop = npc.shop.iter();
        shop.flat_map(|shop| shop.goods.iter().map(|goods| (npc.id, *goods)))
    });
    let index = goods.position(|goods| goods == (vendor, class));
    0x7F00_0000 + u32::try_from(index.expect("the vendor sells that")).unwrap()
}

/// The file of the database that has this table.
fn file_with(dir: &Path, table: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).unwrap().find_map(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            return file_with(&path, table);
        }
        if path.extension()? != "sqlite" {
            return None;
        }
        let database = rusqlite::Connection::open(&path).unwrap();
        let has_table = database.prepare(&format!("SELECT 1 FROM {table}")).is_ok();
        has_table.then_some(path)
    })
}

/// Characters whose IDs are from before those were in retail's range.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_refuses_old_character_ids() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-ids",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let worker = WorkerGuard::new("ids", udp, http, &persist, label);
        (worker, udp)
    };
    let (mut worker, _) = start("new");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    drop(worker);
    let file = shard_file(&persist).expect("a shard database");
    let old = "INSERT INTO characters (id, account, name, created_at) VALUES (1, 'old', 'Ari', 0)";
    let database = || rusqlite::Connection::open(&file).unwrap();
    database().execute_batch(old).unwrap();

    let (worker, port) = start("refuses");
    let answer = worker.first_answer();
    assert!(answer.contains("\"migrated\":false"), "{answer}");
    assert!(answer.contains("Delete that database"), "{answer}");
    let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    let timeout = Some(Duration::from_secs(5));
    socket.set_read_timeout(timeout).unwrap();
    let login = login_request("old");
    socket.send_to(&login, ("127.0.0.1", port)).unwrap();
    assert!(socket.recv(&mut [0; 2048]).is_err(), "nobody can log in");
    drop(worker);
    let sql = "SELECT id FROM characters";
    let kept: u32 = database().query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(kept, 1);

    let _ = std::fs::remove_dir_all(&persist);
}

/// A new character has items, and the operator gives them another with the SQL in
/// the README. This also shows that D1 allows what the schema does to number items.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_shows_first_items_and_what_the_operator_gave() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-items",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("items", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let player = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop((player, worker));
    let readme = include_str!("../README.md");
    let command = readme
        .lines()
        .find(|line| line.contains("INSERT INTO items"));
    let sql = command.unwrap().trim().trim_matches('"');
    let sql = sql.replace("Their Character", "ari");
    let given = rusqlite::Connection::open(&file).unwrap().execute(&sql, []);
    assert_eq!(given.unwrap(), 1);

    let (worker, port) = start("again");
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{port}"))
        .with_account("ari", "pw")
        .with_connect_timeout(Duration::from_secs(20));
    let client = client.connect().await.expect("login should succeed");
    // The name is in use, so this must not give Ari the first items again.
    client.create_character("Ari").await.expect_err("in use");
    let mut events = client.subscribe();
    client.enter_world("Ari").await.expect("enter the world");
    let mut items = Vec::new();
    let all = async {
        while items.len() < 8 {
            let event = events.recv().await.unwrap();
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                object_id,
                name,
                stack_size,
                container_id: Some(_),
                ..
            })) = event
            {
                items.push((object_id - 0x8000_0000, name, stack_size.unwrap_or(1)));
            }
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(20), all).await;
    assert!(in_time.is_ok(), "only these came: {items:?}");
    let expected = [
        (0, "Sack", 1),
        (1, "Pyreal", 10_000),
        (2, "Ust", 1),
        (3, "Pathwarden Token", 1),
        (4, "Blackmoor's Favor", 1),
        (5, "Bread", 1),
        (6, "Letter From Home", 1),
        (9, "Apple", 5),
    ];
    assert_eq!(items, expected.map(|(id, name, n)| (id, name.into(), n)));
    let database = rusqlite::Connection::open(&file).unwrap();
    let count = database.query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0));
    assert_eq!(count, Ok(10));

    // Then the player splits the stack, and merges it again.
    let owner: u32 = {
        let shard = rusqlite::Connection::open(&file).unwrap();
        let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
        let owner = shard.query_row(sql, [], |row| row.get(0));
        owner.unwrap()
    };
    let stacks = || {
        let shard = rusqlite::Connection::open(&file).ok()?;
        let sql = "SELECT id, amount FROM items WHERE id > 0x80000008 ORDER BY id";
        let mut stmt = shard.prepare(sql).ok()?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.ok()?.collect::<Result<Vec<(u32, u32)>, _>>().ok()
    };
    let become_stacks = async |expected: &[(u32, u32)]| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while stacks().as_deref() != Some(expected) {
            assert!(Instant::now() < deadline, "{:?}", stacks());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let [old, new, newer, newest] = [9, 10, 11, 12].map(|index| 0x8000_0000 + index);
    drop(client);
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    let split = GameAction::InventoryStackableSplitToContainer as u32;
    let merge = GameAction::InventoryStackableMerge as u32;
    let split = |client: &SkillClient, id: u32| {
        client.send(0xF7B1, &words(&[0, split, id, owner, 0, 2]));
    };
    let merge = |client: &SkillClient, from: u32, to: u32, amount: u32| {
        client.send(0xF7B1, &words(&[0, merge, from, to, amount]));
    };
    split(&client, old);
    become_stacks(&[(old, 3), (new, 2)]).await;
    merge(&client, old, new, 3);
    become_stacks(&[(new, 5)]).await;
    split(&client, new);
    become_stacks(&[(new, 3), (newer, 2)]).await;
    merge(&client, newer, new, 2);
    become_stacks(&[(new, 5)]).await;
    drop(worker);

    // The newest item is gone, but its ID isn't used again after a restart.
    let (worker, port) = start("restarted");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    split(&client, new);
    become_stacks(&[(new, 3), (newest, 2)]).await;

    // It's still on the ground after a restart, and can be taken from there.
    let lies = async |expected: bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let shard = rusqlite::Connection::open(&file).unwrap();
            let sql =
                "SELECT id FROM items WHERE owner = 1 AND location IS NOT NULL AND id > 0x80000008";
            let found = shard.query_row(sql, [], |row| row.get::<_, u32>(0));
            if found.ok() == expected.then_some(newest) {
                break;
            }
            assert!(Instant::now() < deadline, "not {expected}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let drop_item = GameAction::InventoryDropItem as u32;
    client.send(0xF7B1, &words(&[0, drop_item, newest]));
    lies(true).await;
    drop(worker);
    let (worker, port) = start("ground");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    let put = GameAction::InventoryPutItemInContainer as u32;
    client.send(0xF7B1, &words(&[0, put, newest, owner, 9]));
    lies(false).await;
    become_stacks(&[(new, 3), (newest, 2)]).await;
    drop(worker);

    // workerd without wrangler has no way to run SQL from outside.
    if !uses_workerd() {
        let has = inventory(&file, owner).await;
        let merge = statements(owner, &has.merge(newest, new, 2).unwrap().0);
        let split = statements(owner, &has.split(new, 0, 0, 1).unwrap().0);
        let set = |amount: u32| {
            let sql = format!("UPDATE items SET amount = {amount} WHERE id = {new}");
            let shard = rusqlite::Connection::open(&file).unwrap();
            assert_eq!(shard.execute(&sql, []), Ok(1));
        };
        // Only one of the two rows of the merge isn't what it was planned with,
        // but neither may change.
        set(4);
        for planned in [&merge, &split] {
            assert!(run_on_d1(&persist, planned).is_empty());
            become_stacks(&[(new, 4), (newest, 2)]).await;
        }
        set(3);
        let changed = run_on_d1(&persist, &merge);
        let ids: Vec<_> = changed.iter().map(|row| row["id"].as_u64()).collect();
        assert_eq!(ids, [new, newest].map(|id| Some(id.into())));
        become_stacks(&[(new, 5)]).await;
        assert!(
            run_on_d1(&persist, &merge).is_empty(),
            "it was made already"
        );
        become_stacks(&[(new, 5)]).await;

        // Someone gets all of it, and gives it back.
        let friend = owner + 1;
        let has_new = async |owner| {
            let has = inventory(&file, owner).await;
            has.items().iter().any(|item| item.id == new)
        };
        let to_friend = inventory(&file, owner).await;
        let to_friend = to_friend.give(new, 5, friend, &Inventory::default());
        let to_friend = statements(owner, &to_friend.unwrap().0);
        assert_eq!(run_on_d1(&persist, &to_friend).len(), 1);
        assert!(run_on_d1(&persist, &to_friend).is_empty(), "only once");
        become_stacks(&[(new, 5)]).await;
        assert!(!has_new(owner).await && has_new(friend).await);
        // They swap it for an equal one, unless one of the items has changed.
        let other = {
            let shard = rusqlite::Connection::open(&file).unwrap();
            let sql = "INSERT INTO items (class, amount, owner) VALUES (258, 5, ?1) RETURNING id";
            let id = shard.query_row(sql, [owner], |row| row.get::<_, u32>(0));
            id.unwrap()
        };
        let theirs = inventory(&file, owner).await;
        let back = inventory(&file, friend).await;
        let back = back.trade(&[new], owner, &theirs, &[other]);
        let back = statements(friend, &back.unwrap().0);
        set(4);
        assert!(run_on_d1(&persist, &back).is_empty());
        assert!(!has_new(owner).await && has_new(friend).await);
        set(5);
        assert_eq!(run_on_d1(&persist, &back).len(), 2);
        assert!(run_on_d1(&persist, &back).is_empty(), "only once");
        assert!(has_new(owner).await && !has_new(friend).await);
        let got = inventory(&file, friend).await;
        assert!(got.items().iter().any(|item| item.id == other));
        let shard = rusqlite::Connection::open(&file).unwrap();
        let sql = "DELETE FROM items WHERE id = ?1";
        assert_eq!(shard.execute(sql, [other]), Ok(1));
        drop(shard);
        become_stacks(&[(new, 5)]).await;

        // Items that are too old disappear, but not if someone has them again.
        let old = format!("'[{new}]'");
        let remove = item_store::remove_ground_items(None).replace("?1", &old);
        run_on_d1(&persist, &remove);
        become_stacks(&[(new, 5)]).await;
        let spot = Spot {
            position: Position::from_text("3991797797 108 108 0.005 1 0").unwrap(),
            since: 1_766_757_000.125,
        };
        let has = inventory(&file, owner).await;
        let planned = has.drop(new, spot).unwrap().0;
        let planned = statements(owner, &planned);
        assert_eq!(run_on_d1(&persist, &planned).len(), 1);
        assert!(run_on_d1(&persist, &planned).is_empty(), "only once");
        let list = item_store::ground_items(None);
        let lying = run_on_d1(&persist, &list);
        let lying = lying.iter().find(|row| row["id"] == new).unwrap();
        assert_eq!(
            lying["location"],
            serde_json::json!(spot.position.to_text())
        );
        assert_eq!(lying["dropped_at"], serde_json::json!(spot.since));
        run_on_d1(&persist, &remove);
        become_stacks(&[]).await;
    }
    let _ = std::fs::remove_dir_all(&persist);
}

/// What's in books is in the world database, line breaks included.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_opens_books_and_keeps_what_is_written() {
    require_worker();

    const GUIDE: u32 = 29328;
    const BOOK: u32 = 0x8000_0100;
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-books",
        std::process::id()
    ));
    let (port, http) = (free_udp_port(), free_http_port());
    let mut worker = WorkerGuard::new("books", port, http, &persist, "books");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let player = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).unwrap();
    // Otherwise they could get the IDs after the book's.
    wait_for_placed_items(&file).await;
    drop(player);
    let shard = rusqlite::Connection::open(file).unwrap();
    let sql = "INSERT INTO items (id, class, amount, owner) SELECT ?1, ?2, 1, id FROM characters";
    assert_eq!(shard.execute(sql, [BOOK, GUIDE]), Ok(1));

    let pages = MemoryStore::new().book_pages(GUIDE).await.unwrap();
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let use_item = GameAction::InventoryUseEvent as u32;
    client.send(0xF7B1, &words(&[0, use_item, BOOK]));
    let open = GameEvent::WritingBookOpen as u32;
    let count = pages.len() as u32;
    client.wait_for(&words(&[open, BOOK, count, count, 1000, count]));
    let ask = GameAction::WritingBookPageData as u32;
    client.send(0xF7B1, &words(&[0, ask, BOOK, 1]));
    let (heading, _) = pages[1].text.split_at(40);
    assert!(heading.contains('\n'));
    client.wait_for(heading.as_bytes());

    let drop_item = GameAction::InventoryDropItem as u32;
    client.send(0xF7B1, &words(&[0, drop_item, BOOK]));
    client.wait_for(&words(&[GameEvent::ItemServerSaysMoveItem as u32, BOOK]));
    // There's no answer about a book on the ground, except that this is done.
    client.send(0xF7B1, &words(&[0, use_item, BOOK]));
    client.wait_for(&words(&[GameEvent::ItemUseDone as u32, 0]));
    let pick_up = GameAction::InventoryPutItemInContainer as u32;
    client.send(0xF7B1, &words(&[0, pick_up, BOOK, FIRST_ID, 0]));
    let contain = GameEvent::ItemServerSaysContainId as u32;
    client.wait_for(&words(&[contain, BOOK, FIRST_ID]));
    client.send(0xF7B1, &words(&[0, use_item, BOOK]));
    client.wait_for(&words(&[open, BOOK, count]));

    // Then they write in one of their own.
    const OWN: u32 = BOOK + 1;
    let sql = "INSERT INTO items (id, class, amount, owner) VALUES (?1, 364, 1, ?2)";
    assert_eq!(shard.execute(sql, [OWN, FIRST_ID]), Ok(1));
    let add = GameAction::WritingBookAddPage as u32;
    let added = GameEvent::WritingBookAddPageResponse as u32;
    for page in 0..2 {
        client.send(0xF7B1, &words(&[0, add, OWN]));
        client.wait_for(&words(&[added, OWN, page, 1]));
    }
    let write = GameAction::WritingBookModifyPage as u32;
    let text = string_bytes("It's\nwritten");
    client.send(0xF7B1, &[words(&[0, write, OWN, 1]), text].concat());
    let written = GameEvent::WritingBookModifyPageResponse as u32;
    client.wait_for(&words(&[written, OWN, 1, 1]));
    let remove = GameAction::WritingBookDeletePage as u32;
    client.send(0xF7B1, &words(&[0, remove, OWN, 0]));
    let removed = GameEvent::WritingBookDeletePageResponse as u32;
    client.wait_for(&words(&[removed, OWN, 0, 1]));
    client.send(0xF7B1, &words(&[0, ask, OWN, 0]));
    client.wait_for(b"It's\nwritten");
    let whole = GameAction::WritingBookData as u32;
    client.send(0xF7B1, &words(&[0, whole, OWN]));
    client.wait_for(&words(&[open, OWN, 50, 50, 1000, 1, FIRST_ID]));
    drop(worker);

    // Pages go with their book. workerd without wrangler can't run this.
    if !uses_workerd() {
        let count = || {
            let sql = "SELECT COUNT(*) FROM item_pages";
            shard
                .query_row(sql, [], |row| row.get::<_, u32>(0))
                .unwrap()
        };
        assert_eq!(count(), 1);
        run_on_d1(&persist, &format!("DELETE FROM items WHERE id = {OWN}"));
        assert_eq!(count(), 0);
    }
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to accept the schemas for NPCs and monsters, and give all of them back.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_shows_the_npcs_and_monsters() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-npcs",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("npcs", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    // The world loads them when someone enters.
    let (client, _, _) = enter(port, "bo", "Bo").await;
    drop((client, worker));
    // The monsters live too far away to be seen from here.
    let world = file_with(&persist, "monster_placements").expect("a world database");
    let world = rusqlite::Connection::open(&world).unwrap();
    let sql = "UPDATE monster_placements SET cell = 0xA9B40019, x = 94.0, y = 17.0, z = 94.005, home_radius = 0.0, floor = 0, temporary = 0";
    assert_eq!(world.execute(sql, []), Ok(monsters::all().len()));
    // So do Aun Akuarea, the Reformed Bandit, Jeeves, Monty and the statues in Arwic.
    let sql = "UPDATE npc_placements SET cell = 0xA9B40019, x = 90.0, y = 17.0, z = 94.005, temporary = 0 WHERE class IN (27266, 14410, 6826, 9492, 49514, 49515, 49516)";
    assert_eq!(world.execute(sql, []), Ok(7));
    drop(world);

    let (worker, port) = start("near");
    let (client, mut events, _) = enter(port, "ari", "Ari").await;
    let npcs = npcs::temporary().map(|npc| (npc.id, npc.name));
    let monsters = monsters::all().into_iter();
    let monsters = monsters.map(|monster| (monster.id, monster.name));
    let mut expected = npcs.to_vec();
    expected.extend(monsters);
    let creatures = async {
        while !expected.is_empty() {
            let event = events.recv().await.unwrap();
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                object_id,
                name,
                ..
            })) = event
            {
                expected.retain(|creature| *creature != (object_id, name.clone()));
            }
        }
    };
    let seen = tokio::time::timeout(Duration::from_secs(20), creatures).await;
    assert!(seen.is_ok(), "never saw {expected:?}");
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to accept the schema for portals, and give them back.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_shows_portals() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-portals",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("portals", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    drop(enter(port, "ari", "Ari").await);
    drop(worker);
    // Both are too far away to be seen, so the operator moves one.
    let [cave, ..] = portals::temporary();
    let file = file_with(&persist, "portal_placements").expect("a world database");
    let world = rusqlite::Connection::open(&file).unwrap();
    let sql = "UPDATE portal_placements SET cell = 0xA9B40019, x = 90.0, y = 7.1, z = 94.005, temporary = 0 WHERE id = ?1";
    assert_eq!(world.execute(sql, [cave.id]), Ok(1));
    drop(world);

    let (worker, port) = start("again");
    let (client, mut events, _) = enter(port, "bob", "Bo").await;
    let portal = async {
        loop {
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                object_id,
                name,
                ..
            })) = events.recv().await.unwrap()
                && object_id == cave.id
            {
                break name;
            }
        }
    };
    let name = tokio::time::timeout(Duration::from_secs(20), portal).await;
    assert_eq!(name.expect("never saw the portal"), cave.name);
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to give back which rooms can be seen from which, also if that's more
/// than one row.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_shows_what_is_in_view_in_dungeons() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-rooms",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("rooms", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let says_so = |worker: &WorkerGuard| {
        let log = std::fs::read_to_string(worker.temp_dir.join("wrangler.log")).unwrap();
        log.contains("players won't see everything in dungeons")
    };
    let (worker, port) = start("new");
    drop(enter(port, "ari", "Ari").await);
    assert!(says_so(&worker));
    drop(worker);

    // Ari is in the first room, which only sees the second one.
    let every_other = |number: u16| (0x200 + number % 400..60_000).step_by(2).collect();
    let others = (0x200..0x210).map(|number| (number, false, every_other(number)));
    let rooms = [(0x100, false, vec![0x101]), (0x101, false, vec![0x100])];
    let rooms = Rooms::new(rooms.into_iter().chain(others));
    let file = file_with(&persist, "portal_placements").expect("a world database");
    let world = rusqlite::Connection::open(&file).unwrap();
    for statement in rooms::store::replace(None, &[(0x0107, rooms)].into()) {
        world.execute_batch(&statement).unwrap();
    }
    let count = "SELECT count(*) FROM rooms";
    let parts: u32 = world.query_row(count, [], |row| row.get(0)).unwrap();
    assert!(parts > 1);
    let [cave, surface, ..] = portals::temporary();
    for (portal, cell) in [(&surface, 0x0107_0200), (&cave, 0x0107_0101)] {
        let sql = "UPDATE portal_placements SET cell = ?1, x = 9.0, y = 9.0, z = 0.0, temporary = 0 WHERE id = ?2";
        assert_eq!(world.execute(sql, [cell, portal.id]), Ok(1));
    }
    drop(world);
    let place = format!("{} 0 0 0 1 0", 0x0107_0100);
    let file = shard_file(&persist).expect("a shard database");
    change_shard(
        &file,
        &format!("UPDATE character_played SET place = '{place}'"),
    );

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let about = |id: u32| words(&[S2CMessage::ItemCreateObject as u32, id]);
    let received = client.wait_for(&about(cave.id));
    // They're sent in the order of their IDs.
    assert!(surface.id < cave.id);
    let unseen = about(surface.id);
    assert!(!received.windows(8).any(|bytes| bytes == unseen));
    assert!(!says_so(&worker));
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to accept the schema for fixtures and houses, and give them back.
/// The crystal of a house is only shown if what it costs could be read too.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_shows_fixtures() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-fixtures",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("fixtures", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    drop(enter(port, "ari", "Ari").await);
    drop(worker);
    // All are too far away to be seen, so the operator moves one.
    let fixtures = fixtures::temporary();
    let crystal = fixtures.iter().find(|it| it.house.is_some()).unwrap();
    let file = file_with(&persist, "fixture_placements").expect("a world database");
    let world = rusqlite::Connection::open(&file).unwrap();
    let sql = "UPDATE fixture_placements SET cell = 0xA9B40019, x = 90.0, y = 7.1, z = 94.005, temporary = 0 WHERE id = ?1";
    assert_eq!(world.execute(sql, [crystal.id]), Ok(1));
    drop(world);

    let (worker, port) = start("again");
    let (client, mut events, _) = enter(port, "bob", "Bo").await;
    let shown = async {
        loop {
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                object_id,
                name,
                ..
            })) = events.recv().await.unwrap()
                && object_id == crystal.id
            {
                break name;
            }
        }
    };
    let name = tokio::time::timeout(Duration::from_secs(20), shown).await;
    assert_eq!(name.expect("never saw the crystal"), crystal.name);
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// A chest gets more in one transaction, in front of what's left in it.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_fills_a_chest_up_again() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-refills",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("refills", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let player = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop((player, worker));

    // The operator moves the chest to where they are. It always gets two peas, every second.
    let fixtures = fixtures::temporary();
    let chest = fixtures.iter().find(|it| it.refill.is_some()).unwrap().id;
    let world = file_with(&persist, "fixture_placements").expect("a world database");
    let world = rusqlite::Connection::open(&world).unwrap();
    let sql = "UPDATE fixture_placements SET cell = 0xA9B40019, x = 86.0, y = 7.1, z = 94.005, temporary = 0 WHERE id = ?1";
    assert_eq!(world.execute(sql, [chest]), Ok(1));
    world
        .execute_batch(
            "INSERT INTO treasure_types (type, tier, mundane_amounts, mundane_kinds, plain_amounts, plain_kinds, magic_amounts, magic_kinds) VALUES (9, 1, 'two', 'peas', 'none', 'plain 8', 'none', 'magic 8');
             INSERT INTO treasure_chances (list, result, chance) VALUES ('two', 2, 1.0), ('peas', 14, 1.0);
             UPDATE chest_refills SET treasure = 9, every = 1, temporary = 0;",
        )
        .unwrap();
    drop(world);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
    let owner: u32 = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    let inside = || {
        let sql = "SELECT id, class FROM items WHERE owner = ?1 ORDER BY place, id";
        let mut stmt = shard.prepare(sql).unwrap();
        let rows = stmt.query_map([chest], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap()
            .collect::<Result<Vec<(u32, u32)>, _>>()
            .unwrap()
    };

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    let use_it = words(&[0, GameAction::InventoryUseEvent as u32, chest]);
    let holds = |count| words(&[GameEvent::ItemOnViewContents as u32, chest, count]);
    client.send(0xF7B1, &use_it);
    client.wait_for(&holds(2));
    let first = inside();
    let [(taken, 8329), (left, 8329)] = first[..] else {
        panic!("{first:?}");
    };
    let put = GameAction::InventoryPutItemInContainer as u32;
    client.send(0xF7B1, &words(&[0, put, taken, owner, 0]));
    let told = [GameEvent::ItemServerSaysContainId as u32, taken, owner];
    client.wait_for(&words(&told));
    assert_eq!(inside(), [(left, 8329)]);
    let closes = GameEvent::ItemStopViewingObjectContents as u32;
    client.send(0xF7B1, &use_it);
    client.wait_for(&words(&[closes, chest]));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    client.send(0xF7B1, &use_it);
    client.wait_for(&holds(3));
    let then = inside();
    assert_eq!(then.len(), 3);
    assert_eq!(then[2], (left, 8329));
    drop((client, worker));

    // It keeps all of that after a restart.
    let (worker, port) = start("restarted");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    client.send(0xF7B1, &use_it);
    client.wait_for(&holds(3));
    assert_eq!(inside(), then);
    drop((client, worker, shard));
    let _ = std::fs::remove_dir_all(&persist);
}

/// Paying and getting the house is one transaction, and giving it up another.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_sells_a_house_once() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-houses",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("houses", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let player = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop((player, worker));

    // The operator gives them the price, and moves a crystal to where they are.
    let fixtures = fixtures::temporary();
    let crystal = fixtures.iter().find(|it| it.house.is_some()).unwrap();
    let house = crystal.house.as_ref().unwrap().number;
    let world = file_with(&persist, "fixture_placements").expect("a world database");
    let world = rusqlite::Connection::open(&world).unwrap();
    let sql = "UPDATE fixture_placements SET cell = 0xA9B40019, x = 86.0, y = 7.1, z = 94.005, temporary = 0 WHERE id = ?1";
    assert_eq!(world.execute(sql, [crystal.id]), Ok(1));
    drop(world);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
    let owner: u32 = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    let sql = "UPDATE character_stats SET stats = json_set(stats, '$.level', 20)";
    assert_eq!(shard.execute(sql, []), Ok(1));
    let first = items(&file).unwrap();
    // The last owner left this in the chest.
    let grounds = fixtures.iter().filter_map(|it| it.grounds.as_ref());
    let cells = &grounds.clone().find(|it| it.house == house).unwrap().cells;
    let chest = |it: &&fixtures::FixtureRecord| it.kind == 6 && cells.contains(&it.cell);
    let chest = fixtures.iter().find(chest).unwrap();
    let sql = "INSERT INTO items (class, amount, owner) VALUES (258, 7, ?1)";
    assert_eq!(shard.execute(sql, [chest.id]), Ok(1));
    let price = std::iter::repeat_n((273, 25_000), 12).chain([(11710, 1), (3672, 1)]);
    let mut offered: Vec<u32> = Vec::new();
    for (class, amount) in price {
        let sql = "INSERT INTO items (class, amount, owner) VALUES (?1, ?2, ?3) RETURNING id";
        let row = [class, amount, owner];
        offered.push(shard.query_row(sql, row, |row| row.get(0)).unwrap());
    }
    drop(shard);
    let owners = || {
        let shard = rusqlite::Connection::open(&file).ok()?;
        let mut stmt = shard
            .prepare("SELECT house, owner FROM owned_houses")
            .ok()?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.ok()?.collect::<Result<Vec<(u32, u32)>, _>>().ok()
    };

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    let buy = GameAction::HouseBuyHouse as u32;
    let count = offered.len() as u32;
    let request = [&[0, buy, crystal.id, count], &offered[..]].concat();
    client.send(0xF7B1, &words(&request));
    client.send(0xF7B1, &words(&request));
    client.wait_for(b"Congratulations!  You now own this dwelling.");
    client.wait_for(b"You already own a house!");
    wait_for_items(&file, &first).await;
    assert_eq!(owners(), Some(vec![(house, owner)]));

    drop((client, worker));

    // What they put into the chest is still there after a restart, and can be taken out.
    let shard = rusqlite::Connection::open(&file).unwrap();
    let place = format!("{} {} {} {} 1 0", chest.cell, chest.x, chest.y, chest.z);
    let sql = "SELECT place FROM character_played WHERE character_id = ?1";
    let before = shard.query_row(sql, [owner], |row| row.get::<_, Option<String>>(0));
    let go = |place: Option<String>| {
        let sql = "UPDATE character_played SET place = ?1 WHERE character_id = ?2";
        assert_eq!(shard.execute(sql, (place, owner)), Ok(1));
    };
    go(Some(place));
    let sql = "SELECT id FROM items WHERE owner = ?1 AND class = 20646";
    let item: u32 = shard.query_row(sql, [owner], |row| row.get(0)).unwrap();
    let owner_of = |item: u32| {
        let sql = "SELECT owner FROM items WHERE id = ?1";
        shard
            .query_row(sql, [item], |row| row.get::<_, u32>(0))
            .unwrap()
    };
    let put = GameAction::InventoryPutItemInContainer as u32;
    for (label, from, to) in [("store", owner, chest.id), ("take", chest.id, owner)] {
        assert_eq!(owner_of(item), from);
        let (worker, port) = start(label);
        let client = SkillClient::connect_as(port, "ari");
        client.enter_as("ari", owner);
        client.send(
            0xF7B1,
            &words(&[0, GameAction::InventoryUseEvent as u32, chest.id]),
        );
        client.wait_for(&words(&[GameEvent::ItemOnViewContents as u32, chest.id]));
        client.send(0xF7B1, &words(&[0, put, item, to, 0]));
        client.wait_for(&words(&[
            GameEvent::ItemServerSaysContainId as u32,
            item,
            to,
        ]));
        assert_eq!(owner_of(item), to);
        drop((client, worker));
    }

    // What hangs on a hook is shown after a restart, too. The class and the icon behind
    // the name are the hook's.
    let hook = |it: &&fixtures::FixtureRecord| it.kind == 9 && it.cell == chest.cell;
    let hook = fixtures.iter().find(hook).unwrap();
    let sql = "INSERT INTO items (class, amount, owner) VALUES (314, 1, ?1)";
    assert_eq!(shard.execute(sql, [hook.id]), Ok(1));
    let (worker, port) = start("hooks");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    client.wait_for(b"\x06\0Dagger\xD6\x25\xC0\x20");
    drop((client, worker));
    // The steps after this count all items.
    let sql = "DELETE FROM items WHERE owner = ?1";
    assert_eq!(shard.execute(sql, [hook.id]), Ok(1));
    go(before.unwrap()); // To the crystal
    drop(shard);

    // A guest is still one after a restart, and nothing changes twice.
    let named = |action, name: &str| {
        let mut data = words(&[0, action]);
        data.extend((name.len() as u16).to_le_bytes());
        data.extend(name.as_bytes());
        data.resize(data.len().next_multiple_of(4), 0);
        data
    };
    let (worker, port) = start("guests");
    let guest = enter(port, "bob", "Bo").await;
    // They start with the same items.
    let both = [&first[..], &first[..]].concat();
    wait_for_items(&file, &both).await;
    drop(guest);
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    let add = named(GameAction::HouseAddPermanentGuest as u32, "Bo");
    client.send(0xF7B1, &add);
    client.wait_for(b"Bo has been added to your guest list.");
    drop((client, worker));
    let (worker, port) = start("guests-again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    client.send(0xF7B1, &add);
    client.wait_for(b"Bo is already on your guest list.");
    let open = GameAction::HouseSetOpenHouseStatus as u32;
    client.send(0xF7B1, &words(&[0, open, 1]));
    client.wait_for(b"Your house is now open to the public.");
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT access FROM owned_houses";
    let access: String = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    let access: serde_json::Value = serde_json::from_str(&access).unwrap();
    assert_eq!(access["is_open"], true);
    let guests = access["guests"].as_object().unwrap();
    assert_eq!(guests.values().collect::<Vec<_>>(), ["Bo"]);
    drop((shard, client, worker));

    // The operator gives them some rent, and later moves the period into the past.
    let shard = rusqlite::Connection::open(&file).unwrap();
    let mut rent = Vec::new();
    for amount in [25_000, 10_000] {
        let sql = "INSERT INTO items (class, amount, owner) VALUES (273, ?1, ?2) RETURNING id";
        let row = [amount, owner];
        rent.push(
            shard
                .query_row(sql, row, |row| row.get::<_, u32>(0))
                .unwrap(),
        );
    }
    let (worker, port) = start("rent");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    client.wait_for(b"Warning!  You have not paid your maintenance costs");
    let pay = GameAction::HouseRentHouse as u32;
    for (item, answer) in rent.iter().zip([
        &b"Maintenance partially paid."[..],
        &b"Maintenance paid."[..],
    ]) {
        client.send(0xF7B1, &words(&[0, pay, crystal.id, 1, *item]));
        client.wait_for(answer);
    }
    // The first stack is gone, and what they and Bo started with is still there.
    let mut left = both;
    left.push((273, 5_000));
    wait_for_items(&file, &left).await;
    let days = |days: u32| {
        let sql = "UPDATE owned_houses SET rent_since = rent_since - ?1";
        assert_eq!(shard.execute(sql, [days * 24 * 60 * 60]), Ok(1));
    };
    let paid = || {
        let sql = "SELECT rent_paid FROM owned_houses";
        shard.query_row(sql, [], |row| row.get::<_, u32>(0)).ok()
    };
    assert_eq!(paid(), Some(30_000));
    drop((client, worker));
    days(30);

    // The rent is collected, and it's still theirs after a restart.
    let (worker, port) = start("later");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    assert_eq!(paid(), Some(0));
    let abandon = GameAction::HouseAbandonHouse as u32;
    client.send(0xF7B1, &words(&[0, abandon]));
    client.wait_for(b"You abandon your house!");
    let deadline = Instant::now() + Duration::from_secs(20);
    while owners() != Some(vec![]) {
        assert!(Instant::now() < deadline, "{:?}", owners());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop((client, worker));

    // Someone who doesn't pay loses the house, and is told once.
    let sql =
        "INSERT INTO owned_houses (house, owner, bought_at, rent_since) VALUES (?1, ?2, 0, 0)";
    assert_eq!(shard.execute(sql, [house, owner]), Ok(1));
    let (worker, port) = start("unpaid");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", owner);
    client.wait_for(b"Your house has reverted due to non-payment");
    assert_eq!(owners(), Some(vec![]));
    let told = shard.query_row("SELECT COUNT(*) FROM lost_houses", [], |row| row.get(0));
    assert_eq!(told, Ok(0));
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to store where and how characters are, and give it back.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_remembers_where_characters_left() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-places",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("places", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let (client, _, id) = enter(port, "ari", "Ari").await;
    client.disconnect().await.unwrap();
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let place = || -> Option<String> {
        let sql = "SELECT place FROM character_played WHERE character_id = ?1";
        shard.query_row(sql, [id], |row| row.get(0)).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while place().is_none() {
        assert!(Instant::now() < deadline, "the place was never stored");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let town = place().unwrap();
    assert!(town.starts_with("2847146009 84 7.1 94.005 "), "{town}");
    let vitals = || -> String {
        let sql = "SELECT vitals FROM character_played WHERE character_id = ?1";
        shard.query_row(sql, [id], |row| row.get(0)).unwrap()
    };
    // All that a character with 10 in every attribute can have
    assert_eq!(vitals(), "5 10 10");
    drop(worker);

    let sql = "UPDATE character_played SET place = '23200209 60 -10 12 0 -1', vitals = '99 3 10' WHERE character_id = ?1";
    assert_eq!(shard.execute(sql, [id]), Ok(1));
    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let origin = [60.0f32, -10.0, 12.0].map(f32::to_le_bytes).concat();
    client.wait_for(&[words(&[23200209]), origin].concat());
    // Once the character leaves, what it has is stored again. It can't have more than 5
    // health.
    client.send(C2SMessage::LoginLogOffCharacter as u32, &[]);
    let deadline = Instant::now() + Duration::from_secs(20);
    while vitals() != "5 3 10" {
        assert!(Instant::now() < deadline, "{}", vitals());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to accept the lifestone, store who used it, and give that back.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_remembers_who_used_the_lifestone() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-lifestones",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("lifestones", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let (client, _, id) = enter(port, "ari", "Ari").await;
    client.disconnect().await.unwrap();
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let stored = |column: &str| -> Option<String> {
        let sql = format!("SELECT {column} FROM character_played WHERE character_id = ?1");
        shard.query_row(&sql, [id], |row| row.get(0)).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while stored("place").is_none() {
        assert!(Instant::now() < deadline, "the place was never stored");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(stored("lifestone"), None);
    drop(worker);

    let near = "2847146009 83.5 10.5 94.005 1 0";
    let sql = "UPDATE character_played SET place = ?1 WHERE character_id = ?2";
    assert_eq!(shard.execute(sql, (near, id)), Ok(1));
    // What a spell tied them to is stored with it. The server wouldn't write the first zero, so
    // this shows that it read them.
    let tied = "UPDATE character_played SET ties = '02056994895 0 4937 0' WHERE character_id = ?1";
    assert_eq!(shard.execute(tied, [id]), Ok(1));
    let (worker, port) = start("uses it");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let act = |client: &SkillClient, action: GameAction, data: &[u32]| {
        client.send(0xF7B1, &words(&[&[0, action as u32], data].concat()));
    };
    let loaded = GameAction::CharacterLoginCompleteNotification;
    act(&client, loaded, &[]);
    act(&client, GameAction::InventoryUseEvent, &[0x7A9B_404F]);
    client.wait_for(b"You have attuned your spirit to this Lifestone.");
    assert_eq!(stored("lifestone").as_deref(), Some(near));
    assert_eq!(stored("ties").as_deref(), Some("2056994895 0 4937 0"));
    drop((client, worker));

    let elsewhere = "23200209 60 -10 12 0 -1";
    assert_eq!(shard.execute(sql, (elsewhere, id)), Ok(1));
    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    act(&client, GameAction::CharacterLoginCompleteNotification, &[]);
    // This takes 15 seconds.
    let patience = Some(Duration::from_secs(25));
    client.0.set_read_timeout(patience).unwrap();
    act(&client, GameAction::CharacterTeleToLifestone, &[]);
    let origin = [83.5f32, 10.5, 94.005].map(f32::to_le_bytes).concat();
    client.wait_for(&[words(&[2847146009]), origin].concat());
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to store the corpse of a player, with what they lost, and remove both.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_keeps_the_corpses_of_players() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-corpses",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("corpses", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let (player, _, id) = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_items(&file, &FIRST_ITEMS).await;
    drop((player, worker));

    // Someone who loses coins, next to a drudge that kills them with one hit
    let mut stats = CharacterStats::new();
    stats.level = 6;
    let stats = serde_json::to_string(&stats).unwrap();
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "INSERT INTO character_stats (character_id, stats) VALUES (?1, ?2) ON CONFLICT (character_id) DO UPDATE SET stats = excluded.stats";
    assert_eq!(shard.execute(sql, (id, stats)), Ok(1));
    keep_100_pyreals(&shard, id);
    let world = file_with(&persist, "monster_placements").expect("a world database");
    let world = rusqlite::Connection::open(&world).unwrap();
    let [drudge, ..] = monsters::temporary();
    let sql = "UPDATE monster_placements SET cell = 0xA9B40019, x = 84.0, y = 8.1, z = 94.005, temporary = 0 WHERE id = ?1";
    assert_eq!(world.execute(sql, [drudge.id]), Ok(1));
    let sql =
        "UPDATE monster_definitions SET melee_attack = 1000000, temporary = 0 WHERE class = ?1";
    assert_eq!(world.execute(sql, [drudge.class]), Ok(1));
    let sql = "UPDATE monster_attacks SET damage = 1000, temporary = 0 WHERE class = ?1";
    assert!(world.execute(sql, [drudge.class]).unwrap() > 0);

    let (worker, port) = start("dies");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    client.send(0xF7B1, &words(&[0, loaded]));
    client
        .0
        .set_read_timeout(Some(Duration::from_secs(25)))
        .unwrap();
    client.wait_for(b"You've lost 50 Pyreals!");
    let corpse: u32 = shard
        .query_row("SELECT id FROM player_corpses", [], |row| row.get(0))
        .unwrap();
    let inside = || -> Vec<(u32, u32)> {
        let sql = "SELECT class, amount FROM items WHERE owner = ?1";
        let mut statement = shard.prepare(sql).unwrap();
        let rows = statement.query_map([corpse], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(inside(), [(273, 50)]);
    drop((client, worker));

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_with("ari", id, b"Corpse of Ari");
    drop((client, worker));

    let sql = "UPDATE player_corpses SET until = since + 1";
    assert_eq!(shard.execute(sql, []), Ok(1));
    let (worker, port) = start("much later");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let count = || -> u32 {
        let sql = "SELECT count(*) FROM player_corpses";
        shard.query_row(sql, [], |row| row.get(0)).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while count() > 0 {
        assert!(Instant::now() < deadline, "the corpse is still there");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(inside(), []);
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// Inscriptions are in the shard database, and go with their item.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_keeps_inscriptions() {
    require_worker();

    const SACK: u32 = 166;
    const ITEM: u32 = 0x8000_0100;
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-inscriptions",
        std::process::id()
    ));
    let (port, http) = (free_udp_port(), free_http_port());
    let mut worker = WorkerGuard::new("inscriptions", port, http, &persist, "inscriptions");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    drop(enter(port, "ari", "Ari").await);
    drop(enter(port, "bo", "Bo").await);
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let sql = "INSERT INTO items (id, class, amount, owner) VALUES (?1, ?2, 1, ?3)";
    assert_eq!(shard.execute(sql, [ITEM, SACK, FIRST_ID]), Ok(1));

    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let inscribe = GameAction::WritingSetInscription as u32;
    let examine = GameAction::ItemAppraise as u32;
    for text in ["Ari's", "It's\nmine"] {
        let set = [words(&[0, inscribe, ITEM]), string_bytes(text)].concat();
        client.send(0xF7B1, &set);
        client.send(0xF7B1, &words(&[0, examine, ITEM]));
        client.wait_for(text.as_bytes());
    }

    // It goes along when the sack is given away, and stays the writer's.
    let bo = FIRST_ID + 1;
    let friend = SkillClient::connect_as(port, "bo");
    friend.enter_as("bo", bo);
    client.wait_for(&words(&[S2CMessage::ItemCreateObject as u32, bo]));
    let give = GameAction::InventoryGiveObjectRequest as u32;
    client.send(0xF7B1, &words(&[0, give, bo, ITEM, 1]));
    client.wait_for(b"You give Bo Sack.");
    friend.wait_for(b"Ari gives you Sack.");
    let set = [words(&[0, inscribe, ITEM]), string_bytes("Bo's")].concat();
    friend.send(0xF7B1, &set);
    friend.send(0xF7B1, &words(&[0, examine, ITEM]));
    friend.wait_for(b"It's\nmine");
    // The vendor sells sacks, so it only keeps those that someone wrote on. Sacks have no
    // pages, but the query doesn't care.
    let [vendor, ..] = npcs::temporary();
    for id in [ITEM + 1, ITEM + 2] {
        assert_eq!(shard.execute(sql, [id, SACK, bo]), Ok(1));
    }
    let page =
        "INSERT INTO item_pages (item_id, author_id, author, text) VALUES (?1, ?2, 'Bo', 'Bo')";
    assert_eq!(shard.execute(page, [ITEM + 1, bo]), Ok(1));
    let sell = GameAction::VendorSell as u32;
    let sold = [1, ITEM, 1, ITEM + 1, 1, ITEM + 2];
    let request = [&[0, sell, vendor.id, 3], &sold[..]].concat();
    friend.send(0xF7B1, &words(&request));
    friend.wait_for(&words(&[GameEvent::VendorVendorInfo as u32, vendor.id]));
    let mut kept = shard
        .prepare("SELECT id FROM items WHERE owner = ?1 ORDER BY id")
        .unwrap();
    let kept = kept.query_map([vendor.id], |row| row.get::<_, u32>(0));
    let kept: Vec<u32> = kept.unwrap().map(Result::unwrap).collect();
    assert_eq!(kept, [ITEM, ITEM + 1]);
    drop(worker);

    // workerd without wrangler can't run this.
    if !uses_workerd() {
        let count = || {
            let sql = "SELECT COUNT(*) FROM item_inscriptions";
            let count = shard.query_row(sql, [], |row| row.get::<_, u32>(0));
            count.unwrap()
        };
        assert_eq!(count(), 1);
        run_on_d1(&persist, &format!("DELETE FROM items WHERE id = {ITEM}"));
        assert_eq!(count(), 0);
    }
    let _ = std::fs::remove_dir_all(&persist);
}

/// A deal changes and adds several items in one transaction.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_makes_deals_with_vendors() {
    require_worker();

    let (udp, http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-vendors",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("vendors", udp, http, &persist, "vendors");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let player = enter(udp, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop(player);
    drop(worker);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
    let owner: u32 = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    keep_100_pyreals(&shard, owner);
    let apples = give_apples(&shard, owner);
    drop(shard);
    let mut worker = WorkerGuard::new("vendors", udp, http, &persist, "vendors");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", owner);
    let [vendor, ..] = npcs::temporary();
    let buy = GameAction::VendorBuy as u32;
    // An apple for 10, and a sack for 88. That leaves 2 of the first 100 pyreals.
    let wanted = [1, goods_id(vendor.id, 258), 1, goods_id(vendor.id, 166)];
    let request = [&[0, buy, vendor.id, 2], &wanted[..], &[0]].concat();
    client.send(0xF7B1, &words(&request));
    client.send(0xF7B1, &words(&request));

    let expected = first_items_and(2, &[(258, 5), (258, 1), (166, 1)]);
    wait_for_items(&file, &expected).await;
    // There was no money left for the second time.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(items(&file).as_deref(), Some(&expected[..]));

    // The vendor pays 0.9 times the value, rounded down: 58 and 12.
    let sell = GameAction::VendorSell as u32;
    let sack = apples + 2;
    let request = [0, sell, vendor.id, 2, 1, sack, 2, apples];
    client.send(0xF7B1, &words(&request));
    let expected = first_items_and(2, &[(258, 3), (258, 1), (273, 70)]);
    wait_for_items(&file, &expected).await;
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// What a vendor resells can be many items that the window shows as one. In the captures, that was up
/// to 233 healing kits.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_moves_many_items_in_one_deal() {
    require_worker();

    const PIE: u32 = 4709;
    const KIT: u32 = 629;
    const LEFTOVERS: u32 = 300;
    const PIES: u32 = 45;
    const KITS: u32 = 240;
    const BOUGHT: u32 = 60;
    let (udp, http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-resale",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("resale", udp, http, &persist, "resale");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let (player, _, owner) = enter(udp, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop(player);
    drop(worker);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let [vendor, ..] = npcs::temporary();
    // Returns the ID of the first.
    let add = |class: u32, count: u32, owner: u32| -> u32 {
        let sql = "WITH RECURSIVE n (i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < ?2 - 1) INSERT INTO items (class, amount, owner, place) SELECT ?1, 1, ?3, i FROM n";
        shard.execute(sql, [class, count, owner]).unwrap();
        let sql = "SELECT MIN(id) FROM items WHERE class = ?1 AND owner = ?2";
        shard
            .query_row(sql, [class, owner], |row| row.get(0))
            .unwrap()
    };
    let count = |class: u32, owner: u32| -> u32 {
        let sql = "SELECT COUNT(*) FROM items WHERE class = ?1 AND owner = ?2";
        shard
            .query_row(sql, [class, owner], |row| row.get(0))
            .unwrap()
    };
    let wait_for = async |class, owner, expected| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while count(class, owner) != expected {
            assert!(Instant::now() < deadline, "{}", count(class, owner));
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    add(KIT, LEFTOVERS, vendor.id);
    let sql = "UPDATE items SET amount = 25000 WHERE class = 273 AND owner = ?1";
    assert_eq!(shard.execute(sql, [owner]), Ok(1));
    let pies = add(PIE, PIES, owner);
    let mut worker = WorkerGuard::new("resale", udp, http, &persist, "resale");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", owner);

    // What's left from before the restart is gone.
    let sell = GameAction::VendorSell as u32;
    let sold = (pies..pies + PIES).flat_map(|pie| [1, pie]);
    let request: Vec<u32> = [0, sell, vendor.id, PIES].into_iter().chain(sold).collect();
    client.send(0xF7B1, &words(&request));
    wait_for(PIE, vendor.id, PIES).await;
    assert_eq!((count(PIE, owner), count(KIT, vendor.id)), (0, 0));

    let kits = add(KIT, KITS, vendor.id);
    let buy = GameAction::VendorBuy as u32;
    let request = [0, buy, vendor.id, 1, BOUGHT, kits, 0];
    client.send(0xF7B1, &words(&request));
    wait_for(KIT, owner, BOUGHT).await;
    assert_eq!(count(KIT, vendor.id), KITS - BOUGHT);
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// Food is used up and restores something at once.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_uses_up_food_for_what_it_restores() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-food",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("food", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let (player, _, id) = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_items(&file, &FIRST_ITEMS).await;
    drop((player, worker));
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "INSERT INTO character_played (character_id, seconds, vitals) VALUES (?1, 0, '5 1 10') ON CONFLICT (character_id) DO UPDATE SET vitals = excluded.vitals";
    assert_eq!(shard.execute(sql, [id]), Ok(1));
    let apples = give_apples(&shard, id);

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    client.send(0xF7B1, &words(&[0, loaded]));
    let eat = GameAction::InventoryUseEvent as u32;
    client.send(0xF7B1, &words(&[0, eat, apples]));
    client.wait_for(b"The Apple restores 4 points of your stamina.");

    // The character is still in the world, so nothing else has stored them.
    let sql = "SELECT vitals FROM character_played WHERE character_id = ?1";
    let vitals: String = shard.query_row(sql, [id], |row| row.get(0)).unwrap();
    assert_eq!(vitals, "5 5 10");
    wait_for_items(&file, &first_items_and(10_000, &[(258, 4)])).await;
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// How often a healing kit can still be used is stored with what it healed.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_uses_up_healing_kits_bit_by_bit() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-healing",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("healing", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    let (player, _, id) = enter(port, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_items(&file, &FIRST_ITEMS).await;
    drop((player, worker));

    // Someone who always heals, but with stamina for only 5 points of health
    let mut stats = CharacterStats::new();
    let healing = skills::info(21).unwrap();
    stats
        .train_skill(healing, healing.training_cost, 1)
        .unwrap();
    for attribute in &mut stats.attributes[3..5] {
        attribute.innate = 4000;
    }
    let stats = serde_json::to_string(&stats).unwrap();
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "INSERT INTO character_stats (character_id, stats) VALUES (?1, ?2) ON CONFLICT (character_id) DO UPDATE SET stats = excluded.stats";
    assert_eq!(shard.execute(sql, (id, stats)), Ok(1));
    let sql = "INSERT INTO character_played (character_id, seconds, vitals) VALUES (?1, 0, '1 1 10') ON CONFLICT (character_id) DO UPDATE SET vitals = excluded.vitals";
    assert_eq!(shard.execute(sql, [id]), Ok(1));
    let sql = "INSERT INTO items (class, amount, owner, own_values) VALUES (628, 1, ?1, 'value=7') RETURNING id";
    let kit: u32 = shard.query_row(sql, [id], |row| row.get(0)).unwrap();

    let (worker, port) = start("again");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", id);
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    client.send(0xF7B1, &words(&[0, loaded]));
    let heal = GameAction::InventoryUseWithTargetEvent as u32;
    client.send(0xF7B1, &words(&[0, heal, kit, id]));
    client.wait_for(b" Your Handy Healing Kit has 19 uses left.");
    let stored = || {
        let sql = "SELECT uses, vitals FROM items JOIN character_played ON character_id = owner WHERE id = ?1 AND own_values = 'value=7'";
        let row = shard.query_row(sql, [kit], |row| Ok((row.get(0)?, row.get(1)?)));
        row.unwrap()
    };
    // The character is still in the world, so nothing else has stored them.
    assert_eq!(stored(), (19, "6 0 10".to_string()));
    client.send(0xF7B1, &words(&[0, heal, kit, id]));
    client.wait_for(b" Your Handy Healing Kit has 18 uses left.");
    assert_eq!(stored().0, 18);
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// The recipes are in the world database, and what they make in the shard one.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_makes_things_out_of_items() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-crafting",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("crafting", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, udp) = start("crafting-new");
    let player = enter(udp, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop((player, worker));
    // This character can't cook, and nothing should fail by chance.
    let world = file_with(&persist, "recipes").expect("a world database");
    let world = rusqlite::Connection::open(&world).unwrap();
    let sql = "UPDATE recipes SET skill = 0, temporary = 0";
    assert_eq!(world.execute(sql, []), Ok(5));
    drop(world);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
    let owner: u32 = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    let apples = give_apples(&shard, owner);
    drop(shard);
    let (worker, udp) = start("crafting");
    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", owner);
    let [vendor, ..] = npcs::temporary();
    let buy = GameAction::VendorBuy as u32;
    // 3 flour for 13, and a water for 3
    let wanted = [3, goods_id(vendor.id, 4761), 1, goods_id(vendor.id, 4746)];
    let request = [&[0, buy, vendor.id, 2], &wanted[..], &[0]].concat();
    client.send(0xF7B1, &words(&request));
    let expected = first_items_and(9_984, &[(258, 5), (4761, 3), (4746, 1)]);
    wait_for_items(&file, &expected).await;

    let use_on = GameAction::InventoryUseWithTargetEvent as u32;
    let [flour, water, dough] = [1, 2, 3].map(|index| apples + index);
    client.send(0xF7B1, &words(&[0, use_on, flour, water]));
    client.wait_for(b"You make dough.");
    let expected = first_items_and(9_984, &[(258, 5), (4761, 2), (4760, 1)]);
    wait_for_items(&file, &expected).await;
    client.send(0xF7B1, &words(&[0, use_on, flour, dough]));
    client.wait_for(b"You cannot use Bags of Flour on Dough.");
    client.send(0xF7B1, &words(&[0, use_on, dough, apples]));
    client.wait_for(b"You make an apple pie.");
    let expected = first_items_and(9_984, &[(258, 4), (4761, 2), (4709, 1)]);
    wait_for_items(&file, &expected).await;
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// An item and a bag of salvage become a new bag, which then makes some armor better.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_salvages_and_tinkers_items() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-salvage",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("salvage", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, udp) = start("salvage-new");
    let player = enter(udp, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    drop((player, worker));
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT DISTINCT owner FROM items WHERE owner <> 1";
    let owner: u32 = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    // An Ust, a steel girth and a full bag of steel
    let sql = "DELETE FROM items WHERE owner = ?1";
    shard.execute(sql, [owner]).unwrap();
    let mut ids = Vec::new();
    for (class, uses, own_values) in [
        (20646, None, None),
        (415, None, Some("value=11618;material=64;workmanship=6")),
        (
            20993,
            Some(100),
            Some("value=5000;material=64;workmanship=8;items=1"),
        ),
        (415, None, Some("armor=130;workmanship=1")),
    ] {
        let sql =
            "INSERT INTO items (class, amount, owner, uses, own_values) VALUES (?1, 1, ?2, ?3, ?4)";
        let values = rusqlite::params![class, owner, uses, own_values];
        shard.execute(sql, values).unwrap();
        ids.push(u32::try_from(shard.last_insert_rowid()).unwrap());
    }
    // So good at it that nothing goes wrong
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = 4000;
    }
    let tinkering = skills::info(SkillId::ArmorTinkering as u32).unwrap();
    let price = tinkering.training_cost;
    stats.train_skill(tinkering, price, 1).unwrap();
    let sql = "INSERT INTO character_stats (character_id, stats) VALUES (?1, ?2) ON CONFLICT (character_id) DO UPDATE SET stats = excluded.stats";
    let stats = serde_json::to_string(&stats).unwrap();
    shard.execute(sql, rusqlite::params![owner, stats]).unwrap();
    drop(shard);

    let (worker, udp) = start("salvage");
    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", owner);
    let salvage = GameAction::InventoryCreateTinkeringTool as u32;
    client.send(0xF7B1, &words(&[0, salvage, ids[0], 2, ids[1], ids[2]]));
    wait_for_items(&file, &[(20646, 1), (415, 1), (20993, 1)]).await;
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT id, uses, own_values FROM items WHERE class = 20993";
    let (id, uses, own): (u32, u32, String) = shard
        .query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap();
    assert!(!ids.contains(&id), "A new bag");
    assert_eq!(uses, 100);
    assert!(
        own.ends_with(";material=64;workmanship=14;items=2"),
        "{own}"
    );
    assert!(!own.starts_with("value=5000;"), "{own}");

    let use_on = GameAction::InventoryUseWithTargetEvent as u32;
    client.send(0xF7B1, &words(&[0, use_on, id, ids[3]]));
    client.wait_for(b"Ari successfully applies the Steel Salvage (100)");
    wait_for_items(&file, &[(20646, 1), (415, 1)]).await;
    let sql = "SELECT own_values FROM items WHERE class = 415";
    let own: String = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(own, "armor=150;workmanship=1;tinkers=1;tinkerer=Ari");
    let sql = "SELECT json_extract(stats, '$.skills.29.experience_spent'), json_extract(stats, '$.skills.29.last_use.difficulty') FROM character_stats WHERE character_id = ?1";
    let practice = || {
        let read = |row: &rusqlite::Row| Ok((row.get(0)?, row.get(1)?));
        shard.query_row(sql, [owner], read).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    // 10 * (5 + 2 * 1 - 7 * 2 / 5)
    while practice() != (Some(42), Some(42)) {
        assert!(Instant::now() < deadline, "{:?}", practice());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop((shard, worker));

    // The client is told at login: the experience, no innate points, and the difficulty.
    let (worker, udp) = start("salvage-again");
    let client = SkillClient::connect_as(udp, "ari");
    client.enter_with("ari", owner, &words(&[42, 0, 42]));
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// The class and amount of all items, by their IDs. `None` if the database can't be
/// read right now.
fn items(file: &Path) -> Option<Vec<(u32, u32)>> {
    let shard = rusqlite::Connection::open(file).ok()?;
    let sql = "SELECT class, amount FROM items WHERE owner <> 1 ORDER BY id";
    let mut stmt = shard.prepare(sql).ok()?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    rows.ok()?.collect::<Result<_, _>>().ok()
}

async fn wait_for_items(file: &Path, expected: &[(u32, u32)]) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while items(file).as_deref() != Some(expected) {
        assert!(Instant::now() < deadline, "{:?}", items(file));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Handing in an item changes the items and the stats in one transaction, and what
/// the NPC says about it comes without another request.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_hands_in_items_once() {
    require_worker();

    let (udp, http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-hand-ins",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("hand-ins", udp, http, &persist, "hand-ins");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    drop(enter(udp, "ari", "Ari").await);
    let file = shard_file(&persist).expect("a shard database");
    // All apples of characters, and all experience.
    let state = || {
        let shard = rusqlite::Connection::open(&file).ok()?;
        let sql = "SELECT (SELECT SUM(amount) FROM items WHERE class = 258), (SELECT json_extract(stats, '$.total_experience') FROM character_stats)";
        let row = shard.query_row(sql, [], |row| Ok([row.get(0)?, row.get(1)?]));
        row.ok()
    };
    let become_state = async |expected: [Option<u32>; 2]| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while state() != Some(expected) {
            assert!(Instant::now() < deadline, "{:?}", state());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    become_state([None, Some(1000)]).await;
    drop(worker);
    let shard = rusqlite::Connection::open(&file).unwrap();
    let apples = give_apples(&shard, FIRST_ID);
    drop(shard);

    // Flinrala stands 2 m from new characters, so nobody has to walk to her, and wants
    // apples, until she has one.
    // Buckminster and Thorolf are there too.
    let [greeter, flinrala, _, buckminster, thorolf, ..] = npcs::temporary();
    let world = format!(
        "UPDATE npc_placements SET cell = {}, x = {}, y = {}, temporary = 0 WHERE id IN ({}, {}, {}); UPDATE npc_emotes SET item = 258, temporary = 0 WHERE item = 5027;",
        greeter.cell, 84.0, 9.1, flinrala.id, buckminster.id, thorolf.id
    );
    // Not through wrangler, which can't change workerd's databases.
    let world_file = file_with(&persist, "npc_placements").expect("a world database");
    let database = rusqlite::Connection::open(world_file).unwrap();
    database.execute_batch(&world).unwrap();
    drop(database);
    let mut worker = WorkerGuard::new("hand-ins", udp, http, &persist, "hand-ins");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");

    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", FIRST_ID);
    let give = GameAction::InventoryGiveObjectRequest as u32;
    let request = words(&[0, give, flinrala.id, apples, 1]);
    for _ in 0..3 {
        client.send(0xF7B1, &request);
    }
    client.wait_for(b"You found one of my father's axes!");
    client.wait_for(b"I just miss him still");
    client.wait_for(b"You've earned 15,000 experience.");
    assert_eq!(state(), Some([Some(4), Some(16_000)]), "she was busy");

    client.send(0xF7B1, &request);
    become_state([Some(3), Some(31_000)]).await;

    // Buckminster gives experience, coins and a stamp for nothing, but only once.
    let rewards = || {
        let shard = rusqlite::Connection::open(&file).unwrap();
        let sql = "SELECT (SELECT SUM(amount) FROM items WHERE class = 273), (SELECT times FROM character_stamps WHERE quest = 'BartenderFound1111')";
        let row = shard.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)));
        row.unwrap()
    };
    let (coins, stamps): (Option<u32>, Option<u32>) = rewards();
    assert_eq!(stamps, None);
    let once = (Some(coins.unwrap_or(0) + 500), Some(1));
    let use_event = GameAction::InventoryUseEvent as u32;
    let request = words(&[0, use_event, buckminster.id]);
    client.send(0xF7B1, &request);
    client.wait_for(b"Always a pleasure to see a new face in town.");
    client.wait_for(b"You've earned 9,300 experience.");
    client.wait_for(b"Buckminster gives you 500 Pyreals.");
    client.wait_for(b"if you ever get lost in this world");
    become_state([Some(3), Some(40_300)]).await;
    assert_eq!(rewards(), once);
    client.send(0xF7B1, &request);
    client.wait_for(b"Make sure you stop by the Pathwarden");
    assert_eq!(state(), Some([Some(3), Some(40_300)]));
    assert_eq!(rewards(), once);

    // Thorolf takes the token for a key and two stamps.
    let token = 0x8000_0003;
    client.send(0xF7B1, &words(&[0, give, thorolf.id, token, 1]));
    client.wait_for(b"Pathwarden Thorolf gives you Pathwarden Supply Key.");
    client.wait_for(b"You've earned 12,500 experience.");
    become_state([Some(3), Some(52_800)]).await;
    let shard = rusqlite::Connection::open(&file).unwrap();
    let sql = "SELECT (SELECT COUNT(*) FROM items WHERE class = 33613), (SELECT COUNT(*) FROM items WHERE class = 33608), (SELECT group_concat(quest || times, ' ') FROM (SELECT quest, times FROM character_stamps ORDER BY quest))";
    let left = shard.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
    let stamps = "BartenderFound11111 PathwardenComplete1 PathwardenFound11111";
    assert_eq!(left, Ok((0, 1, stamps.to_string())));
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to accept the schema for quests that count kills. It begins one, counts, and ends
/// it with one stamp more and the counter gone.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_counts_kills() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-kills",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("kills", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    drop(enter(port, "ari", "Ari").await);
    drop(worker);
    let [_, _, _, _, _, guard, ..] = npcs::temporary();
    let mut all = monsters::all().into_iter();
    let mukkir = all.find(|it| !it.quests.is_empty()).unwrap();
    let world = file_with(&persist, "monster_placements").expect("a world database");
    let world = rusqlite::Connection::open(world).unwrap();
    let place = "cell = 0xA9B40019, x = 84.0, z = 94.005, temporary = 0";
    world
        .execute_batch(&format!(
            "UPDATE npc_placements SET {place}, y = 9.1 WHERE id = {0};
             UPDATE monster_placements SET {place}, y = 8.1, respawn = 1 WHERE id = {1};
             UPDATE monster_definitions SET health = 1, melee_defense = 0, temporary = 0 WHERE class = {2};
             UPDATE monster_attacks SET damage = 0, temporary = 0 WHERE class = {2};",
            guard.id, mukkir.id, mukkir.class
        ))
        .unwrap();
    drop(world);
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let stamps = || -> Option<String> {
        let sql = "SELECT group_concat(quest || ' ' || times, ', ') FROM character_stamps";
        shard.query_row(sql, [], |row| row.get(0)).unwrap()
    };

    let (worker, port) = start("counts");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let act = |action: GameAction, content: &[u32]| {
        client.send(0xF7B1, &words(&[&[0, action as u32], content].concat()));
    };
    act(GameAction::CharacterLoginCompleteNotification, &[]);
    act(GameAction::InventoryUseEvent, &[guard.id]);
    client.wait_for(b"kill 15 of the Small Mukkir Fledglings");
    let counter = &mukkir.quests[0].quest;
    assert_eq!(stamps(), Some(format!("{counter} 0")));
    act(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    let attack = [mukkir.id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    act(GameAction::CombatTargetedMeleeAttack, &attack);
    client.wait_for(b"You have killed 1 Small Fledgling Mukkirs!");
    assert_eq!(stamps(), Some(format!("{counter} 1")));
    // It comes back as soon as the operator said, and not after 10 minutes. It falls for a second.
    tokio::time::sleep(Duration::from_secs(4)).await;
    act(GameAction::CombatTargetedMeleeAttack, &attack);
    client.wait_for(b"You have killed 2 Small Fledgling Mukkirs!");
    drop((client, worker));

    let sql = "UPDATE character_stamps SET times = 15";
    assert_eq!(shard.execute(sql, []), Ok(1));
    let (worker, port) = start("rewards");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let use_event = GameAction::InventoryUseEvent as u32;
    client.send(0xF7B1, &words(&[0, use_event, guard.id]));
    client.wait_for(b"The Royal Guard grants you the");
    let done = "KillTaskSmallFledglingMukkirCompleted0806 1";
    assert_eq!(stamps(), Some(done.into()));
    // At first, all 20 hours would be left.
    tokio::time::sleep(Duration::from_secs(2)).await;
    client.send(0xF7B1, &words(&[0, use_event, guard.id]));
    client.wait_for(b"You may complete this quest again in 19h 59m");
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// The cloak gains what its wearer earns for a kill, and has it once it's off.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_gives_cloaks_experience() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-cloaks",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("cloaks", udp, http, &persist, label);
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start("new");
    drop(enter(port, "ari", "Ari").await);
    drop(worker);
    let mut all = monsters::all().into_iter();
    let mukkir = all.find(|it| !it.quests.is_empty()).unwrap();
    let world = file_with(&persist, "monster_placements").expect("a world database");
    let world = rusqlite::Connection::open(world).unwrap();
    world
        .execute_batch(&format!(
            "UPDATE monster_placements SET cell = 0xA9B40019, x = 84.0, y = 8.1, z = 94.005, temporary = 0 WHERE id = {0};
             UPDATE monster_definitions SET health = 1, melee_defense = 0, experience = 1000, temporary = 0 WHERE class = {1};
             UPDATE monster_attacks SET damage = 0, temporary = 0 WHERE class = {1};",
            mukkir.id, mukkir.class
        ))
        .unwrap();
    drop(world);
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let sql = "UPDATE character_stats SET stats = json_set(stats, '$.level', 30)";
    assert_eq!(shard.execute(sql, []), Ok(1));
    let sql = "INSERT INTO items (class, amount, owner, own_values) VALUES (44840, 1, ?1, 'max_level=2;item_experience=999999500') RETURNING id";
    let cloak: u32 = shard.query_row(sql, [FIRST_ID], |row| row.get(0)).unwrap();
    let values = || -> String {
        let sql = "SELECT own_values FROM items WHERE id = ?1";
        shard.query_row(sql, [cloak], |row| row.get(0)).unwrap()
    };

    let (worker, port) = start("wears");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let act = |action: GameAction, content: &[u32]| {
        client.send(0xF7B1, &words(&[&[0, action as u32], content].concat()));
    };
    act(GameAction::CharacterLoginCompleteNotification, &[]);
    act(GameAction::InventoryGetAndWieldItem, &[cloak, 0x0800_0000]);
    act(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    let attack = [mukkir.id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    act(GameAction::CombatTargetedMeleeAttack, &attack);
    client.wait_for(b"Your Cloak has increased in power to level 1!");
    client.wait_for(b"Cloak cast Weave of Invulnerability I on you");
    let before = "max_level=2;item_experience=999999500;since_experience=0";
    assert_eq!(values(), before, "a kill only changes the character");
    act(
        GameAction::InventoryPutItemInContainer,
        &[cloak, FIRST_ID, 0],
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while values() != "max_level=2;item_experience=1000000500" {
        assert!(Instant::now() < deadline, "{}", values());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop((client, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// What a vassal earns while its patron isn't in the world has to wait in D1 until the
/// patron is back, which gets it once.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_keeps_experience_for_patrons() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-patrons",
        std::process::id()
    ));
    let start = || {
        let (udp, http) = (free_udp_port(), free_http_port());
        let mut worker = WorkerGuard::new("patrons", udp, http, &persist, "patrons");
        assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
        (worker, udp)
    };
    let (worker, port) = start();
    let (_, _, patron) = enter(port, "patron", "Ari").await;
    let (_, _, vassal) = enter(port, "vassal", "Bo").await;
    drop(worker);
    // Buckminster gives experience to everyone who talks to him. Put him next to new characters.
    let [greeter, _, _, buckminster, ..] = npcs::temporary();
    let world_file = file_with(&persist, "npc_placements").expect("a world database");
    let world = rusqlite::Connection::open(world_file).unwrap();
    let sql = "UPDATE npc_placements SET cell = ?1, x = 84.0, y = 9.1, temporary = 0 WHERE id = ?2";
    assert_eq!(world.execute(sql, (greeter.cell, buckminster.id)), Ok(1));
    drop(world);

    let (worker, port) = start();
    let act = |client: &SkillClient, action: GameAction, data: &[u32]| {
        client.send(0xF7B1, &words(&[&[0, action as u32], data].concat()));
    };
    let ari = SkillClient::connect_as(port, "patron");
    ari.enter_as("patron", patron);
    let bo = SkillClient::connect_as(port, "vassal");
    bo.enter_as("vassal", vassal);
    act(&bo, GameAction::AllegianceSwearAllegiance, &[patron]);
    const OATH: u32 = ConfirmationType::SwearAllegiance as u32;
    let request = words(&[GameEvent::CharacterConfirmationRequest as u32, OATH]);
    let received = ari.wait_for(&request);
    let at = received.windows(8).position(|it| it == request).unwrap() + 8;
    let context = u32::from_le_bytes(received[at..at + 4].try_into().unwrap());
    act(
        &ari,
        GameAction::CharacterConfirmationResponse,
        &[OATH, context, 1],
    );
    bo.wait_for(b"has accepted");
    // The answer is the same message.
    let log_off = C2SMessage::LoginLogOffCharacter as u32;
    ari.send(log_off, &[]);
    ari.wait_for(&log_off.to_le_bytes());
    act(&bo, GameAction::InventoryUseEvent, &[buckminster.id]);
    bo.wait_for(b"You've earned 9,300 experience.");

    let file = shard_file(&persist).expect("a shard database");
    // What the patron has and what waits for it, and what the vassal has passed up.
    type Row = (u32, Option<u32>, u32);
    let state = || -> Option<Row> {
        let shard = rusqlite::Connection::open(&file).ok()?;
        let sql = "SELECT json_extract(s.stats, '$.total_experience'), (SELECT experience FROM waiting_experience WHERE character_id = ?1), (SELECT passed_up FROM allegiance_service WHERE vassal_id = ?2) FROM character_stats s WHERE s.character_id = ?1";
        let row = shard.query_row(sql, (patron, vassal), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        });
        row.ok()
    };
    let become_state = async |expected: Row| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while state() != Some(expected) {
            assert!(Instant::now() < deadline, "{:?}", state());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    become_state((1000, Some(2343), 4686)).await;
    drop((ari, bo, worker));

    let (worker, port) = start();
    let ari = SkillClient::connect_as(port, "patron");
    let text = b"Your Vassals have produced experience points for you. Taking your skills as a leader into account, you gain 2,343 xp.";
    ari.enter_with("patron", patron, text);
    become_state((3343, None, 4686)).await;
    drop((ari, worker));
    let _ = std::fs::remove_dir_all(&persist);
}

/// An operator who deletes the world database doesn't lose what characters have, as the
/// README says. Contracts are the example here: this also shows that D1 keeps them.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_keeps_contracts_in_a_new_world_database() {
    require_worker();

    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-contracts",
        std::process::id()
    ));
    let start = |label| {
        let (udp, http) = (free_udp_port(), free_http_port());
        let worker = WorkerGuard::new("contracts", udp, http, &persist, label);
        (worker, udp)
    };
    let world_file = || file_with(&persist, "npc_placements").expect("a world database");
    let change_world = |sql: &str| {
        let database = rusqlite::Connection::open(world_file()).unwrap();
        database.execute_batch(sql).unwrap();
    };
    // Find the Pathwarden, with version 0
    let contract = |stage| [0, ContractId::Contract189FindThePathwarden as u32, stage];

    let (mut worker, port) = start("new");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    drop(enter(port, "ari", "Ari").await);
    drop(worker);
    let [greeter, _, _, buckminster, ..] = npcs::temporary();
    change_world(&format!(
        "UPDATE npc_placements SET cell = {}, x = {}, y = {}, temporary = 0 WHERE id = {}",
        greeter.cell, greeter.x, greeter.y, buckminster.id
    ));
    let (mut worker, port) = start("gives");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_as("ari", FIRST_ID);
    let use_event = GameAction::InventoryUseEvent as u32;
    client.send(0xF7B1, &words(&[0, use_event, buckminster.id]));
    client.wait_for(&words(&contract(ContractStage::New as u32)));
    let in_progress = contract(ContractStage::InProgress as u32);
    client.wait_for(&words(&in_progress));
    drop(worker);

    // An older version had no such column.
    change_world("ALTER TABLE npc_emotes RENAME COLUMN gift TO something");
    let (worker, port) = start("refuses");
    let answer = worker.first_answer();
    assert!(answer.contains("\"migrated\":false"), "{answer}");
    let what = "the world database is from another version";
    assert!(answer.contains(what), "{answer}");
    assert_eq!(logs_in(port, "ari", "pw"), None);
    let log = std::fs::read_to_string(worker.temp_dir.join("wrangler.log")).unwrap();
    assert!(log.contains(what), "{log}");
    drop(worker);

    let old = world_file();
    for end in ["", "-wal", "-shm"] {
        let mut file = old.clone().into_os_string();
        file.push(end);
        let _ = std::fs::remove_file(file);
    }
    assert!(!old.exists());
    // An item that gives the contract Drudge Hideout
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let sql = "INSERT INTO items (class, amount, owner) VALUES (44900, 1, ?1) RETURNING id";
    let item: u32 = shard.query_row(sql, [FIRST_ID], |row| row.get(0)).unwrap();
    drop(shard);
    let (mut worker, port) = start("starts over");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let client = SkillClient::connect_as(port, "ari");
    client.enter_with("ari", FIRST_ID, &words(&in_progress));
    let abandon = GameAction::SocialAbandonContract as u32;
    client.send(0xF7B1, &words(&[0, abandon, in_progress[1]]));
    // Both times are 0. The client removes it, and doesn't show it first.
    let gone = [&in_progress[..], &[0, 0, 0, 0, 1, 0]].concat();
    client.wait_for(&words(&gone));
    let shard = rusqlite::Connection::open(shard_file(&persist).unwrap()).unwrap();
    let sql = "SELECT (SELECT COUNT(*) FROM character_contracts), (SELECT COUNT(*) FROM character_stamps)";
    let left = shard.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(left, Ok((0, 1)));

    client.send(0xF7B1, &words(&[0, use_event, item]));
    let hideout = ContractId::Contract191DrudgeHideout as u32;
    let new = [0, hideout, ContractStage::New as u32, 0, 0, 0, 0, 1, 1];
    client.wait_for(&words(&new));
    let sql = "SELECT (SELECT contract FROM character_contracts), (SELECT COUNT(*) FROM items WHERE id = ?1)";
    let left = shard.query_row(sql, [item], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(left, Ok((hideout, 0)));
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// What new characters like Ari have, in the order of their IDs: a sack, pyreals, an Ust, a
/// Pathwarden Token, Blackmoor's Favor, bread and a letter.
const FIRST_ITEMS: [(u32, u32); 7] = [
    (166, 1),
    (273, 10_000),
    (20646, 1),
    (33613, 1),
    (31000, 1),
    (259, 1),
    (30988, 1),
];

/// The same with this many pyreals instead, and with `others` after that.
fn first_items_and(pyreals: u32, others: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut items = [&FIRST_ITEMS[..], others].concat();
    items[1].1 = pyreals;
    items
}

/// Give a character five apples while the worker is stopped. Returns their ID.
fn give_apples(shard: &rusqlite::Connection, owner: u32) -> u32 {
    let sql = "INSERT INTO items (class, amount, owner) VALUES (258, 5, ?1) RETURNING id";
    shard.query_row(sql, [owner], |row| row.get(0)).unwrap()
}

/// Leave a character with 100 pyreals.
fn keep_100_pyreals(shard: &rusqlite::Connection, owner: u32) {
    let sql = "UPDATE items SET amount = 100 WHERE class = 273 AND owner = ?1";
    assert_eq!(shard.execute(sql, [owner]), Ok(1));
}

/// Wait until the items lie there that the world has. That takes a player, and
/// they get the next free IDs.
async fn wait_for_placed_items(file: &Path) {
    let expected = Ok(placements::temporary().len() as u32);
    let count = || {
        let shard = rusqlite::Connection::open(file)?;
        let sql = "SELECT COUNT(*) FROM items WHERE owner = 1";
        shard.query_row(sql, [], |row| row.get::<_, u32>(0))
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while count() != expected {
        assert!(Instant::now() < deadline, "{:?}", count());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Taking an item of a quest moves it and stamps the character in one transaction.
/// Then another one comes back.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_gives_the_items_of_quests_once() {
    require_worker();

    let (udp, http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-stamps",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("stamps", udp, http, &persist, "stamps");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    let (player, _, ari) = enter(udp, "ari", "Ari").await;
    let file = shard_file(&persist).expect("a shard database");
    wait_for_placed_items(&file).await;
    player.disconnect().await.unwrap();

    // Ari comes back next to the axe, as if she had left there.
    let [axe, _] = placements::temporary();
    let place = format!("{} {} {} {} 1 0", axe.cell, axe.x + 1.0, axe.y, axe.z);
    let shard = rusqlite::Connection::open(&file).unwrap();
    shard.busy_timeout(Duration::from_secs(10)).unwrap();
    let sql =
        "UPDATE character_played SET place = ?1 WHERE character_id = ?2 AND place IS NOT NULL";
    let deadline = Instant::now() + Duration::from_secs(20);
    while shard.execute(sql, rusqlite::params![place, ari]) != Ok(1) {
        assert!(Instant::now() < deadline, "the place was never stored");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // It mustn't store the place again.
    drop((shard, worker));
    let mut worker = WorkerGuard::new("stamps", udp, http, &persist, "stamps");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");

    // The axe on the ground, how many Ari has, and how often she got one.
    let state = || {
        let shard = rusqlite::Connection::open(&file).ok()?;
        let class = axe.class;
        let sql = format!(
            "SELECT (SELECT id FROM items WHERE owner = 1 AND class = {class}), (SELECT COUNT(*) FROM items WHERE owner <> 1 AND class = {class}), (SELECT times FROM character_stamps)"
        );
        let row = shard.query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
        row.ok()
    };
    type State = (Option<u32>, u32, Option<u32>);
    let become_state = async |is_expected: &dyn Fn(State) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            match state() {
                Some(state) if is_expected(state) => break state,
                other => assert!(Instant::now() < deadline, "{other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let there =
        |has, times| move |state: State| state.0.is_some() && (state.1, state.2) == (has, times);
    let (first, ..) = become_state(&there(0, None)).await;
    let first = first.unwrap();

    let client = SkillClient::connect_as(udp, "ari");
    client.enter_as("ari", FIRST_ID);
    let put = GameAction::InventoryPutItemInContainer as u32;
    let take = |id: u32| client.send(0xF7B1, &words(&[0, put, id, FIRST_ID, 0]));
    client.wait_for(b"Brogord's Axe");
    take(first);
    become_state(&|state| state == (None, 1, Some(1))).await;
    let (second, ..) = become_state(&there(1, Some(1))).await;
    let second = second.unwrap();
    assert_ne!(first, second);
    client.wait_for(&words(&[S2CMessage::ItemCreateObject as u32, second]));
    take(second);
    client.wait_for(b"You may complete this quest again in 19h 59m ");
    assert_eq!(state(), Some((Some(second), 1, Some(1))));

    // As if that was a day ago.
    let day_ago = "UPDATE character_stamps SET stamped_at = stamped_at - 86400";
    change_shard(&file, day_ago);
    take(second);
    become_state(&|state| state == (None, 2, Some(2))).await;
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// D1 has to say whether it did what a moderator wants, or whether they lost the
/// right to it meanwhile.
#[tokio::test]
#[ignore = "needs a built worker, see the README"]
async fn worker_d1_checks_moderators_when_it_stores() {
    require_worker();

    let (udp, http) = (free_udp_port(), free_http_port());
    let persist = std::env::temp_dir().join(format!(
        "gromnie-worker-e2e-state-{}-moderators",
        std::process::id()
    ));
    let mut worker = WorkerGuard::new("moderators", udp, http, &persist, "moderators");
    assert!(worker.wait_ready(Duration::from_secs(120)), "not ready");
    drop(enter(udp, "mo", "Mo").await);
    drop(enter(udp, "bob", "Bob").await);
    let auth = auth_database(&persist).expect("an auth database");
    auth.busy_timeout(Duration::from_secs(10)).unwrap();
    // What the README says to run
    let sql = "INSERT OR REPLACE INTO account_roles SELECT name, created_at, 'moderator' FROM accounts WHERE name = 'mo'";
    assert_eq!(auth.execute(sql, []), Ok(1));
    let client = SkillClient::connect_as(udp, "mo");
    client.enter_as("mo", FIRST_ID);
    let command = |text: &str, answer: &str| {
        let talk = GameAction::CommunicationTalk as u32;
        client.send(0xF7B1, &[words(&[0, talk]), string_bytes(text)].concat());
        client.wait_for(answer.as_bytes());
    };
    let count = |table: &str| {
        let sql = format!("SELECT COUNT(*) FROM {table} WHERE account = 'bob'");
        let count = auth.query_row(&sql, [], |row| row.get::<_, u32>(0));
        count.unwrap()
    };
    command("@gag Bob, 1h", "Gagged the account of Bob for 60 minutes.");
    assert_eq!((count("sanctions"), count("moderation_log")), (1, 1));
    command("@ungag Bob", "Bob can talk again.");
    assert_eq!((count("sanctions"), count("moderation_log")), (0, 2));

    // The connection doesn't know about this yet, as if it had just happened.
    let sql = "INSERT INTO sanctions VALUES ('mo', 'gag', NULL, '')";
    assert_eq!(auth.execute(sql, []), Ok(1));
    command("@gag Bob, 1h", "You can't do that to Bob.");
    assert_eq!((count("sanctions"), count("moderation_log")), (0, 2));
    drop(worker);
    let _ = std::fs::remove_dir_all(&persist);
}

/// What a character has in the database now.
async fn inventory(file: &Path, owner: u32) -> Inventory {
    let shard = rusqlite::Connection::open(file).unwrap();
    let mut stmt = shard.prepare(&item_store::list_items(None)).unwrap();
    let records = stmt.query_map([owner], |row| {
        Ok(ItemRecord {
            id: row.get(0)?,
            class: row.get(1)?,
            amount: row.get(2)?,
            container: row.get(3)?,
            place: row.get(4)?,
            uses: row.get(5)?,
            own: row.get::<_, Option<String>>(6)?.map(Into::into),
        })
    });
    let records: Vec<ItemRecord> = records.unwrap().map(Result::unwrap).collect();
    let classes: Vec<u32> = records.iter().map(|record| record.class).collect();
    let found = MemoryStore::new().item_definitions(&classes).await.unwrap();
    let (inventory, wrong) = Inventory::new(records, &by_class(found));
    assert_eq!(wrong, []);
    inventory
}

/// What the store runs for a move, with the parameters in it.
fn statements(owner: u32, planned: &Move) -> String {
    let params = item_store::move_parameters(owner, planned);
    let [owners, before, changed] = params.map(|text| format!("'{}'", text.replace('\'', "''")));
    let sql = item_store::move_items(None).join("; ");
    sql.replace("?1", &owners)
        .replace("?2", &before)
        .replace("?3", &changed)
}

/// Change one row of the shard database while the server runs, which works with
/// wrangler and with workerd.
fn change_shard(file: &Path, sql: &str) {
    let shard = rusqlite::Connection::open(file).unwrap();
    shard.busy_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(shard.execute(sql, []), Ok(1));
}

/// Run statements on the shard database, in D1 itself. Returns the rows of the
/// first one.
fn run_on_d1(persist: &Path, statements: &str) -> Vec<serde_json::Value> {
    let config = persist.join("wrangler.toml");
    let database = r#"name = "gromnie-server"
compatibility_date = "2026-12-18"

[[d1_databases]]
binding = "SHARD"
database_name = "gromnie-shard"
database_id = "00000000-0000-0000-0000-000000000002"
"#;
    std::fs::write(&config, database).unwrap();
    let output = Command::new("npx")
        .args(["wrangler@latest", "d1", "execute", "gromnie-shard"])
        .args(["--local", "--json", "--command", statements])
        .arg("--persist-to")
        .arg(persist)
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let results: serde_json::Value = serde_json::from_str(&said)
        .unwrap_or_else(|_| panic!("{said}{}", String::from_utf8_lossy(&output.stderr)));
    results[0]["results"].as_array().unwrap().clone()
}
