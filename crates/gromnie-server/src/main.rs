//! Host the AC server core as a native binary (login port + world port).
//!
//! Storage: SQLite in three databases (auth/shard/world) at the `DATA_DIR`
//! env var (default `./gromnie-data`). If they can't be used, it exits with
//! status 1. Logging: `GROMNIE_LOG_LEVEL` (RUST_LOG-style directive, default
//! `info`).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod server;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use gromnie_server_core::moderation::Role;
use gromnie_server_storage::SqliteStore;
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

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Choose what an account may do, and exit. The server can be running.
    ///
    /// Nobody is a moderator until you do this. The account has to exist, so log
    /// in with it first. A new role counts from its next login, and taking one
    /// away counts at once.
    SetRole {
        /// The exact name, in the same case
        account: String,
        role: RoleArg,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum RoleArg {
    /// Can't moderate
    Player,
    /// Can use some of the channels for staff: @abuse and @av1 to @av3
    Advocate,
    /// Can boot, ban and gag players: @boot, @ban, @unban, @gag, @ungag and
    /// @reports in local chat. Also has @audit and @sentinel
    Moderator,
    /// Can do that to moderators too. Also has @admin
    Admin,
}

fn set_role(account: &str, role: Role) -> Result<(), String> {
    let store = SqliteStore::open_file(data_dir());
    let exists = store.and_then(|store| store.set_role(account, role));
    if exists.map_err(|err| format!("couldn't set the role: {err}"))? {
        Ok(())
    } else {
        Err(format!(
            "there's no account {account:?}. Log in with it first, and check the case: clients can send names in lowercase"
        ))
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn data_dir() -> PathBuf {
    std::env::var_os("DATA_DIR").map_or_else(|| PathBuf::from("gromnie-data"), PathBuf::from)
}

/// There's no fallback to an empty store: anybody could register the names of
/// existing accounts, and bans wouldn't count.
fn open_store() -> Result<SqliteStore, String> {
    let dir = data_dir();
    SqliteStore::open_file(&dir)
        .map_err(|err| format!("couldn't open the databases in {}: {err}", dir.display()))
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let args = Args::parse();
    if let Some(Command::SetRole { account, role }) = args.command {
        let role = match role {
            RoleArg::Player => Role::Player,
            RoleArg::Advocate => Role::Advocate,
            RoleArg::Moderator => Role::Moderator,
            RoleArg::Admin => Role::Admin,
        };
        if let Err(err) = set_role(&account, role) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        println!("{account:?} is now: {}", role.as_str());
        return Ok(());
    }

    let filter =
        EnvFilter::try_from_env("GROMNIE_LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let store = match open_store() {
        Ok(store) => store,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };

    tracing::info!("starting v{VERSION} ({})", std::env::consts::ARCH);
    tracing::info!("storage: sqlite (DATA_DIR={})", data_dir().display());

    server::run(server::ServerArgs {
        host: args.host,
        port: args.port,
        store: Arc::new(store),
        now: Arc::new(now_secs),
        log_fn: Arc::new(|msg: &str| tracing::info!(target: "gromnie_server", "{msg}")),
        idle_timeout: Duration::from_secs(args.idle_timeout_secs),
        passwords: Arc::new(server::hash_in_background()),
    })
    .await
}
