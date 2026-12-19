//! Headless prototype client: connects to a gromnie-server worker over UDP,
//! walks through the login flow (account creation, listing characters,
//! entering the world), optionally creates a character, and optionally sends
//! a chat message and waits for the server's echo.
//!
//! Env vars:
//!   SERVER    - host:port of the server (default 127.0.0.1:9000)
//!   ACCOUNT   - account name (default testuser)
//!   PASSWORD  - password (default testpass)
//!   CHARACTER - character to auto-login as (default Hero)
//!   CREATE    - if set, create a new character with this name before entering
//!   CHAT      - if set, send this chat message after entering the world and
//!               wait for the server echo
//!   EMOTE     - if set, perform this emote after entering the world and
//!               wait for the server echo
//!   SOUL_EMOTE - if set, perform this soul emote after entering the world and
//!               wait for the server echo
//!   TELEPORT   - if set (pk_arena, pkl_arena, lifestone, house, mansion,
//!               marketplace), teleport and wait for the server's
//!               EffectsPlayerTeleport
//!   AFK        - if set (on|off), toggle the AFK state (server-side ack only)
//!   AFK_MESSAGE - if set, send an AFK message after the AFK toggle (ack only)

use std::process::ExitCode;
use std::time::Duration;

use gromnie_client::api::{GromnieClient, TeleportTarget};
use gromnie_client::client::ace_protocol::{
    AceCharGenConfig, AceCharGenResult, RawSkillAdvancementClass,
};
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};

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
    let create_name = std::env::var("CREATE").ok();
    let chat_text = std::env::var("CHAT").ok();
    let emote_text = std::env::var("EMOTE").ok();
    let soul_emote_text = std::env::var("SOUL_EMOTE").ok();
    let teleport_name = std::env::var("TELEPORT").ok();
    let afk_mode = std::env::var("AFK").ok();
    let afk_message = std::env::var("AFK_MESSAGE").ok();

    println!("Connecting to {server} ...");

    let mut builder = GromnieClient::builder()
        .with_server(&server)
        .with_account(&account, &password);

    // Auto-login is only enabled for the default (non-CREATE) flow.
    if create_name.is_none() {
        builder = builder.with_character(&character);
    }

    let client = match builder.connect().await {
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

    // Optional character-creation test: queue the creation request, then wait
    // for the server to re-send the roster containing the new character.
    let world_character = match &create_name {
        Some(name) => {
            let config = AceCharGenConfig {
                heritage: asheron_rs::enums::HeritageGroup::Aluvian,
                gender: asheron_rs::enums::Gender::Male,
                eyes_strip: 0,
                nose_strip: 0,
                mouth_strip: 0,
                hair_color: 0,
                eye_color: 0,
                hair_style: 0,
                headgear_style: 0,
                headgear_color: 0,
                shirt_style: 0,
                shirt_color: 0,
                trousers_style: 0,
                trousers_color: 0,
                footwear_style: 0,
                footwear_color: 0,
                skin_shade: 0,
                hair_shade: 0,
                headgear_shade: 0,
                shirt_shade: 0,
                trousers_shade: 0,
                tootwear_shade: 0,
                template_num: 1,
                strength: 10,
                endurance: 0,
                coordination: 0,
                quickness: 0,
                focus: 0,
                self_: 0,
                slot: 0,
                class_id: 0x14,
                skills: asheron_rs::types::PackableList {
                    count: 1,
                    list: vec![RawSkillAdvancementClass(2)],
                },
                name: name.clone(),
                start_area: 0,
                is_admin: 0,
                is_envoy: 0,
                validation: 0,
            };
            let char_gen = AceCharGenResult::from_generic(config);
            let mut events = client.subscribe();
            if let Err(e) = client.create_character_ace(char_gen) {
                eprintln!("failed to queue character creation: {e}");
                return ExitCode::FAILURE;
            }
            println!("Requested creation of character {name:?}");

            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            let mut found = false;
            loop {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                match events.recv().await {
                    Ok(ClientEvent::Protocol(ProtocolEvent::S2C(
                        S2CEvent::LoginCharacterSet { characters, .. },
                    ))) => {
                        if characters.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                            println!("SUCCESS: character {name:?} appears in the roster");
                            found = true;
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(e) => {
                        eprintln!("event stream closed: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            if !found {
                eprintln!("timed out waiting for new character {name:?} to appear in the roster");
                return ExitCode::FAILURE;
            }
            name.clone()
        }
        None => character.clone(),
    };

    // Enter the world as the requested character (auto-entered above if
    // CREATE is not set).
    if create_name.is_some() {
        if let Err(e) = client.enter_world(&world_character).await {
            eprintln!("failed to enter the world: {e}");
            return ExitCode::FAILURE;
        }
        println!(
            "Entered world as {:?} ({})",
            client.scene(),
            world_character
        );
    } else {
        // Wait for the auto-login to land in the world.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if matches!(client.scene(), gromnie_client::client::Scene::InWorld(_)) {
                println!("Entered world as {:?}", client.scene());
                break;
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

    // Optional chat echo test: send the message and wait for the server's echo.
    if let Some(text) = chat_text {
        let mut events = client.subscribe();
        if let Err(e) = client.say(&text).await {
            eprintln!("failed to send chat: {e}");
            return ExitCode::FAILURE;
        }
        println!("Sent chat: {text:?}");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() >= deadline {
                eprintln!("timed out waiting for chat echo");
                return ExitCode::FAILURE;
            }
            match events.recv().await {
                Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSpeech {
                    message,
                    ..
                }))) if message == text => {
                    println!("SUCCESS: chat echo received: {message:?}");
                    break;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => {
                    eprintln!("event stream closed: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // Optional emote test: perform the emote and wait for the server echo.
    if let Some(text) = emote_text {
        let mut events = client.subscribe();
        if let Err(e) = client.emote(&text).await {
            eprintln!("failed to send emote: {e}");
            return ExitCode::FAILURE;
        }
        println!("Sent emote: {text:?}");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() >= deadline {
                eprintln!("timed out waiting for emote echo");
                return ExitCode::FAILURE;
            }
            match events.recv().await {
                Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearEmote {
                    message,
                    ..
                }))) if message == text => {
                    println!("SUCCESS: emote echo received: {message:?}");
                    return ExitCode::SUCCESS;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => {
                    eprintln!("event stream closed: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // Optional soul emote test: perform the soul emote and wait for echo.
    if let Some(text) = soul_emote_text {
        let mut events = client.subscribe();
        if let Err(e) = client.soul_emote(&text).await {
            eprintln!("failed to send soul emote: {e}");
            return ExitCode::FAILURE;
        }
        println!("Sent soul emote: {text:?}");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() >= deadline {
                eprintln!("timed out waiting for soul emote echo");
                return ExitCode::FAILURE;
            }
            match events.recv().await {
                Ok(ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSoulEmote {
                    message,
                    ..
                }))) if message == text => {
                    println!("SUCCESS: soul emote echo received: {message:?}");
                    return ExitCode::SUCCESS;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => {
                    eprintln!("event stream closed: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // Optional teleport test: teleport and wait for the EffectsPlayerTeleport echo.
    if let Some(name) = teleport_name {
        let target = match name.to_lowercase().as_str() {
            "pk_arena" | "pkarena" => TeleportTarget::PKArena,
            "pkl_arena" | "pklarena" => TeleportTarget::PKLArena,
            "lifestone" => TeleportTarget::Lifestone,
            "house" => TeleportTarget::House,
            "mansion" => TeleportTarget::Mansion,
            "marketplace" => TeleportTarget::Marketplace,
            other => {
                eprintln!("unknown TELEPORT target: {other:?}");
                return ExitCode::FAILURE;
            }
        };
        let mut events = client.subscribe();
        if let Err(e) = client.teleport_to(target).await {
            eprintln!("failed to send teleport: {e}");
            return ExitCode::FAILURE;
        }
        println!("Sent teleport: {}", name);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() >= deadline {
                eprintln!("timed out waiting for EffectsPlayerTeleport");
                return ExitCode::FAILURE;
            }
            match events.recv().await {
                Ok(ClientEvent::Protocol(ProtocolEvent::S2C(
                    S2CEvent::EffectsPlayerTeleport {
                        object_teleport_sequence,
                    },
                ))) => {
                    println!(
                        "SUCCESS: teleport acknowledged (sequence {object_teleport_sequence})"
                    );
                    return ExitCode::SUCCESS;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => {
                    eprintln!("event stream closed: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // Optional AFK test: toggle AFK state. No reply is expected; success is
    // sending the message without error (the server logs the ack).
    if let Some(mode) = afk_mode {
        let on = matches!(mode.to_lowercase().as_str(), "on" | "true" | "1" | "yes");
        if let Err(e) = client.set_afk_mode(on).await {
            eprintln!("failed to send AFK state: {e}");
            return ExitCode::FAILURE;
        }
        println!("Sent AFK mode: {}", if on { "on" } else { "off" });
        if let Some(msg) = afk_message {
            if let Err(e) = client.set_afk_message(&msg).await {
                eprintln!("failed to send AFK message: {e}");
                return ExitCode::FAILURE;
            }
            println!("Sent AFK message: {msg:?}");
        }
        // Give the server a moment to process; no reply is awaited.
        tokio::time::sleep(Duration::from_millis(500)).await;
        println!("SUCCESS: AFK state sent (server ack logged)");
        return ExitCode::SUCCESS;
    }

    println!("SUCCESS: connected to worker, listed characters, and entered the world");
    ExitCode::SUCCESS
}
