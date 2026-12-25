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
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, FriendRecord, Store,
    StoreError, WorldInfo, auth_schema, shard_schema, world_schema,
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
struct StatsRow {
    stats: String,
}

#[derive(serde::Deserialize)]
struct FriendRow {
    friend_id: u32,
    name: String,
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

    /// Run a statement on the shard database for its effect.
    async fn run_on_shard(&self, sql: &str, values: &[JsValue]) -> Result<(), StoreError> {
        let stmt = self.shard.prepare(sql).bind(values).map_err(err)?;
        let result = SendFuture::new(stmt.run()).await.map_err(err)?;
        if result.success() {
            return Ok(());
        }
        let error = result.error();
        Err(StoreError::new(
            error.unwrap_or_else(|| "a statement failed".to_string()),
        ))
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

    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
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
            let id: Option<u32> = SendFuture::new(stmt.first(Some("id"))).await.map_err(err)?;
            Ok(id.map_or(AddCharacter::NameInUse, AddCharacter::Added))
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

    fn list_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FriendRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(
                    "SELECT friend_id, name FROM character_friends WHERE character_id = ? ORDER BY friend_id",
                )
                .bind(&[JsValue::from_f64(character_id.into())])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<FriendRow> = result.results().map_err(err)?;
            let friends = rows.into_iter().map(|row| FriendRecord {
                id: row.friend_id,
                name: row.name,
            });
            Ok(friends.collect())
        })
    }

    fn add_friend<'a>(
        &'a self,
        character_id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<AddFriend, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // Checking the limit in the same statement makes this atomic.
            let stmt = self
                .shard
                .prepare(
                    "INSERT INTO character_friends (character_id, friend_id, name) SELECT ?1, ?2, ?3 WHERE (SELECT COUNT(*) FROM character_friends WHERE character_id = ?1 AND friend_id <> ?2) < ?4 ON CONFLICT (character_id, friend_id) DO UPDATE SET name = excluded.name WHERE name <> excluded.name RETURNING friend_id",
                )
                .bind(&[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend.id.into()),
                    JsValue::from_str(&friend.name),
                    JsValue::from_f64(limit.into()),
                ])
                .map_err(err)?;
            let added: Option<u32> = SendFuture::new(stmt.first(Some("friend_id")))
                .await
                .map_err(err)?;
            if added.is_some() {
                return Ok(AddFriend::Added);
            }
            let stmt = self
                .shard
                .prepare(
                    "SELECT friend_id FROM character_friends WHERE character_id = ? AND friend_id = ?",
                )
                .bind(&[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend.id.into()),
                ])
                .map_err(err)?;
            let existing: Option<u32> = SendFuture::new(stmt.first(Some("friend_id")))
                .await
                .map_err(err)?;
            Ok(existing.map_or(AddFriend::Full, |_| AddFriend::AlreadyAdded))
        })
    }

    fn remove_friend<'a>(
        &'a self,
        character_id: u32,
        friend_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            self.run_on_shard(
                "DELETE FROM character_friends WHERE character_id = ? AND friend_id = ?",
                &[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend_id.into()),
                ],
            )
            .await
        }))
    }

    fn clear_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            self.run_on_shard(
                "DELETE FROM character_friends WHERE character_id = ?",
                &[JsValue::from_f64(character_id.into())],
            )
            .await
        }))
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
