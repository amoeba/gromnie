//! Host the AC server core as a native binary (login port + world port).
//!
//! Storage: SQLite in three databases (auth/shard/world) at the `DATA_DIR`
//! env var (default `./gromnie-data`). If they can't be used, it exits with
//! status 1. With `--in-memory`, it only reads imports from them. Logging: `GROMNIE_LOG_LEVEL` (RUST_LOG-style directive, default
//! `info`).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod import;
mod publisher;
mod server;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand, ValueEnum};
use gromnie_server_core::items::definitions;
use gromnie_server_core::items::{GiveItem, MAX_PACK_ITEMS, MAX_SIDE_PACKS, Stack};
use gromnie_server_core::links::check_did;
use gromnie_server_core::looks;
use gromnie_server_core::moderation::Role;
use gromnie_server_core::rooms;
use gromnie_server_core::tickets::{Logins, MAX_SECONDS, Ticket, TicketChecker, TicketKey};
use gromnie_server_sheets::Key;
use gromnie_server_storage::{SqliteStore, look_tables_as_sql, rooms_as_sql};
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

    /// Also take login tickets that were signed with this public key, from
    /// `make-ticket-key`. Without this, only passwords count. To replace the key, give this
    /// twice for a while, with the old and the new one
    #[arg(
        long,
        value_name = "PUBLIC_KEY",
        requires = "ticket_server",
        allow_hyphen_values = true
    )]
    ticket_key: Vec<String>,

    /// The name that those tickets have for this server, such as its address. A ticket for
    /// another name doesn't count
    #[arg(long, value_name = "NAME", requires = "ticket_key")]
    ticket_server: Option<String>,

    /// Only take login tickets, and no passwords. Accounts that aren't linked to anybody
    /// can't log in then
    #[arg(long, requires = "ticket_key")]
    no_passwords: bool,

    /// Send the character sheets of linked accounts to this site, such as
    /// https://ac.treestats.net, whenever a character leaves the world, and every 15
    /// minutes before that if it changed, or every 4 hours if not. It publishes those of
    /// players who allowed that. Sheets don't say what the account is called, where the
    /// character is or what it carries. When the server starts and every 15 minutes, it also
    /// tells the site since when its world exists, and how many accounts it has
    #[arg(
        long,
        value_name = "URL",
        requires = "publish_as",
        requires = "record_key"
    )]
    publish_to: Option<String>,

    /// The DID that the site has for this server. Its DID document has the public key
    #[arg(long, value_name = "DID", requires = "publish_to")]
    publish_as: Option<String>,

    /// Don't tell the site how many accounts there are
    #[arg(long, requires = "publish_to")]
    hide_accounts: bool,

    /// The private key that signs those sheets, from `make-record-key`
    #[arg(long, value_name = "FILE", requires = "publish_to")]
    record_key: Option<PathBuf>,

    /// Keep everything in memory, and forget it when the server stops. It only reads what was
    /// imported into the databases in DATA_DIR, when it starts, and never writes there. The
    /// other commands below don't count for it
    #[arg(long)]
    in_memory: bool,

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
    /// Import what players can look like from your game client, and exit. The
    /// server can be running.
    ///
    /// Without this, everyone has the plain body of their heritage and gender.
    /// Players have the face, hair, eyes and skin that they chose the next time they enter the
    /// world. They only get the clothes that they chose if this was done before they created
    /// the character.
    ImportLooks {
        /// The client_portal.dat in the client's folder. It's only read
        client_portal: PathBuf,
        /// Write SQL to this new file instead, for the world database of a
        /// server on Cloudflare
        #[arg(long)]
        sql: Option<PathBuf>,
    },
    /// Import which rooms of dungeons can be seen from which from your game client,
    /// and exit. A server that's running has to be started again.
    ///
    /// Without this, players miss objects in dungeons: clients drop what's out of
    /// sight, and the server can't tell when to send it again.
    ImportRooms {
        /// The client_cell_1.dat in the client's folder. It's only read
        client_cell: PathBuf,
        /// Write SQL to this new file instead, for the world database of a
        /// server on Cloudflare
        #[arg(long)]
        sql: Option<PathBuf>,
    },
    /// Give a character a new item, and exit. The server can be running.
    ///
    /// Apart from what new characters start with, this is the only way to create
    /// items. The player sees it the next time they enter the world.
    GiveItem {
        /// The character's name, in any case
        character: String,
        /// The item's name, in any case, or its class. If several have the name, such as
        /// Staff, it's the one with the lowest class. Without one that exists, this lists some
        item: String,
        /// How many, as one stack
        #[arg(default_value_t = 1)]
        amount: u32,
    },
    /// Let someone log in to an account with their login tickets, and exit. The server can be
    /// running.
    ///
    /// Accounts that a ticket created are linked already. This is for older ones, and for
    /// players who lost their identity. An account has one identity, so this replaces the one
    /// that it had. The password keeps working, if it has one.
    LinkAccount {
        /// The exact name, in the same case
        account: String,
        /// Who gets the account, such as did:plc:ewvi7nxzyoun6zhxrhs64oiz. That's not the
        /// handle, which can change. If they tried to log in, the server's log has it
        did: String,
    },
    /// Undo that, and exit. The server can be running.
    ///
    /// It counts from the next login. If a ticket created the account, nobody can log in to
    /// it until you link it again, as it has no password.
    UnlinkAccount {
        /// The exact name, in the same case
        account: String,
    },
    /// Make a key that signs login tickets, and exit. Prints the public key, for
    /// `--ticket-key`.
    ///
    /// Whoever has the private key can log in to any account that's linked, so keep it where
    /// the tickets are made, and not on the server.
    MakeTicketKey {
        /// The new file for the private key
        file: PathBuf,
    },
    /// Make a key that signs character sheets, and exit. Prints the public key, for the site
    /// that publishes them.
    ///
    /// The server needs the private key. Whoever has it can make up characters on this server.
    MakeRecordKey {
        /// The new file for the private key
        file: PathBuf,
    },
    /// Make a login ticket for testing, and exit. Prints the ticket, which logs in once.
    MakeTicket {
        /// The private key, from `make-ticket-key`
        #[arg(long)]
        key: PathBuf,
        /// The server's name, the same as its `--ticket-server`
        #[arg(long)]
        server: String,
        /// How long someone can log in with it
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=MAX_SECONDS))]
        seconds: u64,
        /// Who it's for, such as did:plc:ewvi7nxzyoun6zhxrhs64oiz. The account has to be
        /// linked to them
        #[arg(long)]
        did: String,
        /// Create the account if there's none with that name, and link it to them
        #[arg(long)]
        create: bool,
        /// The exact name, in the same case
        account: String,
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

/// Returns what to tell the operator.
fn link_account(account: &str, did: &str) -> Result<String, String> {
    check_did(did)?;
    let store = SqliteStore::open_file(data_dir());
    let exists = store.and_then(|store| store.link_account(account, did));
    match exists.map_err(|err| format!("couldn't link the account: {err}"))? {
        true => Ok(format!("{account:?} now belongs to {did}")),
        false => Err(format!(
            "there's no account {account:?}. Check the case. A new one doesn't need this: it's linked to whoever creates it with a ticket"
        )),
    }
}

/// Returns what to tell the operator.
fn unlink_account(account: &str) -> Result<String, String> {
    let store = SqliteStore::open_file(data_dir());
    let was_linked = store.and_then(|store| store.unlink_account(account));
    match was_linked.map_err(|err| format!("couldn't unlink the account: {err}"))? {
        true => Ok(format!("tickets don't count for {account:?} anymore")),
        false => Err(format!("{account:?} isn't linked. Check the case")),
    }
}

/// How many items to list if there's none with the name that the operator gave.
const NAMES_SHOWN: u32 = 20;

/// Returns what to tell the operator.
fn import_looks(client_portal: &Path, sql: Option<&Path>) -> Result<String, String> {
    let looks = import::looks(client_portal, &definitions::clothing_ids())
        .map_err(|err| format!("couldn't read {}: {err}", client_portal.display()))?;
    let Some(sql) = sql else {
        let store = SqliteStore::open_file(data_dir());
        store
            .and_then(|store| store.set_look_tables(&looks))
            .map_err(|err| format!("couldn't store the looks: {err}"))?;
        return Ok("players have the face, hair, eyes and skin that they chose the next time they enter the world. Only characters created from now on get the clothes that they chose"
            .into());
    };
    let statements = look_tables_as_sql(&looks).map_err(|err| err.to_string())?;
    write_sql(sql, [statements])
}

/// Returns what to tell the operator.
fn import_rooms(client_cell: &Path, sql: Option<&Path>) -> Result<String, String> {
    let rooms = import::rooms(client_cell)
        .map_err(|err| format!("couldn't read {}: {err}", client_cell.display()))?;
    if let Some(sql) = sql {
        return write_sql(sql, rooms_as_sql(&rooms));
    }
    let store = SqliteStore::open_file(data_dir());
    store
        .and_then(|store| store.set_rooms(&rooms))
        .map_err(|err| format!("couldn't store the rooms: {err}"))?;
    Ok(format!(
        "imported the rooms of {} landblocks. If the server is running, start it again",
        rooms.len()
    ))
}

/// Write what was imported to a new file. Returns what to tell the operator.
fn write_sql(path: &Path, statements: impl IntoIterator<Item = String>) -> Result<String, String> {
    let write = || {
        // Don't overwrite anything.
        let mut file = BufWriter::new(File::create_new(path)?);
        for statement in statements {
            file.write_all(statement.as_bytes())?;
        }
        file.flush()
    };
    write().map_err(|err: std::io::Error| format!("couldn't write {}: {err}", path.display()))?;
    Ok(format!(
        "wrote {}. Run it on the world database. It's from the game's files, so don't publish it",
        path.display()
    ))
}

fn give_item(character: &str, item: &str, amount: u32) -> Result<String, String> {
    let failed = |err| format!("couldn't give the item: {err}");
    let store = SqliteStore::open_file(data_dir()).map_err(failed)?;
    let Some(definition) = store.find_definition(item).map_err(failed)? else {
        let names = store.definition_names(NAMES_SHOWN).map_err(failed)?;
        return Err(format!(
            "there's no item {item:?}. The first {} are: {}",
            names.len(),
            names.join(", ")
        ));
    };
    let (name, max) = (definition.name.clone(), definition.max_stack);
    let stack = Stack::new(definition, amount)
        .ok_or_else(|| format!("a stack of {name} has 1 to {max}"))?;
    let is_pack = stack.takes_pack_slot();
    let given = store.give_item(character, stack);
    match given.map_err(failed)? {
        GiveItem::Given(id) => Ok(format!(
            "{character:?} has a new item 0x{id:08X}: {name}, {amount}"
        )),
        GiveItem::NoCharacter => Err(format!("there's no character {character:?}")),
        GiveItem::PackFull if is_pack => {
            Err(format!("{character:?} already has {MAX_SIDE_PACKS} packs"))
        }
        GiveItem::PackFull => Err(format!(
            "{character:?} already has {MAX_PACK_ITEMS} items in their main pack"
        )),
    }
}

/// Returns the public key.
fn make_ticket_key(path: &Path) -> Result<String, String> {
    let key = TicketKey::generate()?;
    write_key(path, &key.secret())?;
    Ok(key.public())
}

/// Returns the public key.
fn make_record_key(path: &Path) -> Result<String, String> {
    let key = Key::generate()?;
    write_key(path, &key.secret())?;
    Ok(key.public()?.to_string())
}

fn write_key(path: &Path, secret: &str) -> Result<(), String> {
    let mut options = File::options();
    // Don't overwrite anything.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| writeln!(file, "{secret}"))
        .map_err(|err| format!("couldn't write {}: {err}", path.display()))
}

fn make_ticket(
    key: &Path,
    server: &str,
    did: &str,
    account: &str,
    seconds: u64,
    create: bool,
) -> Result<String, String> {
    let key = std::fs::read_to_string(key)
        .map_err(|err| format!("couldn't read {}: {err}", key.display()))?;
    let expires = now_secs() as u64 + seconds;
    let mut ticket = Ticket::new(server, account, did, expires)?;
    if create {
        ticket = ticket.creating();
    }
    TicketKey::from_secret(&key)?.sign(&ticket)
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
fn open_store(in_memory: bool) -> Result<SqliteStore, String> {
    let dir = data_dir();
    let store = if in_memory {
        SqliteStore::in_memory_from(&dir)
    } else {
        SqliteStore::open_file(&dir)
    };
    store.map_err(|err| format!("couldn't open the databases in {}: {err}", dir.display()))
}

/// Do what the operator asked for. Returns what to tell them.
fn run(command: Command) -> Result<String, String> {
    match command {
        Command::SetRole { account, role } => {
            let role = match role {
                RoleArg::Player => Role::Player,
                RoleArg::Advocate => Role::Advocate,
                RoleArg::Moderator => Role::Moderator,
                RoleArg::Admin => Role::Admin,
            };
            set_role(&account, role)?;
            Ok(format!("{account:?} is now: {}", role.as_str()))
        }
        Command::ImportLooks { client_portal, sql } => import_looks(&client_portal, sql.as_deref()),
        Command::ImportRooms { client_cell, sql } => import_rooms(&client_cell, sql.as_deref()),
        Command::GiveItem {
            character,
            item,
            amount,
        } => give_item(&character, &item, amount),
        Command::LinkAccount { account, did } => link_account(&account, &did),
        Command::UnlinkAccount { account } => unlink_account(&account),
        Command::MakeTicketKey { file } => make_ticket_key(&file),
        Command::MakeRecordKey { file } => make_record_key(&file),
        Command::MakeTicket {
            key,
            server,
            seconds,
            did,
            create,
            account,
        } => make_ticket(&key, &server, &did, &account, seconds, create),
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let args = Args::parse();
    if let Some(command) = args.command {
        match run(command) {
            Ok(done) => println!("{done}"),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    let tickets = match args.ticket_server {
        Some(server) => match TicketChecker::new(&server, &args.ticket_key) {
            Ok(checker) => Some(Arc::new(checker)),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        },
        None => None,
    };

    let site = match (args.publish_to, args.publish_as, args.record_key) {
        (Some(site), Some(server), Some(key)) => match publisher::Site::new(&site, server, &key) {
            Ok(site) => Some(site),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        },
        _ => None,
    };

    let filter =
        EnvFilter::try_from_env("GROMNIE_LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    tracing::info!("starting v{VERSION} ({})", std::env::consts::ARCH);
    let mode = if args.in_memory { " in memory" } else { "" };
    tracing::info!("storage: sqlite{mode} (DATA_DIR={})", data_dir().display());
    let store = match open_store(args.in_memory) {
        Ok(store) => store,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    let notices = [looks::notice(&store).await, rooms::notice(&store).await];
    for notice in notices.into_iter().flatten() {
        tracing::warn!("{notice}");
    }

    let store = Arc::new(store);
    if let Some(site) = &site {
        site.report(store.clone(), !args.hide_accounts);
    }

    server::run(server::ServerArgs {
        host: args.host,
        port: args.port,
        store,
        now: Arc::new(now_secs),
        log_fn: Arc::new(|msg: &str| tracing::info!(target: "gromnie_server", "{msg}")),
        idle_timeout: Duration::from_secs(args.idle_timeout_secs),
        passwords: Arc::new(server::hash_in_background()),
        logins: Logins {
            passwords: !args.no_passwords,
            tickets,
        },
        sheets: site.map(|site| site.sheets()),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One in 64 does.
    #[test]
    fn keys_can_start_with_a_dash() {
        let args = "gromnie-server --ticket-server here --ticket-key -AbC";
        let args = Args::try_parse_from(args.split(' ')).unwrap();
        assert_eq!(args.ticket_key, ["-AbC"]);
    }

    #[test]
    fn a_server_without_passwords_needs_tickets() {
        let parse = |args: &str| Args::try_parse_from(args.split(' '));
        assert!(parse("gromnie-server --no-passwords").is_err());
        let both = "gromnie-server --ticket-server here --ticket-key a --ticket-key b";
        assert_eq!(parse(both).unwrap().ticket_key, ["a", "b"]);
        assert!(!parse(both).unwrap().no_passwords);
        let only = format!("{both} --no-passwords");
        assert!(parse(&only).unwrap().no_passwords);
    }
}
