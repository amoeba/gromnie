//! The game servers that players can get tickets for.
//!
//! Anyone can add theirs. Its key is who it is: only whoever has that can change what's
//! listed, or send sheets. A new one also has to show that it's at its address, see
//! `reach`.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use gromnie_server_sheets::{PublicKey, Registration};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::sessions::open_private;

const MAX_NAME: usize = 60;
/// 80 random bits, so that nobody gets one that another has.
const ID_LENGTH: usize = 16;
const ID_LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// The last part of its DID. It never changes.
    pub id: String,
    /// What players call it.
    pub name: String,
    pub host: String,
    pub port: u16,
    /// The public key of the character sheets that it sends. Without
    /// one, this site takes none. Launchers don't need it.
    #[serde(default, skip_serializing)]
    pub record_key: Option<String>,
    /// Whether it's in the list that comes with this program. Those have their ID in tickets,
    /// and the others their DID.
    #[serde(default, skip)]
    pub is_built_in: bool,
}

impl Server {
    /// The key, if it has one that makes sense.
    pub fn public_key(&self) -> Option<PublicKey> {
        PublicKey::parse(self.record_key.as_deref()?).ok()
    }

    /// The server's DID, which this site hosts at `host`.
    pub fn did(&self, host: &str) -> String {
        did(host, &self.id)
    }

    /// Whether it has an address.
    fn is_listed(&self) -> bool {
        !self.host.is_empty()
    }

    /// What tickets call it. A ticket only counts there.
    pub fn ticket_name(&self, host: &str) -> String {
        if self.is_built_in {
            self.id.clone()
        } else {
            self.did(host)
        }
    }
}

/// The DID of the server with this ID, also if it isn't listed anymore.
pub fn did(host: &str, id: &str) -> String {
    format!("did:web:{host}:servers:{id}")
}

pub fn read(json: &str) -> Result<Vec<Server>> {
    let mut servers: Vec<Server> = serde_json::from_str(json)?;
    let mut ids = HashSet::new();
    for server in &servers {
        ensure!(
            (1..=255).contains(&server.id.len()),
            "a server needs an id of 1 to 255 bytes"
        );
        if let Some(key) = &server.record_key {
            PublicKey::parse(key).map_err(|err| anyhow!(err))?;
            // It's part of a DID and of the names of records.
            let allowed = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
            ensure!(
                server.id.chars().all(allowed),
                "the id of a server with sheets can only have letters, digits, dots and dashes"
            );
        }
        ensure!(ids.insert(&server.id), "two servers are {:?}", server.id);
    }
    for server in &mut servers {
        server.is_built_in = true;
    }
    Ok(servers)
}

/// Why a registration doesn't count.
#[derive(Debug)]
pub enum Refused {
    /// What to tell the operator.
    Because(String),
    Broken(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Refused {
    fn from(err: E) -> Self {
        Self::Broken(err.into())
    }
}

fn because<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::Because(why.into()))
}

/// Names that differ only by case or spaces are the same.
fn same_name(name: &str) -> String {
    let words: Vec<_> = name.split_whitespace().map(str::to_lowercase).collect();
    words.join(" ")
}

/// Tidy a registration up, or say why it makes no sense.
pub fn check(registration: Registration) -> Result<Registration, Refused> {
    let words: Vec<_> = registration.name.split_whitespace().collect();
    let name = words.join(" ");
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(is_invisible) {
        return because(format!("the name needs 1 to {MAX_NAME} visible characters"));
    }
    let host = registration.host.trim_end_matches('.').to_ascii_lowercase();
    let is_label = |label: &str| {
        let allowed = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
        (1..=63).contains(&label.len())
            && label.bytes().all(allowed)
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let last = host.rsplit('.').next().unwrap_or_default();
    // Clients only know IPv4. Without this, 127.1 would be an address too.
    let is_number = last.bytes().all(|c| c.is_ascii_digit());
    let is_address = host.parse::<std::net::Ipv4Addr>().is_ok();
    if host.len() > 253
        || !host.contains('.')
        || !host.split('.').all(is_label)
        || (is_number && !is_address)
    {
        return because(
            "the address has to be a name such as play.example.org, or an IPv4 address",
        );
    }
    // The next one is for the world.
    if !(1..u16::MAX).contains(&registration.port) {
        return because("the port has to be between 1 and 65534");
    }
    Ok(Registration {
        name,
        host,
        ..registration
    })
}

/// Those can make a name look like another, or like nothing.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            u32::from(c),
            0xad | 0x34f
                | 0x61c
                | 0x115f
                | 0x1160
                | 0x17b4
                | 0x17b5
                | 0x180b..=0x180f
                | 0x200b..=0x200f
                | 0x202a..=0x202e
                | 0x2060..=0x206f
                | 0x3164
                | 0xfe00..=0xfe0f
                | 0xfeff
                | 0xffa0
                | 0xfff0..=0xfffb
                | 0xe0000..=0xe0fff
        )
}

fn random_id() -> String {
    let bytes = rand::random::<[u8; ID_LENGTH]>();
    let letters = bytes.map(|it| char::from(ID_LETTERS[usize::from(it) % ID_LETTERS.len()]));
    letters.into_iter().collect()
}

/// All servers that are listed.
pub struct Servers {
    built_in: Vec<Server>,
    database: Mutex<Connection>,
}

/// The address is NULL if another server has it now.
const COLUMNS: &str = "id, name, COALESCE(host, ''), COALESCE(port, 0), key";

fn read_row(row: &Row) -> rusqlite::Result<Server> {
    Ok(Server {
        id: row.get(0)?,
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        record_key: Some(row.get(4)?),
        is_built_in: false,
    })
}

impl Servers {
    pub fn open(path: &Path, built_in: Vec<Server>) -> Result<Self> {
        Self::with(open_private(path)?, built_in)
    }

    pub fn in_memory(built_in: Vec<Server>) -> Result<Self> {
        Self::with(Connection::open_in_memory()?, built_in)
    }

    fn with(database: Connection, built_in: Vec<Server>) -> Result<Self> {
        // While it's deployed, the old and the new service have it open.
        database.busy_timeout(Duration::from_secs(5))?;
        // Unlike the other files, nobody can make this one again: it says who has which DID.
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS servers (id TEXT PRIMARY KEY, name TEXT NOT NULL, same_name TEXT UNIQUE, host TEXT, port INTEGER, key TEXT NOT NULL UNIQUE, snapshot INTEGER NOT NULL, UNIQUE (host, port));
            CREATE TABLE IF NOT EXISTS players (server TEXT NOT NULL, did TEXT NOT NULL, PRIMARY KEY (server, did)) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS hidden (id TEXT PRIMARY KEY, moderator TEXT NOT NULL);",
        )?;
        Ok(Self {
            built_in,
            database: Mutex::new(database),
        })
    }

    /// Nothing in here can be left half done by a panic.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.database.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those that come with this program, and then the others by name.
    pub fn all(&self) -> Result<Vec<Server>> {
        let mut all = self.all_even_unlisted()?;
        all.retain(Server::is_listed);
        Ok(all)
    }

    /// Also those whose address another server has now.
    pub fn all_even_unlisted(&self) -> Result<Vec<Server>> {
        let database = self.lock();
        let sql = format!("SELECT {COLUMNS} FROM servers ORDER BY same_name");
        let mut query = database.prepare(&sql)?;
        let found = query.query_map([], read_row)?;
        let mut all = self.built_in.clone();
        all.extend(found.collect::<Result<Vec<_>, _>>()?);
        Ok(all)
    }

    /// Those that everyone can see on this site.
    pub fn all_shown(&self) -> Result<Vec<Server>> {
        let hidden = self.hidden()?;
        let mut all = self.all()?;
        all.retain(|it| !hidden.contains_key(&it.id));
        Ok(all)
    }

    pub fn find_shown(&self, id: &str) -> Result<Option<Server>> {
        let hidden = self.hidden()?;
        Ok(self.find(id)?.filter(|it| !hidden.contains_key(&it.id)))
    }

    /// Don't show a server on this site, also if it registers again. Its players can still get
    /// tickets.
    pub fn hide(&self, id: &str, moderator: &str) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO hidden (id, moderator) VALUES (?1, ?2)";
        self.lock().execute(sql, [id, moderator])?;
        Ok(())
    }

    /// Undo `hide`.
    pub fn show(&self, id: &str) -> Result<()> {
        self.lock()
            .execute("DELETE FROM hidden WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The IDs of hidden servers, and the DIDs of the moderators who hid them.
    pub fn hidden(&self) -> Result<HashMap<String, String>> {
        let database = self.lock();
        let mut query = database.prepare("SELECT id, moderator FROM hidden")?;
        let found = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    pub fn find(&self, id: &str) -> Result<Option<Server>> {
        let found = self.find_even_unlisted(id)?;
        Ok(found.filter(Server::is_listed))
    }

    /// Also finds one whose address another server has now. It's still the same if it registers
    /// again, but until then, only what it signed before counts.
    pub fn find_even_unlisted(&self, id: &str) -> Result<Option<Server>> {
        if let Some(server) = self.built_in.iter().find(|it| it.id == id) {
            return Ok(Some(server.clone()));
        }
        let sql = format!("SELECT {COLUMNS} FROM servers WHERE id = ?1");
        Ok(self.lock().query_row(&sql, [id], read_row).optional()?)
    }

    /// The one with this DID.
    pub fn find_did(&self, host: &str, wanted: &str) -> Result<Option<Server>> {
        match wanted.strip_prefix(&did(host, "")) {
            Some(id) => self.find(id),
            None => Ok(None),
        }
    }

    /// The one that a player means: by its ID, DID or address. The port can be left out if
    /// there's only one server at the host. Fails with what to tell them.
    pub fn find_typed(&self, host: &str, typed: &str) -> Result<Result<Server, &'static str>> {
        if let Some(server) = self.find(typed)? {
            return Ok(Ok(server));
        }
        if let Some(server) = self.find_did(host, typed)? {
            return Ok(Ok(server));
        }
        let typed = typed.to_ascii_lowercase();
        let mut found = self.all()?;
        found.retain(|it| it.host == typed || format!("{}:{}", it.host, it.port) == typed);
        let more = found.len() > 1;
        Ok(match found.pop() {
            Some(_) if more => Err("there are several servers there, so add the port"),
            Some(server) => Ok(server),
            None => Err("this site doesn't know that server"),
        })
    }

    /// Remember that someone wants to play there.
    pub fn add_player(&self, server: &Server, did: &str) -> Result<()> {
        let sql = "INSERT OR IGNORE INTO players VALUES (?1, ?2)";
        self.lock().execute(sql, [&server.id, did])?;
        Ok(())
    }

    /// Whether someone wanted to play there. The servers that come with this program are
    /// trusted to say so themselves.
    pub fn has_player(&self, server: &Server, did: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM players WHERE server = ?1 AND did = ?2";
        Ok(server.is_built_in || self.lock().prepare(sql)?.exists([&server.id, did])?)
    }

    /// Whether `key` could be registered like this, and whether it has to show that it's at
    /// this address. Changes nothing.
    pub fn needs_challenge(
        &self,
        registration: &Registration,
        key: &PublicKey,
    ) -> Result<bool, Refused> {
        let name = same_name(&registration.name);
        let is_there = |host: &str, port| host == registration.host && port == registration.port;
        for it in &self.built_in {
            if same_name(&it.name) == name || is_there(&it.host, it.port) {
                return because("another server has that name or address");
            }
        }
        let key = key.to_string();
        let database = self.lock();
        let sql = "SELECT host, port, snapshot FROM servers WHERE key = ?1";
        let known = database.query_row(sql, [&key], |row| {
            let columns: (Option<String>, Option<u16>, i64) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok(columns)
        });
        let known = known.optional()?;
        if let Some((_, _, snapshot)) = known
            && u64::try_from(snapshot)? >= registration.snapshot
        {
            return because("this site has a newer registration of this server");
        }
        // Whoever was at this address before isn't there anymore, if this one is.
        let sql = "SELECT 1 FROM servers WHERE same_name = ?1 AND key <> ?2 AND NOT (host = ?3 AND port = ?4)";
        let taken = (&name, &key, &registration.host, registration.port);
        if database.prepare(sql)?.exists(taken)? {
            return because("another server has that name");
        }
        Ok(match known {
            Some((Some(host), Some(port), _)) => !is_there(&host, port),
            _ => true,
        })
    }

    /// Add a server, or change it. `was_challenged` is whether it showed that it's at its
    /// address. Another server that had this address isn't listed anymore: its operator lost
    /// the key, or someone else has the address now.
    pub fn save(
        &self,
        registration: &Registration,
        key: &PublicKey,
        was_challenged: bool,
    ) -> Result<Server, Refused> {
        let key = key.to_string();
        let mut database = self.lock();
        let change = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Registration {
            name, host, port, ..
        } = registration;
        // Any of this can have changed since `needs_challenge`.
        let sql = "SELECT COALESCE(host = ?2 AND port = ?3, 0), snapshot < ?4 FROM servers WHERE key = ?1";
        let snapshot = i64::try_from(registration.snapshot)?;
        let known = change.query_row(sql, (&key, host, port, snapshot), |row| {
            let columns: (bool, bool) = (row.get(0)?, row.get(1)?);
            Ok(columns)
        });
        let (is_there, is_newer) = known.optional()?.unwrap_or((false, true));
        if !is_newer || !(is_there || was_challenged) {
            return because("this server was changed at the same time, try again");
        }
        let gone = "UPDATE servers SET same_name = NULL, host = NULL, port = NULL WHERE host = ?1 AND port = ?2 AND key <> ?3";
        change.execute(gone, (host, port, &key))?;
        let taken = "SELECT 1 FROM servers WHERE same_name = ?1 AND key <> ?2";
        if change.prepare(taken)?.exists((same_name(name), &key))? {
            return because("another server has that name");
        }
        let sql = format!(
            "INSERT INTO servers (id, name, same_name, host, port, key, snapshot) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (key) DO UPDATE SET name = excluded.name, same_name = excluded.same_name, host = excluded.host, port = excluded.port, snapshot = excluded.snapshot RETURNING {COLUMNS}"
        );
        let row = (
            random_id(),
            name,
            same_name(name),
            host,
            port,
            &key,
            snapshot,
        );
        let server = change.query_row(&sql, row, read_row)?;
        change.commit()?;
        Ok(server)
    }

    /// Take a server off the list, for the operator of this site. Returns whether it was
    /// there. It can register again, with another DID.
    pub fn remove(&self, id: &str) -> Result<bool> {
        let changed = self
            .lock()
            .execute("DELETE FROM servers WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use gromnie_server_sheets::Key;

    use super::*;

    #[test]
    fn the_list_is_right() {
        assert!(!read(include_str!("../servers.json")).unwrap().is_empty());
    }

    #[test]
    fn keys_and_their_servers_have_to_make_sense() {
        let key = Key::generate().unwrap().public().unwrap().to_string();
        let list = |id: &str, key: &str| {
            read(&format!(
                r#"[{{"id": "{id}", "name": "A", "host": "a", "port": 1, "record_key": "{key}"}}]"#
            ))
        };
        assert!(
            list("a.example.org", &key).unwrap()[0]
                .public_key()
                .is_some()
        );
        assert!(list("a.example.org", "zAbc").is_err());
        assert!(list("a/b", &key).is_err());
    }

    fn registration(name: &str, host: &str, port: u16) -> Registration {
        Registration {
            site: "https://site.example.org".into(),
            name: name.into(),
            host: host.into(),
            port,
            snapshot: 1,
        }
    }

    #[test]
    fn registrations_are_tidied_up_or_refused() {
        let good = check(registration("  Dere   Thaw ", "Play.Example.org.", 9000)).unwrap();
        assert_eq!(
            (&*good.name, &*good.host),
            ("Dere Thaw", "play.example.org")
        );
        assert!(check(registration("A", "203.0.113.9", 9000)).is_ok());
        let long = "a".repeat(MAX_NAME + 1);
        for (name, host, port) in [
            ("", "a.example.org", 9000),
            (&long, "a.example.org", 9000),
            ("A\u{200b}", "a.example.org", 9000),
            ("A\u{202e}B", "a.example.org", 9000),
            ("A", "localhost", 9000),
            ("A", "", 9000),
            ("A", "a..org", 9000),
            ("A", "a.example.org/b", 9000),
            ("A", "127.1", 9000),
            ("A", "2001:db8::1", 9000),
            ("A", "a.example.org", 0),
            ("A", "a.example.org", u16::MAX),
        ] {
            let checked = check(registration(name, host, port));
            assert!(
                matches!(checked, Err(Refused::Because(_))),
                "{name} {host} {port}"
            );
        }
    }

    /// While one server renamed itself, another showed that it has the address now.
    #[test]
    fn an_address_that_changed_hands_needs_a_challenge() {
        let servers = Servers::in_memory(Vec::new()).unwrap();
        let old = Key::generate().unwrap().public().unwrap();
        let new = Key::generate().unwrap().public().unwrap();
        let first = registration("A", "a.example.org", 9000);
        assert!(servers.save(&first, &old, false).is_err());
        servers.save(&first, &old, true).unwrap();
        let renamed = Registration {
            snapshot: 2,
            ..registration("B", "a.example.org", 9000)
        };
        assert!(!servers.needs_challenge(&renamed, &old).unwrap());
        servers.save(&first, &new, true).unwrap();
        assert!(servers.save(&renamed, &old, false).is_err());
        assert_eq!(servers.all().unwrap().len(), 1);
    }

    #[test]
    fn a_server_that_lost_its_address_is_still_itself() {
        let servers = Servers::in_memory(Vec::new()).unwrap();
        let old = Key::generate().unwrap().public().unwrap();
        let new = Key::generate().unwrap().public().unwrap();
        let first = registration("A", "a.example.org", 9000);
        let id = servers.save(&first, &old, true).unwrap().id;
        // The name is free too.
        assert_ne!(servers.save(&first, &new, true).unwrap().id, id);
        assert!(servers.find(&id).unwrap().is_none());
        // What it signed can still be checked.
        let known = servers.find_even_unlisted(&id).unwrap().unwrap();
        assert_eq!(known.record_key, Some(old.to_string()));

        let moved = Registration {
            snapshot: 2,
            ..registration("B", "b.example.org", 9000)
        };
        assert!(servers.needs_challenge(&moved, &old).unwrap());
        assert_eq!(servers.save(&moved, &old, true).unwrap().id, id);
        assert_eq!(servers.all().unwrap().len(), 2);
    }

    #[test]
    fn a_removed_server_is_gone() {
        let servers = Servers::in_memory(Vec::new()).unwrap();
        let key = Key::generate().unwrap().public().unwrap();
        let server = registration("A", "a.example.org", 9000);
        let id = servers.save(&server, &key, true).unwrap().id;
        assert!(servers.remove(&id).unwrap());
        assert!(!servers.remove(&id).unwrap());
        assert!(servers.find(&id).unwrap().is_none());
    }

    /// Or tickets for one would count on the other.
    #[test]
    fn no_two_servers_are_the_same() {
        let one = r#"{"id": "a", "name": "A", "host": "a", "port": 1}"#;
        assert!(read(&format!("[{one}]")).is_ok());
        assert!(read(&format!("[{one}, {one}]")).is_err());
        assert!(read(&format!("[{}]", one.replace(r#""a", "n"#, r#""", "n"#))).is_err());
    }
}
