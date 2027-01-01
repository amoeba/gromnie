//! A small, headless UDP client for exercising the prototype server.
//!
//! This crate deliberately depends only on `asheron-rs` and the shared server
//! core. The native client has its own scene/event machinery; this binary
//! instead serializes typed protocol messages, sends the core's packet framing,
//! and reads replies with asheron-rs readers.
//!
//! Environment variables: `SERVER`, `ACCOUNT`, `PASSWORD`, `TICKET` (a signed
//! login ticket; when set, it is sent with the GlsTicket auth type instead of
//! `PASSWORD`), `LOGIN_ONLY=1` (stop after the character roster, without
//! entering the world), `CHARACTER`, `CREATE` (the name of a character to
//! create first), `CHAT`, `EMOTE`, `SOUL_EMOTE`, `TELEPORT`, `AFK`, and
//! `AFK_MESSAGE`.

use std::collections::VecDeque;
use std::io::Cursor;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use asheron_rs::enums::{NetAuthType, PacketHeaderFlags};
use asheron_rs::gameactions::{
    CharacterLoginCompleteNotification, CharacterTeleToLifestone, CharacterTeleToMarketplace,
    CharacterTeleToPKArena, CharacterTeleToPKLArena, CommunicationEmote,
    CommunicationSetAFKMessage, CommunicationSetAFKMode, CommunicationSoulEmote, CommunicationTalk,
    HouseTeleToHouse, HouseTeleToMansion,
};
use asheron_rs::message::{C2SMessage, GameActionMessage, GameEventMessage, S2CMessage};
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{
    BlobFragments, CharacterIdentity, ConnectRequestHeader, ObjectId, PackableList,
};
use asheron_rs::writers::{write_i32, write_packable_list, write_string, write_u32, write_u64};
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::protocol::{build_c2s_fragment_packet, build_c2s_packet, encode_message};
use tokio::net::UdpSocket;

const PHASE_TIMEOUT: Duration = Duration::from_secs(15);
const ECHO_TIMEOUT: Duration = Duration::from_secs(10);
/// Going to a lifestone or a house takes 15 seconds.
const TELEPORT_TIMEOUT: Duration = Duration::from_secs(25);

struct UdpClient {
    socket: UdpSocket,
    client_id: u16,
    table: u16,
    sealer: PacketSealer,
    fragment_sequence: u32,
    action_sequence: u32,
    pending_messages: VecDeque<S2CMessage>,
}

#[allow(clippy::large_enum_variant)]
enum ServerMessage {
    Connect(ConnectRequestHeader, u16),
    Message(S2CMessage),
    Ignored,
}

impl UdpClient {
    async fn connect(server: &str) -> Result<Self, String> {
        let socket = UdpSocket::bind("0.0.0.0:0")
            .await
            .map_err(|err| format!("bind UDP socket: {err}"))?;
        socket
            .connect(server)
            .await
            .map_err(|err| format!("connect UDP socket to {server}: {err}"))?;
        Ok(Self {
            socket,
            client_id: 0,
            table: 0,
            sealer: PacketSealer::default(),
            fragment_sequence: 1,
            action_sequence: 0,
            pending_messages: VecDeque::new(),
        })
    }

    async fn send_login(
        &mut self,
        account: &str,
        auth_type: NetAuthType,
        secret: &str,
    ) -> Result<(), String> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| err.to_string())?
            .as_secs() as i32;
        let payload = login_request_payload(account, auth_type, secret, timestamp)?;

        let packet = build_c2s_packet(
            0,
            PacketHeaderFlags::LOGIN_REQUEST,
            0,
            0,
            payload.len() as u16,
            0,
            &payload,
        );
        self.socket
            .send(&self.sealer.seal(&packet))
            .await
            .map_err(|err| format!("send LoginRequest: {err}"))?;
        Ok(())
    }

    async fn send_connect_response(&mut self, cookie: u64) -> Result<(), String> {
        let payload = cookie.to_le_bytes();
        let packet = build_c2s_packet(
            0,
            PacketHeaderFlags::CONNECT_RESPONSE,
            self.client_id,
            0,
            payload.len() as u16,
            self.table,
            &payload,
        );
        self.socket
            .send(&self.sealer.seal(&packet))
            .await
            .map_err(|err| format!("send ConnectResponse: {err}"))?;
        Ok(())
    }

    async fn send_message(&mut self, message: C2SMessage) -> Result<(), String> {
        self.send_fragmented(encode_message(&message)).await
    }

    async fn send_action(&mut self, action: GameActionMessage) -> Result<(), String> {
        let message = C2SMessage::OrderedGameAction {
            sequence: self.action_sequence,
            action,
        };
        self.action_sequence = self.action_sequence.wrapping_add(1);
        self.send_message(message).await
    }

    async fn send_fragmented(&mut self, message: Vec<u8>) -> Result<(), String> {
        let packet = build_c2s_fragment_packet(
            0, // The sealer sets the sequence.
            self.table,
            self.client_id,
            self.fragment_sequence,
            u32::from_le_bytes(message[0..4].try_into().expect("datagram has an opcode")),
            &message[4..],
        );
        self.fragment_sequence = self.fragment_sequence.wrapping_add(1);
        self.socket
            .send(&self.sealer.seal(&packet))
            .await
            .map_err(|err| format!("send fragmented message: {err}"))?;
        Ok(())
    }

    async fn send_character_creation(&mut self, account: &str, name: &str) -> Result<(), String> {
        self.send_fragmented(ace_character_creation(account, name)?)
            .await
    }

    fn parse_fragment_message(data: Vec<u8>) -> Option<S2CMessage> {
        S2CMessage::read(&mut Cursor::new(data)).ok()
    }

    async fn receive(&mut self, deadline: Instant) -> Result<ServerMessage, String> {
        const FRAGMENT_HEADER_SIZE: usize = 16;

        if let Some(message) = self.pending_messages.pop_front() {
            return Ok(ServerMessage::Message(message));
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out waiting for server reply".to_string());
        }

        let mut buffer = [0u8; 65_535];
        let size = tokio::time::timeout(remaining, self.socket.recv(&mut buffer))
            .await
            .map_err(|_| "timed out waiting for server reply".to_string())?
            .map_err(|err| format!("receive UDP datagram: {err}"))?;
        self.sealer.receive(&buffer[..size]);
        let mut cursor = Cursor::new(&buffer[..size]);
        let packet =
            S2CPacket::read(&mut cursor).map_err(|err| format!("read AC packet: {err}"))?;

        if let Some(connect) = packet.connect_request {
            return Ok(ServerMessage::Connect(connect, packet.iteration));
        }

        if let Some(fragment) = packet.fragments {
            if let Some(message) = Self::parse_fragment_message(fragment.data) {
                self.pending_messages.push_back(message);
            }
            // The generated S2CPacket reader only reads the first
            // BlobFragment; read any trailing fragments in the same packet.
            while (cursor.position() as usize) + FRAGMENT_HEADER_SIZE <= size {
                let start = cursor.position() as usize;
                let fragment_size =
                    u16::from_le_bytes([buffer[start + 10], buffer[start + 11]]) as usize;
                if fragment_size < FRAGMENT_HEADER_SIZE || fragment_size > size - start {
                    break;
                }
                match BlobFragments::read(&mut cursor) {
                    Ok(fragment) => {
                        if let Some(message) = Self::parse_fragment_message(fragment.data) {
                            self.pending_messages.push_back(message);
                        }
                    }
                    Err(_) => break,
                }
            }
            if let Some(message) = self.pending_messages.pop_front() {
                return Ok(ServerMessage::Message(message));
            }
            // Some prototype world-state messages contain values not yet
            // represented by asheron-rs; keep receiving datagrams.
            return Ok(ServerMessage::Ignored);
        }

        if packet.flags.contains(PacketHeaderFlags::ACK_SEQUENCE)
            || packet.flags.contains(PacketHeaderFlags::TIME_SYNC)
        {
            return Ok(ServerMessage::Ignored);
        }
        Err("received an AC packet without a connect request or fragment".to_string())
    }
}

fn write_error(error: Box<dyn std::error::Error>) -> String {
    error.to_string()
}

/// The body of a LoginRequest (everything after the packet header): regular AC
/// strings plus the ACE timestamp field and a String32L secret, which is a
/// password or a login ticket depending on `auth_type`. Every field is written
/// through asheron-rs; core supplies packet framing.
fn login_request_payload(
    account: &str,
    auth_type: NetAuthType,
    secret: &str,
    timestamp: i32,
) -> Result<Vec<u8>, String> {
    let mut payload = Vec::new();
    let mut cursor = Cursor::new(&mut payload);
    write_string(&mut cursor, "1802").map_err(write_error)?;
    write_u32(&mut cursor, 0).map_err(write_error)?;
    asheron_rs::writers::ACWritable::write(&auth_type, &mut cursor).map_err(write_error)?;
    write_u32(&mut cursor, 0).map_err(write_error)?;
    write_i32(&mut cursor, timestamp).map_err(write_error)?;
    write_string(&mut cursor, &account.to_lowercase()).map_err(write_error)?;
    write_string(&mut cursor, "").map_err(write_error)?;
    asheron_rs::writers::write_string32l(&mut cursor, secret, false).map_err(write_error)?;
    Ok(payload)
}

fn ace_character_creation(account: &str, name: &str) -> Result<Vec<u8>, String> {
    // ACE's CharGenResult predates protocol.xml: heritage/gender and style
    // fields are u32, and the inner account string is omitted. asheron-rs has
    // the primitive writers but no ACE-specific type, so this is the documented
    // ACE layout written with those writers rather than fabricated packet bytes.
    let mut message = Vec::new();
    let mut cursor = Cursor::new(&mut message);
    write_u32(&mut cursor, 0xF656).map_err(write_error)?;
    write_string(&mut cursor, account).map_err(write_error)?;
    for value in [1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] {
        write_u32(&mut cursor, value).map_err(write_error)?;
    }
    for _ in 0..6 {
        write_u64(&mut cursor, 0).map_err(write_error)?;
    }
    // Template, attributes, slot and class
    for value in [1, 10, 10, 10, 10, 10, 10, 0, 0] {
        write_u32(&mut cursor, value).map_err(write_error)?;
    }
    write_packable_list(
        &mut cursor,
        &PackableList {
            // One for each skill. All of them are inactive.
            count: 55,
            list: vec![0u32; 55],
        },
    )
    .map_err(write_error)?;
    write_string(&mut cursor, name).map_err(write_error)?;
    for value in [0, 0, 0, 0] {
        write_u32(&mut cursor, value).map_err(write_error)?;
    }
    Ok(message)
}

fn character_id(character: &CharacterIdentity) -> u32 {
    character.character_id.0
}

fn find_character(characters: &[CharacterIdentity], name: &str) -> Option<CharacterIdentity> {
    characters
        .iter()
        .find(|character| character.name.eq_ignore_ascii_case(name))
        .cloned()
}

async fn send_enter_request(client: &mut UdpClient) -> Result<(), String> {
    client
        .send_message(C2SMessage::LoginSendEnterWorldRequest(
            asheron_rs::messages::c2s::LoginSendEnterWorldRequest {},
        ))
        .await
}

async fn wait_for_echo(client: &mut UdpClient, expected: &str, kind: &str) -> Result<(), String> {
    let deadline = Instant::now() + ECHO_TIMEOUT;
    loop {
        match client.receive(deadline).await? {
            ServerMessage::Message(S2CMessage::CommunicationHearSpeech(message))
                if kind == "chat" && message.message == expected =>
            {
                println!("SUCCESS: chat echo received: {expected:?}");
                return Ok(());
            }
            ServerMessage::Message(S2CMessage::CommunicationHearEmote(message))
                if kind == "emote" && message.text == expected =>
            {
                println!("SUCCESS: emote echo received: {expected:?}");
                return Ok(());
            }
            ServerMessage::Message(S2CMessage::CommunicationHearSoulEmote(message))
                if kind == "soul emote" && message.text == expected =>
            {
                println!("SUCCESS: soul emote echo received: {expected:?}");
                return Ok(());
            }
            _ => {}
        }
    }
}

async fn run() -> Result<(), String> {
    let server = std::env::var("SERVER").unwrap_or_else(|_| "127.0.0.1:9000".to_string());
    let account = std::env::var("ACCOUNT").unwrap_or_else(|_| "testuser".to_string());
    let password = std::env::var("PASSWORD").unwrap_or_else(|_| "testpass".to_string());
    let ticket = std::env::var("TICKET")
        .ok()
        .filter(|ticket| !ticket.is_empty());
    let login_only = std::env::var("LOGIN_ONLY").is_ok_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    let character = std::env::var("CHARACTER").unwrap_or_else(|_| "Hero".to_string());
    let create_name = std::env::var("CREATE").ok();
    let chat_text = std::env::var("CHAT").ok();
    let emote_text = std::env::var("EMOTE").ok();
    let soul_emote_text = std::env::var("SOUL_EMOTE").ok();
    let teleport_name = std::env::var("TELEPORT").ok();
    let afk_mode = std::env::var("AFK").ok();
    let afk_message = std::env::var("AFK_MESSAGE").ok();

    println!("Connecting to {server} ...");
    let mut client = UdpClient::connect(&server)
        .await
        .map_err(|err| format!("connect: {err}"))?;
    let (auth_type, secret) = match &ticket {
        Some(ticket) => (NetAuthType::GlsTicket, ticket.as_str()),
        None => (NetAuthType::AccountPassword, password.as_str()),
    };
    client
        .send_login(&account, auth_type, secret)
        .await
        .map_err(|err| format!("login request: {err}"))?;

    let mut characters = Vec::new();
    let mut sent_ddd_response = false;
    let mut sent_creation = false;
    let mut requested_enter = false;
    let mut selected_character = None;
    let login_deadline = Instant::now() + PHASE_TIMEOUT;
    while !requested_enter {
        match client
            .receive(login_deadline)
            .await
            .map_err(|err| format!("login handshake: {err}"))?
        {
            ServerMessage::Connect(connect, table) => {
                client.client_id = connect.net_id as u16;
                client.table = table;
                client
                    .send_connect_response(connect.cookie)
                    .await
                    .map_err(|err| format!("connect response: {err}"))?;
            }
            ServerMessage::Message(S2CMessage::LoginLoginCharacterSet(roster)) => {
                characters = roster.characters.list;
                println!("Logged in — characters on account {account:?}:");
                for character in &characters {
                    println!("  - {} (ID: {})", character.name, character_id(character));
                }
                if login_only {
                    println!("SUCCESS: logged in");
                    return Ok(());
                }
                if let Some(name) = &create_name
                    && !sent_creation
                {
                    client
                        .send_character_creation(&account, name)
                        .await
                        .map_err(|err| format!("character creation: {err}"))?;
                    println!("Requested creation of character {name:?}");
                    sent_creation = true;
                } else if characters.is_empty() {
                    return Err("the account has no characters; use CREATE to add one".into());
                }
            }
            ServerMessage::Message(S2CMessage::DDDInterrogationMessage(_)) => {
                if !sent_ddd_response {
                    client
                        .send_message(C2SMessage::DDDInterrogationResponseMessage(
                            asheron_rs::messages::c2s::DDDInterrogationResponseMessage {
                                language: 0,
                                files: PackableList {
                                    count: 0,
                                    list: Vec::new(),
                                },
                            },
                        ))
                        .await
                        .map_err(|err| format!("DDD response: {err}"))?;
                    sent_ddd_response = true;
                }
            }
            ServerMessage::Message(S2CMessage::CharacterCharacterError(error)) => {
                return Err(format!("server character error: {error:?}"));
            }
            _ => {}
        }

        if !requested_enter && sent_ddd_response && !characters.is_empty() {
            selected_character = if let Some(name) = &create_name {
                find_character(&characters, name)
            } else {
                find_character(&characters, &character)
            };
            if selected_character.is_some() {
                send_enter_request(&mut client)
                    .await
                    .map_err(|err| format!("enter-world request: {err}"))?;
                requested_enter = true;
                println!("Requested world entry");
            }
        }
    }

    let world_character = selected_character.ok_or_else(|| {
        format!(
            "character select: character {:?} was not found",
            create_name.as_deref().unwrap_or(&character)
        )
    })?;
    let world_deadline = Instant::now() + PHASE_TIMEOUT;
    loop {
        match client
            .receive(world_deadline)
            .await
            .map_err(|err| format!("enter world: {err}"))?
        {
            ServerMessage::Message(S2CMessage::LoginEnterGameServerReady(_)) => {
                client
                    .send_message(C2SMessage::LoginSendEnterWorld(
                        asheron_rs::messages::c2s::LoginSendEnterWorld {
                            character_id: ObjectId(character_id(&world_character)),
                            account: account.clone(),
                        },
                    ))
                    .await
                    .map_err(|err| format!("send LoginSendEnterWorld: {err}"))?;
            }
            ServerMessage::Message(S2CMessage::LoginCreatePlayer(_)) => {
                client
                    .send_action(GameActionMessage::CharacterLoginCompleteNotification(
                        CharacterLoginCompleteNotification {},
                    ))
                    .await
                    .map_err(|err| format!("login complete notification: {err}"))?;
                println!(
                    "Entered world as {:?} ({})",
                    world_character.name,
                    character_id(&world_character)
                );
                break;
            }
            ServerMessage::Message(S2CMessage::CharacterCharacterError(error)) => {
                return Err(format!("server character error entering world: {error:?}"));
            }
            _ => {}
        }
    }

    if let Some(text) = &chat_text {
        client
            .send_action(GameActionMessage::CommunicationTalk(CommunicationTalk {
                message: text.clone(),
            }))
            .await
            .map_err(|err| format!("chat: {err}"))?;
        println!("Sent chat: {text:?}");
        wait_for_echo(&mut client, text, "chat")
            .await
            .map_err(|err| format!("chat echo: {err}"))?;
    }
    if let Some(text) = &emote_text {
        client
            .send_action(GameActionMessage::CommunicationEmote(CommunicationEmote {
                message: text.clone(),
            }))
            .await
            .map_err(|err| format!("emote: {err}"))?;
        println!("Sent emote: {text:?}");
        wait_for_echo(&mut client, text, "emote")
            .await
            .map_err(|err| format!("emote echo: {err}"))?;
    }
    if let Some(text) = &soul_emote_text {
        client
            .send_action(GameActionMessage::CommunicationSoulEmote(
                CommunicationSoulEmote {
                    message: text.clone(),
                },
            ))
            .await
            .map_err(|err| format!("soul emote: {err}"))?;
        println!("Sent soul emote: {text:?}");
        wait_for_echo(&mut client, text, "soul emote")
            .await
            .map_err(|err| format!("soul emote echo: {err}"))?;
    }

    if let Some(name) = &teleport_name {
        let action = match name.to_ascii_lowercase().as_str() {
            "pk_arena" | "pkarena" => {
                GameActionMessage::CharacterTeleToPKArena(CharacterTeleToPKArena {})
            }
            "pkl_arena" | "pklarena" => {
                GameActionMessage::CharacterTeleToPKLArena(CharacterTeleToPKLArena {})
            }
            "lifestone" => GameActionMessage::CharacterTeleToLifestone(CharacterTeleToLifestone {}),
            "house" => GameActionMessage::HouseTeleToHouse(HouseTeleToHouse {}),
            "mansion" => GameActionMessage::HouseTeleToMansion(HouseTeleToMansion {}),
            "marketplace" => {
                GameActionMessage::CharacterTeleToMarketplace(CharacterTeleToMarketplace {})
            }
            other => return Err(format!("teleport: unknown target {other:?}")),
        };
        client
            .send_action(action)
            .await
            .map_err(|err| format!("teleport: {err}"))?;
        println!("Sent teleport: {name}");
        let deadline = Instant::now() + TELEPORT_TIMEOUT;
        loop {
            match client
                .receive(deadline)
                .await
                .map_err(|err| format!("teleport echo: {err}"))?
            {
                ServerMessage::Message(S2CMessage::EffectsPlayerTeleport(message)) => {
                    println!(
                        "SUCCESS: teleport acknowledged (sequence {})",
                        message.object_teleport_sequence
                    );
                    break;
                }
                ServerMessage::Message(S2CMessage::OrderedGameEvent { event, .. }) => {
                    if let GameEventMessage::CommunicationWeenieError(error) = *event {
                        return Err(format!("teleport refused: {:?}", error.type_));
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(mode) = &afk_mode {
        let on = matches!(
            mode.to_ascii_lowercase().as_str(),
            "on" | "true" | "1" | "yes"
        );
        client
            .send_action(GameActionMessage::CommunicationSetAFKMode(
                CommunicationSetAFKMode { afk: on },
            ))
            .await
            .map_err(|err| format!("AFK mode: {err}"))?;
        println!("Sent AFK mode: {}", if on { "on" } else { "off" });
        if let Some(message) = &afk_message {
            client
                .send_action(GameActionMessage::CommunicationSetAFKMessage(
                    CommunicationSetAFKMessage {
                        message: message.clone(),
                    },
                ))
                .await
                .map_err(|err| format!("AFK message: {err}"))?;
            println!("Sent AFK message: {message:?}");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        println!("SUCCESS: AFK state sent (server ack logged)");
    }

    if create_name.is_some() {
        println!("SUCCESS: character creation and world entry completed");
    } else if chat_text.is_none()
        && emote_text.is_none()
        && soul_emote_text.is_none()
        && teleport_name.is_none()
        && afk_mode.is_none()
    {
        println!("SUCCESS: connected to worker, listed characters, and entered the world");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAILED: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_server_core::protocol::{ParsedLoginRequest, Secret};

    fn login_packet(auth_type: NetAuthType, secret: &str) -> Vec<u8> {
        let payload =
            login_request_payload("Account", auth_type, secret, 1234).expect("build payload");
        build_c2s_packet(
            0,
            PacketHeaderFlags::LOGIN_REQUEST,
            0,
            0,
            payload.len() as u16,
            0,
            &payload,
        )
    }

    #[test]
    fn ticket_login_request_uses_gls_ticket_auth_type() {
        let ticket = "AgFzZXJ2ZXIBticket-value";
        let packet = login_packet(NetAuthType::GlsTicket, ticket);
        let login = ParsedLoginRequest::parse(&packet).expect("login request parses");
        assert_eq!(login.login_type, NetAuthType::GlsTicket as u32);
        assert_eq!(login.timestamp, 1234);
        assert_eq!(login.account, "account");
        assert!(matches!(&login.secret, Some(Secret::Ticket(value)) if value == ticket));
    }

    #[test]
    fn password_login_request_uses_account_password_auth_type() {
        let packet = login_packet(NetAuthType::AccountPassword, "testpass");
        let login = ParsedLoginRequest::parse(&packet).expect("login request parses");
        assert_eq!(login.login_type, NetAuthType::AccountPassword as u32);
        assert!(matches!(&login.secret, Some(Secret::Password(value)) if value == "testpass"));
    }

    fn spawn_position_pack() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x04u32.to_le_bytes());
        out.extend_from_slice(&0xEDEE_0025u32.to_le_bytes());
        for value in [108.0f32, 108.0, 0.005, 0.945327, 0.0, 0.0, 0.326123] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0u16, 0, 1, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    #[test]
    fn parses_position_and_movement_event() {
        let mut data = 0xF619u32.to_le_bytes().to_vec();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&spawn_position_pack());
        for value in [1u16, 1, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.push(0);
        data.push(0);
        data.extend_from_slice(&0x3Du16.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&[0, 0]);

        match UdpClient::parse_fragment_message(data).expect("event parses") {
            S2CMessage::MovementPositionAndMovementEvent(message) => {
                assert_eq!(message.position.origin.landcell.0, 0xEDEE_0025);
                assert_eq!(message.position.w_quat, Some(0.945327));
                assert_eq!(message.position.object_teleport_sequence, 1);
                match message.movement_data {
                    asheron_rs::types::MovementData::Type0(movement) => {
                        assert_eq!(movement.stance, asheron_rs::enums::StanceMode::NonCombat);
                        assert_eq!(movement.state.flags, 0);
                    }
                    other => panic!("expected Type0, got {other:?}"),
                }
            }
            other => panic!("expected position+movement event, got {other:?}"),
        }
    }

    #[test]
    fn parses_versioned_character_title_table() {
        let mut data = Vec::new();
        for value in [0xF7B0u32, 0x5000_0001, 7, 0x29, 1, 14, 1, 14] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        match UdpClient::parse_fragment_message(data).expect("title event parses") {
            S2CMessage::OrderedGameEvent { event, .. } => match *event {
                GameEventMessage::SocialCharacterTitleTable(title) => {
                    assert_eq!(title.display_title, 14);
                    assert_eq!(title.titles.count, 1);
                    assert_eq!(title.titles.list, vec![14]);
                }
                other => panic!("expected title table, got {other:?}"),
            },
            other => panic!("expected ordered game event, got {other:?}"),
        }
    }
}
