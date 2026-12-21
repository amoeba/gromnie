//! gromnie-server-local: run the AC server core as a native binary.
//!
//! Hosts the same `Connection` logic as the Cloudflare Worker: listens on a
//! login UDP port (default 127.0.0.1:9000) and a world UDP port (default
//! login+1), spawns one connection task per peer IP, resets it on each new
//! login, and replies on the socket the peer sent the datagram to.
//!
//! Args:
//!   --host <ip>          — address to bind (default: 127.0.0.1)
//!   --port <n>           — port to bind (default: 9000)
//!   --idle-timeout-secs <n> — idle timeout for per-connection tasks (default: 120)
//!
//! Storage: `gromnie_server_storage::SqliteStore` in three SQLite databases
//! (auth/shard/world). The location is configured by the `DATA_DIR` env var
//! (default: `./gromnie-data`).
//!
//! Logging is controlled by the `GROMNIE_LOG_LEVEL` env var (RUST_LOG-style
//! directive(s), e.g. `info`, `debug`, `gromnie_server_local=debug`),
//! defaulting to `info`.
//!
//! If opening SQLite fails, the binary falls back to in-memory storage
//! (accounts vanish on exit).

mod server;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use gromnie_server_core::store::{MemoryStore, Store};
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

    /// Idle timeout for per-connection tasks, in seconds
    #[arg(long, default_value_t = 120)]
    idle_timeout_secs: u64,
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

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let args = Args::parse();

    let filter =
        EnvFilter::try_from_env("GROMNIE_LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let (store, store_kind) = build_store();

    tracing::info!("starting v{VERSION} ({})", std::env::consts::ARCH);
    tracing::info!(
        "storage: {store_kind} (DATA_DIR={})",
        std::env::var("DATA_DIR").unwrap_or_else(|_| "gromnie-data".to_string())
    );

    server::run(server::ServerArgs {
        host: args.host,
        port: args.port,
        store,
        now: Arc::new(now_secs),
        log_fn: Arc::new(|msg: &str| tracing::info!(target: "gromnie_server", "{msg}")),
        idle_timeout: Duration::from_secs(args.idle_timeout_secs),
    })
    .await
}
