//! gromnie-server-core: the shared AC server logic.
//!
//! Pure and synchronous — no worker, no async, no I/O. The Cloudflare Worker
//! and the native local binary both drive a `Connection` the same way:
//!
//! ```
//! let mut conn = gromnie_server_core::Connection::new(
//!     || 0.0,
//!     |_msg| {},
//! );
//! let replies = conn.handle_datagram(&[]);
//! ```
//!
//! Handles the Asheron's Call login flow plus the basics needed to play:
//!   LoginRequest -> ConnectRequest -> (DDD) -> DDDInterrogationMessage
//!   -> DDD_RESPONSE_UP_TO_DATE (client) -> LoginLoginCharacterSet
//!   -> LoginSendEnterWorldRequest (client) -> LoginEnterGameServerReady
//!   -> LoginSendEnterWorld (client) -> LoginWorldInfo + LoginCreatePlayer
//!   + MovementPositionEvent
//!
//! Also supports character creation (Character_SendCharGenResult), chat
//! (Communication_Talk / Communication_TalkDirectByName echoed as
//! Communication_HearSpeech), emotes (Communication_Emote /
//! Communication_SoulEmote), teleports (empty-payload teleport game actions),
//! and AFK/squelch acks.
//!
//! Accounts are auto-created on first login (any credentials accepted) in
//! per-process memory; no durable storage. Characters are held in the same
//! store; the first character is a sentinel so the flow works out of the box.

pub mod protocol;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use asheron_rs::enums::{ChatFragmentType, MovementOption, PositionFlags, StanceMode};
use asheron_rs::messages::s2c::{
    CommunicationHearEmote, CommunicationHearSoulEmote, CommunicationHearSpeech,
    DDDInterrogationMessage, EffectsPlayerTeleport, LoginCreatePlayer, LoginEnterGameServerReady,
    LoginLoginCharacterSet, LoginWorldInfo, MovementPositionAndMovementEvent,
    MovementPositionEvent,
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
    GAME_ACTION_COMMUNICATION_TALK, GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME,
    GAME_ACTION_HOUSE_TELE_TO_HOUSE, GAME_ACTION_HOUSE_TELE_TO_MANSION,
    GAME_ACTION_MODIFY_ACCOUNT_SQUELCH, GAME_ACTION_MODIFY_CHARACTER_SQUELCH,
    GAME_ACTION_SET_AFK_MESSAGE, GAME_ACTION_SET_AFK_MODE, OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT,
    OPCODE_COMMUNICATION_HEAR_EMOTE, OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE,
    OPCODE_COMMUNICATION_HEAR_SPEECH, OPCODE_DDD_INTERROGATION, OPCODE_DDD_RESPONSE_UP_TO_DATE,
    OPCODE_EFFECTS_PLAYER_TELEPORT, OPCODE_LOGIN_CREATE_PLAYER,
    OPCODE_LOGIN_ENTER_GAME_SERVER_READY, OPCODE_LOGIN_LOGIN_CHARACTER_SET,
    OPCODE_LOGIN_SEND_ENTER_WORLD, OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST, OPCODE_LOGIN_WORLD_INFO,
    OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT, OPCODE_MOVEMENT_POSITION_EVENT,
    OPCODE_ORDERED_GAME_ACTION, hex_preview, name_of_c2s_opcode, name_of_game_action_opcode,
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
fn get_or_create_account(name: &str) -> StoredAccount {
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

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    AwaitLogin,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

impl Phase {
    fn as_name(self) -> PhaseName {
        match self {
            Phase::AwaitLogin => PhaseName::AwaitLogin,
            Phase::AwaitDDDResponse => PhaseName::AwaitDDDResponse,
            Phase::AwaitEnterWorldRequest => PhaseName::AwaitEnterWorldRequest,
            Phase::AwaitEnterWorld => PhaseName::AwaitEnterWorld,
            Phase::Ready => PhaseName::Ready,
        }
    }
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

impl FlowState {
    fn new() -> Self {
        Self {
            server_sequence: 1,
            fragment_sequence: 1,
            cookie: 1,
            net_id: 1,
            table: 1,
            phase: Phase::AwaitLogin,
            account: None,
            character_id: None,
            character_name: None,
        }
    }
}

/// A single inbound connection. Owns all per-connection state; drive it with
/// `handle_datagram`.
pub struct Connection {
    flow: FlowState,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    now_fn: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl Connection {
    /// `now` supplies the server time in seconds; `log` receives every
    /// server-side log line. Both are called per use, never cached across
    /// datagrams.
    pub fn new(
        now: impl Fn() -> f64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            flow: FlowState::new(),
            log_fn: Arc::new(log),
            now_fn: Arc::new(now),
        }
    }

    fn log(&self, message: &str) {
        (self.log_fn)(message);
    }

    /// Handle one inbound datagram; returns the outbound datagrams to send
    /// back on the same connection.
    pub fn handle_datagram(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();

        // Client-sent TIME_SYNC pings: ignore silently.
        if datagram.len() >= 8 {
            let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap_or([0, 0, 0, 0]));
            if flags & protocol::FLAG_TIME_SYNC != 0 {
                return outputs;
            }
        }

        // Character creation can arrive in any phase (user may create a
        // character on the character-select screen before entering the world).
        let parsed = protocol::parse_fragment(datagram);
        if let Some((_id, opcode, payload)) = &parsed
            && *opcode == OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT
        {
            self.handle_char_gen_result(payload, &mut outputs);
            return outputs;
        }

        let phase_name = self.flow.phase.as_name();

        match self.flow.phase {
            Phase::AwaitLogin => {
                if let Some(req) = protocol::parse_login_request(datagram) {
                    let _account = get_or_create_account(&req.account);
                    self.flow.account = Some(req.account.clone());
                    let server_time = (self.now_fn)();
                    outputs.push(self.build_connect_request(server_time));
                    outputs.push(self.build_ddd_interrogation());
                    self.flow.phase = Phase::AwaitDDDResponse;
                } else {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        parsed
                            .as_ref()
                            .map(|(id, opcode, payload)| (*id, *opcode, payload.as_slice())),
                    );
                }
            }
            Phase::AwaitDDDResponse => match &parsed {
                Some((_id, opcode, _payload)) if *opcode == OPCODE_DDD_RESPONSE_UP_TO_DATE => {
                    if let Some(account) = self.flow.account.clone() {
                        outputs.push(self.build_login_character_set(&account));
                    }
                    self.flow.phase = Phase::AwaitEnterWorldRequest;
                }
                Some((_id, opcode, payload)) => {
                    self.log(&format!(
                        "UNEXPECTED_IN_PHASE phase={} opcode=0x{:04x} ({})",
                        phase_name.as_str(),
                        opcode,
                        name_of_c2s_opcode(*opcode),
                    ));
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::AwaitEnterWorldRequest => match &parsed {
                Some((_id, opcode, _payload))
                    if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST =>
                {
                    outputs.push(self.build_login_enter_game_server_ready());
                    self.flow.phase = Phase::AwaitEnterWorld;
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::AwaitEnterWorld => match &parsed {
                Some((_id, opcode, payload)) if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD => {
                    if let Some(parsed_enter) = protocol::parse_send_enter_world(payload) {
                        self.flow.character_id = Some(parsed_enter.character_id);
                        self.flow.account = Some(parsed_enter.account.clone());
                        self.flow.character_name =
                            character_name_for(&parsed_enter.account, parsed_enter.character_id);

                        outputs.push(self.build_world_info());
                        outputs.push(self.build_login_create_player(parsed_enter.character_id));
                        outputs.push(self.build_movement_position_event(parsed_enter.character_id));

                        self.flow.phase = Phase::Ready;
                    } else {
                        self.log_unhandled(
                            phase_name,
                            datagram,
                            Some((*_id, *opcode, payload.as_slice())),
                        );
                    }
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
            Phase::Ready => match &parsed {
                Some((_id, opcode, payload)) if *opcode == OPCODE_ORDERED_GAME_ACTION => {
                    self.handle_ordered_game_action(payload, &mut outputs);
                }
                Some((_id, opcode, payload)) => {
                    self.log_unhandled(
                        phase_name,
                        datagram,
                        Some((*_id, *opcode, payload.as_slice())),
                    );
                }
                None => self.log_unhandled(phase_name, datagram, None),
            },
        }

        outputs
    }

    // ---- packet builders ------------------------------------------------

    /// Build a single-fragment S2C packet; bumps the sequence numbers.
    fn build_s2c_message(&mut self, opcode: u32, payload: &[u8]) -> Vec<u8> {
        let pkt = protocol::build_blob_fragment_packet(
            self.flow.server_sequence,
            self.flow.table,
            0,
            self.flow.net_id as u32,
            self.flow.fragment_sequence,
            opcode,
            payload,
        );
        self.flow.server_sequence += 1;
        self.flow.fragment_sequence += 1;
        pkt
    }

    fn build_connect_request(&mut self, server_time: f64) -> Vec<u8> {
        let payload = protocol::encode_connect_request(
            server_time,
            self.flow.cookie,
            self.flow.net_id,
            0x2a5f_35e1, // outgoing seed (stable, arbitrary)
            0x1e4d_9a2c, // incoming seed
            0,
        );
        let pkt = protocol::build_packet(
            self.flow.server_sequence,
            FLAG_CONNECT_REQUEST,
            0,
            0,
            payload.len() as u16,
            self.flow.table,
            &payload,
        );
        self.flow.server_sequence += 1;
        pkt
    }

    fn build_ddd_interrogation(&mut self) -> Vec<u8> {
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
        self.build_s2c_message(OPCODE_DDD_INTERROGATION, &payload)
    }

    fn build_login_character_set(&mut self, account_name: &str) -> Vec<u8> {
        let account = get_or_create_account(account_name);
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
        self.build_s2c_message(OPCODE_LOGIN_LOGIN_CHARACTER_SET, &payload)
    }

    fn build_login_enter_game_server_ready(&mut self) -> Vec<u8> {
        let msg = LoginEnterGameServerReady {};
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_ENTER_GAME_SERVER_READY, &payload)
    }

    fn build_world_info(&mut self) -> Vec<u8> {
        let msg = LoginWorldInfo {
            connections: 1,
            max_connections: 1,
            world_name: "gromnie".to_string(),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_WORLD_INFO, &payload)
    }

    fn build_login_create_player(&mut self, character_id: u32) -> Vec<u8> {
        let msg = LoginCreatePlayer {
            character_id: ObjectId(character_id),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_CREATE_PLAYER, &payload)
    }

    /// Position of the character in world space (origin at landcell 0, spawn point).
    fn build_movement_position_event(&mut self, character_id: u32) -> Vec<u8> {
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
        self.build_s2c_message(OPCODE_MOVEMENT_POSITION_EVENT, &payload)
    }

    /// Send the character's position + movement event (after the player teleports).
    fn build_movement_position_and_movement_event(&mut self, character_id: u32) -> Vec<u8> {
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
        self.build_s2c_message(OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT, &payload)
    }

    /// Send the Effects_PlayerTeleport event so the client applies the teleport.
    fn build_effects_player_teleport(&mut self) -> Vec<u8> {
        let msg = EffectsPlayerTeleport {
            object_teleport_sequence: 1,
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_EFFECTS_PLAYER_TELEPORT, &payload)
    }

    // ---- handlers --------------------------------------------------------

    /// Handle a teleport game action: relocate the actor to the sentinel origin.
    fn handle_teleport(&mut self, outputs: &mut Vec<Vec<u8>>, name: &str) {
        let (id, actor_name) = self.actor_identity();
        self.log(&format!("Teleporting {} ({}) via {}", actor_name, id, name));
        outputs.push(self.build_movement_position_and_movement_event(id));
        outputs.push(self.build_effects_player_teleport());
    }

    fn actor_identity(&self) -> (u32, String) {
        let id = self.flow.character_id.unwrap_or(1);
        let name = self
            .flow
            .character_name
            .clone()
            .unwrap_or_else(|| "Hero".to_string());
        (id, name)
    }

    fn build_hear_emote(&mut self, text: &str) -> Vec<u8> {
        let (id, name) = self.actor_identity();
        let msg = CommunicationHearEmote {
            sender_id: ObjectId(id),
            sender_name: name,
            text: text.to_string(),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_COMMUNICATION_HEAR_EMOTE, &payload)
    }

    fn build_hear_soul_emote(&mut self, text: &str) -> Vec<u8> {
        let (id, name) = self.actor_identity();
        let msg = CommunicationHearSoulEmote {
            sender_id: ObjectId(id),
            sender_name: name,
            text: text.to_string(),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE, &payload)
    }

    fn build_hear_speech(&mut self, text: &str, chat_type: ChatFragmentType) -> Vec<u8> {
        let (id, name) = self.actor_identity();
        let msg = CommunicationHearSpeech {
            message: text.to_string(),
            sender_name: name,
            sender_id: ObjectId(id),
            type_: chat_type,
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_COMMUNICATION_HEAR_SPEECH, &payload)
    }

    /// Handle a Character_SendCharGenResult: add the character and re-send the roster.
    fn handle_char_gen_result(&mut self, payload: &[u8], outputs: &mut Vec<Vec<u8>>) {
        if let Some(parsed) = protocol::parse_char_gen_result(payload) {
            if let Some(id) = add_character(&parsed.account, &parsed.name) {
                self.log(&format!(
                    "Created character {} (id {}) for account {}",
                    parsed.name, id, parsed.account
                ));
                let account = parsed.account;
                outputs.push(self.build_login_character_set(&account));
            } else {
                self.log(&format!(
                    "Failed to add character {} to unknown account {}",
                    parsed.name, parsed.account
                ));
            }
        } else {
            self.log(&format!(
                "UNPARSEABLE_CHARGEN_RESULT size={} payload={}",
                payload.len(),
                hex_preview(payload),
            ));
        }
    }

    /// Handle an Ordered_GameAction: echo chat/emotes, ack teleports/AFK.
    fn handle_ordered_game_action(&mut self, payload: &[u8], outputs: &mut Vec<Vec<u8>>) {
        if let Some(action) = protocol::parse_ordered_game_action(payload) {
            match action.action_opcode {
                GAME_ACTION_COMMUNICATION_EMOTE => {
                    if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                        let (id, name) = self.actor_identity();
                        self.log(&format!("Emote from {} ({}): {}", name, id, text));
                        outputs.push(self.build_hear_emote(&text));
                    }
                }
                GAME_ACTION_COMMUNICATION_SOUL_EMOTE => {
                    if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                        let (id, name) = self.actor_identity();
                        self.log(&format!("Soul emote from {} ({}): {}", name, id, text));
                        outputs.push(self.build_hear_soul_emote(&text));
                    }
                }
                GAME_ACTION_COMMUNICATION_TALK => {
                    if let Some(text) = protocol::parse_communication_talk(&action.action_data) {
                        outputs.push(self.build_hear_speech(&text, ChatFragmentType::Speech));
                    }
                }
                GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME => {
                    if let Some((message, target)) =
                        protocol::parse_communication_talk_direct_by_name(&action.action_data)
                    {
                        // Tell is only visible to the speaker; echo as an outgoing tell.
                        outputs.push(self.build_hear_speech(
                            &format!("[to {}] {}", target, message),
                            ChatFragmentType::OutgoingTell,
                        ));
                    }
                }
                GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA
                | GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA
                | GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE
                | GAME_ACTION_HOUSE_TELE_TO_HOUSE
                | GAME_ACTION_HOUSE_TELE_TO_MANSION
                | GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE => {
                    self.handle_teleport(outputs, name_of_game_action_opcode(action.action_opcode));
                }
                // AFK + squelch notifications carry no server action for us: we
                // accept them and move on (the character itself is not AFK until
                // the server says otherwise, which it never does in this prototype).
                GAME_ACTION_SET_AFK_MODE
                | GAME_ACTION_SET_AFK_MESSAGE
                | GAME_ACTION_MODIFY_CHARACTER_SQUELCH
                | GAME_ACTION_MODIFY_ACCOUNT_SQUELCH => {
                    let (id, name) = self.actor_identity();
                    self.log(&format!(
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
                    self.log(&format!(
                        "UNHANDLED_ORDERED_GAME_ACTION opcode=0x{:04x} ({}) size={} payload={}",
                        action.action_opcode,
                        name_of_game_action_opcode(action.action_opcode),
                        action.action_data.len(),
                        hex_preview(&action.action_data),
                    ));
                }
            }
        } else {
            self.log(&format!(
                "UNPARSEABLE_ORDERED_GAME_ACTION size={} payload={}",
                payload.len(),
                hex_preview(payload),
            ));
        }
    }

    fn log_unhandled(&self, phase: PhaseName, datagram: &[u8], parsed: Option<(u32, u32, &[u8])>) {
        let flags = if datagram.len() >= 8 {
            u32::from_le_bytes(datagram[4..8].try_into().unwrap_or([0, 0, 0, 0]))
        } else {
            0
        };
        match parsed {
            Some((id, opcode, payload)) => {
                self.log(&format!(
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
                self.log(&format!(
                    "UNHANDLED_MESSAGE phase={} flags=0x{:08x} size={} (unparseable datagram) payload={}",
                    phase.as_str(),
                    flags,
                    datagram.len(),
                    hex_preview(datagram),
                ));
            }
        }
    }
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
