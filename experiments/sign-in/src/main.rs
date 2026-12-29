use std::{env, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use gromnie_sign_in::{
    App,
    characters::Characters,
    keys::Keys,
    logins::Logins,
    moderation,
    oauth::Atproto,
    registering::MAX_CHALLENGES,
    router,
    servers::{self, Servers},
    sessions::Sessions,
};
use tokio::{net::TcpListener, signal::unix, sync::Semaphore};

#[tokio::main]
async fn main() -> Result<()> {
    let host = env::var("PUBLIC_HOST").context("PUBLIC_HOST isn't set")?;
    let port = env::var("PORT").unwrap_or_else(|_| "5000".into());
    let data = PathBuf::from(env::var_os("DATA_DIR").context("DATA_DIR isn't set")?);

    let servers = servers::read(include_str!("../servers.json"))?;
    let servers = Servers::open(&data.join("servers.db"), servers)?;
    let args: Vec<_> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {}
        // The service can be running.
        ["remove-server", id] => {
            ensure!(servers.remove(id)?, "there's no server with the ID {id}");
            println!("removed {id}");
            return Ok(());
        }
        _ => bail!("usage: gromnie-sign-in [remove-server ID]"),
    }

    let keys = Keys::open(&data.join("keys.json"))?;
    println!("the public key for tickets is {}", keys.tickets.public());
    let sign_in = Atproto::new(&host, keys.client)?;
    let moderators = moderation::read(&env::var("MODERATORS").unwrap_or_default())?;
    let app = App {
        metadata: sign_in.metadata()?,
        sign_in,
        host,
        servers,
        allow_private: env::var_os("ALLOW_PRIVATE_SERVERS").is_some(),
        challenges: Semaphore::new(MAX_CHALLENGES),
        ticket_key: keys.tickets,
        logins: Logins::default(),
        sessions: Sessions::open(&data.join("sessions.db"))?,
        visits: Sessions::open(&data.join("visits.db"))?,
        characters: Characters::open(&data.join("characters.db"))?,
        moderators,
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
