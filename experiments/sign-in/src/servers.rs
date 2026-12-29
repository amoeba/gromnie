//! The game servers that players can get tickets for.

use std::collections::HashSet;

use anyhow::{Result, ensure};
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
}

pub fn read(json: &str) -> Result<Vec<Server>> {
    let servers: Vec<Server> = serde_json::from_str(json)?;
    let mut ids = HashSet::new();
    for server in &servers {
        ensure!(
            (1..=255).contains(&server.id.len()),
            "a server needs an id of 1 to 255 bytes"
        );
        ensure!(ids.insert(&server.id), "two servers are {:?}", server.id);
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_right() {
        assert!(!read(include_str!("../servers.json")).unwrap().is_empty());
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
