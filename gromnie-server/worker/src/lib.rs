//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Implements the Asheron's Call login flow plus the basics needed to play:
//!   LoginRequest -> ConnectRequest -> (DDD) -> DDDInterrogationMessage
//!   -> DDD_RESPONSE_UP_TO_DATE (client) -> LoginLoginCharacterSet
//!   -> LoginSendEnterWorldRequest (client) -> LoginEnterGameServerReady
//!   -> LoginSendEnterWorld (client) -> LoginWorldInfo + LoginCreatePlayer
//!   + MovementPositionEvent
//!
//! Also supports character creation (Character_SendCharGenResult) and chat
//! (Ordered_GameAction / Communication_Talk + Communication_TalkDirectByName,
//! echoed back via Communication_TextboxString).
//!
//! Accounts are auto-created on first login (any credentials accepted) in
//! per-isolate memory; no durable storage. Characters are held in the same
//! per-isolate store; the first character is a sentinel so the flow works
//! out of the box.

mod protocol;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use worker::{Context, Date, Env, Result, UdpSocket, event};

use asheron_rs::enums::{ChatFragmentType, MovementOption, PositionFlags, StanceMode};
use asheron_rs::messages::s2c::{
    CommunicationHearEmote, CommunicationHearSoulEmote, CommunicationHearSpeech,
    DDDInterrogationMessage, EffectsPlayerTeleport, LoginCreatePlayer,
    LoginEnterGameServerReady, LoginLoginCharacterSet, LoginWorldInfo,
    MovementPositionAndMovementEvent, MovementPositionEvent,
};
use asheron_rs::types::{
    CharacterIdentity, InterpretedMotionState, LandcellId, MovementData, MovementDataType0,
    ObjectId, Origin, PackableList, PositionPack, Vector3,
};

use protocol::{
    FLAG_CONNECT_REQUEST, GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION,
    GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE, GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE,
    GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA, GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA,
    GAME_ACTION_COMMUNICATION_EMOTE, GAME_ACTION_COMMUNICATION_SOUL_EMOTE,
    GAME_ACTION_COMMUNICATION_TALK,
    GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME, GAME_ACTION_HOUSE_TELE_TO_HOUSE,
    GAME_ACTION_MODIFY_ACCOUNT_SQUELCH, GAME_ACTION_MODIFY_CHARACTER_SQUELCH,
    GAME_ACTION_SET_AFK_MODE, GAME_ACTION_SET_AFK_MESSAGE,
    GAME_ACTION_HOUSE_TELE_TO_MANSION, OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT,
    OPCODE_COMMUNICATION_HEAR_EMOTE, OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE,
    OPCODE_COMMUNICATION_HEAR_SPEECH, OPCODE_EFFECTS_PLAYER_TELEPORT,
    OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT,
    OPCODE_DDD_INTERROGATION, OPCODE_DDD_RESPONSE_UP_TO_DATE, OPCODE_LOGIN_CREATE_PLAYER,
    OPCODE_LOGIN_ENTER_GAME_SERVER_READY, OPCODE_LOGIN_LOGIN_CHARACTER_SET,
    OPCODE_LOGIN_SEND_ENTER_WORLD, OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST, OPCODE_LOGIN_WORLD_INFO,
    OPCODE_MOVEMENT_POSITION_EVENT, OPCODE_ORDERED_GAME_ACTION, hex_preview,
    name_of_c2s_opcode, name_of_game_action_opcode,
};

#[derive(Clone, Copy)]
enum PhaseName {
    AwaitLogin,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

impl PhaseName {
    fn as_str(self) -> &'static str {
        match self {
            PhaseName::AwaitLogin => "AwaitLogin",
            PhaseName::AwaitDDDResponse => "AwaitDDDResponse",
            PhaseName::AwaitEnterWorldRequest => "AwaitEnterWorldRequest",
            PhaseName::AwaitEnterWorld => "AwaitEnterWorld",
            PhaseName::Ready => "Ready",
        }
    }
}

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
/// One sentinel character is created so the flow works out of the box.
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

/// Add a character to the account. Returns the new character id.
fn add_character(account_name: &str, name: &str) -> Option<u32> {
    let mut guard = accounts().lock().unwrap();
    let account = guard.get_mut(account_name)?;
    let id = account.characters.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    account.characters.push(StoredCharacter {
        id,
        name: name.to_string(),
    });
    Some(id)
}

fn server_time_seconds() -> f64 {
    Date::now().as_millis() as f64 / 1000.0
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    AwaitLogin,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

struct FlowState {
    server_sequence: u32,
    fragment_sequence: u32,
    cookie: u64,
    net_id: i32,
    table: u16,
    phase: Phase,
    account: Option<String>,
    character_id: Option<u32>,
    character_name: Option<String>,
}

async fn send_packet_datagram(socket: &mut UdpSocket, bytes: &[u8]) -> Result<()> {
    socket.send(bytes).await?;
    Ok(())
}

/// Build a single-fragment S2C packet and send it; bumps the sequence numbers.
async fn send_s2c_message(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    opcode: u32,
    payload: &[u8],
) -> Result<()> {
    let pkt = protocol::build_blob_fragment_packet(
        state.server_sequence,
        state.table,
        0,
        state.net_id as u32,
        state.fragment_sequence,
        opcode,
        payload,
    );
    state.server_sequence += 1;
    state.fragment_sequence += 1;
    send_packet_datagram(socket, &pkt).await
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
    send_s2c_message(socket, state, OPCODE_DDD_INTERROGATION, &payload).await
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
    send_s2c_message(socket, state, OPCODE_LOGIN_LOGIN_CHARACTER_SET, &payload).await
}

async fn send_login_enter_game_server_ready(
    socket: &mut UdpSocket,
    state: &mut FlowState,
) -> Result<()> {
    let msg = LoginEnterGameServerReady {};
    let payload = protocol::encode_message(&msg);
    send_s2c_message(
        socket,
        state,
        OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
        &payload,
    )
    .await
}

async fn send_world_info(socket: &mut UdpSocket, state: &mut FlowState) -> Result<()> {
    let msg = LoginWorldInfo {
        connections: 1,
        max_connections: 1,
        world_name: "gromnie".to_string(),
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_LOGIN_WORLD_INFO, &payload).await
}

async fn send_login_create_player(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    character_id: u32,
) -> Result<()> {
    let msg = LoginCreatePlayer {
        character_id: ObjectId(character_id),
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_LOGIN_CREATE_PLAYER, &payload).await
}

/// Position of the character in world space (origin at landcell 0, spawn point).
async fn send_movement_position_event(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    character_id: u32,
) -> Result<()> {
    let msg = MovementPositionEvent {
        object_id: ObjectId(character_id),
        position: PositionPack {
            flags: PositionFlags::empty(),
            origin: Origin {
                landcell: LandcellId(0),
                location: Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            },
            w_quat: None,
            x_quat: None,
            y_quat: None,
            z_quat: None,
            velocity: None,
            placement_id: None,
            object_instance_sequence: 0,
            object_position_sequence: 0,
            object_teleport_sequence: 0,
            object_force_position_sequence: 0,
        },
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_MOVEMENT_POSITION_EVENT, &payload).await
}

/// Send the character's position + movement event (after the player teleports).
async fn send_movement_position_and_movement_event(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    character_id: u32,
) -> Result<()> {
    let msg = MovementPositionAndMovementEvent {
        object_id: ObjectId(character_id),
        position: PositionPack {
            flags: PositionFlags::empty(),
            origin: Origin {
                landcell: LandcellId(0),
                location: Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            },
            w_quat: None,
            x_quat: None,
            y_quat: None,
            z_quat: None,
            velocity: None,
            placement_id: None,
            object_instance_sequence: 0,
            object_position_sequence: 0,
            object_teleport_sequence: 1,
            object_force_position_sequence: 0,
        },
        movement_data: MovementData::Type0(MovementDataType0 {
            object_movement_sequence: 1,
            object_server_control_sequence: 1,
            autonomous: 0,
            option_flags: MovementOption::None,
            stance: StanceMode::NonCombat,
            state: InterpretedMotionState {
                flags: 0,
                current_style: None,
                forward_command: None,
                sidestep_command: None,
                turn_command: None,
                forward_speed: None,
                sidestep_speed: None,
                turn_speed: None,
                commands: vec![],
            },
            sticky_object: None,
        }),
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(
        socket,
        state,
        OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT,
        &payload,
    )
    .await
}

/// Send the Effects_PlayerTeleport event so the client applies the teleport.
async fn send_effects_player_teleport(socket: &mut UdpSocket, state: &mut FlowState) -> Result<()> {
    let msg = EffectsPlayerTeleport {
        object_teleport_sequence: 1,
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_EFFECTS_PLAYER_TELEPORT, &payload).await
}

/// Handle a teleport game action: relocate the actor to the sentinel origin.
async fn handle_teleport(socket: &mut UdpSocket, state: &mut FlowState, name: &str) -> Result<()> {
    let (id, actor_name) = actor_identity(state);
    console_log(&format!(
        "Teleporting {} ({}) via {}",
        actor_name, id, name
    ));
    send_movement_position_and_movement_event(socket, state, id).await?;
    send_effects_player_teleport(socket, state).await?;
    Ok(())
}

/// Look up a character by id within an account.
fn character_name_for(account: &str, character_id: u32) -> Option<String> {
    let guard = accounts().lock().unwrap();
    let account = guard.get(account)?;
    account
        .characters
        .iter()
        .find(|c| c.id == character_id)
        .map(|c| c.name.clone())
}

/// Current actor identity for chat/emote echoes: (id, name).
fn actor_identity(state: &FlowState) -> (u32, String) {
    let id = state.character_id.unwrap_or(1);
    let name = state
        .character_name
        .clone()
        .unwrap_or_else(|| "Hero".to_string());
    (id, name)
}

async fn send_hear_emote(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    text: &str,
) -> Result<()> {
    let (id, name) = actor_identity(state);
    let msg = CommunicationHearEmote {
        sender_id: ObjectId(id),
        sender_name: name,
        text: text.to_string(),
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_COMMUNICATION_HEAR_EMOTE, &payload).await
}

async fn send_hear_soul_emote(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    text: &str,
) -> Result<()> {
    let (id, name) = actor_identity(state);
    let msg = CommunicationHearSoulEmote {
        sender_id: ObjectId(id),
        sender_name: name,
        text: text.to_string(),
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE, &payload).await
}

async fn send_hear_speech(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    text: &str,
    chat_type: ChatFragmentType,
) -> Result<()> {
    let (id, name) = actor_identity(state);
    let msg = CommunicationHearSpeech {
        message: text.to_string(),
        sender_name: name,
        sender_id: ObjectId(id),
        type_: chat_type,
    };
    let payload = protocol::encode_message(&msg);
    send_s2c_message(socket, state, OPCODE_COMMUNICATION_HEAR_SPEECH, &payload).await
}

/// Handle a Character_SendCharGenResult: add the character and re-send the roster.
async fn handle_char_gen_result(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    payload: &[u8],
) -> Result<()> {
    if let Some(parsed) = protocol::parse_char_gen_result(payload) {
        if let Some(id) = add_character(&parsed.account, &parsed.name) {
            console_log(&format!(
                "Created character {} (id {}) for account {}",
                parsed.name, id, parsed.account
            ));
            let account = parsed.account;
            send_login_character_set(socket, state, &account).await?;
        } else {
            console_log(&format!(
                "Failed to add character {} to unknown account {}",
                parsed.name, parsed.account
            ));
        }
    } else {
        console_log(&format!(
            "UNPARSEABLE_CHARGEN_RESULT size={} payload={}",
            payload.len(),
            hex_preview(payload),
        ));
    }
    Ok(())
}

/// Respond to chat: echo the message back as a textbox line.
async fn handle_ordered_game_action(
    socket: &mut UdpSocket,
    state: &mut FlowState,
    payload: &[u8],
) -> Result<()> {
    if let Some(action) = protocol::parse_ordered_game_action(payload) {
        match action.action_opcode {
            GAME_ACTION_COMMUNICATION_EMOTE => {
                if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                    let (id, name) = actor_identity(state);
                    console_log(&format!("Emote from {} ({}): {}", name, id, text));
                    send_hear_emote(socket, state, &text).await?;
                }
            }
            GAME_ACTION_COMMUNICATION_SOUL_EMOTE => {
                if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                    let (id, name) = actor_identity(state);
                    console_log(&format!("Soul emote from {} ({}): {}", name, id, text));
                    send_hear_soul_emote(socket, state, &text).await?;
                }
            }
            GAME_ACTION_COMMUNICATION_TALK => {
                if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                    send_hear_speech(socket, state, &text, ChatFragmentType::Speech).await?;
                }
            }
            GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME => {
                if let Some((message, target)) =
                    protocol::parse_communication_talk_direct_by_name(&action.action_data)
                {
                    // Tell is only visible to the speaker; echo as an outgoing tell.
                    send_hear_speech(
                        socket,
                        state,
                        &format!("[to {}] {}", target, message),
                        ChatFragmentType::OutgoingTell,
                    )
                    .await?;
                }
            }
            GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA | GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA
            | GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE | GAME_ACTION_HOUSE_TELE_TO_HOUSE
            | GAME_ACTION_HOUSE_TELE_TO_MANSION | GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE => {
                handle_teleport(
                    socket,
                    state,
                    name_of_game_action_opcode(action.action_opcode),
                )
                .await?;
            }
            // AFK + squelch notifications carry no server action for us: we
            // accept them and move on (the character itself is not AFK until
            // the server says otherwise, which it never does in this prototype).
            GAME_ACTION_SET_AFK_MODE | GAME_ACTION_SET_AFK_MESSAGE
            | GAME_ACTION_MODIFY_CHARACTER_SQUELCH
            | GAME_ACTION_MODIFY_ACCOUNT_SQUELCH => {
                let (id, name) = actor_identity(state);
                console_log(&format!(
                    "Acking {} for {} ({})",
                    name_of_game_action_opcode(action.action_opcode),
                    name,
                    id
                ));
            }
            // Character_LoginCompleteNotification (0xa1): normal client action
            // after entering the world. Known and ignored.
            GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION => {}
            _ => {
                console_log(&format!(
                    "UNHANDLED_ORDERED_GAME_ACTION opcode=0x{:04x} ({}) size={} payload={}",
                    action.action_opcode,
                    name_of_game_action_opcode(action.action_opcode),
                    action.action_data.len(),
                    hex_preview(&action.action_data),
                ));
            }
        }
    } else {
        console_log(&format!(
            "UNPARSEABLE_ORDERED_GAME_ACTION size={} payload={}",
            payload.len(),
            hex_preview(payload),
        ));
    }
    Ok(())
}

fn console_log(message: &str) {
    worker::console_log!("{}", message);
}

/// Log a datagram we could not handle, with a full debug trail so an agent
/// attached to the server can see what the client sent (phase, flags,
/// opcode name/hex, payload size, hex preview).
fn log_unhandled(phase: PhaseName, datagram: &[u8], parsed: Option<(u32, u32, &[u8])>) {
    let flags = if datagram.len() >= 8 {
        u32::from_le_bytes(datagram[4..8].try_into().unwrap_or([0, 0, 0, 0]))
    } else {
        0
    };
    match parsed {
        Some((id, opcode, payload)) => {
            console_log(&format!(
                "UNHANDLED_MESSAGE phase={} frag_id={} flags=0x{:08x} opcode=0x{:04x} ({}) size={} payload={}",
                phase.as_str(),
                id,
                flags,
                opcode,
                name_of_c2s_opcode(opcode),
                payload.len(),
                hex_preview(payload),
            ));
        }
        None => {
            console_log(&format!(
                "UNHANDLED_MESSAGE phase={} flags=0x{:08x} size={} (unparseable datagram) payload={}",
                phase.as_str(),
                flags,
                datagram.len(),
                hex_preview(datagram),
            ));
        }
    }
}

#[event(connect(udp))]
async fn connect(mut socket: UdpSocket, _env: Env, _ctx: Context) -> Result<()> {
    let state = FlowState {
        server_sequence: 1,
        fragment_sequence: 1,
        cookie: 1,
        net_id: 1,
        table: 1,
        phase: Phase::AwaitLogin,
        account: None,
        character_id: None,
        character_name: None,
    };
    let mut state = state;

    while let Some(datagram) = socket.recv().await? {
        // Character creation can arrive in any phase (user may create a
        // character on the character-select screen before entering the world).
        let parsed = protocol::parse_fragment(&datagram);
        if let Some((_id, opcode, payload)) = &parsed
            && *opcode == OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT
        {
            handle_char_gen_result(&mut socket, &mut state, payload).await?;
            continue;
        }

        let phase_name = match state.phase {
            Phase::AwaitLogin => PhaseName::AwaitLogin,
            Phase::AwaitDDDResponse => PhaseName::AwaitDDDResponse,
            Phase::AwaitEnterWorldRequest => PhaseName::AwaitEnterWorldRequest,
            Phase::AwaitEnterWorld => PhaseName::AwaitEnterWorld,
            Phase::Ready => PhaseName::Ready,
        };

        match state.phase {
            Phase::AwaitLogin => {
                if let Some(req) = protocol::parse_login_request(&datagram) {
                    let _account = get_or_create_account(&req.account, &req.password);
                    state.account = Some(req.account.clone());
                    let server_time = server_time_seconds();
                    send_connect_request(&mut socket, &mut state, server_time).await?;
                    send_ddd_interrogation(&mut socket, &mut state).await?;
                    state.phase = Phase::AwaitDDDResponse;
                } else {
                    log_unhandled(
                        phase_name,
                        &datagram,
                        parsed
                            .as_ref()
                            .map(|(id, opcode, payload)| (*id, *opcode, payload.as_slice())),
                    );
                }
            }
            Phase::AwaitDDDResponse => match &parsed {
                Some((_id, opcode, _payload)) if *opcode == OPCODE_DDD_RESPONSE_UP_TO_DATE => {
                    if let Some(account) = state.account.clone() {
                        send_login_character_set(&mut socket, &mut state, &account).await?;
                    }
                    state.phase = Phase::AwaitEnterWorldRequest;
                }
                Some((_id, opcode, payload)) => {
                    console_log(&format!(
                        "UNEXPECTED_IN_PHASE phase={} opcode=0x{:04x} ({})",
                        phase_name.as_str(),
                        opcode,
                        name_of_c2s_opcode(*opcode),
                    ));
                    log_unhandled(
                        phase_name,
                        &datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => log_unhandled(phase_name, &datagram, None),
            },
            Phase::AwaitEnterWorldRequest => match &parsed {
                Some((_id, opcode, _payload))
                    if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST =>
                {
                    send_login_enter_game_server_ready(&mut socket, &mut state).await?;
                    state.phase = Phase::AwaitEnterWorld;
                }
                Some((_id, opcode, payload)) => {
                    log_unhandled(
                        phase_name,
                        &datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => log_unhandled(phase_name, &datagram, None),
            },
            Phase::AwaitEnterWorld => match &parsed {
                Some((_id, opcode, payload)) if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD => {
                    if let Some(parsed_enter) = protocol::parse_send_enter_world(payload) {
                        state.character_id = Some(parsed_enter.character_id);
                        state.account = Some(parsed_enter.account.clone());
                        state.character_name = character_name_for(
                            &parsed_enter.account,
                            parsed_enter.character_id,
                        );

                        send_world_info(&mut socket, &mut state).await?;
                        send_login_create_player(
                            &mut socket,
                            &mut state,
                            parsed_enter.character_id,
                        )
                        .await?;
                        send_movement_position_event(
                            &mut socket,
                            &mut state,
                            parsed_enter.character_id,
                        )
                        .await?;

                        state.phase = Phase::Ready;
                    } else {
                        log_unhandled(
                            phase_name,
                            &datagram,
                            Some((*_id, *opcode, payload.as_slice())),
                        );
                    }
                }
                Some((_id, opcode, payload)) => {
                    log_unhandled(
                        phase_name,
                        &datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => log_unhandled(phase_name, &datagram, None),
            },
            Phase::Ready => match &parsed {
                Some((_id, opcode, payload)) if *opcode == OPCODE_ORDERED_GAME_ACTION => {
                    handle_ordered_game_action(&mut socket, &mut state, payload).await?;
                }
                Some((_id, opcode, payload)) => {
                    log_unhandled(
                        phase_name,
                        &datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => log_unhandled(phase_name, &datagram, None),
            },
        }
    }
    Ok(())
}
