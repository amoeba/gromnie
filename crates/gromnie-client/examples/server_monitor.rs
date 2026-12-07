//! Check which Asheron's Call servers in the community server list are up.
//!
//! This mirrors [ac-server-monitor](https://github.com/amoeba/ac-server-monitor):
//! for each server it sends a short fake login packet over UDP and treats a
//! response of 28 / 44 / 52 bytes as `UP`. It does not log in or otherwise
//! use the game protocol — the packet carries no valid credentials.
//!
//! Exit code is 0 as long as the list was fetched/parsed; individual server
//! downtime is reported and is not itself a failure.
//!
//! ```text
//! cargo run -p gromnie-client --example server_monitor -- [OPTIONS]
//!
//! OPTIONS:
//!   --file <PATH>     read the server list from a local XML file instead of
//!                     fetching the live URL
//!   --url <URL>       server list URL (default: the live acresources/serverslist)
//!   --timeout <SECS>  per-server read timeout (default: 2)
//! ```

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

/// The fake login packet from the original monitor (itself a 1:1 clone of
/// ThwargLauncher). Carries no valid credentials; the server answers with
/// its own login-gate response, if it is alive.
const FAKE_LOGIN_PACKET: [u8; 84] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x93, 0x00, 0xd0, 0x05, 0x00, 0x00, 0x00, 0x00,
    0x40, 0x00, 0x00, 0x00, 0x04, 0x00, 0x31, 0x38, 0x30, 0x32, 0x00, 0x00, 0x34, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3e, 0xb8, 0xa8, 0x58, 0x1c, 0x00, 0x61, 0x63,
    0x73, 0x65, 0x72, 0x76, 0x65, 0x72, 0x74, 0x72, 0x61, 0x63, 0x6b, 0x65, 0x72, 0x3a, 0x6a, 0x6a,
    0x39, 0x68, 0x32, 0x36, 0x68, 0x63, 0x73, 0x67, 0x67, 0x63, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// Response sizes that mean "this server is up".
const EXPECTED_RESPONSE_LENGTHS: [usize; 3] = [52, 44, 28];

const DEFAULT_URL: &str =
    "https://raw.githubusercontent.com/acresources/serverslist/master/Servers.xml";

#[derive(Deserialize)]
struct ServersXml {
    // The root element is <ArrayOfServerItem>; the items are <ServerItem>.
    #[serde(rename = "ServerItem")]
    servers: Vec<ServerItem>,
}

#[derive(Deserialize)]
struct ServerItem {
    name: String,
    #[serde(rename = "server_host")]
    host: String,
    #[serde(rename = "server_port")]
    port: u16,
}

/// The three-way classification the monitor reports, mirroring
/// `getStatusMessage` in the original Go implementation.
#[derive(Debug, PartialEq)]
enum Outcome {
    Up,
    /// No response / timeout / connection refusal.
    Down(String),
    /// The packet was answered, but the response did not match the
    /// expected lengths (or the dial/send failed in some unexpected way).
    Error(String),
}

async fn check_server(host: &str, port: u16, timeout: Duration) -> Outcome {
    let addr = format!("{host}:{port}");
    let socket = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => s,
        Err(e) => return Outcome::Error(format!("bind failed: {e}")),
    };
    if let Err(e) = socket.connect(&addr).await {
        return Outcome::Error(format!("dial failed: {e}"));
    }
    if let Err(e) = socket.send(&FAKE_LOGIN_PACKET).await {
        return Outcome::Error(format!("send failed: {e}"));
    }

    let mut buf = [0u8; 1024];
    let read = tokio::time::timeout(timeout, socket.recv(&mut buf)).await;
    let n = match read {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => return Outcome::Down(format!("read failed: {e}")),
        Err(_) => return Outcome::Down("i/o timeout".to_string()),
    };

    if EXPECTED_RESPONSE_LENGTHS.contains(&n) {
        Outcome::Up
    } else {
        Outcome::Error(format!(
            "unexpected response length {n} (expected 52/44/28)"
        ))
    }
}

fn parse_args() -> (Option<PathBuf>, Option<String>, Duration) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut file = None;
    let mut url = None;
    let mut timeout = Duration::from_secs(2);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--file" => {
                i += 1;
                file = Some(PathBuf::from(args.get(i).unwrap_or_else(|| {
                    eprintln!("--file requires a path");
                    std::process::exit(2);
                })));
            }
            "--url" => {
                i += 1;
                url = Some(
                    args.get(i)
                        .unwrap_or_else(|| {
                            eprintln!("--url requires a URL");
                            std::process::exit(2);
                        })
                        .to_string(),
                );
            }
            "--timeout" => {
                i += 1;
                timeout = Duration::from_secs(
                    args.get(i)
                        .unwrap_or_else(|| {
                            eprintln!("--timeout requires seconds");
                            std::process::exit(2);
                        })
                        .parse()
                        .unwrap_or_else(|_| {
                            eprintln!("--timeout must be a non-negative integer (seconds)");
                            std::process::exit(2);
                        }),
                );
            }
            "-h" | "--help" => {
                println!(
                    "server_monitor — check which AC servers respond\n\n\
                    usage: server_monitor [--file PATH | --url URL] [--timeout SECS]\n\
                    \n\
                    --file <PATH>     read the server list from a local XML file\n\
                    --url <URL>       server list URL (default: live acresources/serverslist)\n\
                    --timeout <SECS>  per-server read timeout (default: 2)"
                );
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    (file, url, timeout)
}

#[tokio::main]
async fn main() {
    let (file, url, timeout) = parse_args();

    let xml = match (file, url) {
        (Some(path), _) => match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("could not read {}: {e}", path.display());
                std::process::exit(1);
            }
        },
        (None, Some(url)) => fetch(&url).await,
        (None, None) => fetch(DEFAULT_URL).await,
    };

    let list: ServersXml = match quick_xml::de::from_str(&xml) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("could not parse server list XML: {e}");
            std::process::exit(1);
        }
    };

    println!(
        "checking {} servers (timeout {:?})",
        list.servers.len(),
        timeout
    );
    let mut tasks = tokio::task::JoinSet::new();
    for server in &list.servers {
        let name = server.name.clone();
        let host = server.host.clone();
        let port = server.port;
        tasks.spawn(async move {
            let outcome = check_server(&host, port, timeout).await;
            (name, outcome)
        });
    }

    let mut up = 0usize;
    let mut down = 0usize;
    let mut errors = 0usize;
    let mut rows: Vec<(String, String, String)> = Vec::new();
    while let Some(result) = tasks.join_next().await {
        let (name, outcome) = match result {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("task failed: {e}");
                continue;
            }
        };
        let (label, detail) = match &outcome {
            Outcome::Up => ("UP  ".to_string(), "".to_string()),
            Outcome::Down(why) => ("DOWN".to_string(), why.clone()),
            Outcome::Error(why) => ("ERROR".to_string(), why.clone()),
        };
        match outcome {
            Outcome::Up => up += 1,
            Outcome::Down(_) => down += 1,
            Outcome::Error(_) => errors += 1,
        }
        rows.push((name, label, detail));
    }

    rows.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, label, detail) in &rows {
        if detail.is_empty() {
            println!("{label}  {name}");
        } else {
            println!("{label}  {name}  ({detail})");
        }
    }
    println!("\n{up} up, {down} down, {errors} error");
}

async fn fetch(url: &str) -> String {
    let response = reqwest::get(url).await.unwrap_or_else(|e| {
        eprintln!("could not fetch {url}: {e}");
        std::process::exit(1);
    });
    let response = response.error_for_status().unwrap_or_else(|e| {
        eprintln!("could not fetch {url}: {e}");
        std::process::exit(1);
    });
    tokio::time::timeout(Duration::from_secs(10), response.text())
        .await
        .unwrap_or_else(|_| {
            eprintln!("{url}: body timed out");
            std::process::exit(1);
        })
        .unwrap_or_else(|e| {
            eprintln!("could not read body from {url}: {e}");
            std::process::exit(1);
        })
}
