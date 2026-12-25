//! Cloudflare D1 storage adapter for gromnie-server.
//!
//! Same three databases (auth/shard/world) as the local SQLite adapter,
//! backed by three D1 database bindings named `AUTH`, `SHARD` and `WORLD`.
//! Migrations run per `connect()` event (cheap; a few statements).
//!
//! `worker/src/lib.rs` falls back to `MemoryStore` when the bindings are not
//! configured, so the worker keeps working with zero D1 setup.

use std::future::Future;
use std::pin::Pin;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, CharacterKey, CharacterRecord, Store, StoreError, WorldInfo,
    auth_schema, shard_schema, world_schema,
};
use worker::{Env, d1::D1Database, send::SendFuture, wasm_bindgen::JsValue};

/// Expected binding names in `wrangler.toml` (`[[d1_databases]]`).
pub const BINDING_AUTH: &str = "AUTH";
pub const BINDING_SHARD: &str = "SHARD";
pub const BINDING_WORLD: &str = "WORLD";

#[derive(serde::Deserialize)]
struct Row {
    name: String,
    password: String,
    created_at: f64,
}

#[derive(serde::Deserialize)]
struct CharacterRow {
    id: i64,
    account: String,
    name: String,
    created_at: f64,
    setup_id: u32,
    heritage_group: u32,
    gender: u32,
}

impl From<CharacterRow> for CharacterRecord {
    fn from(row: CharacterRow) -> Self {
        Self {
            id: row.id as u32,
            account: row.account,
            name: row.name,
            created_at: row.created_at,
            setup_id: row.setup_id,
            heritage_group: row.heritage_group,
            gender: row.gender,
        }
    }
}

#[derive(serde::Deserialize)]
struct WorldRow {
    key: String,
    value: String,
}

#[derive(serde::Deserialize)]
struct IdRow {
    id: u32,
}

#[derive(serde::Deserialize)]
struct StatsRow {
    stats: String,
}

/// Three D1 databases (auth, shard, world) on the same account.
pub struct D1Store {
    auth: D1Database,
    shard: D1Database,
    world: D1Database,
}

fn err<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::new(e.to_string())
}

impl D1Store {
    /// Build a store from the bindings on `env`; `None` if any binding is
    /// missing (callers fall back to in-memory storage in that case).
    pub fn from_env(env: &Env) -> Option<Self> {
        let auth = env.d1(BINDING_AUTH).ok()?;
        let shard = env.d1(BINDING_SHARD).ok()?;
        let world = env.d1(BINDING_WORLD).ok()?;
        Some(Self { auth, shard, world })
    }

    /// Apply the canonical schemas to all three databases (idempotent).
    pub async fn migrate(&self) -> Result<(), StoreError> {
        SendFuture::new(self.auth.exec(&auth_schema(None)))
            .await
            .map_err(err)?;
        SendFuture::new(self.shard.exec(&shard_schema(None)))
            .await
            .map_err(err)?;
        SendFuture::new(self.world.exec(&world_schema(None)))
            .await
            .map_err(err)?;
        Ok(())
    }
}

impl Store for D1Store {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .auth
                .prepare("SELECT name, password, created_at FROM accounts WHERE name = ?")
                .bind(&[JsValue::from_str(name)])
                .map_err(err)?;
            let row: Option<Row> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            Ok(row.map(|r| AccountRecord {
                name: r.name,
                password: r.password,
                created_at: r.created_at,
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
            let stmt = self
                .auth
                .prepare(
                    "INSERT OR IGNORE INTO accounts (name, password, created_at) VALUES (?, ?, ?)",
                )
                .bind(&[
                    JsValue::from_str(name),
                    JsValue::from_str(password),
                    JsValue::from_f64(created_at),
                ])
                .map_err(err)?;
            let result = SendFuture::new(stmt.run()).await.map_err(err)?;
            if !result.success() {
                return Err(StoreError::new(
                    result
                        .error()
                        .unwrap_or_else(|| "create_account failed".to_string()),
                ));
            }
            Ok(())
        })
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // Account must exist (the core creates it before adding characters).
            let exists = SendFuture::new(self.get_account(account)).await?.is_some();
            if !exists {
                return Ok(AddCharacter::NoAccount);
            }

            // Without an ID, SQLite assigns one that's unique across accounts.
            // Checking the name in the same statement makes this atomic. Older
            // databases can have duplicates, so it can't be a unique index.
            let stmt = self
                .shard
                .prepare(
                    "INSERT INTO characters (account, name, created_at, setup_id, heritage_group, gender) SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (SELECT 1 FROM characters WHERE name = ?2 COLLATE NOCASE) RETURNING id",
                )
                .bind(&[
                    JsValue::from_str(account),
                    JsValue::from_str(name),
                    JsValue::from_f64(created_at),
                    JsValue::from_f64(setup.setup_id as f64),
                    JsValue::from_f64(setup.heritage_group as f64),
                    JsValue::from_f64(setup.gender as f64),
                ])
                .map_err(err)?;
            let mut statements = vec![stmt];
            if let Some(stats) = stats {
                // `changes()` is 0 if the name was in use.
                let json = serde_json::to_string(stats).map_err(err)?;
                let stmt = self
                    .shard
                    .prepare(
                        "INSERT OR REPLACE INTO character_stats (character_id, stats) SELECT last_insert_rowid(), ?1 WHERE changes() = 1",
                    )
                    .bind(&[JsValue::from_str(&json)])
                    .map_err(err)?;
                statements.push(stmt);
            }
            // A batch is a transaction.
            let results = SendFuture::new(self.shard.batch(statements))
                .await
                .map_err(err)?;
            for result in &results {
                if !result.success() {
                    let message = result.error();
                    return Err(StoreError::new(
                        message.unwrap_or_else(|| "create_character failed".to_string()),
                    ));
                }
            }
            let added = results.first().map(|result| result.results::<IdRow>());
            let added = added.transpose().map_err(err)?.unwrap_or_default();
            Ok(added
                .first()
                .map_or(AddCharacter::NameInUse, |row| AddCharacter::Added(row.id)))
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare("SELECT stats FROM character_stats WHERE character_id = ?")
                .bind(&[JsValue::from_f64(character_id as f64)])
                .map_err(err)?;
            let row: Option<StatsRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            let parsed = match row {
                Some(r) => Some(serde_json::from_str(&r.stats).map_err(err)?),
                None => None,
            };
            Ok(parsed)
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let json = serde_json::to_string(stats).map_err(err)?;
            let stmt = self
                .shard
                .prepare(
                    "INSERT OR REPLACE INTO character_stats (character_id, stats) VALUES (?, ?)",
                )
                .bind(&[
                    JsValue::from_f64(character_id as f64),
                    JsValue::from_str(&json),
                ])
                .map_err(err)?;
            let result = SendFuture::new(stmt.run()).await.map_err(err)?;
            if !result.success() {
                return Err(StoreError::new(
                    result
                        .error()
                        .unwrap_or_else(|| "save_stats failed".to_string()),
                ));
            }
            Ok(())
        })
    }

    fn replace_stats<'a>(
        &'a self,
        character_id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let id = JsValue::from_f64(character_id.into());
            let new = JsValue::from_str(&serde_json::to_string(new).map_err(err)?);
            let stmt = self
                .shard
                .prepare("SELECT stats FROM character_stats WHERE character_id = ?")
                .bind(std::slice::from_ref(&id))
                .map_err(err)?;
            let stored: Option<StatsRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            // Older characters were stored without some fields, so this
            // compares what the text means.
            let parsed: Option<CharacterStats> = stored
                .as_ref()
                .map(|row| serde_json::from_str(&row.stats))
                .transpose()
                .map_err(err)?;
            if parsed.as_ref() != old {
                return Ok(false);
            }
            // Someone else can have written since, so this checks again.
            let stmt = match stored {
                Some(row) => self
                    .shard
                    .prepare(
                        "UPDATE character_stats SET stats = ?2 WHERE character_id = ?1 AND stats = ?3 RETURNING character_id AS id",
                    )
                    .bind(&[id, new, JsValue::from_str(&row.stats)]),
                None => self
                    .shard
                    .prepare(
                        "INSERT OR IGNORE INTO character_stats (character_id, stats) VALUES (?1, ?2) RETURNING character_id AS id",
                    )
                    .bind(&[id, new]),
            }
            .map_err(err)?;
            let written: Option<IdRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            Ok(written.is_some())
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(
                    "SELECT id, account, name, created_at, setup_id, heritage_group, gender FROM characters WHERE account = ? ORDER BY id",
                )
                .bind(&[JsValue::from_str(account)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<CharacterRow> = result.results().map_err(err)?;
            Ok(rows.into_iter().map(Into::into).collect())
        })
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            let (condition, value) = match key {
                CharacterKey::Id(id) => ("id = ?", JsValue::from_f64(id.into())),
                CharacterKey::Name(name) => ("name = ? COLLATE NOCASE", JsValue::from_str(name)),
            };
            let stmt = self
                .shard
                .prepare(format!(
                    "SELECT id, account, name, created_at, setup_id, heritage_group, gender FROM characters WHERE {condition} ORDER BY id LIMIT 1",
                ))
                .bind(&[value])
                .map_err(err)?;
            let row: Option<CharacterRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            Ok(row.map(Into::into))
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare("SELECT key, value FROM world_info");
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<WorldRow> = result.results().map_err(err)?;
            let mut info = WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            };
            for row in rows {
                match row.key.as_str() {
                    "name" => info.name = row.value,
                    "max_connections" => {
                        if let Ok(n) = row.value.parse() {
                            info.max_connections = n;
                        }
                    }
                    _ => {}
                }
            }
            Ok(info)
        })
    }
}
