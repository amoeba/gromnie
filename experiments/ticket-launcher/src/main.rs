//! Launches the real game client with a login ticket in place of a password.

use std::{io::IsTerminal, path::PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use libalembic::{
    command_line::Login,
    cork::find_cork,
    launcher::Launch,
    settings::{AlembicSettings, ServerInfo},
};

/// Launch the Asheron's Call client with a login ticket.
///
/// Uses the client, and its DLL such as Decal's, that's selected in alembic's settings.
#[derive(Parser)]
struct Args {
    /// The server's address
    #[arg(long)]
    host: String,

    /// The server's port
    #[arg(long, default_value_t = 9000)]
    port: u16,

    /// The account's name. The client doesn't log in without one
    #[arg(long, allow_hyphen_values = true)]
    account: String,

    /// The ticket. Without this, it's read from standard input, which keeps it out of your
    /// shell's history
    #[arg(long, allow_hyphen_values = true)]
    ticket: Option<String>,

    /// Another client from alembic's settings, by name
    #[arg(long)]
    client: Option<String>,

    /// The cork.exe to launch the client with. By default it's the one beside this program,
    /// or else the first one on the PATH
    #[arg(long)]
    cork: Option<PathBuf>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let cork = match args.cork {
        Some(cork) => cork,
        None => find_cork().ok().or_else(cork_on_path).context(
            "There's no cork.exe beside this program or on the PATH. Install alembic, which \
             comes with it, or say where it is with --cork",
        )?,
    };
    let mut settings = AlembicSettings::new();
    settings
        .load()
        .context("Couldn't read alembic's settings")?;
    let index = choose(&settings, args.client.as_deref())?;
    let ticket = match args.ticket {
        Some(ticket) => ticket,
        None => read_ticket()?,
    };

    let pid = Launch {
        cork: &cork,
        client: &settings.clients[index],
        server: &ServerInfo {
            name: args.host.clone(),
            hostname: args.host,
            port: args.port.to_string(),
        },
        account: &args.account,
        login: Login::Ticket(&ticket),
        dll: settings.get_client_selected_dll(index),
    }
    .start()?;
    println!("Launched the client (process {pid}).");
    Ok(())
}

/// The index of the client to launch.
fn choose(settings: &AlembicSettings, name: Option<&str>) -> Result<usize> {
    let index = match name {
        Some(name) => settings
            .clients
            .iter()
            .position(|client| client.name() == name)
            .with_context(|| format!("alembic has no client named {name:?}"))?,
        None => settings
            .selected_client
            .context("No client is selected. Choose one with `alembic config client select`")?,
    };
    ensure!(
        index < settings.clients.len(),
        "The selected client is gone. Choose one with `alembic config client select`"
    );
    Ok(index)
}

/// The first line of standard input.
fn read_ticket() -> Result<String> {
    let input = std::io::stdin();
    if input.is_terminal() {
        eprint!("Ticket: ");
    }
    let mut ticket = String::new();
    input
        .read_line(&mut ticket)
        .context("Couldn't read the ticket")?;
    Ok(ticket.trim_end_matches(['\r', '\n']).into())
}

fn cork_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join("cork.exe"))
        .find(|cork| cork.is_file())
}
