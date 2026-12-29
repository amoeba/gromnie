//! End-to-end test of character sheets: the real binary signs one when a real
//! `gromnie-client` leaves the world, and sends it to a site that isn't real.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use common::{TestServer, next_port, temp_data_dir};
use gromnie_client::api::GromnieClient;
use gromnie_server_sheets::{Challenge, PublicKey, Registration, Report, Submission};
use serde_json::{Value, json};

type Requests = tokio::sync::mpsc::UnboundedReceiver<(String, Vec<u8>)>;

const DID: &str = "did:web:bob.example.org";
const SERVER: &str = "did:web:site.example.org:servers:here";

fn operator(dir: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .args(args)
        .env("DATA_DIR", dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// List a server if it's there, as the site does. It only asks one that it doesn't know, by its
/// key and address. Returns the answer.
fn list(registration: &[u8], known: &mut Vec<String>) -> String {
    let signed = serde_json::from_slice(registration).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    let checked = runtime.unwrap().block_on(Registration::check(&signed));
    let (registration, key) = checked.unwrap();
    let challenge = Challenge::new([7; 32]);
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let patience = Some(Duration::from_secs(1));
    socket.set_read_timeout(patience).unwrap();
    let address = (&*registration.host, registration.port);
    let mut buffer = [0; 256];
    let who = format!("{key} {}:{}", registration.host, registration.port);
    let is_there = known.contains(&who)
        || (0..5).any(|_| {
            socket.send_to(&challenge.question(), address).unwrap();
            let length = socket.recv(&mut buffer).unwrap_or(0);
            challenge.is_answer(&buffer[..length], &key)
        });
    let (status, body) = if is_there {
        known.push(who);
        let ticket_key = "z1uPSXXN3rOlyHl7UeU-UKPvaDWy-K35UHaq0qnjUBw";
        let page = "https://site.example.org/servers/here";
        let body = json!({"did": SERVER, "ticket_key": ticket_key, "page": page});
        ("200 OK", body)
    } else {
        ("409 Conflict", json!({"error": "it isn't there"}))
    };
    let body = body.to_string();
    let length = body.len();
    format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}")
}

/// Read one HTTP request and accept it. Returns its first line and its body, or nothing if
/// it's no POST: other programs can look at ports that open on a developer's computer.
fn answer(
    mut stream: TcpStream,
    known: &mut Vec<String>,
    tx: &tokio::sync::mpsc::UnboundedSender<(String, Vec<u8>)>,
) -> Option<()> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut request = Vec::new();
    loop {
        let mut part = [0; 4096];
        let length = stream.read(&mut part).unwrap();
        if length == 0 {
            return None;
        }
        request.extend_from_slice(&part[..length]);
        let Some(end) = request.windows(4).position(|it| it == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8(request[..end].to_vec()).unwrap();
        if !head.starts_with("POST ") {
            return None;
        }
        let size = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.parse::<usize>().unwrap())
            })
            .unwrap_or_else(|| panic!("no length: {head}"));
        if request.len() >= end + 4 + size {
            let first = head.lines().next().unwrap().to_string();
            let body = request[end + 4..].to_vec();
            let answer = if first == "POST /servers HTTP/1.1" {
                list(&body, known)
            } else {
                "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".into()
            };
            // Whoever gets the answer can look for the request.
            let _ = tx.send((first, body));
            stream.write_all(answer.as_bytes()).unwrap();
            return Some(());
        }
    }
}

async fn play(server: &TestServer, account: &str) {
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account(account, "pw")
        .with_connect_timeout(Duration::from_secs(5));
    let client = client.connect().await.expect("login should succeed");
    if client.character(account).is_none() {
        client.create_character(account).await.expect("create");
    }
    client.enter_world(account).await.expect("enter the world");
    client.disconnect().await.expect("disconnect");
}

/// Set up a server that sends its sheets and reports to the site that this returns, and
/// start it.
fn publishing_with(tag: &str, more: &[&str], run: &[&str]) -> (TestServer, PublicKey, Requests) {
    let site = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", site.local_addr().unwrap());
    // A thread of its own doesn't keep the test from ending.
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut known = Vec::new();
        for stream in site.incoming() {
            answer(stream.unwrap(), &mut known, &tx);
        }
    });

    let dir = temp_data_dir(tag);
    let address = format!("127.0.0.1:{}", next_port());
    let args = ["setup", "--name", "Dereth", "--address", &address];
    let told = operator(&dir, &[&args[..], &["--site", &url], more].concat());
    assert!(told.contains(SERVER), "{told}");
    let (first, body) = requests.try_recv().unwrap();
    assert_eq!(first, "POST /servers HTTP/1.1");
    let registration: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(registration["name"], "Dereth");
    assert_eq!(registration["site"], url);
    let key = PublicKey::parse(registration["key"].as_str().unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::metadata(dir.join("server.key")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }

    let server = TestServer::spawn_with_args(
        tag,
        Some(dir),
        run.iter().map(|it| it.to_string()).collect(),
    );
    (server, key, requests)
}

fn publishing(tag: &str, more: &[&str]) -> (TestServer, PublicKey, Requests) {
    publishing_with(tag, more, &[])
}

/// The body of the next request to `path`.
async fn next(requests: &mut Requests, path: &str) -> Vec<u8> {
    let wanted = format!("POST {path} HTTP/1.1");
    let found = async {
        loop {
            let (first, body) = requests.recv().await.unwrap();
            if first == wanted {
                return body;
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(20), found).await;
    found.expect("a request in time")
}

#[tokio::test]
async fn a_linked_character_is_sent_when_it_leaves() {
    let (server, key, mut requests) = publishing("sheets", &[]);

    // Nobody hears of Ann, who isn't linked.
    play(&server, "Ann").await;
    // Bob isn't either at first.
    play(&server, "Bob").await;
    operator(&server.dir, &["link-account", "bob", DID]);
    play(&server, "Bob").await;

    let body = next(&mut requests, "/characters").await;
    let submission: Submission = serde_json::from_slice(&body).unwrap();
    let checked = submission.check(SERVER, &key).await.unwrap();
    assert_eq!(submission.did, DID);
    assert_eq!(checked.sheet.name, "Bob");
    assert_eq!(checked.sheet.level, 2, "from what new characters get");
    assert_eq!(checked.sheet.attributes.len(), 6);
}

#[tokio::test]
async fn the_server_reports_when_it_starts() {
    let (_server, key, mut requests) = publishing("reports", &[]);
    let signed = serde_json::from_slice(&next(&mut requests, "/reports").await).unwrap();
    let report = Report::check(&signed, SERVER, &key).await.unwrap();
    assert_eq!(report.accounts, Some(0));
    assert!(report.since > 0 && report.since <= report.snapshot);

    let (_server, key, mut requests) = publishing("uncounted", &["--count-accounts", "no"]);
    let signed = serde_json::from_slice(&next(&mut requests, "/reports").await).unwrap();
    let report = Report::check(&signed, SERVER, &key).await.unwrap();
    assert_eq!(report.accounts, None);
}

/// The site deletes the characters of a world that's over. Trying something in memory must not
/// look like that.
#[tokio::test]
async fn only_a_server_that_is_always_in_memory_reports_from_there() {
    let always = &["--in-memory", "yes"];
    for run in [&[][..], &["--in-memory"]] {
        let (_server, _key, mut requests) = publishing_with("always-in-memory", always, run);
        next(&mut requests, "/reports").await;
    }

    let (server, _key, mut requests) = publishing_with("trial", &[], &["--in-memory"]);
    // It reports as soon as it starts, if it does.
    play(&server, "Bob").await;
    let log = std::fs::read_to_string(server.dir.join("server.log")).unwrap();
    assert!(log.contains("hears nothing"), "{log}");
    assert!(requests.try_recv().is_err());
}

/// The name can change while the server runs, but a new address has to be free.
#[tokio::test]
async fn a_server_can_be_set_up_again() {
    let (server, key, mut requests) = publishing("again", &["--passwords", "no"]);
    let config = std::fs::read_to_string(server.dir.join("config.toml")).unwrap();
    // Nobody is there to answer the challenge.
    let port = next_port();
    let taken = UdpSocket::bind(("0.0.0.0", port)).unwrap();
    let elsewhere = format!("127.0.0.1:{port}");
    let setup = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gromnie-server"));
        command.arg("setup").args(args).env("DATA_DIR", &server.dir);
        command.output().unwrap()
    };
    let output = setup(&["--name", "Other", "--address", &elsewhere]);
    let why = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && why.contains("stop it first"),
        "{why}"
    );
    drop(taken);

    // This computer doesn't have that address.
    let output = setup(&["--listen", "192.0.2.1"]);
    let why = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && why.contains("192.0.2.1"),
        "{why}"
    );

    // Everything else stays as it was. `TestServer` uses another port, so something else has to
    // use the one from the setup.
    let table: toml::Table = config.parse().unwrap();
    let port = u16::try_from(table["port"].as_integer().unwrap()).unwrap();
    let _running = UdpSocket::bind(("0.0.0.0", port)).unwrap();
    let output = setup(&["--name", "Other"]);
    assert!(output.status.success(), "{output:?}");
    let body = next(&mut requests, "/servers").await;
    let registration: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(registration["name"], "Other");
    assert_eq!(registration["key"], key.to_string());
    let changed = std::fs::read_to_string(server.dir.join("config.toml")).unwrap();
    assert_eq!(changed, config.replace("Dereth", "Other"));
    assert!(config.contains("passwords = false"));

    let told = String::from_utf8(output.stdout).unwrap();
    assert!(!told.contains("still lists"), "{told}");

    // Another site doesn't tell the first one.
    let (other, _key, _requests) = publishing("another-site", &[]);
    let other = std::fs::read_to_string(other.dir.join("config.toml")).unwrap();
    let other: toml::Table = other.parse().unwrap();
    let (old, new) = (
        &table["site"]["url"],
        other["site"]["url"].as_str().unwrap(),
    );
    // A site that doesn't know it has to ask it.
    let config_file = server.dir.join("config.toml");
    let changed = std::fs::read_to_string(&config_file).unwrap();
    std::fs::write(&config_file, changed.replace(old.as_str().unwrap(), new)).unwrap();
    let output = setup(&[]);
    let why = String::from_utf8(output.stderr).unwrap();
    assert!(why.contains("stop it first"), "{why}");
    std::fs::write(&config_file, changed).unwrap();
    drop(_running);
    let output = setup(&["--site", new]);
    let told = String::from_utf8(output.stdout).unwrap();
    let notice = format!("{} still lists it", old.as_str().unwrap());
    assert!(told.contains(&notice), "{told}");

    // Without a site, there are only passwords.
    let output = setup(&["--list", "no", "--passwords", "no"]);
    let why = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && why.contains("--passwords"),
        "{why}"
    );
    let output = setup(&["--list", "no", "--port", "9010"]);
    assert!(output.status.success(), "{output:?}");
    let config = std::fs::read_to_string(server.dir.join("config.toml")).unwrap();
    assert!(
        !config.contains("did") && config.contains("port = 9010"),
        "{config}"
    );
}
