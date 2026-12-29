//! What players allowed and chose, and the sheets of their characters.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result};
use gromnie_server_core::sheets::Sheet;
use gromnie_server_sheets::Report;
use rusqlite::{Connection, OptionalExtension, Params};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OwnedMutexGuard;

use crate::{
    oauth::Grant,
    sessions::{now, open_private},
};

/// Of the tables. If they change, raise this. Then the file starts over: records stay where
/// they are, but players have to sign in and choose again.
const VERSION: u32 = 1;

pub struct Characters {
    database: Mutex<Connection>,
    /// By DID.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// Where the player wants the sheet of a character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Place {
    /// In their repository, for everyone to read, and shown here.
    #[default]
    Public,
    /// In a space of theirs. Only they, their provider and this service can read it.
    Private,
    Nowhere,
}

impl Place {
    pub const ALL: [Self; 3] = [Self::Public, Self::Private, Self::Nowhere];

    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Nowhere => "nowhere",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.name() == name)
    }
}

/// A character that a server sent the sheet of.
#[derive(Clone, Debug, PartialEq)]
pub struct Character {
    /// The `id` of the server.
    pub server: String,
    pub id: u32,
    pub name: String,
    /// When the newest sheet is from, in seconds since 1970.
    pub snapshot: u64,
    /// The newest one, unless it's for nowhere.
    pub record: Option<Value>,
    pub place: Place,
    /// Whether that record is in its place.
    pub is_saved: bool,
    /// Where records of it can be, also those that should be gone.
    pub traces: Vec<Place>,
    /// It doesn't exist anymore, as its server started over.
    pub is_old: bool,
    /// A moderator hid it. Only `Characters::hide` and `show` change that.
    pub is_hidden: bool,
}

/// A character that a moderator hid.
pub struct Hidden {
    pub server: String,
    pub did: String,
    pub id: u32,
    /// `None` if it isn't public anymore. Then it's not for moderators to see.
    pub name: Option<String>,
    /// The DID of the moderator.
    pub by: String,
}

impl Character {
    /// One whose sheet from `snapshot` isn't kept yet.
    pub fn new(server: &str, sheet: &Sheet, snapshot: u64, place: Place) -> Self {
        Self {
            server: server.into(),
            id: sheet.character_id,
            name: sheet.name.clone(),
            snapshot: snapshot.saturating_sub(1),
            record: None,
            place,
            is_saved: false,
            traces: vec![],
            is_old: false,
            is_hidden: false,
        }
    }

    fn leaves_traces(&self) -> [bool; 2] {
        [Place::Public, Place::Private].map(|it| self.traces.contains(&it))
    }

    pub fn sheet(&self) -> Result<Option<Sheet>> {
        let sheet = self.record.as_ref().map(Sheet::deserialize);
        Ok(sheet.transpose()?)
    }
}

/// What someone who signed in on this site chose.
#[derive(Default)]
pub struct Player {
    /// What they typed when they signed in, if that was a handle.
    pub handle: Option<String>,
    /// Where the sheets of new characters go.
    pub new: Place,
}

/// Whether a row of `characters` is from before its server started over.
const IS_OLD: &str =
    "(snapshot < coalesce((SELECT since FROM reports WHERE server = characters.server), 0))";

/// Whether a moderator hid what a row of `characters` is about. When a server starts over, that
/// ends, as another character can have the ID then.
const IS_HIDDEN: &str = "EXISTS (SELECT 1 FROM hidden WHERE server = characters.server AND did = characters.did AND id = characters.id AND at >= coalesce((SELECT since FROM reports WHERE server = characters.server), 0))";

/// Those of the server ?1 that everyone can see.
fn public() -> String {
    format!(
        "server = ?1 AND place = 'public' AND record <> '' AND NOT {IS_OLD} AND NOT {IS_HIDDEN}"
    )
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
        let version: u32 = database.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != VERSION {
            database.execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 DROP TABLE IF EXISTS grants;
                 DROP TABLE IF EXISTS players;
                 DROP TABLE IF EXISTS characters;
                 PRAGMA user_version = {VERSION};
                 COMMIT;"
            ))?;
        }
        // Names aren't unique, as a server can start over without its old characters.
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS grants (did TEXT PRIMARY KEY, refresh_token TEXT NOT NULL, dpop_key TEXT NOT NULL, private INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS players (did TEXT PRIMARY KEY, handle TEXT, new TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS characters (server TEXT NOT NULL, did TEXT NOT NULL, id INTEGER NOT NULL, name TEXT NOT NULL COLLATE NOCASE, snapshot INTEGER NOT NULL, record TEXT NOT NULL, place TEXT NOT NULL, is_saved INTEGER NOT NULL, is_public INTEGER NOT NULL, is_private INTEGER NOT NULL, PRIMARY KEY (server, did, id));
             CREATE TABLE IF NOT EXISTS reports (server TEXT PRIMARY KEY, since INTEGER NOT NULL, accounts INTEGER, snapshot INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS hidden (server TEXT NOT NULL, did TEXT NOT NULL, id INTEGER NOT NULL, moderator TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (server, did, id));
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
        let sql = "INSERT OR REPLACE INTO grants (did, refresh_token, dpop_key, private) VALUES (?1, ?2, ?3, ?4)";
        let row = (did, &grant.refresh_token, &grant.dpop_key, grant.private);
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// `None` if this may not publish their characters.
    pub fn grant(&self, did: &str) -> Result<Option<Grant>> {
        let sql = "SELECT refresh_token, dpop_key, private FROM grants WHERE did = ?1";
        let database = lock(&self.database);
        let grant = database.query_row(sql, [did], |row| {
            Ok(Grant {
                refresh_token: row.get(0)?,
                dpop_key: row.get(1)?,
                private: row.get(2)?,
            })
        });
        Ok(grant.optional()?)
    }

    /// Stop publishing someone's characters, and forget what's on their sheets. This keeps
    /// what they chose and which records can be left, in case they allow it again. It also
    /// keeps when the last sheets were from, so that nobody can send those again then.
    pub fn forbid(&self, did: &str) -> Result<()> {
        let mut database = lock(&self.database);
        let change = database.transaction()?;
        change.execute("DELETE FROM grants WHERE did = ?1", [did])?;
        let forget =
            "UPDATE characters SET name = '', record = '', is_saved = FALSE WHERE did = ?1";
        change.execute(forget, [did])?;
        Ok(change.commit()?)
    }

    pub fn player(&self, did: &str) -> Result<Player> {
        let sql = "SELECT handle, new FROM players WHERE did = ?1";
        let database = lock(&self.database);
        let found = database.query_row(sql, [did], |row| {
            let new: String = row.get(1)?;
            Ok((row.get(0)?, new))
        });
        let Some((handle, new)) = found.optional()? else {
            return Ok(Player::default());
        };
        let new = Place::from_name(&new).context("no such place")?;
        Ok(Player { handle, new })
    }

    pub fn save_player(&self, did: &str, player: &Player) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO players (did, handle, new) VALUES (?1, ?2, ?3)";
        let row = (did, &player.handle, player.new.name());
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// Those of a player, by name.
    pub fn of(&self, did: &str) -> Result<Vec<Character>> {
        let found = self.select("did = ?1 ORDER BY server, name, id", [did])?;
        Ok(found.into_iter().map(|(_, it)| it).collect())
    }

    pub fn get(&self, server: &str, did: &str, id: u32) -> Result<Option<Character>> {
        let wanted = "server = ?1 AND did = ?2 AND id = ?3";
        let found = self.select(wanted, (server, did, id))?.pop();
        Ok(found.map(|(_, it)| it))
    }

    /// Only keep where records of a character can be.
    pub fn mark(&self, did: &str, character: &Character) -> Result<()> {
        let sql = "UPDATE characters SET is_public = ?4, is_private = ?5 WHERE server = ?1 AND did = ?2 AND id = ?3";
        let it = character;
        let [public, private] = it.leaves_traces();
        let row = (&it.server, did, it.id, public, private);
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// Change where the player wants the sheet of a character.
    pub fn move_to(&self, did: &str, server: &str, id: u32, place: Place) -> Result<()> {
        let sql = "UPDATE characters SET place = ?4, is_saved = FALSE WHERE server = ?1 AND did = ?2 AND id = ?3 AND place <> ?4";
        let row = (server, did, id, place.name());
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    pub fn save(&self, did: &str, character: &Character) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO characters (server, did, id, name, snapshot, record, place, is_saved, is_public, is_private) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let it = character;
        let [public, private] = it.leaves_traces();
        let record = it.record.as_ref().map(Value::to_string);
        let row = (
            &it.server,
            did,
            it.id,
            &it.name,
            i64::try_from(it.snapshot)?,
            record.unwrap_or_default(),
            it.place.name(),
            it.is_saved,
            public,
            private,
        );
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// Forget one that doesn't exist anymore, and has no records left.
    pub fn forget(&self, did: &str, character: &Character) -> Result<()> {
        let sql = "DELETE FROM characters WHERE server = ?1 AND did = ?2 AND id = ?3";
        let row = (&character.server, did, character.id);
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// Whose characters don't exist anymore, but have records that this can still delete.
    pub fn owners_of_old(&self) -> Result<Vec<String>> {
        let old = self.select("is_old AND did IN (SELECT did FROM grants)", ())?;
        let mut dids: Vec<_> = old.into_iter().map(|(did, _)| did).collect();
        dids.sort();
        dids.dedup();
        Ok(dids)
    }

    /// Don't show a character to others, whatever its player chooses.
    pub fn hide(&self, server: &str, did: &str, id: u32, moderator: &str) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO hidden (server, did, id, moderator, at) VALUES (?1, ?2, ?3, ?4, ?5)";
        let row = (server, did, id, moderator, now()?);
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// Undo `hide`.
    pub fn show(&self, server: &str, did: &str, id: u32) -> Result<()> {
        let sql = "DELETE FROM hidden WHERE server = ?1 AND did = ?2 AND id = ?3";
        lock(&self.database).execute(sql, (server, did, id))?;
        Ok(())
    }

    /// The last ones first.
    pub fn hidden(&self) -> Result<Vec<Hidden>> {
        let sql = "SELECT server, did, id, moderator, (SELECT name FROM characters WHERE server = hidden.server AND did = hidden.did AND id = hidden.id AND place = 'public' AND name <> '') FROM hidden WHERE at >= coalesce((SELECT since FROM reports WHERE server = hidden.server), 0) ORDER BY at DESC";
        let database = lock(&self.database);
        let mut query = database.prepare(sql)?;
        let found = query.query_map([], |row| {
            Ok(Hidden {
                server: row.get(0)?,
                did: row.get(1)?,
                id: row.get(2)?,
                by: row.get(3)?,
                name: row.get(4)?,
            })
        })?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    /// What a server told last.
    pub fn report(&self, server: &str) -> Result<Option<Report>> {
        let sql = "SELECT since, accounts, snapshot FROM reports WHERE server = ?1";
        let database = lock(&self.database);
        let found = database.query_row(sql, [server], |row| {
            let columns: (i64, Option<i64>, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok(columns)
        });
        let Some((since, accounts, snapshot)) = found.optional()? else {
            return Ok(None);
        };
        Ok(Some(Report {
            since: since.try_into()?,
            accounts: accounts.map(TryInto::try_into).transpose()?,
            snapshot: snapshot.try_into()?,
        }))
    }

    /// Keep a report, unless there's a newer one.
    pub fn save_report(&self, server: &str, report: &Report) -> Result<()> {
        let sql = "INSERT INTO reports (server, since, accounts, snapshot) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (server) DO UPDATE SET since = excluded.since, accounts = excluded.accounts, snapshot = excluded.snapshot WHERE excluded.snapshot > snapshot";
        let accounts = report.accounts.map(i64::try_from).transpose()?;
        let row = (
            server,
            i64::try_from(report.since)?,
            accounts,
            i64::try_from(report.snapshot)?,
        );
        lock(&self.database).execute(sql, row)?;
        Ok(())
    }

    /// The newest public one with this name, in any case, and whose it is.
    pub fn find(&self, server: &str, name: &str) -> Result<Option<(String, Character)>> {
        let wanted = format!("{} AND name = ?2 ORDER BY snapshot DESC LIMIT 1", public());
        Ok(self.select(&wanted, (server, name))?.pop())
    }

    pub fn count_public(&self, server: &str) -> Result<u32> {
        let sql = format!("SELECT count(*) FROM characters WHERE {}", public());
        Ok(lock(&self.database).query_row(&sql, [server], |row| row.get(0))?)
    }

    /// The names and levels of the public ones with the highest levels.
    pub fn list_public(&self, server: &str, most: u32) -> Result<Vec<(String, u32)>> {
        let sql = format!(
            "SELECT name, json_extract(record, '$.level') AS level FROM characters WHERE {} ORDER BY level DESC, name LIMIT ?2",
            public()
        );
        let database = lock(&self.database);
        let mut query = database.prepare(&sql)?;
        let found = query.query_map((server, most), |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    fn select(&self, wanted: &str, values: impl Params) -> Result<Vec<(String, Character)>> {
        let sql = format!(
            "SELECT did, server, id, name, snapshot, record, place, is_saved, is_public, is_private, {IS_OLD} AS is_old, {IS_HIDDEN} AS is_hidden FROM characters WHERE {wanted}"
        );
        let database = lock(&self.database);
        let mut query = database.prepare(&sql)?;
        let mut rows = query.query(values)?;
        let mut found = vec![];
        while let Some(row) = rows.next()? {
            let [record, place]: [String; 2] = [row.get(5)?, row.get(6)?];
            let mut traces = vec![];
            for (column, place) in [(8, Place::Public), (9, Place::Private)] {
                if row.get(column)? {
                    traces.push(place);
                }
            }
            let character = Character {
                server: row.get(1)?,
                id: row.get(2)?,
                name: row.get(3)?,
                snapshot: row.get::<_, i64>(4)?.try_into()?,
                record: if record.is_empty() {
                    None
                } else {
                    Some(serde_json::from_str(&record)?)
                },
                place: Place::from_name(&place).context("no such place")?,
                is_saved: row.get(7)?,
                traces,
                is_old: row.get(10)?,
                is_hidden: row.get(11)?,
            };
            found.push((row.get(0)?, character));
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_list_that_is_cut_has_the_highest_levels() {
        let characters = Characters::in_memory().unwrap();
        for (id, level) in [(1, 5), (2, 80), (3, 30)] {
            let character = Character {
                server: "here".into(),
                id,
                name: format!("Bob {id}"),
                snapshot: 1,
                record: Some(json!({"level": level})),
                place: Place::Public,
                is_saved: true,
                traces: vec![Place::Public],
                is_old: false,
                is_hidden: false,
            };
            characters.save("did:web:bob", &character).unwrap();
        }
        let listed = characters.list_public("here", 2).unwrap();
        assert_eq!(listed, [("Bob 2".into(), 80), ("Bob 3".into(), 30)]);
        assert_eq!(characters.count_public("here").unwrap(), 3);
    }

    #[test]
    fn a_file_from_an_older_version_starts_over_once() {
        let dir = std::env::temp_dir().join(format!("sign-in-characters-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("characters.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE grants (did TEXT PRIMARY KEY, refresh_token TEXT NOT NULL, dpop_key TEXT NOT NULL);
             CREATE TABLE characters (server TEXT NOT NULL, did TEXT NOT NULL, id INTEGER NOT NULL, name TEXT NOT NULL COLLATE NOCASE, snapshot INTEGER NOT NULL, address TEXT NOT NULL, sheet TEXT NOT NULL, PRIMARY KEY (server, did, id));",
        )
        .unwrap();
        drop(old);
        let grant = Grant {
            refresh_token: "a".into(),
            dpop_key: "key".into(),
            private: true,
        };
        let characters = Characters::open(&path).unwrap();
        assert!(characters.of("did:web:bob").unwrap().is_empty());
        characters.allow("did:web:bob", &grant).unwrap();
        let characters = Characters::open(&path).unwrap();
        let found = characters.grant("did:web:bob").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(found == Some(grant));
    }
}
