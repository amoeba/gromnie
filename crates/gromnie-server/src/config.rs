//! What `gromnie-server setup` asked, so that `gromnie-server run` doesn't have to.

use std::net::IpAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "config.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Which of this computer's addresses to listen on. 0.0.0.0 is all of them.
    pub listen: IpAddr,
    /// The next port is for the world.
    pub port: u16,
    /// Whether the world starts over each time, and a site may hear that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_memory: bool,
    /// Where it's listed, if anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Listing>,
}

/// How a server is listed on a site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    /// Such as https://zefir.treestats.net.
    pub url: String,
    /// What players call the server.
    pub name: String,
    /// Where players find it, without the port.
    pub host: String,
    /// What the site calls the server, also in tickets. This never changes.
    pub did: String,
    /// The site signs tickets with this.
    pub ticket_key: String,
    /// Whether players can also log in with a password.
    pub passwords: bool,
    /// Whether the site hears how many accounts there are.
    pub count_accounts: bool,
}

impl Config {
    /// Nothing if nobody set the server up.
    pub fn load(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("couldn't read {}: {err}", path.display())),
        };
        let config = toml::from_str(&text);
        config.map_err(|err| format!("{} isn't right: {err}", path.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(FILE);
        let text = toml::to_string(self).map_err(|err| err.to_string())?;
        let text = format!("# From `gromnie-server setup`. Run that again to change this.\n{text}");
        // So that there's never half a file.
        let new = dir.join("config.toml.new");
        std::fs::write(&new, text)
            .and_then(|()| std::fs::rename(&new, &path))
            .map_err(|err| format!("couldn't write {}: {err}", path.display()))
    }
}
