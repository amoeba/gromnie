//! Host the AC server core as a native binary (login port + world port).
//!
//! Storage: SQLite in three databases (auth/shard/world) at the `DATA_DIR`
//! env var (default `./gromnie-data`). If they can't be used, it exits with
//! status 1. With `--in-memory`, it only reads imports from them. Logging: `GROMNIE_LOG_LEVEL` (RUST_LOG-style directive, default
//! `info`).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod config;
mod import;
mod publisher;
mod server;
mod setup;

use std::fs::File;
use std::io::{BufRead, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::DateTime;
use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use gromnie_server_core::experience::{CharacterStats, WELCOME_EXPERIENCE};
use gromnie_server_core::items::definitions;
use gromnie_server_core::items::{GiveItem, MAX_PACK_ITEMS, MAX_SIDE_PACKS, Own, Stack, grouped};
use gromnie_server_core::links::check_did;
use gromnie_server_core::looks;
use gromnie_server_core::moderation::Role;
use gromnie_server_core::rooms;
use gromnie_server_core::stamps::Stamp;
use gromnie_server_core::store::{CharacterKey, Store, StoreError};
use gromnie_server_core::tickets::{Logins, MAX_SECONDS, Ticket, TicketChecker, TicketKey};
use gromnie_server_storage::{SqliteStore, look_tables_as_sql, rooms_as_sql};
use tracing_subscriber::EnvFilter;

use config::{Config, Listing};
use setup::{Asker, SetupArgs};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// In DATA_DIR. The key that says which server this is, for the site that lists it.
const KEY_FILE: &str = "server.key";

#[derive(Parser)]
#[command(
    name = "gromnie-server",
    version,
    about = "Asheron's Call prototype server (local binary)"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct RunArgs {
    /// Address to bind. Without `setup`, it's 127.0.0.1, so only this computer can connect
    #[arg(long)]
    host: Option<String>,

    /// Port to bind, 9000 without `setup`. The next one is for the world
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=65534))]
    port: Option<u16>,

    /// Idle timeout for per-connection tasks, in seconds
    #[arg(long, default_value_t = 120)]
    idle_timeout_secs: u64,

    /// Also take login tickets that were signed with this public key, from
    /// `make-ticket-key`, instead of those from the site that lists the server. To replace the key, give this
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
    #[arg(long)]
    no_passwords: bool,

    /// Keep everything in memory, and forget it when the server stops. It only reads what was
    /// imported into the databases in DATA_DIR, and what `setup` chose, when it starts, and
    /// never writes there. The other commands don't count for it. If the server is listed on
    /// a site, that hears nothing, or it would delete the records of all characters. To list a
    /// server that always does this, use `setup --in-memory yes`
    #[arg(long)]
    in_memory: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server, as `setup` chose. The options here only count this time.
    Run(RunArgs),
    /// Choose how to run the server, list it on a site if you want, and exit.
    ///
    /// Do it again to change something, also the name or address. The server stays the same one
    /// as long as it has its key. It can only be running meanwhile if its address stays. If it's
    /// running, start it again afterwards.
    Setup(SetupArgs),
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
        /// What makes it different from others of its class, such as "value=697;armor=87". The
        /// README of the worker lists all that there is
        #[arg(long)]
        values: Option<String>,
    },
    /// Give a character experience, and exit. The server can be running.
    ///
    /// It's as if they had earned it: they can spend it, get the levels and skill credits that it
    /// reaches, and recover from their deaths. Their fellows, their patron and the cloak they
    /// wear get nothing of it. It adds up if you do it again, and either all of it counts or nothing.
    ///
    /// It's stored at once. If they're in the world, have them leave and enter it again: until
    /// then, their client may not show it, and others may still see the old level.
    GiveExperience {
        /// The character's name, in any case
        character: String,
        /// How much, in digits only. All levels together take 191226310247, which includes
        /// the 1000 that everyone gets for entering the world the first time
        #[arg(value_parser = clap::value_parser!(u64).range(1..))]
        amount: u64,
    },
    /// Take all augmentations away from a character, and exit. The server can be running.
    ///
    /// They can buy them again then, with new gems and new experience: what they paid is gone. With
    /// `give-experience` and `give-item`, you can give them both. If they carry more than they can
    /// without Might of the Seventh Mule, they keep it, but can't pick up anything until they have
    /// less.
    ///
    /// It's stored at once. If they're in the world, have them leave and enter it again: until then,
    /// their client still shows the augmentations.
    ResetAugmentations {
        /// The character's name, in any case
        character: String,
    },
    /// List the stamps of a character, and exit. The server can be running.
    ///
    /// Stamps are quest flags: which quests the character did, how often, and when they last
    /// did. For a quest that counts kills, it's how many, and there can be a stamp with 0.
    ListStamps {
        /// The character's name, in any case
        character: String,
    },
    /// Reset a stamp of a character, as if they had never done that quest, and exit. The
    /// server can be running.
    ///
    /// This is for trying quests again without waiting. They keep what they got for the quest,
    /// and their contracts. If they're in the world, NPCs and items of quests heed it at
    /// once, but have them leave and enter it again: until then, portals, the list of
    /// contracts and what counts their kills can still go by the old stamps.
    ///
    /// Some quests have several stamps that belong together, and an NPC can have nothing more
    /// to say if only one of them is gone. Then reset the others too.
    // Otherwise the character would come last there.
    #[command(override_usage = "gromnie-server reset-stamp <CHARACTER> <STAMP|--all>")]
    #[command(group(ArgGroup::new("which").args(["stamp", "all"]).required(true)))]
    ResetStamp {
        /// The character's name, in any case
        character: String,
        /// The exact name, as `list-stamps` writes it
        stamp: Option<String>,
        /// Reset all that the character has instead
        #[arg(long)]
        all: bool,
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
    /// `run --ticket-key`.
    ///
    /// Whoever has the private key can log in to any account that's linked, so keep it where
    /// the tickets are made, and not on the server.
    MakeTicketKey {
        /// The new file for the private key
        file: PathBuf,
    },
    /// Make a login ticket for testing, and exit. Prints the ticket, which logs in once.
    MakeTicket {
        /// The private key, from `make-ticket-key`
        #[arg(long)]
        key: PathBuf,
        /// The server's name, the same as its `--ticket-server`, or its DID if a site lists it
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

fn give_item(
    character: &str,
    item: &str,
    amount: u32,
    values: Option<String>,
) -> Result<String, String> {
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
    let stack = Stack::new(definition.clone(), amount)
        .ok_or_else(|| format!("a stack of {name} has 1 to {max}"))?;
    let stack = match values {
        Some(values) => {
            let own = Own::parse(&values.into());
            let own = own.ok_or("these values make no sense")?;
            // That it can't be in a stack is the only reason left.
            Stack::with_own(&Arc::new(definition), amount, None, Some(own))
                .ok_or_else(|| format!("{name} comes in stacks, so it can't have values"))?
        }
        None => stack,
    };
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

/// How often to try if the server changes the character at the same time.
const ATTEMPTS: usize = 5;

/// What an operator's command did to a character.
struct Changed<T> {
    before: Option<CharacterStats>,
    after: CharacterStats,
    /// What `change` returned.
    outcome: T,
}

/// Change a character, also while the server runs. If that changes it at the same time, `change` does
/// it again to what's there then. If it returns an error, nothing changed, and that's why.
async fn change_character<T>(
    character: &str,
    failed: impl Fn(StoreError) -> String,
    change: impl Fn(&mut CharacterStats) -> Result<T, String>,
) -> Result<Changed<T>, String> {
    let store = open_store(false)?;
    let found = store.find_character(CharacterKey::Name(character)).await;
    let Some(found) = found.map_err(&failed)? else {
        return Err(format!("there's no character {character:?}"));
    };
    for _ in 0..ATTEMPTS {
        let before = store.get_stats(found.id).await.map_err(&failed)?;
        let mut after = before.clone().unwrap_or_else(CharacterStats::new);
        let outcome = change(&mut after).map_err(|why| format!("nothing changed: {why}"))?;
        let replaced = store.replace_stats(found.id, before.as_ref(), &after).await;
        if replaced.map_err(&failed)? {
            return Ok(Changed {
                before,
                after,
                outcome,
            });
        }
    }
    Err(format!(
        "nothing changed: the server changed {character:?} each time. Try again"
    ))
}

/// Returns what to tell the operator.
async fn give_experience(character: &str, amount: u64) -> Result<String, String> {
    let failed = |err| format!("couldn't give the experience: {err}");
    let give = |stats: &mut CharacterStats| {
        stats.give_experience(amount).map_err(|left| match left {
            0 => format!(
                "{character:?} has all the experience that there is until the highest level"
            ),
            left => format!(
                "{character:?} can only get {} more, which is all until the highest level",
                grouped(left)
            ),
        })
    };
    let changed = change_character(character, failed, give).await?;
    // They got that too if they never entered the world.
    let is_new = |old: CharacterStats| old.total_experience == 0;
    let welcome = match changed.before.is_none_or(is_new) {
        true => format!(
            ", and the {} for entering the world the first time",
            grouped(WELCOME_EXPERIENCE)
        ),
        false => String::new(),
    };
    Ok(format!(
        "{character:?} has {} more experience{welcome}, and is level {} now. If they're in the world, have them leave and enter the world again",
        grouped(amount),
        changed.after.level
    ))
}

/// Returns what to tell the operator.
async fn reset_augmentations(character: &str) -> Result<String, String> {
    let failed = |err| format!("couldn't reset the augmentations: {err}");
    let reset = |stats: &mut CharacterStats| {
        let had = stats.reset_augmentations();
        match had.is_empty() {
            true => Err(format!("{character:?} has no augmentations")),
            false => Ok(had),
        }
    };
    let had = change_character(character, failed, reset).await?.outcome;
    let had = had
        .iter()
        .map(|(it, count)| format!("{count} of {}", it.name()));
    Ok(format!(
        "{character:?} had {}, and has none now. They don't get the experience for them back. If they're in the world, have them leave and enter the world again",
        had.collect::<Vec<_>>().join(" and ")
    ))
}

/// Returns the character's ID, and their stamps in the order of their names.
async fn find_stamps(
    store: &SqliteStore,
    character: &str,
) -> Result<(u32, Vec<(String, Stamp)>), String> {
    let failed = |err| format!("couldn't read the stamps: {err}");
    let found = store.find_character(CharacterKey::Name(character)).await;
    let Some(found) = found.map_err(failed)? else {
        return Err(format!("there's no character {character:?}"));
    };
    let tracked = store.tracked(found.id).await.map_err(failed)?;
    Ok((found.id, tracked.quests))
}

fn describe_stamp(quest: &str, stamp: Stamp) -> String {
    let times = match stamp.times {
        1 => "once,".into(),
        times => format!("{times} times, last"),
    };
    let at = DateTime::from_timestamp(stamp.stamped_at as i64, 0);
    let at = at.map_or("an unknown day".into(), |at| {
        at.format("%Y-%m-%d at %H:%M:%S UTC").to_string()
    });
    format!("{quest}: {times} on {at}")
}

/// Returns what to tell the operator.
async fn list_stamps(character: &str) -> Result<String, String> {
    let store = open_store(false)?;
    let (_, stamps) = find_stamps(&store, character).await?;
    if stamps.is_empty() {
        return Ok(format!("{character:?} has no stamps"));
    }
    let lines = stamps.iter().map(|(it, stamp)| describe_stamp(it, *stamp));
    let lines = lines.collect::<Vec<_>>().join("\n");
    Ok(format!("{character:?} has these stamps:\n{lines}"))
}

/// Reset all if there's no `stamp`. Returns what to tell the operator.
async fn reset_stamp(character: &str, stamp: Option<&str>) -> Result<String, String> {
    let store = open_store(false)?;
    let (id, stamps) = find_stamps(&store, character).await?;
    let lost = store.reset_stamps(id, stamp);
    let lost = lost.map_err(|err| format!("couldn't reset the stamps: {err}"))?;
    let what = match (stamp, lost.is_empty()) {
        (None, true) => return Ok(format!("{character:?} has no stamps")),
        (Some(_), true) if stamps.is_empty() => {
            return Err(format!("{character:?} has no stamps"));
        }
        (Some(stamp), true) => {
            let names: Vec<_> = stamps.into_iter().map(|(it, _)| it).collect();
            return Err(format!(
                "{character:?} has no stamp {stamp:?}. These are there: {}",
                names.join(", ")
            ));
        }
        (Some(stamp), false) => format!("the stamp {stamp}"),
        (None, false) => format!("these stamps: {}", lost.join(", ")),
    };
    Ok(format!(
        "{character:?} lost {what}. If they're in the world, have them leave and enter the world again"
    ))
}

/// Returns the public key.
fn make_ticket_key(path: &Path) -> Result<String, String> {
    let key = TicketKey::generate()?;
    write_key(path, &key.secret())?;
    Ok(key.public())
}

fn write_key(path: &Path, secret: &str) -> Result<(), String> {
    let mut options = File::options();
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
async fn run(command: Command) -> Result<String, String> {
    match command {
        Command::Run(args) => {
            serve(args).await?;
            Ok("stopped".into())
        }
        Command::Setup(args) => {
            let stdin = std::io::stdin();
            let mut input = stdin.is_terminal().then(|| stdin.lock());
            let mut asker = Asker {
                input: input.as_mut().map(|it| it as &mut dyn BufRead),
                output: &mut std::io::stdout(),
            };
            setup::setup(&data_dir(), args, &mut asker).await
        }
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
            values,
        } => give_item(&character, &item, amount, values),
        Command::GiveExperience { character, amount } => give_experience(&character, amount).await,
        Command::ResetAugmentations { character } => reset_augmentations(&character).await,
        Command::ListStamps { character } => list_stamps(&character).await,
        // Without a stamp, there has to be `--all`.
        Command::ResetStamp {
            character, stamp, ..
        } => reset_stamp(&character, stamp.as_deref()).await,
        Command::LinkAccount { account, did } => link_account(&account, &did),
        Command::UnlinkAccount { account } => unlink_account(&account),
        Command::MakeTicketKey { file } => make_ticket_key(&file),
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

/// The options count before what `setup` chose.
fn logins(args: &RunArgs, listing: Option<&Listing>) -> Result<Logins, String> {
    let checker = match (&args.ticket_server, listing) {
        (Some(server), _) => Some(TicketChecker::new(server, &args.ticket_key)?),
        (None, Some(it)) => Some(TicketChecker::new(&it.did, [&it.ticket_key])?),
        (None, None) => None,
    };
    if args.no_passwords && checker.is_none() {
        return Err("nobody could log in: --no-passwords needs --ticket-key, or `setup`".into());
    }
    let passwords = listing.is_none_or(|it| it.passwords);
    Ok(Logins {
        passwords: passwords && !args.no_passwords,
        tickets: checker.map(Arc::new),
    })
}

async fn serve(args: RunArgs) -> Result<(), String> {
    let filter =
        EnvFilter::try_from_env("GROMNIE_LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    tracing::info!("starting v{VERSION} ({})", std::env::consts::ARCH);

    let dir = data_dir();
    let config = Config::load(&dir)?;
    let listing = config.as_ref().and_then(|it| it.site.as_ref());
    let logins = logins(&args, listing)?;
    let in_memory = args.in_memory || config.as_ref().is_some_and(|it| it.in_memory);
    // The site would hear that a new world began, and forget all characters of the real one.
    let is_trial = args.in_memory && !config.as_ref().is_some_and(|it| it.in_memory);
    let site = match listing {
        Some(it) if is_trial => {
            tracing::info!("{} hears nothing of this, as it's only in memory", it.url);
            None
        }
        Some(it) => {
            let key = publisher::read_key(&dir.join(KEY_FILE))?;
            Some(publisher::Site::new(&it.url, it.did.clone(), key)?)
        }
        None => None,
    };
    let count_accounts = listing.is_some_and(|it| it.count_accounts);
    let chosen = config.as_ref().map(|it| (it.listen.to_string(), it.port));
    let (host, port) = chosen.unwrap_or_else(|| ("127.0.0.1".into(), 9000));

    let mode = if in_memory { " in memory" } else { "" };
    tracing::info!("storage: sqlite{mode} (DATA_DIR={})", dir.display());
    match listing {
        Some(it) => tracing::info!("listed on {} as {:?}, {}", it.url, it.name, it.did),
        None if config.is_none() => {
            tracing::info!("to let others play here, run `gromnie-server setup`");
        }
        None => {}
    }
    let store = open_store(in_memory)?;
    let notices = [looks::notice(&store).await, rooms::notice(&store).await];
    for notice in notices.into_iter().flatten() {
        tracing::warn!("{notice}");
    }

    let store = Arc::new(store);
    if let Some(site) = &site {
        site.report(store.clone(), count_accounts);
    }

    let served = server::run(server::ServerArgs {
        host: args.host.unwrap_or(host),
        port: args.port.unwrap_or(port),
        store,
        now: Arc::new(now_secs),
        log_fn: Arc::new(|msg: &str| tracing::info!(target: "gromnie_server", "{msg}")),
        idle_timeout: Duration::from_secs(args.idle_timeout_secs),
        passwords: Arc::new(server::hash_in_background()),
        logins,
        sheets: site.map(|site| site.sheets()),
    });
    served.await.map_err(|err| format!("couldn't run: {err}"))
}

#[tokio::main]
async fn main() {
    match run(Args::parse().command).await {
        Ok(done) => println!("{done}"),
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &str) -> Result<RunArgs, String> {
        let args = ["gromnie-server", "run"]
            .into_iter()
            .chain(args.split_whitespace());
        match Args::try_parse_from(args)
            .map_err(|err| err.to_string())?
            .command
        {
            Command::Run(args) => Ok(args),
            _ => panic!("not run"),
        }
    }

    /// One in 64 does.
    #[test]
    fn keys_can_start_with_a_dash() {
        let args = parse("--ticket-server here --ticket-key -AbC").unwrap();
        assert_eq!(args.ticket_key, ["-AbC"]);
        let two = parse("--ticket-server here --ticket-key a --ticket-key b").unwrap();
        assert_eq!(two.ticket_key, ["a", "b"]);
    }

    #[test]
    fn options_count_before_what_setup_chose() {
        let key = TicketKey::generate().unwrap().public();
        let chosen = |passwords| Listing {
            url: "https://site.example.org".into(),
            name: "Dereth".into(),
            host: "play.example.org".into(),
            did: "did:web:site.example.org:servers:here".into(),
            ticket_key: key.clone(),
            passwords,
            count_accounts: true,
        };
        let logins = |args: &str, listing: Option<bool>| {
            let listing = listing.map(chosen);
            let logins = logins(&parse(args).unwrap(), listing.as_ref())?;
            Ok::<_, String>((logins.passwords, logins.tickets.is_some()))
        };
        let own = format!("--ticket-server here --ticket-key {key}");
        assert_eq!(logins("", None), Ok((true, false)));
        assert_eq!(logins("", Some(true)), Ok((true, true)));
        assert_eq!(logins("", Some(false)), Ok((false, true)));
        assert_eq!(logins("--no-passwords", Some(true)), Ok((false, true)));
        assert_eq!(logins(&own, None), Ok((true, true)));
        assert_eq!(logins(&own, Some(false)), Ok((false, true)));
        let only = format!("{own} --no-passwords");
        assert_eq!(logins(&only, None), Ok((false, true)));
        assert!(
            logins("--no-passwords", None).is_err(),
            "nobody could log in"
        );
    }
}
