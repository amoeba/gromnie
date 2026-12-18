//! Headless prototype client: connects to a gromnie-server worker over UDP
//! and walks through the login flow (account creation, listing characters,
//! entering the world).

use std::process::ExitCode;
use std::time::Duration;

use gromnie_client::api::GromnieClient;

#[tokio::main]
async fn main() -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    let server = std::env::var("SERVER").unwrap_or_else(|_| "127.0.0.1:9000".to_string());
    let account = std::env::var("ACCOUNT").unwrap_or_else(|_| "testuser".to_string());
    let password = std::env::var("PASSWORD").unwrap_or_else(|_| "testpass".to_string());
    let character = std::env::var("CHARACTER").unwrap_or_else(|_| "Hero".to_string());

    println!("Connecting to {server} ...");

    let client = match GromnieClient::builder()
        .with_server(&server)
        .with_account(&account, &password)
        .with_character(&character)
        .connect()
        .await
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("connect failed: {e}");
            return ExitCode::FAILURE;
        }
    };

    let characters = client.list_characters();
    println!("Logged in — characters on account {account:?}:");
    for c in &characters {
        println!("  - {} (ID: {})", c.name, c.character_id.0);
    }

    if characters.is_empty() {
        eprintln!("no characters available; cannot enter the world");
        return ExitCode::FAILURE;
    }

    // The client auto-enters the world after character selection; wait for it.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if matches!(client.scene(), gromnie_client::client::Scene::InWorld(_)) {
            let scene = client.scene();
            println!("Entered world as {:?}", scene);
            println!("SUCCESS: connected to worker, listed characters, and entered the world");
            return ExitCode::SUCCESS;
        }
        if std::time::Instant::now() >= deadline {
            eprintln!(
                "timed out waiting to enter the world (scene: {:?})",
                client.scene()
            );
            return ExitCode::FAILURE;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
