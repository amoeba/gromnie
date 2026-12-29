//! Who has signed in on which launcher, so that it can get tickets without the browser, or in
//! which browser.
//!
//! This keeps the DID, a hash of what the launcher has, and when it was last used. Nothing
//! here lets anyone do anything with the player's identity elsewhere.

use std::{
    fs::File,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use base64ct::{Base64UrlUnpadded, Encoding};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

/// How long a session lasts after it was last used.
pub const UNUSED_DAYS: u64 = 90;

pub struct Sessions(Mutex<Connection>);

fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token).to_vec()
}

/// Open a database that only this service can read. Who plays is nobody else's business.
pub(crate) fn open_private(path: &Path) -> Result<Connection> {
    let mut options = File::options();
    options.append(true).create(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .with_context(|| format!("couldn't open {}", path.display()))?;
    Ok(Connection::open(path)?)
}

/// In seconds since 1970.
pub(crate) fn now() -> Result<i64> {
    Ok(SystemTime::UNIX_EPOCH.elapsed()?.as_secs().try_into()?)
}

fn oldest(now: i64) -> i64 {
    now - UNUSED_DAYS as i64 * 24 * 60 * 60
}

impl Sessions {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(open_private(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(database: Connection) -> Result<Self> {
        // While it's deployed, the old and the new service have it open.
        database.busy_timeout(Duration::from_secs(5))?;
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (hash BLOB PRIMARY KEY, did TEXT NOT NULL, used_at INTEGER NOT NULL);",
        )?;
        Ok(Self(Mutex::new(database)))
    }

    /// Nothing in here can be left half done by a panic.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns what the launcher shows to use the session.
    pub fn start(&self, did: &str) -> Result<String> {
        self.start_at(did, now()?)
    }

    fn start_at(&self, did: &str, now: i64) -> Result<String> {
        let token = Base64UrlUnpadded::encode_string(&rand::random::<[u8; 32]>());
        let database = self.lock();
        let old = "DELETE FROM sessions WHERE used_at < ?1";
        database.execute(old, [oldest(now)])?;
        let new = "INSERT INTO sessions (hash, did, used_at) VALUES (?1, ?2, ?3)";
        database.execute(new, (hash(&token), did, now))?;
        Ok(token)
    }

    /// Returns whose session it is, if there's one, which then lasts longer.
    pub fn find(&self, token: &str) -> Result<Option<String>> {
        self.find_at(token, now()?)
    }

    fn find_at(&self, token: &str, now: i64) -> Result<Option<String>> {
        let sql =
            "UPDATE sessions SET used_at = ?2 WHERE hash = ?1 AND used_at >= ?3 RETURNING did";
        let database = self.lock();
        let found = database.query_row(sql, (hash(token), now, oldest(now)), |row| row.get(0));
        Ok(found.optional()?)
    }

    pub fn end(&self, token: &str) -> Result<()> {
        let sql = "DELETE FROM sessions WHERE hash = ?1";
        self.lock().execute(sql, [hash(token)])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60;

    #[test]
    fn sessions_end_if_nobody_uses_them() {
        let sessions = Sessions::in_memory().unwrap();
        let bob = sessions.start_at("did:web:bob", 0).unwrap();
        let ann = sessions.start_at("did:web:ann", 0).unwrap();
        let who = |token: &str, day| sessions.find_at(token, day * DAY).unwrap();
        assert_eq!(who(&bob, 90).as_deref(), Some("did:web:bob"));
        assert_eq!(who(&ann, 91), None);
        assert_eq!(who(&bob, 180).as_deref(), Some("did:web:bob"));
        assert_eq!(who("guess", 0), None);

        sessions.start_at("did:web:eve", 180 * DAY).unwrap();
        let count = "SELECT count(*) FROM sessions";
        let count: u32 = sessions
            .lock()
            .query_row(count, [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2, "ann's is gone");
    }

    #[test]
    fn sessions_survive_a_restart_but_not_a_logout() {
        let dir = std::env::temp_dir().join(format!("sign-in-sessions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sessions.db");
        let token = Sessions::open(&path).unwrap().start("did:web:bob").unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let file = std::fs::read(&path).unwrap();
        let is_in_file = file
            .windows(token.len())
            .any(|part| part == token.as_bytes());
        assert!(!is_in_file, "only its hash");

        let sessions = Sessions::open(&path).unwrap();
        assert_eq!(
            sessions.find(&token).unwrap().as_deref(),
            Some("did:web:bob")
        );
        sessions.end(&token).unwrap();
        assert_eq!(sessions.find(&token).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
