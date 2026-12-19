//! gromnie-server-local: run the AC server core as a native binary.
//!
//! Hosts the same `Connection` logic as the Cloudflare Worker: listens on a
//! UDP port (default 127.0.0.1:9000), creates one `Connection` per peer
//! address, resets it on each new login, and replies on the same socket.
//!
//! Storage: `gromnie-server-storage::SqliteStore` in three SQLite
//! databases (auth/shard/world). The location is configured by env vars:
//!   - `DATA_DIR` — a directory for `auth.db`/`shard.db`/`world.db`
//!     (default: `./gromnie-data`)
//!
//! If opening SQLite fails, the binary falls back to in-memory storage
//! (accounts vanish on exit).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gromnie_server_core::Connection;
use gromnie_server_core::protocol::parse_login_request;
use gromnie_server_core::store::{MemoryStore, Store};
use tokio::net::UdpSocket;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn build_store() -> Arc<dyn Store> {
    let dir = std::env::var("DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("gromnie-data"));
    match gromnie_server_storage::SqliteStore::open_file(&dir) {
        Ok(store) => {
            if let Err(err) = store.migrate() {
                println!(
                    "gromnie-server: SQLite migrations failed: {err}; falling back to in-memory"
                );
                return Arc::new(MemoryStore::new());
            }
            println!("gromnie-server: using SQLite store in {}", dir.display());
            Arc::new(store)
        }
        Err(err) => {
            println!(
                "gromnie-server: failed to open SQLite in {}: {err}; falling back to in-memory",
                dir.display()
            );
            Arc::new(MemoryStore::new())
        }
    }
}

async fn run_local() -> std::io::Result<()> {
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port = std::env::var("PORT").unwrap_or_else(|_| "9000".to_string());
    let bind = format!("{host}:{port}");
    let socket = UdpSocket::bind(&bind).await?;
    println!("gromnie-server listening on {bind}");

    let store: Arc<dyn Store> = build_store();
    let mut peers: HashMap<SocketAddr, Connection> = HashMap::new();
    let mut buf = vec![0u8; 65535];

    loop {
        let (len, peer) = socket.recv_from(&mut buf).await?;
        let datagram = buf[..len].to_vec();

        // A fresh login always starts a fresh connection, even if we already
        // have a (stale) connection for this peer.
        if parse_login_request(&datagram).is_some() && peers.remove(&peer).is_some() {
            println!("gromnie-server: resetting connection for {peer}");
        }

        let conn = peers.entry(peer).or_insert_with(|| {
            Connection::new(
                now_secs,
                |msg| println!("gromnie-server: {msg}"),
                store.clone(),
            )
        });

        for out in conn.handle_datagram(&datagram).await {
            socket.send_to(&out, peer).await?;
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    run_local().await
}
