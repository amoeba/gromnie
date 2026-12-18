//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Implements just enough of the Asheron's Call login flow:
//!   LoginRequest -> ConnectRequest -> (DDD) -> DDDInterrogationMessage
//!   -> DDD_RESPONSE_UP_TO_DATE (client) -> LoginLoginCharacterSet
//!   -> LoginSendEnterWorldRequest (client) -> LoginCreatePlayer
//!
//! Accounts are auto-created on first login (any credentials accepted) in
//! per-isolate memory; no durable storage. One sentinel character is created
//! per account so the client can reach CharacterSelect and enter the world.

mod protocol;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use worker::{Context, Date, Env, Result, UdpSocket, event};

use asheron_rs::messages::s2c::{
    DDDInterrogationMessage, LoginCreatePlayer, LoginLoginCharacterSet,
};
use asheron_rs::types::{CharacterIdentity, ObjectId, PackableList};

use protocol::{
    FLAG_CONNECT_REQUEST, OPCODE_DDD_INTERROGATION, OPCODE_DDD_RESPONSE_UP_TO_DATE,
    OPCODE_LOGIN_CREATE_PLAYER, OPCODE_LOGIN_LOGIN_CHARACTER_SET,
    OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST,
};

#[derive(Clone)]
struct StoredCharacter {
    id: u32,
    name: String,
}

#[derive(Clone)]
struct StoredAccount {
    characters: Vec<StoredCharacter>,
}

static ACCOUNTS: OnceLock<Mutex<HashMap<String, StoredAccount>>> = OnceLock::new();

fn accounts() -> &'static Mutex<HashMap<String, StoredAccount>> {
    ACCOUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Auto-create an account on first login (any credentials accepted).
/// Returns a clone of the account (or the existing one).
#[allow(unused_variables)]
fn get_or_create_account(name: &str, password: &str) -> StoredAccount {
    let mut guard = accounts().lock().unwrap();
    guard
        .entry(name.to_string())
        .or_insert_with(|| StoredAccount {
            characters: vec![StoredCharacter {
                id: 1,
                name: "Hero".to_string(),
            }],
        })
        .clone()
}

fn existing_character_id(account_name: &str) -> Option<u32> {
    let guard = accounts().lock().unwrap();
    let account = guard.get(account_name)?;
    account.characters.first().map(|c| c.id)
}

fn server_time_seconds() -> f64 {
    Date::now().as_millis() as f64 / 1000.0
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    AwaitLogin,
    AwaitDDDResponse,
    AwaitEnterWorld,
    Done,
}

struct FlowState {
    server_sequence: u32,
    fragment_sequence: u32,
    cookie: u64,
    net_id: i32,
    table: u16,
    phase: Phase,
    account: Option<String>,
}

async fn send_packet_datagram(socket: &mut UdpSocket, bytes: &[u8]) -> Result<()> {
    socket.send(bytes).await?;
    Ok(())
}

async fn send_connect_request(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    server_time: f64,
) -> Result<()> {
    let payload = protocol::encode_connect_request(
        server_time,
        state.cookie,
        state.net_id,
        0x2a5f_35e1, // outgoing seed (stable, arbitrary)
        0x1e4d_9a2c, // incoming seed
        0,
    );
    let pkt = protocol::build_packet(
        state.server_sequence,
        FLAG_CONNECT_REQUEST,
        0,
        0,
        payload.len() as u16,
        state.table,
        &payload,
    );
    state.server_sequence += 1;
    send_packet_datagram(socket, &pkt).await
}

async fn send_ddd_interrogation(socket: &mut UdpSocket, state: &mut FlowState) -> Result<()> {
    let msg = DDDInterrogationMessage {
        servers_region: 0,
        name_rule_language: 0,
        product_id: 0,
        supported_languages: PackableList {
            count: 1,
            list: vec![0],
        },
    };
    let payload = protocol::encode_message(&msg);
    let pkt = protocol::build_blob_fragment_packet(
        state.server_sequence,
        state.table,
        0,
        state.net_id as u32,
        state.fragment_sequence,
        OPCODE_DDD_INTERROGATION,
        &payload,
    );
    state.server_sequence += 1;
    state.fragment_sequence += 1;
    send_packet_datagram(socket, &pkt).await
}

async fn send_login_character_set(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    account_name: &str,
) -> Result<()> {
    let account = get_or_create_account(account_name, "");
    let characters: Vec<CharacterIdentity> = account
        .characters
        .iter()
        .map(|c| CharacterIdentity {
            character_id: ObjectId(c.id),
            name: c.name.clone(),
            seconds_greyed_out: 0,
        })
        .collect();
    let num_allowed = 5u32;
    let msg = LoginLoginCharacterSet {
        status: 0,
        characters: PackableList {
            count: characters.len() as u32,
            list: characters,
        },
        deleted_characters: PackableList {
            count: 0,
            list: Vec::new(),
        },
        num_allowed_characters: num_allowed,
        account: account_name.to_string(),
        use_turbine_chat: false,
        has_throneof_destiny: false,
    };
    let payload = protocol::encode_message(&msg);
    let pkt = protocol::build_blob_fragment_packet(
        state.server_sequence,
        state.table,
        0,
        state.net_id as u32,
        state.fragment_sequence,
        OPCODE_LOGIN_LOGIN_CHARACTER_SET,
        &payload,
    );
    state.server_sequence += 1;
    state.fragment_sequence += 1;
    send_packet_datagram(socket, &pkt).await
}

async fn send_login_create_player(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    account_name: &str,
) -> Result<()> {
    let character_id = existing_character_id(account_name).unwrap_or(1);
    let msg = LoginCreatePlayer {
        character_id: ObjectId(character_id),
    };
    let payload = protocol::encode_message(&msg);
    let pkt = protocol::build_blob_fragment_packet(
        state.server_sequence,
        state.table,
        0,
        state.net_id as u32,
        state.fragment_sequence,
        OPCODE_LOGIN_CREATE_PLAYER,
        &payload,
    );
    state.server_sequence += 1;
    state.fragment_sequence += 1;
    send_packet_datagram(socket, &pkt).await
}

#[event(connect(udp))]
async fn connect(mut socket: UdpSocket, _env: Env, _ctx: Context) -> Result<()> {
    // Prototype: one sentinel cookie per flow; per-isolate account store.
    let state = FlowState {
        server_sequence: 1,
        fragment_sequence: 1,
        cookie: 1,
        net_id: 1,
        table: 1,
        phase: Phase::AwaitLogin,
        account: None,
    };
    let mut state = state;

    while let Some(datagram) = socket.recv().await? {
        match state.phase {
            Phase::AwaitLogin => {
                let parsed = protocol::parse_login_request(&datagram);
                if let Some(req) = parsed {
                    let _account = get_or_create_account(&req.account, &req.password);
                    state.account = Some(req.account.clone());
                    let server_time = server_time_seconds();
                    send_connect_request(&mut socket, &mut state, server_time).await?;
                    send_ddd_interrogation(&mut socket, &mut state).await?;
                    state.phase = Phase::AwaitDDDResponse;
                }
            }
            Phase::AwaitDDDResponse => {
                let parsed = protocol::parse_fragment(&datagram);
                if let Some((_id, opcode, _payload)) = parsed
                    && opcode == OPCODE_DDD_RESPONSE_UP_TO_DATE
                {
                    if let Some(account) = state.account.clone() {
                        send_login_character_set(&mut socket, &mut state, &account).await?;
                    }
                    state.phase = Phase::AwaitEnterWorld;
                }
            }
            Phase::AwaitEnterWorld => {
                if let Some((_id, opcode, _payload)) = protocol::parse_fragment(&datagram)
                    && opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST
                {
                    if let Some(account) = state.account.clone() {
                        send_login_create_player(&mut socket, &mut state, &account).await?;
                    }
                    state.phase = Phase::Done;
                }
            }
            Phase::Done => {}
        }
    }
    Ok(())
}
