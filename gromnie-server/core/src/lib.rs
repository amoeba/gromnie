//! gromnie-server-core: the shared AC server logic.
//!
//! Driven identically by the Cloudflare Worker and the native local binary,
//! both of which inject a storage adapter (`Store`) — SQLite, in-memory
//! SQLite, or Cloudflare D1 (see `store`):
//!
//! ```no_run
//! use std::sync::Arc;
//! use gromnie_server_core::store::MemoryStore;
//! use gromnie_server_core::Connection;
//!
//! # async fn f() {
//! let mut conn = Connection::new(
//!     || 0.0,
//!     |_msg| {},
//!     Arc::new(MemoryStore::new()),
//! );
//! let replies = conn.handle_datagram(&[]).await;
//! # }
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
//! Accounts are auto-created on first login (any credentials accepted);
//! durable accounts/characters live in the configured `Store` (SQLite
//! locally, D1 on the Worker). The first character is a sentinel so the
//! flow works out of the box.

pub mod crypto;
pub mod experience;
pub mod protocol;
pub mod store;

use std::io::Cursor;
use std::sync::Arc;

use experience::{CharacterStats, WELCOME_EXPERIENCE};
use store::{CharacterRecord, Store, StoreError, WorldInfo};

use asheron_rs::enums::AttributeId;
use asheron_rs::enums::CharacterErrorType;
use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::enums::PropertyInt64;
use asheron_rs::enums::VitalId;
use asheron_rs::enums::{ChatFragmentType, MovementOption, PositionFlags, StanceMode};
use asheron_rs::messages::s2c::{
    CharacterCharacterError, CommunicationHearEmote, CommunicationHearSoulEmote,
    CommunicationHearSpeech, DDDInterrogationMessage, EffectsPlayerTeleport, LoginCreatePlayer,
    LoginEnterGameServerReady, LoginLoginCharacterSet, LoginWorldInfo,
    MovementPositionAndMovementEvent, MovementPositionEvent, QualitiesPrivateUpdateAttribute,
    QualitiesPrivateUpdateAttribute2nd, QualitiesPrivateUpdateInt64,
};
use asheron_rs::network::packet::PacketHeader;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{
    AttributeInfo, CharacterIdentity, InterpretedMotionState, LandcellId, MovementData,
    MovementDataType0, ObjectId, Origin, PackableList, PositionPack, SecondaryAttributeInfo,
    Vector3,
};

use crypto::ISAAC;
use protocol::{
    GAME_ACTION_CHARACTER_LOGIN_COMPLETE_NOTIFICATION, GAME_ACTION_CHARACTER_TELE_TO_LIFESTONE,
    GAME_ACTION_CHARACTER_TELE_TO_MARKETPLACE, GAME_ACTION_CHARACTER_TELE_TO_PK_ARENA,
    GAME_ACTION_CHARACTER_TELE_TO_PKL_ARENA, GAME_ACTION_COMMUNICATION_EMOTE,
    GAME_ACTION_COMMUNICATION_SOUL_EMOTE, GAME_ACTION_COMMUNICATION_TALK,
    GAME_ACTION_COMMUNICATION_TALK_DIRECT_BY_NAME, GAME_ACTION_HOUSE_TELE_TO_HOUSE,
    GAME_ACTION_HOUSE_TELE_TO_MANSION, GAME_ACTION_MODIFY_ACCOUNT_SQUELCH,
    GAME_ACTION_MODIFY_CHARACTER_SQUELCH, GAME_ACTION_SET_AFK_MESSAGE, GAME_ACTION_SET_AFK_MODE,
    GAME_ACTION_TRAIN_ATTRIBUTE, GAME_ACTION_TRAIN_ATTRIBUTE_2ND, OPCODE_CHARACTER_CHARACTER_ERROR,
    OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT, OPCODE_COMMUNICATION_HEAR_EMOTE,
    OPCODE_COMMUNICATION_HEAR_SOUL_EMOTE, OPCODE_COMMUNICATION_HEAR_SPEECH,
    OPCODE_DDD_INTERROGATION, OPCODE_DDD_RESPONSE_UP_TO_DATE, OPCODE_EFFECTS_PLAYER_TELEPORT,
    OPCODE_LOGIN_CREATE_PLAYER, OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
    OPCODE_LOGIN_LOGIN_CHARACTER_SET, OPCODE_LOGIN_SEND_ENTER_WORLD,
    OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST, OPCODE_LOGIN_WORLD_INFO,
    OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT, OPCODE_MOVEMENT_POSITION_EVENT,
    OPCODE_ORDERED_GAME_ACTION, OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE,
    OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND, OPCODE_QUALITIES_PRIVATE_UPDATE_INT64,
    hex_preview, name_of_c2s_opcode, name_of_game_action_opcode,
};

#[derive(Clone, Copy)]
enum PhaseName {
    AwaitLogin,
    AwaitConnectResponse,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

impl PhaseName {
    fn as_str(self) -> &'static str {
        match self {
            PhaseName::AwaitLogin => "AwaitLogin",
            PhaseName::AwaitConnectResponse => "AwaitConnectResponse",
            PhaseName::AwaitDDDResponse => "AwaitDDDResponse",
            PhaseName::AwaitEnterWorldRequest => "AwaitEnterWorldRequest",
            PhaseName::AwaitEnterWorld => "AwaitEnterWorld",
            PhaseName::Ready => "Ready",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    AwaitLogin,
    AwaitConnectResponse,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

impl Phase {
    fn as_name(self) -> PhaseName {
        match self {
            Phase::AwaitLogin => PhaseName::AwaitLogin,
            Phase::AwaitConnectResponse => PhaseName::AwaitConnectResponse,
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
    net_id: u32,
    table: u16,
    phase: Phase,
    account: Option<String>,
    character_id: Option<u32>,
    character_name: Option<String>,
    /// Seed of the outgoing ISAAC generator; set when the connect request is
    /// built. The retail client verifies every packet after the handshake with
    /// this seed (ACDiscovery: ServerSeed).
    outgoing_seed: u32,
    issac: Option<ISAAC>,
    seed_counter: u32,
    /// Per-attribute update sequence numbers (1-based, per attribute).
    attribute_sequence: [u8; 6],
    /// Per-vital update sequence numbers (1-based, per vital).
    vital_sequence: [u8; 3],
    /// Per-property-int64 update sequence numbers: [TotalExperience, AvailableExperience].
    int64_sequence: [u8; 2],
}

impl FlowState {
    fn new() -> Self {
        Self {
            server_sequence: 2, // the connect request itself goes out at sequence 0;
            // encrypted packets start at sequence 2 (ACE: UIntSequence(1))
            fragment_sequence: 1,
            cookie: 1,
            net_id: 0,
            table: 1,
            phase: Phase::AwaitLogin,
            account: None,
            character_id: None,
            character_name: None,
            outgoing_seed: 0,
            issac: None,
            seed_counter: 0,
            attribute_sequence: [0; 6],
            vital_sequence: [0; 3],
            int64_sequence: [0; 2],
        }
    }
}

/// A single inbound connection. Owns all per-connection state; drive it with
/// `handle_datagram`.
pub struct Connection {
    flow: FlowState,
    store: Arc<dyn Store>,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    now_fn: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl Connection {
    /// `now` supplies the server time in seconds; `log` receives every
    /// server-side log line; `store` backs accounts/characters/world info.
    /// All are called per use, never cached across datagrams.
    pub fn new(
        now: impl Fn() -> f64 + Send + Sync + 'static,
        log: impl Fn(&str) + Send + Sync + 'static,
        store: Arc<dyn Store>,
    ) -> Self {
        Self {
            flow: FlowState::new(),
            store,
            log_fn: Arc::new(log),
            now_fn: Arc::new(now),
        }
    }

    /// Auto-create an account on first login (any credentials accepted).
    /// One sentinel character is created so the flow works out of the box.
    /// An existing account with a non-matching password is rejected — the
    /// login proceeds without a reply, which leaves the client hanging.
    async fn ensure_account(&self, name: &str, password: &str) -> Result<bool, StoreError> {
        if let Some(existing) = self.store.get_account(name).await? {
            return Ok(existing.password == password);
        }
        let now = (self.now_fn)();
        self.store.create_account(name, password, now).await?;
        self.store.add_character(name, "Hero", now).await?;
        Ok(true)
    }

    /// List the characters of an account (empty if the account is unknown).
    async fn characters_for(&self, name: &str) -> Result<Vec<CharacterRecord>, StoreError> {
        self.store.list_characters(name).await
    }

    /// Find a character's name within an account; `None` if unknown.
    async fn character_name_for(&self, account: &str, character_id: u32) -> Option<String> {
        match self.store.list_characters(account).await {
            Ok(chars) => chars
                .into_iter()
                .find(|c| c.id == character_id)
                .map(|c| c.name),
            Err(err) => {
                self.log(&format!("STORE_ERROR list_characters({account}): {err}"));
                None
            }
        }
    }

    fn log(&self, message: &str) {
        (self.log_fn)(message);
    }

    /// Handle one inbound datagram; returns the outbound datagrams to send
    /// back on the same connection.
    pub async fn handle_datagram(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();

        self.log(&format!(
            "INBOUND phase={} len={}",
            self.flow.phase.as_name().as_str(),
            datagram.len()
        ));

        // Client-sent TIME_SYNC pings: ignore silently.
        if let Ok(header) = PacketHeader::read(&mut Cursor::new(datagram))
            && header.flags.contains(PacketHeaderFlags::TIME_SYNC)
        {
            return outputs;
        }

        // Character creation can arrive in any phase (user may create a
        // character on the character-select screen before entering the world).
        let parsed = protocol::parse_fragment(datagram);
        if let Some((_id, opcode, payload)) = &parsed
            && *opcode == OPCODE_CHARACTER_SEND_CHAR_GEN_RESULT
        {
            self.handle_char_gen_result(payload, &mut outputs).await;
            return outputs;
        }

        let phase_name = self.flow.phase.as_name();

        match self.flow.phase {
            Phase::AwaitLogin => {
                if let Some(req) = protocol::parse_login_request(datagram) {
                    // Thwarg-Launcher ping: send the ConnectRequest, then a
                    // CharacterError Pong and reset, matching the real ACE server.
                    // Do not create/store the account.
                    if req.account == "acservertracker:jj9h26hcsggc" {
                        let server_time = (self.now_fn)();
                        outputs.push(self.build_connect_request(server_time));
                        outputs.push(self.build_character_error(CharacterErrorType::ServerCrash));
                        self.log("sent ConnectRequest + CharacterError (Pong) — launcher ping");
                        return outputs;
                    }

                    let authenticated = match self.ensure_account(&req.account, &req.password).await
                    {
                        Ok(ok) => ok,
                        Err(err) => {
                            self.log(&format!(
                                "STORE_ERROR ensure_account({}): {err}",
                                req.account
                            ));
                            return outputs;
                        }
                    };
                    if !authenticated {
                        self.log(&format!("LOGIN_FAILED {} (password mismatch)", req.account));
                        return outputs;
                    }
                    self.log(&format!(
                        "LOGIN_REQUEST account={} client_version={} len={}",
                        req.account, req.client_version, req.length
                    ));
                    self.flow.account = Some(req.account.clone());
                    let server_time = (self.now_fn)();
                    outputs.push(self.build_connect_request(server_time));
                    self.log("sent ConnectRequest");
                    self.flow.phase = Phase::AwaitConnectResponse;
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
            Phase::AwaitConnectResponse => {
                if let Some(cookie) = protocol::parse_connect_response(datagram) {
                    if cookie != self.flow.cookie {
                        self.log(&format!(
                            "CONNECT_RESPONSE cookie mismatch (expected {}, got {cookie})",
                            self.flow.cookie
                        ));
                        return outputs;
                    }
                    self.log("CONNECT_RESPONSE received");
                    if let Some(account) = self.flow.account.clone() {
                        match self.build_login_character_set(&account).await {
                            Ok(pkt) => {
                                outputs.push(pkt);
                                self.log("sent LoginLoginCharacterSet");
                            }
                            Err(err) => {
                                self.log(&format!(
                                    "STORE_ERROR login_character_set({account}): {err}"
                                ));
                                return outputs;
                            }
                        }
                    }
                    outputs.push(self.build_ddd_interrogation());
                    self.log("sent DDDInterrogation");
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
                    self.log("DDD_RESPONSE_UP_TO_DATE received");
                    self.flow.phase = Phase::AwaitEnterWorldRequest;
                }
                // Some clients send the enter-world request before the DDD
                // response; tolerate either order (the world login does not
                // depend on the DDD handshake completing).
                Some((_id, opcode, _payload))
                    if *opcode == OPCODE_LOGIN_SEND_ENTER_WORLD_REQUEST =>
                {
                    self.handle_enter_world_request(&mut outputs);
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
                    self.handle_enter_world_request(&mut outputs);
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
                        self.log(&format!(
                            "LOGIN_SEND_ENTER_WORLD received account={} character_id={}",
                            parsed_enter.account, parsed_enter.character_id
                        ));
                        self.flow.character_id = Some(parsed_enter.character_id);
                        self.flow.account = Some(parsed_enter.account.clone());
                        self.flow.character_name = self
                            .character_name_for(&parsed_enter.account, parsed_enter.character_id)
                            .await;

                        outputs.push(self.build_world_info().await);
                        outputs.push(self.build_login_create_player(parsed_enter.character_id));
                        outputs.push(self.build_movement_position_event(parsed_enter.character_id));
                        self.log("sent WorldInfo + CreatePlayer + PositionEvent");

                        // Experience gaining: welcome grant on world entry.
                        let mut stats = self.load_stats(parsed_enter.character_id).await;
                        let leveled = stats.gain_experience(WELCOME_EXPERIENCE);
                        if leveled {
                            self.log(&format!(
                                "LEVEL_UP {} level={} total={}",
                                parsed_enter.character_id, stats.level, stats.total_experience
                            ));
                        }
                        self.log(&format!(
                            "WELCOME_EXPERIENCE id={} total={} available={} level={}",
                            parsed_enter.character_id,
                            stats.total_experience,
                            stats.available_experience,
                            stats.level
                        ));
                        if let Err(err) = self
                            .store
                            .save_stats(parsed_enter.character_id, &stats)
                            .await
                        {
                            self.log(&format!(
                                "STORE_ERROR save_stats({}): {err}",
                                parsed_enter.character_id
                            ));
                        }
                        outputs.push(self.build_private_update_int64(
                            PropertyInt64::TotalExperience,
                            stats.total_experience as i64,
                        ));
                        outputs.push(self.build_private_update_int64(
                            PropertyInt64::AvailableExperience,
                            stats.available_experience as i64,
                        ));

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
                    self.handle_ordered_game_action(payload, &mut outputs).await;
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

    /// Handle a LoginSendEnterWorldRequest datagram (0xF7C8).
    /// Returns the outbound packets (LoginEnterGameServerReady) and logs.
    fn handle_enter_world_request(&mut self, outputs: &mut Vec<Vec<u8>>) {
        self.log("LOGIN_SEND_ENTER_WORLD_REQUEST received");
        outputs.push(self.build_login_enter_game_server_ready());
        self.log("sent LoginEnterGameServerReady");
        self.flow.phase = Phase::AwaitEnterWorld;
    }

    // ---- packet builders ------------------------------------------------

    /// Build a single-fragment S2C packet; bumps the sequence numbers.
    fn build_s2c_message(&mut self, opcode: u32, payload: &[u8]) -> Vec<u8> {
        // Every packet after the handshake is encrypted (ACE: NetworkBundle
        // sets both flags for game messages). The key for this packet is its
        // sequence: the generator hands out one key per new packet.
        let key = self.flow.issac.as_mut().map(|isaac| isaac.next_key());
        let pkt = protocol::build_s2c_fragment_packet(
            self.flow.server_sequence,
            self.flow.table,
            0xB,
            self.flow.fragment_sequence,
            opcode,
            payload,
            key,
        );
        self.flow.server_sequence += 1;
        self.flow.fragment_sequence += 1;
        pkt
    }

    fn build_connect_request(&mut self, server_time: f64) -> Vec<u8> {
        // A fresh outgoing seed per connection, as ACE generates one per
        // session. The pack is the server's answer to the client's login
        // request; the retail client verifies every later packet's checksum
        // against it.
        self.flow.seed_counter += 1;
        let mix = (server_time.to_bits())
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(self.flow.seed_counter as u64 ^ 0x1B4D_31A5_542A_EFD3u64);
        let outgoing_seed = mix as u32 ^ (mix >> 32) as u32;
        self.flow.outgoing_seed = outgoing_seed;
        self.flow.issac = Some(ISAAC::new(outgoing_seed));

        // The retail client requires the connect request to carry sequence 0
        // (retail: ClientNet::HandleConnectionRequest); the low 16 bits of the
        // server's seconds are the header time, as ACE does.
        protocol::build_connect_request_packet(protocol::ConnectRequestParams {
            sequence: 0,
            server_time,
            cookie: self.flow.cookie,
            net_id: self.flow.net_id,
            outgoing_seed,
            incoming_seed: 0x1e4d_9a2c, // arbitrary; the client does not use it to verify us
            unknown: 0,
            server_id: 0xB,
            time: server_time as u64 as u16,
            iteration: 0x01,
        })
    }

    fn build_character_error(&mut self, reason: CharacterErrorType) -> Vec<u8> {
        let msg = CharacterCharacterError { reason };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_CHARACTER_CHARACTER_ERROR, &payload)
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

    async fn build_login_character_set(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<u8>, StoreError> {
        let account = self.characters_for(account_name).await?;
        let characters: Vec<CharacterIdentity> = account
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
        Ok(self.build_s2c_message(OPCODE_LOGIN_LOGIN_CHARACTER_SET, &payload))
    }

    fn build_login_enter_game_server_ready(&mut self) -> Vec<u8> {
        let msg = LoginEnterGameServerReady {};
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_ENTER_GAME_SERVER_READY, &payload)
    }

    async fn build_world_info(&mut self) -> Vec<u8> {
        let info = self.store.world_info().await.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR world_info: {err}"));
            WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            }
        });
        let msg = LoginWorldInfo {
            connections: 1,
            max_connections: info.max_connections,
            world_name: info.name,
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

    // ---- experience/attribute/vital state helpers ----

    /// Load a character's stats; default innate stats on miss or error.
    async fn load_stats(&self, character_id: u32) -> CharacterStats {
        match self.store.get_stats(character_id).await {
            Ok(Some(stats)) => stats,
            Ok(None) => CharacterStats::new(),
            Err(err) => {
                self.log(&format!(
                    "STORE_ERROR get_stats({character_id}): {err} — using defaults"
                ));
                CharacterStats::new()
            }
        }
    }

    /// Pure mapping: wire `AttributeId` value (1..6) -> attribute index.
    fn attribute_index_of(id: u32) -> Option<usize> {
        match id {
            0x1 => Some(0), // Strength
            0x2 => Some(1), // Endurance
            0x3 => Some(2), // Quickness
            0x4 => Some(3), // Coordination
            0x5 => Some(4), // Focus
            0x6 => Some(5), // Self
            _ => None,
        }
    }

    /// Pure mapping: wire `VitalId` value (1, 3, 5) -> vital index.
    fn vital_index_of(id: u32) -> Option<usize> {
        match id {
            0x1 => Some(0), // MaximumHealth
            0x3 => Some(1), // MaximumStamina
            0x5 => Some(2), // MaximumMana
            _ => None,
        }
    }

    fn attribute_key(index: usize) -> AttributeId {
        match index {
            0 => AttributeId::Strength,
            1 => AttributeId::Endurance,
            2 => AttributeId::Quickness,
            3 => AttributeId::Coordination,
            4 => AttributeId::Focus,
            _ => AttributeId::Self_,
        }
    }

    fn vital_key(index: usize) -> VitalId {
        match index {
            0 => VitalId::MaximumHealth,
            1 => VitalId::MaximumStamina,
            _ => VitalId::MaximumMana,
        }
    }

    fn attribute_name(index: usize) -> &'static str {
        match index {
            0 => "Strength",
            1 => "Endurance",
            2 => "Quickness",
            3 => "Coordination",
            4 => "Focus",
            _ => "Self",
        }
    }

    fn vital_name(index: usize) -> &'static str {
        match index {
            0 => "Health",
            1 => "Stamina",
            _ => "Mana",
        }
    }

    fn next_int64_sequence(&mut self, property: &PropertyInt64) -> u8 {
        let idx = match property {
            PropertyInt64::TotalExperience => 0,
            PropertyInt64::AvailableExperience => 1,
            _ => 0,
        };
        self.flow.int64_sequence[idx] = self.flow.int64_sequence[idx].wrapping_add(1);
        self.flow.int64_sequence[idx]
    }

    fn build_private_update_int64(&mut self, key: PropertyInt64, value: i64) -> Vec<u8> {
        let sequence = self.next_int64_sequence(&key);
        let msg = QualitiesPrivateUpdateInt64 {
            sequence,
            key,
            value,
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_INT64, &payload)
    }

    fn build_private_update_attribute(
        &mut self,
        index: usize,
        stat: &crate::experience::AttributeStat,
    ) -> Vec<u8> {
        self.flow.attribute_sequence[index] = self.flow.attribute_sequence[index].wrapping_add(1);
        let sequence = self.flow.attribute_sequence[index];
        let msg = QualitiesPrivateUpdateAttribute {
            sequence,
            key: Self::attribute_key(index),
            value: AttributeInfo {
                points_raised: stat.ranks,
                innate_points: stat.innate,
                experience_spent: stat.experience_spent,
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE, &payload)
    }

    fn build_private_update_attribute2nd(
        &mut self,
        index: usize,
        stat: &crate::experience::VitalStat,
    ) -> Vec<u8> {
        self.flow.vital_sequence[index] = self.flow.vital_sequence[index].wrapping_add(1);
        let sequence = self.flow.vital_sequence[index];
        let msg = QualitiesPrivateUpdateAttribute2nd {
            sequence,
            key: Self::vital_key(index),
            value: SecondaryAttributeInfo {
                attribute: AttributeInfo {
                    points_raised: stat.ranks,
                    innate_points: stat.innate,
                    experience_spent: stat.experience_spent,
                },
                current: stat.current,
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_QUALITIES_PRIVATE_UPDATE_ATTRIBUTE2ND, &payload)
    }

    async fn handle_train_attribute(
        &mut self,
        index: usize,
        amount: u32,
        outputs: &mut Vec<Vec<u8>>,
    ) {
        let character_id = self.flow.character_id.unwrap_or(1);
        let mut stats = self.load_stats(character_id).await;
        let outcome = stats.train_attribute(index, amount);
        if outcome.ranks_gained > 0 {
            self.log(&format!(
                "ATTR_UP {} ranks={} spent={}",
                Self::attribute_name(index),
                stats.attributes[index].ranks,
                outcome.experience_spent
            ));
        } else {
            self.log(&format!(
                "ATTR_TRAIN_DENIED {} amount={} available={}",
                Self::attribute_name(index),
                amount,
                stats.available_experience
            ));
        }
        if let Err(err) = self.store.save_stats(character_id, &stats).await {
            self.log(&format!("STORE_ERROR save_stats({character_id}): {err}"));
        }
        outputs.push(self.build_private_update_attribute(index, &stats.attributes[index]));
        outputs.push(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
    }

    async fn handle_train_vital(&mut self, index: usize, amount: u32, outputs: &mut Vec<Vec<u8>>) {
        let character_id = self.flow.character_id.unwrap_or(1);
        let mut stats = self.load_stats(character_id).await;
        let outcome = stats.train_vital(index, amount);
        if outcome.ranks_gained > 0 {
            self.log(&format!(
                "VITAL_UP {} ranks={} spent={} current={}",
                Self::vital_name(index),
                stats.vitals[index].ranks,
                outcome.experience_spent,
                stats.vitals[index].current
            ));
        } else {
            self.log(&format!(
                "VITAL_TRAIN_DENIED {} amount={} available={}",
                Self::vital_name(index),
                amount,
                stats.available_experience
            ));
        }
        if let Err(err) = self.store.save_stats(character_id, &stats).await {
            self.log(&format!("STORE_ERROR save_stats({character_id}): {err}"));
        }
        outputs.push(self.build_private_update_attribute2nd(index, &stats.vitals[index]));
        outputs.push(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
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
    async fn handle_char_gen_result(&mut self, payload: &[u8], outputs: &mut Vec<Vec<u8>>) {
        if let Some(parsed) = protocol::parse_char_gen_result(payload) {
            let now = (self.now_fn)();
            match self
                .store
                .add_character(&parsed.account, &parsed.name, now)
                .await
            {
                Ok(Some(id)) => {
                    self.log(&format!(
                        "Created character {} (id {}) for account {}",
                        parsed.name, id, parsed.account
                    ));
                    let account = parsed.account;
                    match self.build_login_character_set(&account).await {
                        Ok(pkt) => outputs.push(pkt),
                        Err(err) => {
                            self.log(&format!(
                                "STORE_ERROR login_character_set({account}): {err}"
                            ));
                        }
                    }
                }
                Ok(None) => {
                    self.log(&format!(
                        "Failed to add character {} to unknown account {}",
                        parsed.name, parsed.account
                    ));
                }
                Err(err) => {
                    self.log(&format!(
                        "STORE_ERROR add_character({}): {err}",
                        parsed.account
                    ));
                }
            }
        } else {
            self.log(&format!(
                "UNPARSEABLE_CHARGEN_RESULT size={} payload={}",
                payload.len(),
                hex_preview(payload),
            ));
        }
    }

    /// Handle an Ordered_GameAction: echo chat/emotes, handle training, ack
    /// teleports/AFK.
    async fn handle_ordered_game_action(&mut self, payload: &[u8], outputs: &mut Vec<Vec<u8>>) {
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
                    self.handle_teleport(
                        outputs,
                        &name_of_game_action_opcode(action.action_opcode),
                    );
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
                GAME_ACTION_TRAIN_ATTRIBUTE => {
                    match protocol::parse_train_attribute(&action.action_data) {
                        Some((id, experience)) => match Self::attribute_index_of(id) {
                            Some(index) => {
                                self.handle_train_attribute(index, experience, outputs)
                                    .await
                            }
                            None => self.log(&format!(
                                "INVALID_TRAIN_ATTRIBUTE id=0x{id:04x} (not a known attribute)"
                            )),
                        },
                        None => self.log(&format!(
                            "UNPARSEABLE_TRAIN_ATTRIBUTE size={}",
                            action.action_data.len()
                        )),
                    }
                }
                GAME_ACTION_TRAIN_ATTRIBUTE_2ND => {
                    match protocol::parse_train_attribute2nd(&action.action_data) {
                        Some((id, experience)) => match Self::vital_index_of(id) {
                            Some(index) => {
                                self.handle_train_vital(index, experience, outputs).await
                            }
                            None => self.log(&format!(
                                "INVALID_TRAIN_VITAL id=0x{id:04x} (not a known vital)"
                            )),
                        },
                        None => self.log(&format!(
                            "UNPARSEABLE_TRAIN_VITAL size={}",
                            action.action_data.len()
                        )),
                    }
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
                // Do not log the datagram's payload in full here: an
                // unparseable login-request datagram may carry credentials.
                let preview = hex_preview(datagram);
                self.log(&format!(
                    "UNHANDLED_MESSAGE phase={} flags=0x{:08x} size={} (unparseable datagram) payload={}",
                    phase.as_str(),
                    flags,
                    datagram.len(),
                    preview,
                ));
            }
        }
    }
}
