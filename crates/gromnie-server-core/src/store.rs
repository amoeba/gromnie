//! Pluggable persistence for the server core.
//!
//! Three databases (mirroring ACE deployments), backed by whichever adapter
//! the driver chooses:
//!   - **auth**  — accounts (name, password, created_at)
//!   - **shard** — characters (id, account, name, created_at)
//!   - **world** — world info (key/value rows: name, max_connections)
//!
//! Adapters:
//!   - `gromnie-server-storage` (local): three SQLite files (or `:memory:`
//!     for ephemeral runs) — see its README/docs.
//!   - `worker` (Cloudflare): three D1 databases — see `worker/src/d1_store.rs`.
//!   - `memory` (built in): process-lifetime HashMaps — used as the worker
//!     fallback when no D1 bindings are configured, and in tests.
//!
//! The trait is `async` because Cloudflare D1 is async; SQLite adapters just
//! wrap their synchronous calls in a trivially-polled future. The boxed
//! futures are `Send`-bounded so drivers can run each connection on a
//! spawned task (`tokio::spawn`); the worker bridges its `!Send` D1 futures
//! via `worker::send::SendFuture`. Adapters themselves stay `Send + Sync`.
//!
//! What the store deliberately does **NOT** own:
//!
//! - **Game rules** — leveling/training math lives in `crate::experience`;
//!   the store only persists the resulting stats and returns them.
//! - **Protocol** — no wire/packet types here; the core owns flow state and
//!   asheron-rs owns packet parsing.
//! - **Leveling math** — levels are derived from experience by
//!   `crate::experience`, never recomputed here.
//!
//! The store's contract is dumb persistence: it stores the JSON/rows it is
//! handed and returns them unchanged. Any interpretation of that data is the
//! caller's job.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::appearance::CharacterSetup;
use crate::experience::CharacterStats;

/// Any error surfaced by a storage adapter.
#[derive(Debug, Clone)]
pub struct StoreError {
    message: String,
}

impl StoreError {
    pub fn new<M: Into<String>>(message: M) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StoreError {}

/// An account row (auth database).
#[derive(Clone, Debug, PartialEq)]
pub struct AccountRecord {
    pub name: String,
    pub password: String,
    pub created_at: f64,
}

/// A character row (shard database).
#[derive(Clone, Debug, PartialEq)]
pub struct CharacterRecord {
    pub id: u32,
    pub account: String,
    pub name: String,
    pub created_at: f64,
    /// Appearance setup established by character creation.
    pub setup_id: u32,
    pub heritage_group: u32,
    pub gender: u32,
}

impl CharacterRecord {
    pub fn setup(&self) -> CharacterSetup {
        CharacterSetup {
            setup_id: self.setup_id,
            heritage_group: self.heritage_group,
            gender: self.gender,
        }
    }
}

/// World metadata (world database).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldInfo {
    pub name: String,
    pub max_connections: u32,
}

/// Storage adapter for the three databases. `Connection::handle_datagram`
/// calls these; implementations return `Err(StoreError)` on failure so the
/// core can log it and keep the flow moving.
pub trait Store: Send + Sync + 'static {
    /// Load a character's experience/attribute/vital state; `None` when the
    /// character has no stored stats yet (e.g. just created).
    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>>;

    /// Persist a character's experience/attribute/vital state (upsert).
    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>>;

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// Insert a character for `account`; returns the new id. Returns `None`
    /// if the account does not exist. Uses the default player setup.
    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>>;

    /// Insert a character with the appearance setup established at character
    /// creation. Adapters that do not override this fall back to
    /// `add_character` (default setup).
    fn add_character_with_setup<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        let _ = setup;
        self.add_character(account, name, created_at)
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>>;

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>>;
}

/// Canonical schema for the auth database (accounts).
///
/// `prefix` is the SQLite attach alias ("auth"); pass `None` for a bare
/// database (Cloudflare D1 has no alias).
pub fn auth_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.accounts"),
        None => "accounts".to_string(),
    };
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (name TEXT PRIMARY KEY, password TEXT NOT NULL, created_at REAL NOT NULL);"
    )
}

/// Canonical schema for the shard database (characters).
/// Indexes are intentionally omitted: SQLite rejects schema-qualified table
/// names in CREATE INDEX, and the prototype queries are small enough.
pub fn shard_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.characters"),
        None => "characters".to_string(),
    };
    let stats_table = match prefix {
        Some(p) => format!("{p}.character_stats"),
        None => "character_stats".to_string(),
    };
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (id INTEGER PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL, created_at REAL NOT NULL, setup_id INTEGER NOT NULL DEFAULT 33554433, heritage_group INTEGER NOT NULL DEFAULT 1, gender INTEGER NOT NULL DEFAULT 1); CREATE TABLE IF NOT EXISTS {stats_table} (character_id INTEGER PRIMARY KEY, stats TEXT NOT NULL);"
    )
}

/// Canonical schema for the world database (world info). The default rows are
/// inserted by the schema migration; customize by updating them afterwards.
pub fn world_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.world_info"),
        None => "world_info".to_string(),
    };
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT OR IGNORE INTO {table} (key, value) VALUES ('name', 'gromnie'), ('max_connections', '1');"
    )
}

/// Process-lifetime in-memory storage. Used by the worker as a fallback when
/// no D1 bindings are configured, and by the core test suite. NOT durable:
/// restarting the driver wipes everything.
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    inner: Arc<Mutex<HashMap<String, StoredAccount>>>,
    stats: Arc<Mutex<HashMap<u32, CharacterStats>>>,
}

#[derive(Clone, Debug)]
struct StoredAccount {
    account: AccountRecord,
    characters: Vec<CharacterRecord>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Store for MemoryStore {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = self
                .inner
                .lock()
                .expect("memory store account map poisoned");
            Ok(guard.get(name).map(|s| s.account.clone()))
        })
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = self
                .inner
                .lock()
                .expect("memory store account map poisoned");
            if guard.contains_key(name) {
                return Ok(());
            }
            guard.insert(
                name.to_string(),
                StoredAccount {
                    account: AccountRecord {
                        name: name.to_string(),
                        password: password.to_string(),
                        created_at,
                    },
                    characters: Vec::new(),
                },
            );
            Ok(())
        })
    }

    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        self.add_character_with_setup(
            account,
            name,
            CharacterSetup {
                setup_id: crate::appearance::DEFAULT_SETUP_ID,
                heritage_group: crate::appearance::DEFAULT_HERITAGE_GROUP,
                gender: crate::appearance::DEFAULT_GENDER,
            },
            created_at,
        )
    }

    fn add_character_with_setup<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = self
                .inner
                .lock()
                .expect("memory store account map poisoned");
            let Some(stored) = guard.get_mut(account) else {
                return Ok(None);
            };
            let id = stored.characters.iter().map(|c| c.id).max().unwrap_or(0) + 1;
            stored.characters.push(CharacterRecord {
                id,
                account: account.to_string(),
                name: name.to_string(),
                created_at,
                setup_id: setup.setup_id,
                heritage_group: setup.heritage_group,
                gender: setup.gender,
            });
            Ok(Some(id))
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = self
                .inner
                .lock()
                .expect("memory store account map poisoned");
            Ok(guard
                .get(account)
                .map(|s| s.characters.clone())
                .unwrap_or_default())
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = self.stats.lock().expect("memory store stats map poisoned");
            Ok(guard.get(&character_id).cloned())
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = self.stats.lock().expect("memory store stats map poisoned");
            guard.insert(character_id, stats.clone());
            Ok(())
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async {
            Ok(WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            })
        })
    }
}
