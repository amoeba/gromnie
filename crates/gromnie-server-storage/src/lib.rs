//! SQLite storage adapter for gromnie-server.
//!
//! Mirrors ACE's three-database layout over a single connection with attached
//! databases:
//!
//!   - **auth**  — `auth.db` (or in-memory): accounts
//!   - **shard** — `shard.db` (or in-memory): characters
//!   - **world** — `world.db` (or in-memory): world info
//!
//! `open_file(dir)` attaches three files under `dir` and creates them
//! (recursively creating the directory). `in_memory()` attaches three
//! `:memory:` databases — same queries, no files, wiped on drop.
//!
//! Both run the same schema migrations (canonical schemas live in
//! `gromnie_server_core::store`). `rusqlite::Connection` is not `Sync`; it is
//! wrapped in a `Mutex` and the trait methods wrap the calls in trivially
//! polled futures, so callers see the same async trait the worker's D1
//! adapter implements.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::MutexGuard;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::moderation::store::{self as moderation_store, Statement, Value};
use gromnie_server_core::moderation::{Record, Report, Role, Sanction, Sanctions};
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, CharacterKey, CharacterRecord, Store, StoreError, WorldInfo,
    auth_schema, shard_schema, world_schema,
};
use rusqlite::{Connection, OptionalExtension, params_from_iter};

/// Three attached databases backed by a single SQLite connection.
#[derive(Debug)]
pub struct SqliteStore {
    conn: Mutex<Connection>,
    /// Where the file mode was opened; kept for log lines and tests.
    /// `None` for in-memory mode.
    data_dir: Option<PathBuf>,
}

fn err<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::new(e.to_string())
}

/// Escape a string for safe interpolation into an SQL literal.
fn sql_literal(value: &str) -> String {
    value.replace('\'', "''")
}

impl SqliteStore {
    /// Ephemeral store: three `:memory:` databases, no files.
    pub fn in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory().map_err(err)?;
        // A separate attach per database, each a private `:memory:` db.
        conn.execute_batch("ATTACH ':memory:' AS auth;")
            .map_err(err)?;
        conn.execute_batch("ATTACH ':memory:' AS shard;")
            .map_err(err)?;
        conn.execute_batch("ATTACH ':memory:' AS world;")
            .map_err(err)?;
        let store = Self {
            conn: Mutex::new(conn),
            data_dir: None,
        };
        store.migrate()?;
        Ok(store)
    }

    /// Persistent store: three files under `dir` (`auth.db`, `shard.db`,
    /// `world.db`), creating the directory if needed.
    pub fn open_file<P: AsRef<Path>>(dir: P) -> Result<Self, StoreError> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(err)?;
        let auth_path = dir.join("auth.db");
        let shard_path = dir.join("shard.db");
        let world_path = dir.join("world.db");

        let conn = Connection::open_in_memory().map_err(err)?;
        conn.execute_batch(&format!(
            "ATTACH '{}' AS auth;",
            sql_literal(&auth_path.to_string_lossy())
        ))
        .map_err(err)?;
        conn.execute_batch(&format!(
            "ATTACH '{}' AS shard;",
            sql_literal(&shard_path.to_string_lossy())
        ))
        .map_err(err)?;
        conn.execute_batch(&format!(
            "ATTACH '{}' AS world;",
            sql_literal(&world_path.to_string_lossy())
        ))
        .map_err(err)?;

        let store = Self {
            conn: Mutex::new(conn),
            data_dir: Some(dir),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Directory the persistent files live in (`None` for in-memory mode).
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Apply the canonical schema to all three databases. Idempotent.
    pub fn migrate(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute_batch(&auth_schema(Some("auth")))
            .map_err(err)?;
        conn.execute_batch(&shard_schema(Some("shard")))
            .map_err(err)?;
        conn.execute_batch(&world_schema(Some("world")))
            .map_err(err)?;
        // Older databases predate character appearance columns; add them so
        // existing shards keep opening after the setup fields were introduced.
        let mut columns = Vec::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA shard.table_info(characters)")
                .map_err(err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(err)?;
            for row in rows {
                columns.push(row.map_err(err)?);
            }
        }
        for (name, ddl) in [
            (
                "setup_id",
                "ALTER TABLE shard.characters ADD COLUMN setup_id INTEGER NOT NULL DEFAULT 33554433",
            ),
            (
                "heritage_group",
                "ALTER TABLE shard.characters ADD COLUMN heritage_group INTEGER NOT NULL DEFAULT 1",
            ),
            (
                "gender",
                "ALTER TABLE shard.characters ADD COLUMN gender INTEGER NOT NULL DEFAULT 1",
            ),
        ] {
            if !columns.iter().any(|c| c == name) {
                conn.execute_batch(ddl).map_err(err)?;
            }
        }
        Ok(())
    }

    /// Give `account` a role, for the operator. Returns whether there's such an
    /// account.
    pub fn set_role(&self, account: &str, role: Role) -> Result<bool, StoreError> {
        let conn = self.lock()?;
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM auth.accounts WHERE name = ?1)",
                [account],
                |row| row.get(0),
            )
            .map_err(err)?;
        let changed = if role == Role::Player {
            conn.execute(&moderation_store::remove_role(DATABASE), [account])
        } else {
            let sql = moderation_store::set_role(DATABASE);
            conn.execute(&sql, [account, role.as_str()])
        };
        changed.map_err(err)?;
        Ok(exists)
    }

    /// Run all of `statements`, or none.
    fn run(&self, statements: Vec<Statement>) -> Result<(), StoreError> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        for (sql, values) in statements {
            let values = values.into_iter().map(parameter);
            transaction
                .execute(&sql, params_from_iter(values))
                .map_err(err)?;
        }
        transaction.commit().map_err(err)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn
            .lock()
            .map_err(|_| StoreError::new("a panic interrupted an earlier use of the database"))
    }
}

/// The alias of the database with accounts and what moderators do.
const DATABASE: Option<&str> = Some("auth");

fn parameter(value: Value) -> rusqlite::types::Value {
    match value {
        Value::Null => rusqlite::types::Value::Null,
        Value::Number(number) => number.into(),
        Value::Text(text) => text.to_string().into(),
    }
}

/// Read a character from its columns, in the order of the table.
fn character(row: &rusqlite::Row) -> rusqlite::Result<CharacterRecord> {
    Ok(CharacterRecord {
        id: row.get(0)?,
        account: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        setup_id: row.get(4)?,
        heritage_group: row.get(5)?,
        gender: row.get(6)?,
    })
}

impl Store for SqliteStore {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare("SELECT name, password, created_at FROM auth.accounts WHERE name = ?1")
                .map_err(err)?;
            let mut rows = stmt.query([name]).map_err(err)?;
            let row = rows.next().map_err(err)?;
            Ok(row.map(|r| AccountRecord {
                name: r.get(0).unwrap_or_default(),
                password: r.get(1).unwrap_or_default(),
                created_at: r.get(2).unwrap_or(0.0),
            }))
        })
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            conn.execute(
                "INSERT OR IGNORE INTO auth.accounts (name, password, created_at) VALUES (?1, ?2, ?3)",
                (name, password, created_at),
            )
            .map_err(err)?;
            Ok(())
        })
    }

    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;

            let account_exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM auth.accounts WHERE name = ?1)",
                    [account],
                    |row| row.get(0),
                )
                .map_err(err)?;
            if !account_exists {
                return Ok(AddCharacter::NoAccount);
            }

            let next_id: u32 = conn
                .query_row(
                    "SELECT COALESCE(MAX(id), 0) + 1 FROM shard.characters",
                    [],
                    |row| row.get(0),
                )
                .map_err(err)?;

            // Older databases can have the same name more than once, so this
            // can't be a unique index.
            let added = conn.execute(
                "INSERT INTO shard.characters (id, account, name, created_at, setup_id, heritage_group, gender) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE NOT EXISTS (SELECT 1 FROM shard.characters WHERE name = ?3 COLLATE NOCASE)",
                (
                    next_id,
                    account,
                    name,
                    created_at,
                    setup.setup_id,
                    setup.heritage_group,
                    setup.gender,
                ),
            )
            .map_err(err)?;

            Ok(if added == 0 {
                AddCharacter::NameInUse
            } else {
                AddCharacter::Added(next_id)
            })
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare("SELECT stats FROM shard.character_stats WHERE character_id = ?1")
                .map_err(err)?;
            let mut rows = stmt.query([character_id]).map_err(err)?;
            let row = rows.next().map_err(err)?;
            let parsed = match row {
                Some(row) => {
                    let json: String = row.get(0).map_err(err)?;
                    serde_json::from_str(&json).map_err(err)?
                }
                None => return Ok(None),
            };
            Ok(Some(parsed))
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let json = serde_json::to_string(stats).map_err(err)?;
            conn.execute(
                "INSERT OR REPLACE INTO shard.character_stats (character_id, stats) VALUES (?1, ?2)",
                (character_id, json),
            )
            .map_err(err)?;
            Ok(())
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, account, name, created_at, setup_id, heritage_group, gender FROM shard.characters WHERE account = ?1 ORDER BY id",
                )
                .map_err(err)?;
            let rows = stmt.query_map([account], character).map_err(err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(err)?);
            }
            Ok(out)
        })
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            let conn = self.lock()?;
            let select = "SELECT id, account, name, created_at, setup_id, heritage_group, gender FROM shard.characters";
            let found = match key {
                CharacterKey::Id(id) => {
                    conn.query_row(&format!("{select} WHERE id = ?1"), [id], character)
                }
                CharacterKey::Name(name) => conn.query_row(
                    &format!("{select} WHERE name = ?1 COLLATE NOCASE ORDER BY id LIMIT 1"),
                    [name],
                    character,
                ),
            };
            found.optional().map_err(err)
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare("SELECT key, value FROM world.world_info")
                .map_err(err)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(err)?;
            let mut info = WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            };
            for row in rows {
                let (key, value) = row.map_err(err)?;
                match key.as_str() {
                    "name" => info.name = value,
                    "max_connections" => {
                        if let Ok(n) = value.parse() {
                            info.max_connections = n;
                        }
                    }
                    _ => {}
                }
            }
            Ok(info)
        })
    }

    fn get_role<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Role, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let name: Option<String> = conn
                .query_row(&moderation_store::get_role(DATABASE), [account], |row| {
                    row.get(0)
                })
                .optional()
                .map_err(err)?;
            let Some(name) = name else {
                return Ok(Role::Player);
            };
            Role::from_name(&name)
                .ok_or_else(|| StoreError::new(format!("there's no role {name:?}")))
        })
    }

    fn get_sanctions<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Sanctions, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&moderation_store::get_sanctions(DATABASE))
                .map_err(err)?;
            let rows = stmt.query_map([account], |row| {
                let sanction = Sanction {
                    until: row.get(1)?,
                    reason: row.get(2)?,
                };
                Ok((row.get::<_, String>(0)?, sanction))
            });
            let rows: Result<Vec<_>, _> = rows.map_err(err)?.collect();
            Ok(moderation_store::to_sanctions(rows.map_err(err)?))
        })
    }

    fn moderate<'a>(
        &'a self,
        record: &'a Record,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move { self.run(moderation_store::moderate(DATABASE, record)) })
    }

    fn add_report<'a>(
        &'a self,
        report: &'a Report,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move { self.run(moderation_store::add_report(DATABASE, report)) })
    }

    fn recent_reports(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Report>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&moderation_store::recent_reports(DATABASE))
                .map_err(err)?;
            let rows = stmt.query_map([], |row| {
                Ok(Report {
                    at: row.get(0)?,
                    account: row.get(1)?,
                    character: row.get(2)?,
                    reported_account: row.get(3)?,
                    reported: row.get(4)?,
                    complaint: row.get(5)?,
                })
            });
            rows.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }
}
