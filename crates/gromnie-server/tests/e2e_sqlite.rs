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

mod common;

use std::io::Cursor;
use std::process::Command;
use std::time::{Duration, Instant};

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
use common::{TestServer, temp_data_dir};
use gromnie_client::api::{ApiError, GromnieClient};
use gromnie_client::client::Scene;
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::protocol::{
    OPCODE_DDD_RESPONSE_UP_TO_DATE, OPCODE_LOGIN_LOGIN_CHARACTER_SET, build_c2s_fragment_packet,
    build_c2s_packet,
};

/// Log in to a new account, create a character called Hero and enter the world.
async fn enter_as_new_hero(server: &TestServer, account: &str) -> GromnieClient {
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account(account, "pw")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");
    client.create_character("Hero").await.expect("create Hero");
    client.enter_world("Hero").await.expect("enter the world");
    client
}

#[tokio::test]
async fn login_roster_enter_world_and_chat() {
    let server = TestServer::spawn("login", None);
    let client = enter_as_new_hero(&server, "e2e-login").await;
    assert!(matches!(client.scene(), Scene::InWorld(_)));

    // Roster lists the character.
    let characters = client.list_characters();
    assert!(
        characters.iter().any(|c| c.name == "Hero"),
        "roster should contain Hero, got {:?}",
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
async fn in_memory_servers_start_from_the_files_and_leave_them_alone() {
    let dir = temp_data_dir("in-memory");
    let on_disk = TestServer::spawn("in-memory", Some(dir.clone()));
    drop(enter_as_new_hero(&on_disk, "e2e-kept").await);
    on_disk.kill();
    let files = || ["auth.db", "shard.db", "world.db"].map(|name| std::fs::read(dir.join(name)));
    let before = files().map(Result::unwrap);

    let spawn = || {
        let args = vec!["--in-memory".to_string()];
        TestServer::spawn_with_args("in-memory", Some(dir.clone()), args)
    };
    let connect = |server: &TestServer, account: &str, password: &str| {
        GromnieClient::builder()
            .with_server(format!("127.0.0.1:{}", server.port))
            .with_account(account, password)
            .with_connect_timeout(Duration::from_secs(45))
            .connect()
    };
    let server = spawn();
    let kept = connect(&server, "e2e-kept", "pw").await.expect("login");
    assert_eq!(kept.list_characters().len(), 1);
    drop(connect(&server, "e2e-new", "first").await.expect("login"));
    server.kill();
    assert!(before == files().map(Result::unwrap), "the files changed");

    // Nobody has the new account anymore, so another password makes it again.
    let server = spawn();
    drop(connect(&server, "e2e-new", "second").await.expect("login"));
}

#[tokio::test]
async fn login_failure_rejected() {
    let server = TestServer::spawn("login-failure", None);

    // Create the account first.
    let client = enter_as_new_hero(&server, "e2e-failure").await;
    drop(client);

    // Wrong password: the server says so, and the client's connect fails.
    let result = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-failure", "wrong-pw")
        .with_connect_timeout(Duration::from_secs(20))
        .connect()
        .await
        .err();
    assert!(
        matches!(&result, Some(ApiError::Authentication(why)) if why.contains("password")),
        "{result:?}"
    );
}

#[tokio::test]
async fn players_create_and_name_their_own_characters() {
    let server = TestServer::spawn("char-create", None);
    let connect = |account: &'static str| {
        GromnieClient::builder()
            .with_server(format!("127.0.0.1:{}", server.port))
            .with_account(account, "pw")
            .with_connect_timeout(Duration::from_secs(45))
            .connect()
    };
    let client = connect("e2e-charcreate").await.expect("login");
    assert_eq!(client.list_characters(), [], "new accounts start empty");

    // Names have to follow the rules.
    let refused = client.create_character("R2-D2").await;
    assert!(
        matches!(refused, Err(ApiError::CharacterRejected(4))),
        "{refused:?}"
    );
    assert_eq!(client.list_characters(), []);

    let created = client.create_character("bob the Bold").await.unwrap();
    assert_eq!(created.name, "Bob the Bold");
    let names = |client: &GromnieClient| -> Vec<String> {
        let characters = client.list_characters();
        characters.into_iter().map(|c| c.name).collect()
    };
    assert_eq!(names(&client), ["Bob the Bold"]);

    // Nobody else can have the same one.
    let other = connect("e2e-other").await.expect("login");
    let refused = other.create_character("BOB THE BOLD").await;
    assert!(
        matches!(refused, Err(ApiError::CharacterRejected(3))),
        "{refused:?}"
    );
    assert!(names(&other).is_empty());

    client.enter_world("Bob the Bold").await.expect("enter");
    assert!(matches!(client.scene(), Scene::InWorld(_)));
}

#[tokio::test]
async fn account_persists_across_restart() {
    let dir = temp_data_dir("restart");

    // Start the server, log in, and create the account.
    {
        let server = TestServer::spawn("restart", Some(dir.clone()));
        let client = enter_as_new_hero(&server, "e2e-restart").await;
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
    let client = enter_as_new_hero(&server, "e2e-idle").await;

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
    sealer: std::sync::Mutex<PacketSealer>,
}

fn contains(datagram: &[u8], part: &[u8]) -> bool {
    datagram.windows(part.len()).any(|bytes| bytes == part)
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
            sealer: Default::default(),
        }
    }

    fn seal(&self, packet: &[u8]) -> Vec<u8> {
        self.sealer.lock().unwrap().seal(packet)
    }

    fn login_request(&self) -> Vec<u8> {
        self.login_request_with(2, "pw") // NetAuthType::AccountPassword
    }

    fn login_request_with(&self, auth_type: u32, secret: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        let mut cursor = Cursor::new(&mut payload);
        write_string(&mut cursor, "1802").unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_u32(&mut cursor, auth_type).unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_i32(&mut cursor, 0).unwrap();
        write_string(&mut cursor, self.account).unwrap();
        write_string(&mut cursor, "").unwrap();
        write_string32l(&mut cursor, secret, false).unwrap();
        let size = payload.len() as u16;
        let flags = PacketHeaderFlags::LOGIN_REQUEST;
        self.seal(&build_c2s_packet(0, flags, 0, 0, size, 0, &payload))
    }

    /// Returns the cookie from the server's reply.
    async fn request_login(&self) -> u64 {
        self.request_login_with(self.login_request()).await
    }

    async fn request_login_with(&self, request: Vec<u8>) -> u64 {
        self.login.send(&request).await.unwrap();
        // The cookie follows the header and an 8-byte time.
        let reply = recv(&self.login).await;
        self.sealer.lock().unwrap().receive(&reply);
        u64::from_le_bytes(reply[28..36].try_into().unwrap())
    }

    async fn respond(&self, cookie: u64) {
        let flags = PacketHeaderFlags::CONNECT_RESPONSE;
        let packet = build_c2s_packet(0, flags, 0, 0, 8, 1, &cookie.to_le_bytes());
        self.world.send(&self.seal(&packet)).await.unwrap();
        recv(&self.world).await;
    }

    /// Returns the packet with the character list.
    async fn roster(&self) -> Vec<u8> {
        let ddd = build_c2s_fragment_packet(2, 1, 0, 1, OPCODE_DDD_RESPONSE_UP_TO_DATE, &[0; 12]);
        self.login.send(&self.seal(&ddd)).await.unwrap();
        loop {
            let packet = recv(&self.login).await;
            if contains(&packet, &OPCODE_LOGIN_LOGIN_CHARACTER_SET.to_le_bytes()) {
                return packet;
            }
        }
    }
}

fn operator(args: &[&str]) -> Result<String, String> {
    operator_in(None, args)
}

/// The same, for the server with this data.
fn operator_in(dir: Option<&std::path::Path>, args: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .args(args)
        .envs(dir.map(|dir| ("DATA_DIR", dir)))
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap().trim().to_string();
    match output.status.success() {
        true => Ok(text(output.stdout)),
        false => Err(text(output.stderr)),
    }
}

/// With what the operator uses for that.
#[tokio::test]
async fn a_ticket_logs_in_once() {
    let dir = temp_data_dir("tickets");
    let file = dir.join("ticket.key");
    let file = file.to_str().unwrap();
    let key = operator(&["make-ticket-key", file]).unwrap();
    let again = operator(&["make-ticket-key", file]);
    assert!(again.is_err(), "it would overwrite the key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let args = ["--ticket-server", "here", "--ticket-key", &key];
    let args = args.map(String::from).to_vec();
    let server = TestServer::spawn_with_args("tickets", Some(dir.clone()), args);

    let ticket = ["make-ticket", "--key", file, "--server", "here"];
    let ticket = [&ticket[..], &["--did", "did:web:ari.example.org", "ari"]].concat();
    let ticket = operator(&ticket).unwrap();
    let client = TwoSocketClient::connect(&server, "ari").await;
    let request = client.login_request_with(0x4000_0002, &ticket); // NetAuthType::GlsTicket
    let cookie = client.request_login_with(request.clone()).await;
    // Clients repeat it until the answer arrives.
    assert_eq!(client.request_login_with(request.clone()).await, cookie);
    client.respond(cookie).await;
    client.roster().await;

    let thief = TwoSocketClient::connect(&server, "ari").await;
    let cookie = thief.request_login_with(request).await;
    let flags = PacketHeaderFlags::CONNECT_RESPONSE;
    let packet = build_c2s_packet(0, flags, 0, 0, 8, 1, &cookie.to_le_bytes());
    thief.world.send(&thief.seal(&packet)).await.unwrap();
    let told = recv(&thief.world).await;
    assert!(contains(&told, b"was used before"), "{told:?}");
}

/// The operator gives an account to someone else, on a server without passwords.
#[tokio::test]
async fn an_operator_links_accounts() {
    let dir = temp_data_dir("links");
    let file = dir.join("ticket.key");
    let file = file.to_str().unwrap();
    let key = operator(&["make-ticket-key", file]).unwrap();
    let args = [
        "--ticket-server",
        "here",
        "--ticket-key",
        &key,
        "--no-passwords",
    ];
    let args = args.map(String::from).to_vec();
    let server = TestServer::spawn_with_args("links", Some(dir.clone()), args);
    let ticket = |did| {
        let args = [
            "make-ticket",
            "--key",
            file,
            "--server",
            "here",
            "--did",
            did,
            "ari",
        ];
        operator(&args).unwrap()
    };
    let on_server = |args: &[&str]| operator_in(Some(&dir), args);
    // What the server says if it doesn't let them in
    let refusal = async |login_type, secret: &str| {
        let client = TwoSocketClient::connect(&server, "ari").await;
        let request = client.login_request_with(login_type, secret);
        let cookie = client.request_login_with(request).await.to_le_bytes();
        let flags = PacketHeaderFlags::CONNECT_RESPONSE;
        let packet = build_c2s_packet(0, flags, 0, 0, 8, 1, &cookie);
        client.world.send(&client.seal(&packet)).await.unwrap();
        let told = recv(&client.world).await;
        let texts = ["linked to your identity", "take passwords"];
        texts.into_iter().find(|it| contains(&told, it.as_bytes()))
    };
    let (old, new) = ("did:web:old.example.org", "did:web:new.example.org");
    const TICKET: u32 = 0x4000_0002; // NetAuthType::GlsTicket

    assert!(
        on_server(&["link-account", "ari", new]).is_err(),
        "no account"
    );
    assert_eq!(refusal(TICKET, &ticket(old)).await, None);
    let not_linked = Some("linked to your identity");
    assert_eq!(refusal(TICKET, &ticket(new)).await, not_linked);
    assert!(on_server(&["link-account", "ari", "new.example.org"]).is_err());
    on_server(&["link-account", "ari", new]).unwrap();
    assert_eq!(refusal(TICKET, &ticket(new)).await, None);
    assert_eq!(refusal(TICKET, &ticket(old)).await, not_linked);
    on_server(&["unlink-account", "ari"]).unwrap();
    assert!(on_server(&["unlink-account", "ari"]).is_err());
    assert_eq!(refusal(TICKET, &ticket(new)).await, not_linked);
    let password = 0x0000_0002; // NetAuthType::AccountPassword
    assert_eq!(refusal(password, "pw").await, Some("take passwords"));
}

#[test]
fn a_server_needs_a_real_key_for_tickets() {
    let error = operator(&["--ticket-server", "here", "--ticket-key", "nonsense"]).unwrap_err();
    assert!(error.contains("no public key"), "{error}");
    assert!(operator(&["--ticket-server", "here"]).is_err());
}

/// This is also up to the host, which has to wait for the right time.
#[tokio::test]
async fn the_server_acknowledges_packets_while_a_client_only_pings() {
    let server = TestServer::spawn("acknowledgments", None);
    let client = TwoSocketClient::connect(&server, "ari").await;
    let cookie = client.request_login().await;
    client.respond(cookie).await;
    client.roster().await;
    let ping = build_c2s_packet(0, PacketHeaderFlags::TIME_SYNC, 0, 0, 8, 1, &[0; 8]);
    let ping = client.seal(&ping);
    client.login.send(&ping).await.unwrap();
    loop {
        let packet = recv(&client.login).await;
        let flags = PacketHeaderFlags::ACK_SEQUENCE.bits().to_le_bytes();
        if packet[4..8] == flags && packet[20..] == ping[..4] {
            break;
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
            contains(&roster, client.account.as_bytes()),
            "{} should get its own character list",
            client.account
        );
    }
}

/// Anyone can send a login that seems to come from a player's address.
#[tokio::test]
async fn another_login_does_not_end_a_connection() {
    let server = TestServer::spawn("second-login", None);
    let mut client = TwoSocketClient::connect(&server, "account-a").await;
    let cookie = client.request_login().await;
    client.respond(cookie).await;
    client.roster().await;

    client.account = "account-b";
    client.login.send(&client.login_request()).await.unwrap();
    client.login.send(b"garbage").await.unwrap();

    let ask = build_c2s_fragment_packet(3, 1, 0, 2, 0xF7C8, &[]);
    client.login.send(&client.seal(&ask)).await.unwrap();
    let ready = 0xF7DFu32.to_le_bytes(); // Login_EnterGameServerReady
    while !contains(&recv(&client.login).await, &ready) {}
}

/// Anyone can also send logins from a player's address before the player does,
/// or while the player's own is still being answered.
#[tokio::test]
async fn other_logins_do_not_keep_a_player_out() {
    let server = TestServer::spawn("forged-logins", None);
    let mut client = TwoSocketClient::connect(&server, "forged-before").await;
    client.login.send(&client.login_request()).await.unwrap();
    recv(&client.login).await;

    client.account = "player";
    let cookie = client.request_login().await;

    client.account = "forged-after";
    client.login.send(&client.login_request()).await.unwrap();
    recv(&client.login).await;

    client.account = "player";
    client.respond(cookie).await;
    let roster = client.roster().await;
    assert!(contains(&roster, b"player"));
}

/// More logins than can wait for the client to go on, which it never does.
#[tokio::test]
async fn made_up_logins_do_not_fill_up_the_server() {
    let server = TestServer::spawn("flood", None);
    let player = TwoSocketClient::connect(&server, "player").await;
    let cookie = player.request_login().await;
    let mut flood = TwoSocketClient::connect(&server, "").await;
    for i in 0..100 {
        flood.account = Box::leak(format!("flood{i}").into_boxed_str());
        flood.request_login().await;
    }
    // The player was waiting for the longest, so that login made room.
    let late = tokio::time::timeout(Duration::from_millis(500), player.respond(cookie));
    assert!(late.await.is_err());
    // It works again right away.
    let cookie = player.request_login().await;
    player.respond(cookie).await;
    assert!(contains(&player.roster().await, b"player"));
}
