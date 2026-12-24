//! End-to-end tests for the Cloudflare Worker driver with D1 storage.
//!
//! Each test boots `wrangler dev` (local D1) and drives the worker with the
//! real `gromnie-client` over UDP. Tests are gated behind
//! `GROMNIE_E2E_WORKER=1` — they need `wrangler` on PATH, a built worker
//! (`build/index.js`; run `worker-build --release --panic-unwind` first) and
//! take ~30-60s each.

use std::io::{Cursor, Read, Write};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
use gromnie_client::api::GromnieClient;
use gromnie_client::client::Scene;
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};
use gromnie_server_core::protocol::build_c2s_packet;

fn gate() -> bool {
    if std::env::var("GROMNIE_E2E_WORKER").is_err() {
        eprintln!("skipping worker e2e (set GROMNIE_E2E_WORKER=1)");
        return false;
    }
    if Command::new("npx")
        .arg("wrangler@latest")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping worker e2e (npx wrangler not available)");
        return false;
    }
    if !std::path::Path::new("build/index.js").exists() {
        eprintln!(
            "skipping worker e2e (build/index.js missing — run `worker-build --release --panic-unwind`)"
        );
        return false;
    }
    true
}

fn free_udp_port() -> u16 {
    let socket = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    socket.local_addr().unwrap().port()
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

[[connect]]
protocol = "udp"
port = {port_udp}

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
            worker_dir = worker_dir.display()
        );
        std::fs::write(&config, &toml).unwrap();

        let log = std::fs::File::create(temp_dir.join("wrangler.log")).unwrap();
        let log2 = log.try_clone().unwrap();
        let mut cmd = Command::new("npx");
        cmd.arg("wrangler@latest")
            .arg("dev")
            .arg("--config")
            .arg(&config)
            .arg("--ip")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port_http.to_string())
            .arg("--persist-to")
            .arg(persist)
            .current_dir(&worker_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log2));
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn().expect("spawn wrangler dev");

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

    fn wait_ready(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(body) = self.health_check()
                && body.contains("\"storage\":\"d1\"")
                && body.contains("\"migrated\":true")
            {
                return true;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                eprintln!(
                    "wrangler exited early: {status}\n{}",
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
    // Kill the workerd process group.
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(format!("-{pid}"))
        .status();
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
async fn worker_d1_flow_and_durability() {
    if !gate() {
        return;
    }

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
async fn worker_d1_chat_echo() {
    if !gate() {
        return;
    }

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
    let mut payload = Vec::new();
    let mut cursor = Cursor::new(&mut payload);
    write_string(&mut cursor, "1802").unwrap();
    write_u32(&mut cursor, 0).unwrap();
    write_u32(&mut cursor, 2).unwrap();
    write_u32(&mut cursor, 0).unwrap();
    write_i32(&mut cursor, 0).unwrap();
    write_string(&mut cursor, account).unwrap();
    write_string(&mut cursor, "").unwrap();
    write_string32l(&mut cursor, "pw", false).unwrap();
    let size = payload.len() as u16;
    build_c2s_packet(0, PacketHeaderFlags::LOGIN_REQUEST, 0, 0, size, 0, &payload)
}

#[tokio::test]
async fn worker_d1_accepts_several_new_accounts() {
    if !gate() {
        return;
    }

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
