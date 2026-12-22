//! gromnie-server-local: run the AC server core as a native binary.
//!
//! Hosts the same `Connection` logic as the Cloudflare Worker: listens on a
//! login UDP port (default 127.0.0.1:9000) and a world UDP port (default
//! login+1), creates one `Connection` per peer IP, resets it on each new
//! login, and replies on the socket the peer sent the datagram to.
//!
//! Args:
//!   --host <ip>  — address to bind (default: 127.0.0.1)
//!   --port <n>   — port to bind (default: 9000)
//!
//! Storage: `gromnie-server-storage::SqliteStore` in three SQLite
//! databases (auth/shard/world). The location is configured by the `DATA_DIR`
//! env var (default: `./gromnie-data`).
//!
//! Logging is controlled by the `GROMNIE_LOG_LEVEL` env var (RUST_LOG-style
//! directive(s), e.g. `info`, `debug`, `gromnie_server_local=debug`),
//! defaulting to `info`.
//!
//! If opening SQLite fails, the binary falls back to in-memory storage
//! (accounts vanish on exit).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Parser;
use gromnie_server_core::Connection;
use gromnie_server_core::protocol::is_login_request;
use gromnie_server_core::store::{MemoryStore, Store};
use tokio::net::UdpSocket;
use tracing::{debug, info};
use tracing_subscriber::EnvFilter;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(
    name = "gromnie-server",
    version,
    about = "Asheron's Call prototype server (local binary)"
)]
struct Args {
    /// Address to bind
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    /// Port to bind
    #[arg(long, default_value_t = 9000)]
    port: u16,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn build_store() -> (Arc<dyn Store>, &'static str) {
    let dir = std::env::var("DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("gromnie-data"));
    match gromnie_server_storage::SqliteStore::open_file(&dir) {
        Ok(store) => {
            if let Err(err) = store.migrate() {
                tracing::warn!("SQLite migrations failed ({err}); falling back to in-memory");
                return (Arc::new(MemoryStore::new()), "in-memory");
            }
            (Arc::new(store), "sqlite")
        }
        Err(err) => {
            tracing::warn!(
                "failed to open SQLite in {} ({err}); falling back to in-memory",
                dir.display()
            );
            (Arc::new(MemoryStore::new()), "in-memory")
        }
    }
}

async fn run_local(args: Args) -> std::io::Result<()> {
    let bind = format!("{}:{}", args.host, args.port);
    let world_bind = format!("{}:{}", args.host, args.port + 1);

    let (store, store_kind) = build_store();
    let login_socket = UdpSocket::bind(&bind).await?;
    let world_socket = UdpSocket::bind(&world_bind).await?;

    info!("starting v{VERSION} ({})", std::env::consts::ARCH);
    info!("listening on {bind} (UDP login)");
    info!("listening on {world_bind} (UDP world)");
    info!(
        "storage: {store_kind} (DATA_DIR={})",
        std::env::var("DATA_DIR").unwrap_or_else(|_| "gromnie-data".to_string())
    );
    info!("waiting for client connections...");

    let mut peers: HashMap<std::net::IpAddr, Connection> = HashMap::new();
    let mut login_buf = vec![0u8; 65535];
    let mut world_buf = vec![0u8; 65535];

    loop {
        let (len, peer, from_world) = tokio::select! {
            res = login_socket.recv_from(&mut login_buf) => {
                let (len, peer) = res?;
                (len, peer, false)
            }
            res = world_socket.recv_from(&mut world_buf) => {
                let (len, peer) = res?;
                (len, peer, true)
            }
        };
        let datagram = if from_world {
            world_buf[..len].to_vec()
        } else {
            login_buf[..len].to_vec()
        };
        let peer_ip = peer.ip();

        // Host-local debug line, then stale-login reset via core's validator.
        debug_inbound_datagram(&datagram, from_world, peer, len);
        let is_login = is_login_request(&datagram);
        if is_login {
            info!("connect attempt from {peer}");
            if peers.remove(&peer_ip).is_some() {
                info!("resetting stale connection for {peer}");
            }
        }

        let conn = peers.entry(peer_ip).or_insert_with(|| {
            debug!("new connection for {peer}");
            Connection::new(
                now_secs,
                |msg| tracing::info!(target: "gromnie_server", "{msg}"),
                store.clone(),
            )
        });

        let replies = conn.handle_datagram(&datagram).await;
        if replies.is_empty() {
            debug!("no reply(s) for {peer}");
        } else {
            debug!("sending {} reply packet(s) to {peer}", replies.len());
        }
        let socket = if from_world {
            &world_socket
        } else {
            &login_socket
        };
        for out in replies {
            socket.send_to(&out, peer).await?;
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let args = Args::parse();

    let filter =
        EnvFilter::try_from_env("GROMNIE_LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    run_local(args).await
}

/// Host-local debug view of an inbound datagram.
///
/// Reads the packet flags and first fragment opcode straight from the raw
/// bytes (no `gromnie_server_core::protocol` helpers) and logs them.
/// Stale-login detection is left to the core's `is_login_request`, which
/// validates the packet before the host resets a per-peer connection.
fn debug_inbound_datagram(
    datagram: &[u8],
    from_world: bool,
    peer: std::net::SocketAddr,
    len: usize,
) {
    const FLAGS_OFFSET: usize = 4;
    const FRAGMENT_OPCODE_OFFSET: usize = 20 + 16; // packet header + fragment header
    const CONNECT_RESPONSE_FLAG: u32 = 0x0008_0000;

    let read_u32 = |offset: usize| -> u32 {
        datagram
            .get(offset..offset + 4)
            .and_then(|slice| slice.try_into().ok())
            .map(u32::from_le_bytes)
            .unwrap_or(0)
    };

    let flags = read_u32(FLAGS_OFFSET);
    let opcode = read_u32(FRAGMENT_OPCODE_OFFSET);
    debug!(
        "recv ({}) from {peer} len={len} flags=0x{flags:08x} opcode=0x{opcode:04x}{}",
        if from_world { "world" } else { "login" },
        if flags & CONNECT_RESPONSE_FLAG != 0 {
            " connect_response"
        } else {
            ""
        }
    );
}
