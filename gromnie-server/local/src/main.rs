//! gromnie-server — native local driver for the AC game server core.
//!
//! Binds a UDP socket and serves every inbound flow through the same
//! `gromnie-server-core` `Connection` the Cloudflare Worker uses, one
//! `Connection` per remote peer address. A new `LoginRequest` resets the
//! connection (a fresh flow), mirroring the worker's per-flow model.
//!
//! Env vars:
//!   HOST — bind address (default: 127.0.0.1)
//!   PORT — UDP port (default: 9000)

use std::collections::HashMap;
use std::env;
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use gromnie_server_core::Connection;
use gromnie_server_core::protocol;
use tokio::net::UdpSocket;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = env::var("HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = env::var("PORT")
        .unwrap_or_else(|_| "9000".to_string())
        .parse()
        .unwrap_or_else(|_| {
            eprintln!("invalid PORT, falling back to 9000");
            9000
        });

    let socket = UdpSocket::bind((host.as_str(), port)).await?;
    eprintln!("gromnie-server listening on {host}:{port} (UDP)");

    let mut conns: HashMap<SocketAddr, Connection> = HashMap::new();
    let mut buf = vec![0u8; 65535];

    loop {
        let (len, peer) = socket.recv_from(&mut buf).await?;
        let datagram = buf[..len].to_vec();

        // A fresh LoginRequest begins a new flow: drop the stale connection.
        if protocol::parse_login_request(&datagram).is_some() {
            conns.remove(&peer);
        }
        let conn = conns.entry(peer).or_insert_with(|| {
            Connection::new(
                || {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0)
                },
                |msg| println!("{msg}"),
            )
        });
        let replies = conn.handle_datagram(&datagram);
        for bytes in replies {
            if let Err(err) = socket.send_to(&bytes, peer).await {
                eprintln!("send to {peer} failed: {err}");
            }
        }
    }
}
