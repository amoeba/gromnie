//! End-to-end test of character sheets: the real binary signs one when a real
//! `gromnie-client` leaves the world, and sends it to a site that isn't real.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use common::{TestServer, temp_data_dir};
use gromnie_client::api::GromnieClient;
use gromnie_server_sheets::{PublicKey, Report, Submission};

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

/// Read one HTTP request and accept it. Returns its first line and its body, or nothing if
/// it's no POST: other programs can look at ports that open on a developer's computer.
fn answer(mut stream: TcpStream) -> Option<(String, Vec<u8>)> {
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
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
                .unwrap();
            let first = head.lines().next().unwrap().to_string();
            return Some((first, request[end + 4..].to_vec()));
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

/// Start a server that sends its sheets and reports to the site that this returns.
fn publishing(tag: &str, more: &[&str]) -> (TestServer, PublicKey, Requests) {
    let site = TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = temp_data_dir(tag);
    let key_file = dir.join("record.key");
    let key_file = key_file.to_str().unwrap();
    let public = operator(&dir, &["make-record-key", key_file]);
    let args = [
        "--publish-to",
        &format!("http://{}", site.local_addr().unwrap()),
        "--publish-as",
        SERVER,
        "--record-key",
        key_file,
    ];
    let args = args.iter().chain(more).map(|it| it.to_string()).collect();
    let server = TestServer::spawn_with_args(tag, Some(dir), args);
    // A thread of its own doesn't keep the test from ending.
    let (tx, requests) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for request in site.incoming().filter_map(|stream| answer(stream.unwrap())) {
            let _ = tx.send(request);
        }
    });
    (server, PublicKey::parse(&public).unwrap(), requests)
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

    let (_server, key, mut requests) = publishing("uncounted", &["--hide-accounts"]);
    let signed = serde_json::from_slice(&next(&mut requests, "/reports").await).unwrap();
    let report = Report::check(&signed, SERVER, &key).await.unwrap();
    assert_eq!(report.accounts, None);
}
