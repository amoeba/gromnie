//! Makes the server's keys if there are none, and writes its public files.
//!
//! Usage: `setup DIRECTORY`

use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf};

use anyhow::{Context, Result};
use gromnie_atproto_experiment::server::Server;

fn main() -> Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .context("usage: setup DIRECTORY")?;
    let dir = PathBuf::from(dir);

    let path = Server::path()?;
    if !path.exists() {
        fs::create_dir_all(path.parent().context("no folder")?)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(&serde_json::to_vec(&Server::generate()?)?)?;
        println!("Made new keys in {}", path.display());
    }

    for (name, content) in Server::load()?.public_files()? {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().context("no folder")?)?;
        fs::write(&file, serde_json::to_vec_pretty(&content)?)?;
        println!("Wrote {}", file.display());
    }
    Ok(())
}
