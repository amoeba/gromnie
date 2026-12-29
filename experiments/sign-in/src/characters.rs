//! Whose characters this service publishes, and what it published.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::Result;
use gromnie_server_core::sheets::Sheet;
use rusqlite::{Connection, OptionalExtension};
use tokio::sync::OwnedMutexGuard;

use crate::{oauth::Grant, sessions::open_private};

pub struct Characters {
    database: Mutex<Connection>,
    /// By DID.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

pub struct Published {
    /// The DID of whose character it is.
    pub did: String,
    /// The `id` of the server.
    pub server: String,
    /// In seconds since 1970.
    pub snapshot: u64,
    /// Where the record is.
    pub address: String,
    pub sheet: Sheet,
}

/// Nothing in here can be left half done by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Characters {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(open_private(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(database: Connection) -> Result<Self> {
        // While it's deployed, the old and the new service have it open.
        database.busy_timeout(Duration::from_secs(5))?;
        // Names aren't unique, as a server can start over without its old characters.
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS grants (did TEXT PRIMARY KEY, refresh_token TEXT NOT NULL, dpop_key TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS characters (server TEXT NOT NULL, did TEXT NOT NULL, id INTEGER NOT NULL, name TEXT NOT NULL COLLATE NOCASE, snapshot INTEGER NOT NULL, address TEXT NOT NULL, sheet TEXT NOT NULL, PRIMARY KEY (server, did, id));
             CREATE INDEX IF NOT EXISTS characters_by_name ON characters (server, name);",
        )?;
        Ok(Self {
            database: Mutex::new(database),
            locks: Mutex::default(),
        })
    }

    /// Hold on to this while using or changing someone's grant. Each works only once, and
    /// providers can end them all if one is used twice.
    pub async fn lock(&self, did: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut locks = lock(&self.locks);
            // Forget those that nobody holds.
            locks.retain(|_, it| Arc::strong_count(it) > 1);
            locks.entry(did.into()).or_default().clone()
        };
        mutex.lock_owned().await
    }

    pub fn allow(&self, did: &str, grant: &Grant) -> Result<()> {
        let sql =
            "INSERT OR REPLACE INTO grants (did, refresh_token, dpop_key) VALUES (?1, ?2, ?3)";
        let row = (did, &grant.refresh_token, &grant.dpop_key);
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// `None` if this may not publish their characters.
    pub fn grant(&self, did: &str) -> Result<Option<Grant>> {
        let sql = "SELECT refresh_token, dpop_key FROM grants WHERE did = ?1";
        let database = lock(&self.database);
        let grant = database.query_row(sql, [did], |row| {
            Ok(Grant {
                refresh_token: row.get(0)?,
                dpop_key: row.get(1)?,
            })
        });
        Ok(grant.optional()?)
    }

    /// Stop publishing someone's characters, and forget them. This only keeps when their last
    /// sheets were from, so that nobody can send those again if this is allowed later.
    pub fn forbid(&self, did: &str) -> Result<()> {
        let mut database = lock(&self.database);
        let change = database.transaction()?;
        change.execute("DELETE FROM grants WHERE did = ?1", [did])?;
        let forget = "UPDATE characters SET name = '', address = '', sheet = '' WHERE did = ?1";
        change.execute(forget, [did])?;
        Ok(change.commit()?)
    }

    /// When the published sheet of a character is from, if there's one.
    pub fn snapshot(&self, server: &str, did: &str, id: u32) -> Result<Option<u64>> {
        let sql = "SELECT snapshot FROM characters WHERE server = ?1 AND did = ?2 AND id = ?3";
        let database = lock(&self.database);
        let found = database.query_row(sql, (server, did, id), |row| row.get::<_, i64>(0));
        Ok(found.optional()?.map(TryInto::try_into).transpose()?)
    }

    pub fn add(&self, published: &Published) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO characters (server, did, id, name, snapshot, address, sheet) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let Published {
            did,
            server,
            snapshot,
            address,
            sheet,
        } = published;
        let row = (
            server,
            did,
            sheet.character_id,
            &sheet.name,
            i64::try_from(*snapshot)?,
            address,
            serde_json::to_string(sheet)?,
        );
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// The newest with this name, in any case.
    pub fn find(&self, server: &str, name: &str) -> Result<Option<Published>> {
        let sql = "SELECT did, snapshot, address, sheet FROM characters WHERE server = ?1 AND name = ?2 AND sheet <> '' ORDER BY snapshot DESC LIMIT 1";
        let database = lock(&self.database);
        let found = database.query_row(sql, (server, name), |row| {
            let columns: (String, i64, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            Ok(columns)
        });
        let Some((did, snapshot, address, sheet)) = found.optional()? else {
            return Ok(None);
        };
        Ok(Some(Published {
            did,
            server: server.into(),
            snapshot: snapshot.try_into()?,
            address,
            sheet: serde_json::from_str(&sheet)?,
        }))
    }
}
