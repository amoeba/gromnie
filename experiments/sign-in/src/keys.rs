//! The service's private keys. It makes them itself, so that they're nowhere else.

use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

use anyhow::{Context, Result, anyhow};
use atproto_identity::key::{KeyData, KeyType, generate_key, identify_key};
use gromnie_server_core::tickets::TicketKey;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Stored {
    /// Proves to a player's provider that it's this service that asks.
    client: String,
    /// Signs tickets. Whoever has it can log in to every linked account of every server.
    tickets: String,
}

pub struct Keys {
    pub client: KeyData,
    pub tickets: TicketKey,
}

impl Keys {
    /// Read them, or make them if there's no such file.
    pub fn open(path: &Path) -> Result<Self> {
        if !path.exists() {
            let tickets = TicketKey::generate().map_err(|err| anyhow!(err))?;
            let stored = Stored {
                client: generate_key(KeyType::P256Private)?.to_string(),
                tickets: tickets.secret(),
            };
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .and_then(|mut file| file.write_all(&serde_json::to_vec(&stored)?))
                .with_context(|| format!("couldn't write {}", path.display()))?;
        }
        let text = fs::read(path).with_context(|| format!("couldn't read {}", path.display()))?;
        // The error could quote a key.
        let stored: Stored =
            serde_json::from_slice(&text).map_err(|_| anyhow!("the keys are damaged"))?;
        Ok(Self {
            client: identify_key(&stored.client).map_err(|_| anyhow!("a key is damaged"))?,
            tickets: TicketKey::from_secret(&stored.tickets).map_err(|err| anyhow!(err))?,
        })
    }
}
