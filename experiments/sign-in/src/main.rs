use std::{collections::HashSet, env, path::PathBuf};

use anyhow::{Context, Result};
use gromnie_sign_in::{
    App, characters::Characters, keys::Keys, logins::Logins, oauth::Atproto, router, servers,
    sessions::Sessions,
};
use tokio::{net::TcpListener, signal::unix};

#[tokio::main]
async fn main() -> Result<()> {
    let host = env::var("PUBLIC_HOST").context("PUBLIC_HOST isn't set")?;
    let port = env::var("PORT").unwrap_or_else(|_| "5000".into());
    let data = PathBuf::from(env::var_os("DATA_DIR").context("DATA_DIR isn't set")?);

    let keys = Keys::open(&data.join("keys.json"))?;
    println!("the public key for tickets is {}", keys.tickets.public());
    let testers = env::var("TESTERS").unwrap_or_default();
    let testers: HashSet<_> = testers.split_whitespace().map(String::from).collect();
    let sign_in = Atproto::new(&host, keys.client, testers)?;
    let app = App {
        metadata: sign_in.metadata()?,
        sign_in,
        host,
        servers: servers::read(include_str!("../servers.json"))?,
        ticket_key: keys.tickets,
        logins: Logins::default(),
        sessions: Sessions::open(&data.join("sessions.db"))?,
        characters: Characters::open(&data.join("characters.db"))?,
    };

    let listener = TcpListener::bind(format!("0.0.0.0:{port}")).await?;
    let mut stop = unix::signal(unix::SignalKind::terminate())?;
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async move {
            stop.recv().await;
        })
        .await?;
    Ok(())
}
