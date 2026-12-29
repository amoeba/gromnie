//! The game servers that players can get tickets for.

use std::collections::HashSet;

use anyhow::{Result, anyhow, ensure};
use gromnie_server_sheets::PublicKey;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// What tickets call it, the same as its `--ticket-server`. A ticket only counts there.
    pub id: String,
    /// What players call it.
    pub name: String,
    pub host: String,
    pub port: u16,
    /// The public key of the character sheets that it sends, from `make-record-key`. Without
    /// one, this site takes none. Launchers don't need it.
    #[serde(default, skip_serializing)]
    pub record_key: Option<String>,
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
}

/// The DID of the server with this ID, also if it isn't listed anymore.
pub fn did(host: &str, id: &str) -> String {
    format!("did:web:{host}:servers:{id}")
}

pub fn read(json: &str) -> Result<Vec<Server>> {
    let servers: Vec<Server> = serde_json::from_str(json)?;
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
    Ok(servers)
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

    /// Or tickets for one would count on the other.
    #[test]
    fn no_two_servers_are_the_same() {
        let one = r#"{"id": "a", "name": "A", "host": "a", "port": 1}"#;
        assert!(read(&format!("[{one}]")).is_ok());
        assert!(read(&format!("[{one}, {one}]")).is_err());
        assert!(read(&format!("[{}]", one.replace(r#""a", "n"#, r#""", "n"#))).is_err());
    }
}
