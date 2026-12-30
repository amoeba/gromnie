use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::Arc;

use asheron_rs::enums::{
    GameEvent as GameEventType, GameMessageGroup, MessageQueue, PacketHeaderFlags, S2CMessage,
};

use asheron_rs::gameactions::CharacterLoginCompleteNotification;
use asheron_rs::gameevents::{
    MagicRemoveEnchantment, MagicUpdateEnchantment, TradeAcceptTrade as TradeAcceptTradeEvent,
    TradeAddToTrade, TradeCloseTrade, TradeDeclineTrade as TradeDeclineTradeEvent, TradeOpenTrade,
    TradeRegisterTrade, TradeRemoveFromTrade, TradeResetTrade as TradeResetTradeEvent,
    TradeTradeFailure,
};
use asheron_rs::message::{C2SMessage, GameActionMessage};
use asheron_rs::messages::c2s::{LoginSendEnterWorld, LoginSendEnterWorldRequest};
use asheron_rs::messages::s2c::{
    CommunicationTurbineChat,
    CommunicationTurbineChatType1BlobDispatchTypeVariant as TurbineChatEvent,
    CommunicationTurbineChatType1BlobDispatchTypeVariantType1 as TurbineChatLine,
};
use tokio::sync::{mpsc, watch};

use crate::client::event_queue::EventSender;

// Import from our new modules
use crate::client::connection::ServerInfo;
use crate::client::messages::{OutgoingMessage, OutgoingMessageContent};
use crate::client::pending_message::PendingMessage;
use crate::client::protocol::{
    C2SPacketExt, encode_login_request, encrypt_checksum, mark_as_resent,
};
use crate::client::scene::{
    CharacterCreateScene, CharacterSelectScene, ClientError,
    ConnectingProgress as SceneConnectingProgress, ConnectingScene, EnteringWorldState, ErrorScene,
    InWorldScene, PatchingProgress as ScenePatchingProgress, Scene,
};
use crate::client::session::{Account, ClientSession, ConnectionState, SessionState};

use asheron_rs::network::RawMessage;
use asheron_rs::packets::c2s_packet::C2SPacket;
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{BlobFragments, PackableList};
use asheron_rs::writers::{ACWritable, write_string, write_u32};
use tracing::{debug, error, info, warn};

use crate::client::constants::*;
use crate::client::protocol_conversions::{
    trade_accept_trade_event_to_game_event_msg, trade_add_to_trade_to_game_event_msg,
    trade_close_trade_to_game_event_msg, trade_decline_trade_event_to_game_event_msg,
    trade_failure_to_game_event_msg, trade_register_trade_to_game_event_msg,
    trade_remove_from_trade_to_game_event_msg, trade_reset_trade_event_to_game_event_msg,
};
use crate::client::protocol_coverage::{
    GameEventCoverage, S2cCoverage, game_event_coverage, s2c_coverage,
};
use crate::client::trade::{PendingTradeState, is_outdated};
use crate::client::{ClientEvent, ClientLink, ClientSnapshot, ClientSystemEvent};
#[cfg(not(target_arch = "wasm32"))]
use crate::transport::NativeUdpTransport;
use crate::transport::{ClientTransport, TransportChannel};
use asheron_rs::network::crypto::{Isaac, checksum};
use gromnie_events::{ParsedProtocolMessage, ProtocolEvent};

/// Maximum number of packets we can send without receiving before considering connection dead
const MAX_UNACKED_SENDS: u32 = 20;

/// How many packets are kept in case the server asks for them again. Retail clients
/// keep all until the server acknowledges them. This is for servers that don't, or not
/// for a long time. It's as many as gromnie-server keeps for a client.
const MOST_SENT_PACKETS: usize = 4096;

// NOTE: ConnectingProgress and PatchingProgress are now defined in scene.rs
// Import them from there instead
use crate::client::scene::{ConnectingProgress, PatchingProgress};

// TODO: Don't require both bind_address and connect_address. I had to do this
// to get things to work but I should be able to listen on any random port so
// I'm not sure what I'm doing wrong
pub struct Client {
    pub id: u32,
    pub server: ServerInfo,
    transport: Box<dyn ClientTransport>,
    pub(crate) account: Account,

    // ========== Session-Based Architecture ==========
    pub session: ClientSession, // Protocol state + metadata
    pub scene: Scene,           // UI state

    pub send_count: u32,
    /// The encrypted packets that the server hasn't acknowledged, by sequence number.
    /// It can ask for them again.
    sent_packets: BTreeMap<u32, Vec<u8>>,
    pub recv_count: u32,
    last_ack_sent: u32,      // Track the last sequence we ACKed to the server
    unacked_send_count: u32, // Track how many sends we've done without receiving a packet
    last_receive_time: Option<crate::instant::Instant>, // Track when we last received any packet from server
    fragment_sequence: u32,                             // Counter for outgoing fragment sequences
    next_game_action_sequence: u32,                     // Sequence counter for GameAction messages
    pending_fragments: HashMap<u32, PendingMessage>,    // Track incomplete fragment sequences
    message_queue: VecDeque<RawMessage>,                // Queue of parsed messages to process
    pub(crate) outgoing_message_queue: VecDeque<OutgoingMessage>, // Queue of messages to send with optional delays
    /// Raw event sender to runner. Use `emit`, which publishes the state first.
    pub(crate) raw_event_tx: EventSender,
    /// The state for code that can't wait for the client's lock
    snapshot_tx: watch::Sender<ClientSnapshot>,
    action_rx: mpsc::UnboundedReceiver<gromnie_events::SimpleClientAction>, // Receive actions from handlers
    pub game_action_tx: mpsc::UnboundedSender<GameActionMessage>, // Direct game action sender for scripting
    game_action_rx: mpsc::UnboundedReceiver<GameActionMessage>,   // Receive direct game actions
    pub(crate) ddd_response: Option<OutgoingMessageContent>,      // Cached DDD response for retries
    pub(crate) known_characters: Vec<asheron_rs::types::CharacterIdentity>, // Track characters from list and creation
    // Reconnection state
    reconnect_config: crate::config::ReconnectConfig,
    pub(crate) reconnect_attempt_count: u32, // Track reconnection attempts across state transitions
    pub(crate) reconnect_at: Option<crate::instant::Instant>, // When to attempt reconnection (None if not waiting)
    /// How long a Connecting scene may sit without a response before it is
    /// considered to have timed out. Defaults to 20s; UIs that want faster
    /// login-failure feedback can shorten it with `set_login_timeout`.
    login_timeout: std::time::Duration,
    /// Re-send the LoginRequest while stuck in Connecting. Off by default: a
    /// stalled handshake fails via `check_state_timeout` (20s) instead, and a
    /// rejected login surfaces quickly via the server's `LoginAccountBooted`
    /// message. Opt in with `set_login_retry(true)`.
    retry_login: bool,
    /// UI pacing delay used to make progress bars visible. Set to zero for
    /// headless operation (the facade does this by default).
    pub(crate) ui_delay: std::time::Duration,
    /// Optional character name to auto-login with after receiving character list
    pub(crate) character: Option<String>,
    /// Pending auto-login action to be processed after character list is received
    pub(crate) pending_auto_login: Option<gromnie_events::SimpleClientAction>,
    /// The open trade, from the server's TradeRegisterTrade. Only TradeCloseTrade or
    /// leaving the world ends it: a declined or failed trade can still be accepted.
    pub(crate) pending_trade: Option<PendingTradeState>,
    /// Set by `ClientCommand::Disconnect`: send a Disconnect packet when the loop exits.
    pub(crate) send_disconnect_on_exit: bool,
}

/// A packet that only has a header. Sending it fills in the rest.
fn empty_packet(client_id: u16, table: u16) -> C2SPacket {
    C2SPacket {
        sequence: 0,
        flags: PacketHeaderFlags::empty(),
        checksum: 0,
        recipient_id: client_id,
        time_since_last_packet: 0,
        size: 0,
        iteration: table,
        server_switch: None,
        retransmit_sequences: None,
        reject_sequences: None,
        ack_sequence: None,
        login_request: None,
        world_login_request: None,
        connect_response: None,
        cicmd_command: None,
        time: None,
        echo_time: None,
        flow: None,
        fragments: None,
    }
}

/// The fragment group for a message's queue in protocol.xml.
fn group_for_queue(queue: MessageQueue) -> GameMessageGroup {
    match queue {
        MessageQueue::CLCache => GameMessageGroup::Database,
        MessageQueue::Control => GameMessageGroup::Control,
        MessageQueue::Logon => GameMessageGroup::Logon,
        MessageQueue::SmartBox => GameMessageGroup::SmartBox,
        MessageQueue::UIQueue => GameMessageGroup::UIQueue,
        MessageQueue::Weenie => GameMessageGroup::Weenie,
    }
}

/// The ID retail clients gave a message's fragments: the low 24 bits of the
/// sequence, and a high byte that depended on the group. They were only seen
/// sending the `Logon`, `Database`, `Control` and `Weenie` groups, so the high
/// byte for any other group is a guess.
fn fragment_id(sequence: u32, group: &GameMessageGroup) -> u32 {
    let high_byte = match group {
        GameMessageGroup::Logon | GameMessageGroup::Database => 0x23,
        _ => 0x03,
    };
    high_byte << 24 | (sequence & 0x00FF_FFFF)
}

/// Stable tracing target for unhandled-message diagnostics.
const UNHANDLED_LOG_TARGET: &str = "net";

/// Stable, testable format for unhandled-message diagnostics.
fn unhandled_log_message(message: &RawMessage, reason: &str) -> String {
    format!(
        "Unhandled message opcode=0x{:08X} type={} seq={} bytes={} reason={}",
        message.opcode,
        message.message_type,
        message.sequence,
        message.data.len(),
        reason
    )
}

impl Client {
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn new(
        id: u32,
        address: String,
        name: String,
        password: String,
        character: Option<String>,
        raw_event_tx: EventSender, // Raw event sender to runner
        reconnect: bool,
    ) -> (
        Client,
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) {
        Self::new_with_reconnect(
            id,
            address,
            name,
            password,
            character,
            raw_event_tx,
            reconnect,
        )
        .await
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::expect_used, reason = "nothing works without a socket")]
    pub async fn new_with_reconnect(
        id: u32,
        address: String,
        name: String,
        password: String,
        character: Option<String>,
        raw_event_tx: EventSender, // Raw event sender to runner
        reconnect_enabled: bool,
    ) -> (
        Client,
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) {
        let transport = NativeUdpTransport::bind_ephemeral()
            .await
            .expect("failed to bind client transport");
        Self::new_with_transport(
            id,
            address,
            name,
            password,
            character,
            raw_event_tx,
            reconnect_enabled,
            Box::new(transport),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn new_with_transport(
        id: u32,
        address: String,
        name: String,
        password: String,
        character: Option<String>,
        raw_event_tx: EventSender,
        reconnect_enabled: bool,
        transport: Box<dyn ClientTransport>,
    ) -> (
        Client,
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) {
        // Parse address to extract host and port
        let parts: Vec<&str> = address.split(':').collect();
        let host = parts[0].to_string();
        let login_port = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(9000);

        // Action channel: Handlers send actions back to client
        let (action_tx, action_rx) = mpsc::unbounded_channel();

        // Direct game action channel: scripting host sends GameActionMessage directly
        let (game_action_tx, game_action_rx) = mpsc::unbounded_channel();

        // Build reconnect config from bool
        let reconnect_config = if reconnect_enabled {
            crate::config::ReconnectConfig {
                enabled: true,
                ..Default::default()
            }
        } else {
            crate::config::ReconnectConfig::default()
        };

        const DEFAULT_LOGIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

        let session = ClientSession::new(SessionState::AuthLoginRequest);
        let scene = Scene::Connecting(ConnectingScene::new());
        let snapshot_tx = watch::Sender::new(ClientSnapshot {
            session: session.state.clone(),
            scene: scene.clone(),
        });

        let client = Client {
            id,
            server: ServerInfo::new(host, login_port),
            account: Account { name, password },
            transport,

            // Initialize session-based architecture
            session,
            scene,

            send_count: 0,
            sent_packets: BTreeMap::new(),
            recv_count: 0,
            last_ack_sent: 0,             // Initialize to 0
            unacked_send_count: 0,        // Initialize to 0
            last_receive_time: None,      // Initialize to None
            fragment_sequence: 1,         // Start at 1 as per actestclient
            next_game_action_sequence: 0, // Start at 0 for GameAction sequences
            pending_fragments: HashMap::new(),
            message_queue: VecDeque::new(),
            outgoing_message_queue: VecDeque::new(),
            raw_event_tx, // Raw event sender to runner
            snapshot_tx,
            action_rx,
            game_action_tx,
            game_action_rx,
            ddd_response: None,
            known_characters: Vec::new(),
            send_disconnect_on_exit: false,
            reconnect_config,
            reconnect_attempt_count: 0,
            reconnect_at: None,
            login_timeout: DEFAULT_LOGIN_TIMEOUT,
            ui_delay: std::time::Duration::from_millis(UI_DELAY_MS),
            retry_login: false,
            character,
            pending_auto_login: None,
            pending_trade: None,
        };

        (client, action_tx)
    }

    /// Forget what only applies to the session that's over.
    fn forget_session(&mut self) {
        self.pending_fragments.clear();
        self.pending_trade = None;
        self.send_count = 0;
        self.sent_packets.clear();
        self.recv_count = 0;
        self.last_ack_sent = 0;
        self.unacked_send_count = 0;
        self.fragment_sequence = 1;
        self.next_game_action_sequence = 0;
    }

    /// Give a packet the next sequence number and the key that goes with it.
    /// Returns the key.
    fn encrypt(&mut self, packet: &mut C2SPacket) -> Result<u32, std::io::Error> {
        let connection = self
            .session
            .connection
            .as_mut()
            .ok_or_else(|| std::io::Error::other("Session not established"))?;
        self.send_count += 1;
        packet.sequence = self.send_count;
        packet.flags |= PacketHeaderFlags::ENCRYPTED_CHECKSUM;
        Ok(connection.keys.next_key())
    }

    /// Centralized packet sending for everything without fragments
    /// - ConnectResponse has no sequence number and a plain checksum
    /// - All others are encrypted, as servers can't trust them otherwise
    /// - Id/Table are only set if ClientId > 0 (actestclient line 292-297)
    /// - Automatically includes ACKs when we have received packets that need acknowledging
    async fn send_packet(&mut self, mut packet: C2SPacket) -> Result<(), std::io::Error> {
        // Check if we've sent too many packets without receiving a response
        if self.unacked_send_count >= MAX_UNACKED_SENDS {
            error!(
                target: "net",
                "Sent {} packets without receiving from server - connection appears dead",
                self.unacked_send_count
            );
            self.enter_disconnected();
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "Server not responding",
            ));
        }

        // Also check if we haven't received ANY packet in too long (30 second timeout)
        // This catches the case where we're only sending TimeSync packets but getting no response
        const RECEIVE_TIMEOUT_SECS: u64 = 60;
        if let Some(last_recv) = self.last_receive_time {
            let time_since_last_recv = last_recv.elapsed().as_secs();
            if time_since_last_recv > RECEIVE_TIMEOUT_SECS {
                error!(
                    target: "net",
                    "Haven't received any packet from server in {}s - connection appears dead",
                    time_since_last_recv
                );
                self.enter_disconnected();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "Server not responding",
                ));
            }
        }

        // CRITICAL: Automatically include ACK if we have received packets that need acknowledging
        // This matches actestclient behavior (NetworkManager.Send lines 266-270)
        // The server uses ACKs to determine if the client is still alive!
        // Retail clients never sent one with a ConnectResponse, and gromnie-server ignores that.
        let is_connect_response = packet.flags.contains(PacketHeaderFlags::CONNECT_RESPONSE);
        if self.recv_count > self.last_ack_sent && !is_connect_response {
            let ack_seq = self.recv_count;
            packet = packet.with_ack_sequence(ack_seq); // Safely sets both field and flag
            self.last_ack_sent = ack_seq;
            debug!(target: "net", "📤 Sending ACK for server seq={} in outgoing packet (send_count={})",
                ack_seq, self.send_count);
        } else if self.recv_count > 0 {
            debug!(target: "net", "📤 No new ACK needed (recv_count={}, last_ack_sent={})",
                self.recv_count, self.last_ack_sent);
        }

        // CRITICAL: Only set recipient_id and iteration if ClientId > 0
        // (matches actestclient NetworkManager.Send lines 292-297)
        // When ClientId is 0, these should remain at their default values from packet construction
        // This affects checksum calculation!

        let buffer = if is_connect_response {
            packet.serialize()?
        } else {
            let key = self.encrypt(&mut packet)?;
            let mut buffer = packet.serialize()?;
            encrypt_checksum(&mut buffer, key);
            self.keep(packet.sequence, &buffer);
            buffer
        };

        // Determine destination channel
        let dest_channel = if packet.flags.contains(PacketHeaderFlags::CONNECT_RESPONSE) {
            TransportChannel::World
        } else {
            TransportChannel::Login
        };

        debug!(
            target: "net",
            "Sending packet: seq={}, id={}, flags={:?}, channel={:?}",
            packet.sequence,
            packet.recipient_id,
            packet.flags,
            dest_channel
        );

        self.transport
            .send(&self.server, dest_channel, buffer)
            .await?;
        Ok(())
    }

    /// Keep an encrypted packet, as the server can ask for it again
    fn keep(&mut self, sequence: u32, packet: &[u8]) {
        self.sent_packets.insert(sequence, packet.to_vec());
        if self.sent_packets.len() > MOST_SENT_PACKETS {
            self.sent_packets.pop_first();
        }
    }

    /// Send the packets again that the server asks for. Like retail clients, reject
    /// the request for those that aren't kept anymore.
    async fn resend(&mut self, sequences: &[u32]) -> Result<(), std::io::Error> {
        let mut gone = Vec::new();
        for sequence in sequences {
            let Some(mut packet) = self.sent_packets.get(sequence).cloned() else {
                gone.push(*sequence);
                continue;
            };
            mark_as_resent(&mut packet);
            debug!(target: "net", "Sending packet {} again", sequence);
            self.transport
                .send(&self.server, TransportChannel::Login, packet)
                .await?;
        }
        if gone.is_empty() {
            return Ok(());
        }
        let connection = self
            .session
            .connection
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Session not established"))?;
        let packet = empty_packet(connection.client_id, connection.table);
        let gone = PackableList {
            count: gone.len() as u32,
            list: gone,
        };
        self.send_packet(packet.with_reject_sequences(gone)).await
    }

    pub async fn recv_packet(
        &mut self,
        buf: &mut [u8],
    ) -> Result<(usize, SocketAddr), std::io::Error> {
        self.transport.recv(buf).await
    }

    /// Check if there are messages waiting to be processed
    pub fn has_messages(&self) -> bool {
        !self.message_queue.is_empty()
    }

    /// Process all queued messages
    pub fn process_messages(&mut self) {
        while let Some(message) = self.message_queue.pop_front() {
            self.handle_message(message);
        }
    }

    /// Check if there are pending outgoing messages to send
    pub fn has_pending_outgoing_messages(&self) -> bool {
        // Check if there are any messages ready to be sent
        self.outgoing_message_queue.iter().any(|msg| msg.is_ready())
    }

    /// Handle queued actions, then send every message that's ready.
    pub async fn send_queued(&mut self) -> Result<(), std::io::Error> {
        self.process_actions();
        self.process_game_actions();
        self.send_pending_messages().await
    }

    /// Send all pending outgoing messages that are ready
    pub async fn send_pending_messages(&mut self) -> Result<(), std::io::Error> {
        // Create a temporary queue to hold messages that aren't ready yet
        let mut remaining_messages = VecDeque::new();
        let mut sent = Ok(());

        while let Some(msg) = self.outgoing_message_queue.pop_front() {
            if msg.is_ready() {
                // Send the message content (logging happens in send_outgoing_message)
                sent = self.send_outgoing_message(msg.content).await;
                if sent.is_err() {
                    break;
                }
            } else {
                // Message is not ready yet, keep for later
                remaining_messages.push_back(msg);
            }
        }

        // Put back the messages that aren't ready yet, before what a failure left
        remaining_messages.append(&mut self.outgoing_message_queue);
        self.outgoing_message_queue = remaining_messages;

        sent
    }

    /// Send keep-alive packet (TimeSync) to maintain connection
    /// Note: ACKs should be piggybacked on outgoing packets, not sent standalone
    pub async fn send_keepalive(&mut self) -> Result<(), std::io::Error> {
        if self.session.connection.is_some() {
            debug!(target: "net", "Sending TimeSync keep-alive");
            self.send_timesync().await?;
        }
        Ok(())
    }

    /// Attempt to log in as the specified character
    /// Returns Ok if login was queued, or an error if already attempted or in wrong state
    pub fn attempt_character_login(
        &mut self,
        character_id: u32,
        character_name: String,
        account: String,
    ) -> Result<(), String> {
        // Check that we're in CharacterSelect scene
        if self.scene.as_character_select().is_none() {
            return Err(format!(
                "Cannot login: not in CharacterSelect scene (current scene: {:?})",
                self.scene
            ));
        }

        // Check if we've already attempted login
        if let Some(char_select) = self.scene.as_character_select()
            && char_select.is_entering_world()
        {
            return Err("Login already in progress".to_string());
        }

        // Step 1: Send CharacterEnterWorldRequest (0xF7C8)
        // This tells the server we want to enter the world
        self.queue_c2s_message(C2SMessage::LoginSendEnterWorldRequest(
            LoginSendEnterWorldRequest {},
        ));

        // Update scene to begin entering world
        if let Some(char_select) = self.scene.as_character_select_mut() {
            char_select.begin_entering_world(character_id, character_name.clone(), account.clone());
        }

        // Notify observers that we are entering the world (auto-login path included)
        self.emit(ClientEvent::State(
            crate::client::ClientStateEvent::EnteringWorld,
        ));

        info!(target: "net", "Sent CharacterEnterWorldRequest for character: {} (ID: {})", character_name, character_id);
        Ok(())
    }

    /// Queue an event. What reads it can get the state it's about from a [`ClientLink`],
    /// so change the state first. Only the events of a message's handler wait until it's
    /// done.
    pub(crate) fn emit(&self, event: ClientEvent) {
        self.publish_snapshot();
        self.raw_event_tx.send(event);
    }

    /// Publish the state, for changes that have no event.
    pub(crate) fn publish_snapshot(&self) {
        self.snapshot_tx.send_replace(ClientSnapshot {
            session: self.session.state.clone(),
            scene: self.scene.clone(),
        });
    }

    /// A way to use this client without its lock.
    pub fn link(&self) -> ClientLink {
        ClientLink {
            snapshot: self.snapshot_tx.subscribe(),
            game_actions: self.game_action_tx.clone(),
        }
    }

    /// Emit a strongly-typed protocol event on the raw event channel.
    ///
    /// Dropped silently once nothing is reading events.
    pub(crate) fn emit_protocol(&self, event: gromnie_events::S2CEvent) {
        self.emit(ClientEvent::Protocol(ProtocolEvent::S2C(event)));
    }

    /// Emit a successfully parsed message that has no dedicated typed event.
    ///
    /// The parsed payload is logged on the stable `net` target and forwarded
    /// with full field fidelity, so no protocol message is silently dropped
    /// just because WIT/scripting does not mirror it yet.
    pub(crate) fn emit_parsed(&self, parsed: ParsedProtocolMessage) {
        debug!(
            target: UNHANDLED_LOG_TARGET,
            "Parsed message opcode=0x{:08X} type={} seq={}",
            parsed.opcode, parsed.message_type, parsed.sequence
        );
        self.emit(ClientEvent::Protocol(ProtocolEvent::Parsed(parsed)));
    }

    /// Surface a wire message that has no typed handler (or failed to parse).
    ///
    /// Every such message is logged once with a stable `net` target and emitted
    /// as `ProtocolEvent::Unhandled`, so diagnostics can detect gaps without
    /// guessing from log strings alone.
    pub(crate) fn emit_unhandled(&self, message: &RawMessage, reason: String) {
        warn!(
            target: UNHANDLED_LOG_TARGET,
            "{}",
            unhandled_log_message(message, &reason)
        );
        let event = gromnie_events::UnhandledMessage {
            opcode: message.opcode,
            message_type: message.message_type.clone(),
            sequence: message.sequence,
            data: message.data.clone(),
            reason,
        };
        self.emit(ClientEvent::Protocol(ProtocolEvent::Unhandled(event)));
    }

    /// Emit a client lifecycle event (progress reporting and friends).
    pub(crate) fn emit_progress(&self, event: ClientSystemEvent) {
        self.emit(ClientEvent::System(event));
    }

    /// Send LoginComplete notification to server after receiving initial world state
    /// Also handles the transition to InWorld and emits LoginSucceeded event
    pub fn send_login_complete_notification(&mut self) {
        // Check if we're in CharacterSelect with entering_world state
        let entering = if let Some(char_select) = self.scene.as_character_select() {
            char_select.entering_world.clone()
        } else {
            None
        };

        let Some(entering) = entering else {
            warn!(target: "net", "send_login_complete_notification: not in CharacterSelect or no entering_world state");
            return;
        };

        // Only send once - check if we're already succeeded
        if entering.login_complete {
            info!(target: "net", "LoginComplete notification already sent");
            return;
        }

        info!(target: "net", "Sending LoginComplete notification to server");

        self.queue_game_action(GameActionMessage::CharacterLoginCompleteNotification(
            CharacterLoginCompleteNotification {},
        ));

        let character_id = entering.character_id;
        let character_name = entering.character_name.clone();

        // Mark login as complete in scene
        if let Some(char_select) = self.scene.as_character_select_mut() {
            char_select.mark_login_complete();
        }

        // Transition to InWorld scene now that login is complete
        self.scene = Scene::InWorld(InWorldScene::new(character_id, character_name.clone()));

        // Emit LoginSucceeded event to update UI
        self.emit(ClientEvent::System(ClientSystemEvent::LoginSucceeded {
            character_id,
            character_name,
        }));
        self.emit_scene_changed();
        info!(target: "net", "Scene transition: CharacterSelect -> InWorld");
    }

    /// Send a chat message to the server
    /// This sends a general chat message that will appear as a /say command
    /// TODO: Parse message for @tell, /say, /emote, etc. commands
    fn send_chat_say(&mut self, message: String) {
        use asheron_rs::gameactions::CommunicationTalk;

        info!(target: "net", "Sending chat say: {}", message);

        // CommunicationTalk is general chat, equivalent to the /say command
        self.queue_game_action(GameActionMessage::CommunicationTalk(CommunicationTalk {
            message,
        }));
        info!(target: "net", "Chat say message queued for sending");
    }

    fn send_chat_tell(&mut self, recipient_name: String, message: String) {
        use asheron_rs::gameactions::CommunicationTalkDirectByName;

        info!(target: "net", "Sending tell to '{}': {}", recipient_name, message);

        self.queue_game_action(GameActionMessage::CommunicationTalkDirectByName(
            CommunicationTalkDirectByName {
                message,
                target_name: recipient_name,
            },
        ));
        info!(target: "net", "Chat tell message queued for sending");
    }

    // ===== Direct Game Actions =====

    /// Queue any top-level C2S message for the generic serializer.
    ///
    /// `OutgoingMessageContent::C2S` writes the message with
    /// `C2SMessage::write`, so callers only need to construct the typed
    /// `asheron_rs::message::C2SMessage` variant.
    pub fn queue_c2s_message(&mut self, message: C2SMessage) {
        self.outgoing_message_queue
            .push_back(OutgoingMessage::new(OutgoingMessageContent::C2S(Arc::new(
                message,
            ))));
    }

    fn follow_trade(&mut self, event: gromnie_events::GameEventMsg) {
        PendingTradeState::follow_game_event(&mut self.pending_trade, &event);
    }

    /// The open trade, as the server last described it
    pub fn pending_trade(&self) -> Option<&PendingTradeState> {
        self.pending_trade.as_ref()
    }

    /// Queue a game action with the next game action sequence.
    pub fn queue_game_action(&mut self, action: GameActionMessage) {
        let sequence = self.next_game_action_sequence;
        self.next_game_action_sequence += 1;
        self.queue_c2s_message(C2SMessage::OrderedGameAction { sequence, action });
    }

    /// Drain the direct game action channel and queue each message for sending
    pub fn process_game_actions(&mut self) {
        while let Ok(action) = self.game_action_rx.try_recv() {
            // What was queued may be about a trade that has changed since.
            if let GameActionMessage::TradeAcceptTrade(accept) = &action
                && is_outdated(accept, self.pending_trade.as_ref())
            {
                warn!(target: "net", "Not accepting the trade: it has changed or ended");
                continue;
            }
            self.queue_game_action(action);
        }
    }

    fn send_do_movement_command(&mut self, motion: u32, speed: f32, hold_key: u32) {
        use asheron_rs::enums::HoldKey;
        use asheron_rs::gameactions::MovementDoMovementCommand;

        let hold_key_enum = HoldKey::try_from(hold_key).unwrap_or(HoldKey::None);
        info!(target: "net", "Sending movement command: motion=0x{:08X}, speed={}, hold_key={:?}",
            motion, speed, hold_key_enum);
        self.queue_game_action(GameActionMessage::MovementDoMovementCommand(
            MovementDoMovementCommand {
                motion,
                speed,
                hold_key: hold_key_enum,
            },
        ));
    }

    fn send_stop_movement_command(&mut self, motion: u32, hold_key: u32) {
        use asheron_rs::enums::HoldKey;
        use asheron_rs::gameactions::MovementStopMovementCommand;

        let hold_key_enum = HoldKey::try_from(hold_key).unwrap_or(HoldKey::None);
        info!(target: "net", "Sending stop movement command: motion=0x{:08X}, hold_key={:?}",
            motion, hold_key_enum);
        self.queue_game_action(GameActionMessage::MovementStopMovementCommand(
            MovementStopMovementCommand {
                motion,
                hold_key: hold_key_enum,
            },
        ));
    }

    /// Send a TimeSync packet to keep connection alive
    /// Uses includeSequence=false, incrementSequence=false (sequence will be 0)
    async fn send_timesync(&mut self) -> Result<(), std::io::Error> {
        let (client_id, table) = {
            let connection = self
                .session
                .connection
                .as_ref()
                .ok_or_else(|| std::io::Error::other("Session not established"))?;
            (connection.client_id, connection.table)
        };

        // Get current time as Unix timestamp (seconds since epoch)
        let current_time = {
            #[cfg(not(target_arch = "wasm32"))]
            {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            }
            #[cfg(target_arch = "wasm32")]
            {
                (js_sys::Date::now() / 1000.0) as u64
            }
        };

        // CRITICAL: Only set recipient_id and iteration if client_id > 0 (matches actestclient line 292-297)
        // When client_id is 0, these should be 0 (default values)
        let (recipient_id, iteration) = if client_id > 0 {
            (client_id, table)
        } else {
            (0, 0)
        };

        let packet = C2SPacket {
            sequence: 0, // Will be set by send_packet
            flags: PacketHeaderFlags::TIME_SYNC,
            checksum: 0,
            recipient_id,
            time_since_last_packet: 0,
            size: 8, // TimeSync payload is a u64
            iteration,
            server_switch: None,
            retransmit_sequences: None,
            reject_sequences: None,
            ack_sequence: None,
            login_request: None,
            world_login_request: None,
            connect_response: None,
            cicmd_command: None,
            time: Some(current_time),
            echo_time: None,
            flow: None,
            fragments: None,
        };

        self.send_packet(packet).await
    }

    /// Send a bare Disconnect (0x8000) packet. ACE terminates the session on receipt.
    pub(crate) async fn send_disconnect_packet(&mut self) -> Result<(), std::io::Error> {
        let (client_id, table) = match self.session.connection.as_ref() {
            Some(c) => (c.client_id, c.table),
            None => return Ok(()),
        };
        let (recipient_id, iteration) = if client_id > 0 {
            (client_id, table)
        } else {
            (0, 0)
        };
        let mut packet = empty_packet(recipient_id, iteration);
        packet.flags = PacketHeaderFlags::DISCONNECT;
        info!(target: "net", "Sending Disconnect packet");
        self.send_packet(packet).await
    }

    /// Get the client ID
    pub fn client_id(&self) -> u32 {
        self.id
    }

    /// Check if current state has timed out (configurable timeout for Connecting/Patching)
    pub fn check_state_timeout(&mut self) -> bool {
        let timeout_duration = self.login_timeout;

        if let Some(connecting) = self.scene.as_connecting()
            && connecting.has_timed_out(timeout_duration)
        {
            // Determine if we're in Connecting or Patching phase. Patching only
            // starts once the server answers the ConnectResponse.
            let logging_in = self.awaits_connection()
                || matches!(connecting.patch_progress, PatchingProgress::NotStarted);
            let phase = if logging_in {
                "LoginRequest"
            } else {
                "Patching"
            };

            info!(target: "net", "{} timeout - no response after {:?} (patch_progress: {:?})", phase, timeout_duration, connecting.patch_progress);

            // Reconnection behavior on timeout:
            // - Initial connection attempts (reconnect_attempt_count == 0) always fail permanently
            //   to provide fast feedback when the server is genuinely unavailable
            // - Subsequent reconnection attempts (reconnect_attempt_count > 0) re-enter Disconnected
            //   state to retry with exponential backoff
            if self.reconnect_config.enabled && self.reconnect_attempt_count > 0 {
                info!(target: "net", "Reconnection attempt timed out - re-entering Disconnected state to retry");
                self.enter_disconnected();
            } else {
                // Initial connection attempt timeout or reconnection disabled - fail permanently
                let error = if logging_in {
                    ClientError::LoginTimeout
                } else {
                    ClientError::PatchingTimeout
                };

                self.transition_to_error(error, false);

                // Emit authentication failed system event
                self.emit(ClientEvent::System(
                    ClientSystemEvent::AuthenticationFailed {
                        reason: "Connection timeout - server not responding".to_string(),
                    },
                ));
                return true;
            }
        }
        false
    }

    /// Check if it's time to retry in current state (2s retry interval).
    ///
    /// Login retries are off by default: a connecting handshake that stalls
    /// fails through `check_state_timeout` (20s), and a rejected login is
    /// surfaced quickly by the `LoginAccountBooted` handler instead of being
    /// retried. Enable explicitly with `set_login_retry(true)`.
    pub fn should_retry(&self) -> bool {
        if !self.retry_login {
            return false;
        }

        const RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

        if let Some(connecting) = self.scene.as_connecting() {
            connecting.should_retry(RETRY_INTERVAL)
        } else {
            false
        }
    }

    /// Update last retry time for current state
    pub fn update_retry_time(&mut self) {
        if let Some(connecting) = self.scene.as_connecting_mut() {
            connecting.update_retry_time();
        }
    }

    /// Enable or disable re-sending the LoginRequest while Connecting.
    /// Disabled by default so a bad password or silent host surfaces as an
    /// authentication failure (via `LoginAccountBooted` or the 20s timeout)
    /// instead of retrying forever.
    pub fn set_login_retry(&mut self, enabled: bool) {
        self.retry_login = enabled;
    }

    /// Override how long a Connecting scene may wait for a response before
    /// `check_state_timeout` fails it. Defaults to 20 seconds.
    pub fn set_login_timeout(&mut self, timeout: std::time::Duration) {
        self.login_timeout = timeout;
    }

    /// Set the UI pacing delay (progress-bar animation pauses). Set to zero
    /// for headless operation.
    pub fn set_ui_delay(&mut self, delay: std::time::Duration) {
        self.ui_delay = delay;
    }

    /// Check if client should attempt to reconnect
    pub fn should_reconnect(&mut self) -> bool {
        if let Some(reconnect_at) = self.reconnect_at {
            // Check if we've reached the reconnect time
            return crate::instant::Instant::now() >= reconnect_at;
        }
        false
    }

    /// Initiate reconnection attempt
    /// Returns true if reconnection is being attempted, false if disabled or max retries reached
    /// Transitions the client to Connecting state with an appropriate backoff delay
    pub fn start_reconnection(&mut self) -> bool {
        if !self.reconnect_config.enabled {
            info!(target: "net", "Reconnection disabled, entering Error state");
            self.scene = Scene::Error(ErrorScene::new(
                ClientError::ConnectionFailed(
                    "Connection lost and reconnection disabled".to_string(),
                ),
                false,
            ));
            return false;
        }

        // Check if we've exceeded max retry attempts
        if !self
            .reconnect_config
            .should_attempt_reconnect(self.reconnect_attempt_count)
        {
            error!(
                target: "net",
                "Max reconnection attempts reached ({}), entering Error state",
                self.reconnect_config.max_attempts
            );
            self.scene = Scene::Error(ErrorScene::new(
                ClientError::ConnectionFailed(format!(
                    "Max reconnection attempts ({}) reached",
                    self.reconnect_config.max_attempts
                )),
                false,
            ));
            return false;
        }

        let delay = self
            .reconnect_config
            .delay_for_attempt(self.reconnect_attempt_count);

        info!(
            target: "net",
            "Starting reconnection attempt {} (waiting {:?} before reconnecting)",
            self.reconnect_attempt_count, delay
        );

        // Transition back to Connecting scene for reconnection attempt
        self.scene = Scene::Connecting(ConnectingScene::new());

        // Clear reconnect_at since we're now reconnecting
        self.reconnect_at = None;

        // Update timing to account for backoff delay
        if let Some(connecting) = self.scene.as_connecting_mut() {
            connecting.last_retry_at = crate::instant::Instant::now() + delay; // Don't retry until after the backoff delay
        }

        // Emit reconnection event
        let delay_secs: u64 = delay.as_secs();
        self.emit(ClientEvent::System(ClientSystemEvent::Reconnecting {
            attempt: self.reconnect_attempt_count,
            delay_secs,
        }));

        true
    }

    /// Enter disconnected state and prepare for potential reconnection
    pub fn enter_disconnected(&mut self) {
        // Increment attempt counter (stored separately from state to survive transitions)
        self.reconnect_attempt_count += 1;

        let delay = self
            .reconnect_config
            .delay_for_attempt(self.reconnect_attempt_count);

        info!(
            target: "net",
            "Connection lost - waiting for reconnection (attempt {}, next retry in {:?})",
            self.reconnect_attempt_count, delay
        );

        // Set reconnect_at for later checking
        self.reconnect_at = Some(crate::instant::Instant::now() + delay);

        // Clear session state
        self.session.connection = None;
        self.last_receive_time = None;
        self.forget_session();

        // Emit disconnected event
        self.emit(ClientEvent::System(ClientSystemEvent::Disconnected {
            will_reconnect: self.reconnect_config.enabled,
            reconnect_attempt: self.reconnect_attempt_count,
            delay_secs: delay.as_secs(),
        }));
    }

    /// Get cached DDD response for retries
    pub fn get_ddd_response(&self) -> Option<&OutgoingMessageContent> {
        self.ddd_response.as_ref()
    }

    /// Retry sending DDD response (used in Patching state)
    pub async fn retry_ddd_response(&mut self) -> Result<(), std::io::Error> {
        if let Some(ref ddd_response) = self.ddd_response {
            self.outgoing_message_queue
                .push_back(OutgoingMessage::new(ddd_response.clone()));
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "No DDD response cached",
            ))
        }
    }

    /// Process actions sent from event handlers
    pub fn process_actions(&mut self) {
        // Process pending auto-login action first (if any)
        if let Some(action) = self.pending_auto_login.take() {
            match action {
                gromnie_events::SimpleClientAction::LoginCharacter {
                    character_id,
                    character_name,
                    account,
                } => {
                    info!(target: "events", "Auto-login: Logging in as character {} (ID: {})", character_name, character_id);
                    if let Err(e) =
                        self.attempt_character_login(character_id, character_name, account)
                    {
                        error!(target: "events", "Failed to attempt auto-login: {}", e);
                    }
                }
                _ => {
                    // Put it back if it's not a LoginCharacter action (shouldn't happen)
                    self.pending_auto_login = Some(action);
                }
            }
        }

        // Process all pending actions without blocking
        while let Ok(action) = self.action_rx.try_recv() {
            match action {
                gromnie_events::SimpleClientAction::Disconnect => {
                    info!(target: "events", "Action: Disconnecting");
                    // Disconnect action - transition to Error state
                    self.scene = Scene::Error(ErrorScene::new(
                        ClientError::ConnectionFailed("Disconnected by client action".to_string()),
                        true, // Can retry
                    ));
                }
                gromnie_events::SimpleClientAction::LoginCharacter {
                    character_id,
                    character_name,
                    account,
                } => {
                    debug!(target: "events", "Action: Logging in as character {} (ID: {})", character_name, character_id);
                    if let Err(e) =
                        self.attempt_character_login(character_id, character_name, account)
                    {
                        error!(target: "events", "Failed to attempt character login: {}", e);
                    }
                }
                gromnie_events::SimpleClientAction::SendLoginComplete => {
                    debug!(target: "events", "Action: Sending LoginComplete notification to server");
                    self.send_login_complete_notification();
                }
                gromnie_events::SimpleClientAction::SendChatSay { message } => {
                    debug!(target: "events", "Action: Sending chat say: {}", message);
                    self.send_chat_say(message);
                }
                gromnie_events::SimpleClientAction::SendChatTell {
                    recipient_name,
                    message,
                } => {
                    debug!(target: "events", "Action: Sending tell to {}: {}", recipient_name, message);
                    self.send_chat_tell(recipient_name, message);
                }
                gromnie_events::SimpleClientAction::ReloadScripts { script_dir } => {
                    debug!(target: "events", "Action: Reloading scripts from {:?}", script_dir);
                    // Note: This action is handled by ScriptRunner, not here
                    // The client just forwards it via the event channel
                    // We shouldn't see this here, but handle it gracefully
                    warn!(target: "events", "ReloadScripts action received in Client - this should be handled by ScriptRunner");
                }
                gromnie_events::SimpleClientAction::LogScriptMessage { script_id, message } => {
                    info!(target: "script", "[{}] {}", script_id, message);
                }
                gromnie_events::SimpleClientAction::DoMovementCommand {
                    motion,
                    speed,
                    hold_key,
                } => {
                    debug!(target: "events", "Action: DoMovementCommand motion=0x{:08X}", motion);
                    self.send_do_movement_command(motion, speed, hold_key);
                }
                gromnie_events::SimpleClientAction::StopMovementCommand { motion, hold_key } => {
                    debug!(target: "events", "Action: StopMovementCommand motion=0x{:08X}", motion);
                    self.send_stop_movement_command(motion, hold_key);
                }
            }
        }
    }

    /// Check and send delayed messages based on login time
    /// Send a single outgoing message
    async fn send_outgoing_message(
        &mut self,
        message: OutgoingMessageContent,
    ) -> Result<(), std::io::Error> {
        match message {
            OutgoingMessageContent::CharacterCreationAce(account, char_gen) => {
                info!(target: "outgoing_msg", "→ CharacterCreationAce (account: {})", account);
                self.send_character_creation_ace_internal(account, *char_gen)
                    .await
            }
            OutgoingMessageContent::C2S(message) => {
                info!(target: "outgoing_msg", "→ C2S {:?}", message);
                self.send_c2s_message_internal(&message).await
            }
        }
    }

    /// Send a message, split into as many fragments as it needs
    async fn send_fragmented_message(
        &mut self,
        message_data: Vec<u8>,
        group: GameMessageGroup,
    ) -> Result<(), std::io::Error> {
        info!(target: "net", "send_fragmented_message: message_data len={}, group={:?}", message_data.len(), group);

        let connection = self
            .session
            .connection
            .as_ref()
            .ok_or_else(|| std::io::Error::other("Session not established"))?;
        let (client_id, table) = (connection.client_id, connection.table);

        // All of a message's fragments share its sequence and ID
        let sequence = self.fragment_sequence;
        self.fragment_sequence += 1;
        let id = fragment_id(sequence, &group);

        let chunks = message_data.chunks(FRAGMENT_CHUNK_SIZE);
        let count = u16::try_from(chunks.len())
            .map_err(|_| std::io::Error::other("Message is too long to send"))?;
        for (index, data) in (0..count).zip(chunks) {
            self.send_fragment(
                client_id,
                table,
                BlobFragments {
                    sequence,
                    id,
                    count,
                    size: (FRAGMENT_HEADER_SIZE + data.len()) as u16,
                    index,
                    group: group.clone(),
                    data: data.to_vec(),
                },
            )
            .await?;
        }
        Ok(())
    }

    /// Send a fragment in a packet of its own
    async fn send_fragment(
        &mut self,
        client_id: u16,
        table: u16,
        blob_fragment: BlobFragments,
    ) -> Result<(), std::io::Error> {
        let frag_sequence = blob_fragment.sequence;

        // Track unacked sends - fragmented messages always expect a response
        self.unacked_send_count += 1;

        // CRITICAL: Automatically include ACK if we have received packets that need acknowledging
        // This matches actestclient behavior and keeps the connection alive!
        // A full fragment doesn't leave room for one, so it waits for the next packet.
        let ack_fits =
            blob_fragment.size as usize + std::mem::size_of::<u32>() <= MAX_PACKET_BODY_SIZE;
        let should_ack = self.recv_count > self.last_ack_sent && ack_fits;
        let ack_seq = if should_ack {
            let seq = self.recv_count;
            self.last_ack_sent = seq;
            debug!(target: "net", "Including ACK for sequence {} in fragmented message", seq);
            Some(seq)
        } else {
            None
        };

        // Create C2SPacket with BlobFragments flag
        let mut packet = C2SPacket {
            sequence: 0, // Will be set by encrypt
            flags: PacketHeaderFlags::BLOB_FRAGMENTS,
            checksum: 0, // Will be calculated
            recipient_id: client_id,
            time_since_last_packet: 0,
            size: 0, // Will be calculated during serialization
            iteration: table,
            server_switch: None,
            retransmit_sequences: None,
            reject_sequences: None,
            ack_sequence: None, // Will be set via with_ack_sequence if needed
            login_request: None,
            world_login_request: None,
            connect_response: None,
            cicmd_command: None,
            time: None,
            echo_time: None,
            flow: None,
            fragments: Some(blob_fragment),
        };

        // Safely add ACK if needed (sets both field and flag together)
        if let Some(seq) = ack_seq {
            packet = packet.with_ack_sequence(seq);
        }
        let key = self.encrypt(&mut packet)?;

        // Serialize packet to get size
        let mut buffer = Vec::new();
        {
            let mut cursor = Cursor::new(&mut buffer);
            packet
                .write(&mut cursor)
                .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;
        }

        // Calculate payload size (everything after the header)
        let payload_size = buffer.len() - PACKET_HEADER_SIZE;

        // Update the size field in the header
        buffer[16..18].copy_from_slice(&(payload_size as u16).to_le_bytes());

        // Calculate checksum: header + fragment
        buffer[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
            .copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());

        // Checksum calculation:
        // 1. Header checksum (with placeholder)
        let header_checksum = checksum(&buffer[0..PACKET_HEADER_SIZE]);

        // 2. Fragment checksum = fragment_header_checksum + fragment_data_checksum
        let fragment_header_checksum =
            checksum(&buffer[PACKET_HEADER_SIZE..PACKET_HEADER_SIZE + FRAGMENT_HEADER_SIZE]);
        let fragment_data_checksum = checksum(&buffer[PACKET_HEADER_SIZE + FRAGMENT_HEADER_SIZE..]);
        let fragment_checksum = fragment_header_checksum.wrapping_add(fragment_data_checksum);

        // 3. Total checksum
        let total_checksum = header_checksum.wrapping_add(fragment_checksum);
        buffer[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].copy_from_slice(&total_checksum.to_le_bytes());
        encrypt_checksum(&mut buffer, key);
        self.keep(packet.sequence, &buffer);

        debug!(target: "net", "Sending fragmented message: seq={}, frag_seq={}, size={}",
            packet.sequence, frag_sequence, buffer.len());

        // After connection, all packets with Id > 0 go to the login channel
        debug!(target: "net", "Sending fragmented message to login channel");
        self.transport
            .send(&self.server, TransportChannel::Login, buffer)
            .await?;
        Ok(())
    }

    /// Serialize any top-level C2S message uniformly and send it as a fragment.
    async fn send_c2s_message_internal(
        &mut self,
        message: &C2SMessage,
    ) -> Result<(), std::io::Error> {
        let mut message_data = Vec::new();
        {
            let mut cursor = Cursor::new(&mut message_data);
            message
                .write(&mut cursor)
                .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;
        }
        let group = message.queue().map(group_for_queue).ok_or_else(|| {
            std::io::Error::other(format!("No queue is defined for {:?}", message))
        })?;
        self.send_fragmented_message(message_data, group).await
    }

    /// Send character creation request with ACE-compatible serialization
    async fn send_character_creation_ace_internal(
        &mut self,
        account: String,
        char_gen: crate::client::ace_protocol::AceCharGenResult,
    ) -> Result<(), std::io::Error> {
        info!(target: "net", "Sending Character Creation (ACE format) - Name: {}", char_gen.name);

        // Serialize the character creation message with opcode prefix
        let mut message_data = Vec::new();
        {
            let mut cursor = Cursor::new(&mut message_data);
            // Write opcode first
            let opcode = asheron_rs::enums::C2SMessage::CharacterSendCharGenResult;
            write_u32(&mut cursor, opcode as u32)
                .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;
            // Write account string (outer wrapper field)
            write_string(&mut cursor, &account)
                .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;
            // Write the ACE-formatted CharGenResult
            char_gen
                .write(&mut cursor)
                .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;
        }

        // Send as a proper fragmented packet
        self.send_fragmented_message(message_data, GameMessageGroup::Logon)
            .await
    }

    /// Handle a single parsed message
    fn handle_message(&mut self, message: RawMessage) {
        debug!(target: "net", "Received message: {} (0x{:08X})", message.message_type, message.opcode);

        // Many handlers send an event before they change the state, so keep those back
        // until the state is published.
        self.raw_event_tx.hold();
        match S2CMessage::try_from(message.opcode) {
            Ok(msg_type) => match s2c_coverage(msg_type) {
                S2cCoverage::Typed(handler)
                | S2cCoverage::Custom(handler)
                | S2cCoverage::Parsed(handler) => handler(self, message),
                // Defensive: no opcode is currently ignored, but keep the
                // diagnostic path if a future enum entry is classified that way.
                S2cCoverage::Ignored(reason) => {
                    self.emit_unhandled(&message, format!("ignored S2C message: {}", reason))
                }
            },
            Err(_) => self.emit_unhandled(&message, "unknown S2C opcode".to_string()),
        }

        self.publish_snapshot();
        self.raw_event_tx.release();
    }

    /// Handle OrderedGameEvent (0xF7B0) messages
    pub(crate) fn handle_game_event(&mut self, event_type: GameEventType, message: RawMessage) {
        info!(target: "net", "Processing OrderedGameEvent message, data len={}", message.data.len());
        debug!(target: "net", "Game event type: {:?}", event_type);

        if message.data.len() < 16 {
            warn!(target: "net",
                  "OrderedGameEvent message too short: {} bytes (expected at least 16)",
                  message.data.len());
            self.emit_unhandled(&message, "short OrderedGameEvent header".to_string());
            return;
        }

        // OrderedGameEvent format: opcode (4) + object_id (4) + sequence (4) + event_type (4) + payload
        let mut cursor = Cursor::new(&message.data[4..]);
        let object_id = match u32::read(&mut cursor) {
            Ok(id) => id,
            Err(e) => {
                self.emit_unhandled(&message, format!("object id read error: {}", e));
                return;
            }
        };
        let sequence = match u32::read(&mut cursor) {
            Ok(seq) => seq,
            Err(e) => {
                self.emit_unhandled(&message, format!("sequence read error: {}", e));
                return;
            }
        };
        if u32::read(&mut cursor).is_err() {
            self.emit_unhandled(
                &message,
                "missing event type in OrderedGameEvent".to_string(),
            );
            return;
        }

        let event_tx = self.raw_event_tx.clone();
        match game_event_coverage(event_type) {
            GameEventCoverage::Typed(handler) | GameEventCoverage::Parsed(handler) => {
                handler(self, &message, object_id, sequence, &event_tx)
            }
            // Defensive: no game event is currently ignored.
            GameEventCoverage::Ignored(reason) => {
                self.emit_unhandled(&message, format!("ignored game event: {}", reason))
            }
        }
    }

    /// Handle LoginEnterGameServerReady (0xF7DF) - Step 2 of character login
    /// Server is ready to receive the character ID, so we send EnterWorld (0xF657)
    pub(crate) fn handle_enter_game_server_ready(&mut self, _message: RawMessage) {
        info!(target: "net", "Received LoginEnterGameServerReady (0xF7DF) - Server ready for character login");

        // Check if we're in the right state and extract the values we need
        if let Some(entering) = self
            .scene
            .as_character_select_mut()
            .and_then(|scene| scene.entering_world.as_ref().cloned())
        {
            let char_id = entering.character_id;
            let char_name = entering.character_name;
            let acc = entering.account;

            // Create the enter world message with character ID
            let enter_world = LoginSendEnterWorld {
                character_id: asheron_rs::types::ObjectId(char_id),
                account: acc,
            };

            // Queue the message for sending
            self.queue_c2s_message(C2SMessage::LoginSendEnterWorld(enter_world));

            info!(target: "net", "Queued EnterWorld (0xF657) for character: {} (ID: {})", char_name, char_id);
        } else {
            warn!(target: "net", "Received ServerReady but not in CharacterSelect with entering_world! Current scene: {:?}", self.scene);
        }
    }

    /// Handle Communication_TurbineChat (0xF7DE).
    pub(crate) fn handle_turbine_chat(&mut self, message: RawMessage) {
        match parse_turbine_chat(&message.data) {
            Ok(Some(line)) => {
                info!(target: "net", "TurbineChat type={:?} from={}", line.chat_type, line.display_name.0);
                self.emit_protocol(gromnie_events::S2CEvent::TurbineChat {
                    room_id: line.room_id,
                    sender_name: line.display_name.0,
                    message: line.text.0,
                    speaker_id: line.speaker_id.0,
                    chat_type: line.chat_type as u32,
                    extra_data_size: line.extra_data_size,
                    h_result: line.h_result,
                });
            }
            Ok(None) => debug!(target: "net", "TurbineChat non-event blob ignored"),
            Err(e) => {
                warn!(target: "net", "TurbineChat parse failed ({} bytes): {e}", message.data.len())
            }
        }
    }

    /// Handle chat message (Communication_TextboxString) from the server
    pub(crate) fn handle_chat_message(&mut self, message: RawMessage) {
        debug!(target: "net", "Processing chat message");

        // Parse the incoming message
        // Note: message.data includes the opcode as the first 4 bytes, skip it
        let mut cursor = Cursor::new(&message.data[4..]);

        // Communication_TextboxString format:
        // - String message (AC string format: i16 length + data + padding)
        // - i32 message_type (ChatMessageType enum)

        use asheron_rs::readers::ACDataType;
        match String::read(&mut cursor) {
            Ok(chat_text) => {
                // Read the message type
                match u32::read(&mut cursor) {
                    Ok(message_type) => {
                        info!(target: "net", "Chat message received - Opcode: 0x{:04X}, Type: {}, Text: {}",
                              message.opcode, message_type, chat_text);

                        // Send on channel (ignore error if no subscribers)
                        self.emit_protocol(gromnie_events::S2CEvent::TextboxChatMessage {
                            message: chat_text,
                            message_type,
                        });
                    }
                    Err(e) => {
                        error!(target: "net", "Failed to parse chat message type: {}", e);
                    }
                }
            }
            Err(e) => {
                error!(target: "net", "Failed to parse chat message text: {}", e);
            }
        }
    }

    /// Handle a fragment received from the server
    fn handle_fragment(&mut self, blob_fragment: asheron_rs::types::BlobFragments) {
        let sequence = blob_fragment.sequence;

        let pending = self
            .pending_fragments
            .entry(sequence)
            .or_insert_with(|| PendingMessage::new(blob_fragment.count));
        pending.add(blob_fragment.index as usize, &blob_fragment.data);

        if pending.is_complete()
            && let Some(pending) = self.pending_fragments.remove(&sequence)
        {
            // Parse the reassembled data as an AC protocol message
            match RawMessage::from_fragment(pending.into_data(), sequence, blob_fragment.id) {
                Ok(message) => {
                    // Add to message queue for processing
                    self.message_queue.push_back(message);
                }
                Err(e) => {
                    error!(target: "net", "Error parsing message from fragment {}: {}", sequence, e);
                }
            }
        }
    }

    /// Handle a packet from the server. One that can't be read is ignored as a whole,
    /// as in retail clients. It doesn't count as a sign of life either.
    pub async fn process_packet(&mut self, buffer: &[u8], size: usize, peer: &SocketAddr) {
        let Some(buffer) = buffer.get(..size) else {
            warn!(target: "net", "Ignored a packet from {}: only {} of {} bytes are there", peer, buffer.len(), size);
            return;
        };
        let mut cursor = Cursor::new(buffer);
        // Of 240,607 packets from servers in retail captures, none had another length.
        let packet = match S2CPacket::read(&mut cursor) {
            Ok(packet) if usize::from(packet.size) == size - PACKET_HEADER_SIZE => Ok(packet),
            Ok(packet) => Err(format!("its header says {} bytes follow", packet.size)),
            Err(e) => Err(e.to_string()),
        };
        let packet = match packet {
            Ok(packet) => packet,
            Err(e) => {
                // The sender, the length and the flags help to find out where it's from.
                let header = &buffer[..size.min(PACKET_HEADER_SIZE)];
                warn!(target: "net", "Ignored a broken packet of {} bytes from {}, header {:02X?}: {}", size, peer, header, e);
                return;
            }
        };
        // Track last receive time for disconnect detection
        self.last_receive_time = Some(crate::instant::Instant::now());

        debug!(target: "net", "Received {} bytes from {}", size, peer);

        // Track server's packet sequence (for ACKing back to server)
        // Only update if this is a sequenced packet (sequence > 0) and it's newer than what we've seen
        if packet.sequence > 0 && packet.sequence > self.recv_count {
            debug!(target: "net", "📥 Received packet with seq={}, updating recv_count from {} to {}",
                packet.sequence, self.recv_count, packet.sequence);
            self.recv_count = packet.sequence;
            self.unacked_send_count = 0; // Reset unacked counter - server is responding
        } else if packet.sequence > 0 {
            debug!(target: "net", "📥 Received packet with seq={} (not newer than recv_count={})",
                packet.sequence, self.recv_count);
            self.unacked_send_count = 0; // Reset unacked counter - server is responding
        } else {
            // Non-sequenced packet, but server is still responding
            self.unacked_send_count = 0;
        }

        let flags = packet.flags;

        // For retail clients, any packet but a ConnectRequest means that the server
        // got the ConnectResponse. ACE also sends a lone ACK two seconds after the
        // login, even if it's still checking the password (NetworkSession.sendAck).
        if !flags.contains(PacketHeaderFlags::CONNECT_REQUEST)
            && flags != PacketHeaderFlags::ACK_SEQUENCE
            && let Some(connection) = &mut self.session.connection
        {
            connection.unanswered_since = None;
        }

        if let Some(connect_req_packet) = packet.connect_request {
            debug!(target: "net", "Raw ConnectRequest bytes: {:02X?}", buffer);
            debug!(target: "net", "Received ConnectRequest from server");
            debug!(target: "net", "  Cookie: 0x{:016X}", connect_req_packet.cookie);
            debug!(target: "net", "  Server ID from header: {}", packet.recipient_id);
            debug!(target: "net", "  Client ID (our session index) from payload: {}", connect_req_packet.net_id);

            // Store session data from ConnectRequest
            // IMPORTANT: Use net_id from payload (our ClientId/session index), NOT recipient_id from the header (ServerId)!
            // The server uses the header's recipient_id for the SERVER's ID, not ours
            // Our session index is in the payload's net_id field
            debug!(target: "net", "🔑 Session established: client_id={}, table={}, server_id={}, cookie=0x{:016X}",
                connect_req_packet.net_id, packet.iteration, packet.recipient_id, connect_req_packet.cookie);
            // The server repeats this if it got more than one login request. Like
            // retail clients, do nothing then: the session goes on where it is,
            // and `repeat_connect_response` answers. A new seed starts over.
            let seed = connect_req_packet.incoming_seed;
            let known = self.session.connection.as_ref();
            if known.is_some_and(|known| {
                known.cookie == connect_req_packet.cookie && known.seed == seed
            }) {
                debug!(target: "net", "ConnectRequest received again");
                return;
            }
            self.forget_session();
            // The first encrypted packet has sequence 2
            self.send_count = 1;
            self.session.set_connection(ConnectionState {
                cookie: connect_req_packet.cookie,
                client_id: connect_req_packet.net_id as u16, // Use net_id from payload - this is our session index!
                table: packet.iteration, // Use iteration from packet header as table value
                seed,
                keys: Isaac::new(seed),
                unanswered_since: None,
            });
            self.session
                .transition_to(SessionState::AuthConnectResponse);

            // Emit authentication success system event
            self.emit(ClientEvent::System(
                ClientSystemEvent::AuthenticationSucceeded,
            ));

            info!(target: "net", "Authentication succeeded - received ConnectRequest from server");

            // Update progress to ConnectRequestReceived (66%)
            if let Some(connecting) = self.scene.as_connecting_mut() {
                connecting.connect_progress = ConnectingProgress::ConnectRequestReceived;
                self.emit_progress(ClientSystemEvent::ConnectingProgress { progress: 0.66 });
                info!(target: "net", "Progress: ConnectRequest received (66%)");
            }

            // Delay before sending ConnectResponse (to make UI progress visible)
            crate::instant::sleep(self.ui_delay).await;

            // Send ConnectResponse
            let _ = self.do_connect_response().await;

            // Update progress to ConnectResponseSent (100%) and transition to Patching phase
            if let Some(connecting) = self.scene.as_connecting_mut() {
                connecting.reset(); // Reset timing for patching phase
                connecting.connect_progress = ConnectingProgress::ConnectResponseSent;
                connecting.patch_progress = PatchingProgress::WaitingForDDD;
                self.emit_progress(ClientSystemEvent::ConnectingProgress { progress: 1.0 });
                info!(target: "net", "Progress: ConnectResponse sent (100%)");
                info!(target: "net", "Scene transition: Connecting phase -> Patching phase");
            }

            // Emit Connected event to notify UI/scripts that connection is established
            self.emit(ClientEvent::State(
                crate::client::ClientStateEvent::Connected,
            ));
            info!(target: "net", "Emitted Connected event - connection handshake complete");
        }

        if let Some(acknowledged) = packet.ack_sequence {
            debug!(target: "net", "Server acknowledged our packet {}", acknowledged);
            // Like retail clients, keep the one that's named
            self.sent_packets = self.sent_packets.split_off(&acknowledged);
        }
        if let Some(lost) = packet.retransmit_sequences
            && let Err(e) = self.resend(&lost.list).await
        {
            warn!(target: "net", "Failed to send lost packets again: {}", e);
        }

        if let Some(server_time) = packet.time {
            debug!(target: "net", "⏰ Received TIME_SYNC from server: time={:.3}, seq={}, recv_count={}",
                server_time, packet.sequence, self.recv_count);

            // TODO: Store server time if needed for future use
        }

        if let Some(blob_fragments) = packet.fragments {
            self.handle_fragment(blob_fragments);
            // A packet can carry several fragments back to back; the generated
            // S2CPacket reader only takes the first. Read the rest here.
            let mut extra = 0;
            while (cursor.position() as usize) + FRAGMENT_HEADER_SIZE <= size {
                let fragment_start = cursor.position() as usize;
                // BlobFragments::read subtracts the 16-byte header size from
                // the declared size, so reject invalid/truncated sizes first.
                let fragment_size =
                    u16::from_le_bytes([buffer[fragment_start + 10], buffer[fragment_start + 11]])
                        as usize;
                if fragment_size < FRAGMENT_HEADER_SIZE || fragment_size > size - fragment_start {
                    warn!(target: "net", "Invalid trailing fragment size: {} ({} bytes remain)", fragment_size, size - fragment_start);
                    break;
                }
                match BlobFragments::read(&mut cursor) {
                    Ok(frag) => {
                        extra += 1;
                        self.handle_fragment(frag);
                    }
                    Err(e) => {
                        warn!(target: "net", "Failed to read trailing fragment: {}", e);
                        break;
                    }
                }
            }
            if extra > 0 {
                debug!(target: "net", "Processed {} additional fragment(s) in packet", extra);
            }
        }
    }

    /// Send LoginRequest to server (part of Connecting state)
    pub async fn do_login(&mut self) -> Result<(), std::io::Error> {
        let account = self.account.name.to_lowercase();
        let password = self.account.password.clone();

        #[cfg(not(target_arch = "wasm32"))]
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        #[cfg(target_arch = "wasm32")]
        let timestamp = (js_sys::Date::now() / 1000.0) as u32;

        let payload_buffer = encode_login_request(&account, &password, timestamp)
            .map_err(|e| std::io::Error::other(format!("Write error: {}", e)))?;

        let payload_size = payload_buffer.len();

        // Build packet manually: header + payload
        let mut buffer = Vec::with_capacity(PACKET_HEADER_SIZE + payload_size);

        // Write packet header (sequence will be overwritten by send_packet, but we need placeholder)
        buffer.extend_from_slice(&0u32.to_le_bytes()); // sequence (4) - will be set by send_packet
        buffer.extend_from_slice(&PacketHeaderFlags::LOGIN_REQUEST.bits().to_le_bytes()); // flags (4)
        buffer.extend_from_slice(&0u32.to_le_bytes()); // checksum placeholder (4)
        buffer.extend_from_slice(&0u16.to_le_bytes()); // recipient_id (2)
        buffer.extend_from_slice(&0u16.to_le_bytes()); // time_since_last_packet (2)
        buffer.extend_from_slice(&(payload_size as u16).to_le_bytes()); // size (2)
        buffer.extend_from_slice(&0u16.to_le_bytes()); // iteration (2)

        // Append payload
        buffer.extend_from_slice(&payload_buffer);

        // Compute checksum like C# does:
        // 1. Set checksum field to placeholder
        buffer[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
            .copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());

        // 2. Checksum header + payload
        let checksum1 = checksum(&buffer[0..PACKET_HEADER_SIZE]);
        let checksum2 = checksum(&payload_buffer);
        let checksum = checksum1.wrapping_add(checksum2);

        // 3. Write final checksum back
        buffer[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].copy_from_slice(&checksum.to_le_bytes());

        debug!(target: "net", "Sending LoginRequest for account: {}", self.account.name);

        // Send to login channel
        self.transport
            .send(&self.server, TransportChannel::Login, buffer)
            .await?;

        // Update progress to LoginRequestSent (33%)
        if let Some(connecting) = self.scene.as_connecting_mut()
            && connecting.connect_progress == ConnectingProgress::Initial
        {
            connecting.connect_progress = ConnectingProgress::LoginRequestSent;
            self.emit_progress(ClientSystemEvent::ConnectingProgress { progress: 0.33 });
            info!(target: "net", "Progress: LoginRequest sent (33%)");
        }

        Ok(())
    }

    pub async fn do_connect_response(&mut self) -> Result<(), std::io::Error> {
        // Get session data
        let connection = self
            .session
            .connection
            .as_mut()
            .ok_or_else(|| std::io::Error::other("Session not established"))?;
        connection.unanswered_since = Some(crate::instant::Instant::now());

        let cookie = connection.cookie;
        let client_id = connection.client_id;
        let table = connection.table;

        // ConnectResponse payload: just a u64 cookie (8 bytes)
        let payload_size = 8;

        // Create C2SPacket with ConnectResponse
        let packet = C2SPacket {
            sequence: 0, // Will be set by send_packet
            flags: PacketHeaderFlags::CONNECT_RESPONSE,
            checksum: 0,
            recipient_id: client_id, // Must match the ClientId from ConnectRequest
            time_since_last_packet: 0,
            size: payload_size,
            iteration: table, // Must match the Table value from ConnectRequest header
            server_switch: None,
            retransmit_sequences: None,
            reject_sequences: None,
            ack_sequence: None,
            login_request: None,
            world_login_request: None,
            connect_response: Some(cookie),
            cicmd_command: None,
            time: None,
            echo_time: None,
            flow: None,
            fragments: None,
        };

        debug!(target: "net", "Sending ConnectResponse to complete handshake");
        debug!(target: "net", "  Cookie: 0x{:016X}", cookie);

        self.send_packet(packet).await
    }

    /// Whether the server hasn't answered the ConnectResponse yet. Until it has,
    /// it may drop anything else.
    pub(crate) fn awaits_connection(&self) -> bool {
        let connection = self.session.connection.as_ref();
        connection.is_some_and(|connection| connection.unanswered_since.is_some())
    }

    /// Send the ConnectResponse again if it's due. ACE ignores it until it has
    /// checked the password, which it does after it sent the ConnectRequest.
    ///
    /// This goes on until the server answers, or `check_state_timeout` gives up.
    pub(crate) async fn repeat_connect_response(&mut self) -> Result<(), std::io::Error> {
        let connection = self.session.connection.as_ref();
        match connection.and_then(|connection| connection.unanswered_since) {
            Some(sent) if sent.elapsed() >= CONNECT_RESPONSE_INTERVAL => {
                self.do_connect_response().await
            }
            _ => Ok(()),
        }
    }

    // ========== Scene Transition Methods ==========

    /// Get the current scene
    pub fn get_scene(&self) -> &Scene {
        &self.scene
    }

    /// Transition to Connecting scene
    pub fn transition_to_connecting(&mut self) {
        self.session = ClientSession::new(SessionState::AuthLoginRequest);
        self.scene = Scene::Connecting(ConnectingScene::new());
        self.emit_scene_changed();
    }

    /// Update connecting progress within the Connecting scene
    pub fn update_connect_progress(&mut self, progress: SceneConnectingProgress) {
        if let Scene::Connecting(ref mut scene) = self.scene {
            scene.connect_progress = progress;
        }
    }

    /// Start patching phase (called after ConnectResponse is sent)
    pub fn start_patching(&mut self) {
        self.session.transition_to(SessionState::AuthConnected);
        if let Scene::Connecting(ref mut scene) = self.scene {
            scene.patch_progress = ScenePatchingProgress::WaitingForDDD;
        }
    }

    /// Update patching progress within the Connecting scene
    pub fn update_patch_progress(&mut self, progress: ScenePatchingProgress) {
        if let Scene::Connecting(ref mut scene) = self.scene {
            scene.patch_progress = progress;
        }
    }

    /// Transition to CharacterSelect scene
    pub fn transition_to_char_select(
        &mut self,
        characters: Vec<asheron_rs::types::CharacterIdentity>,
    ) {
        // session.state should already be AuthConnected
        self.scene = Scene::CharacterSelect(CharacterSelectScene::new(
            self.account.name.clone(),
            characters,
        ));
        self.emit_scene_changed();
    }

    /// Begin entering world process (called when EnterWorldRequest is sent)
    pub fn begin_entering_world(&mut self, character_id: u32, character_name: String) {
        if let Scene::CharacterSelect(ref mut scene) = self.scene {
            scene.entering_world = Some(EnteringWorldState {
                character_id,
                character_name,
                account: self.account.name.clone(),
                login_complete: false,
            });
        }
    }

    /// Mark login as complete (called when Character_LoginCompleteNotification is received)
    pub fn mark_login_complete(&mut self) {
        if let Scene::CharacterSelect(ref mut scene) = self.scene
            && let Some(ref mut entering) = scene.entering_world
        {
            entering.login_complete = true;
        }
    }

    /// Transition to InWorld scene
    pub fn transition_to_in_world(&mut self, character_id: u32, character_name: String) {
        self.session.transition_to(SessionState::WorldConnected);
        self.scene = Scene::InWorld(InWorldScene::new(character_id, character_name));
        self.emit_scene_changed();
    }

    /// Transition to CharacterCreate scene
    pub fn transition_to_char_create(&mut self) {
        // session.state stays AuthConnected
        self.scene = Scene::CharacterCreate(CharacterCreateScene::new());
        self.emit_scene_changed();
    }

    /// Transition to Error scene
    pub fn transition_to_error(&mut self, error: ClientError, can_retry: bool) {
        self.scene = Scene::Error(ErrorScene::new(error, can_retry));
        self.emit_scene_changed();
    }

    /// Retry from error scene (transition back to Connecting)
    pub fn retry_from_error(&mut self) {
        if self.scene.can_retry() {
            self.transition_to_connecting();
        }
    }

    /// Emit scene changed event
    fn emit_scene_changed(&self) {
        // Emit appropriate event based on new scene
        match &self.scene {
            Scene::Connecting(_) => {
                self.emit(ClientEvent::State(
                    crate::client::ClientStateEvent::Connecting,
                ));
            }
            Scene::CharacterSelect(_) => {
                self.emit(ClientEvent::State(
                    crate::client::ClientStateEvent::CharacterSelect,
                ));
            }
            Scene::InWorld(_) => {
                self.emit(ClientEvent::State(crate::client::ClientStateEvent::InWorld));
            }
            Scene::Error(error) => {
                use crate::client::ClientStateEvent;

                let event = match &error.error {
                    ClientError::CharacterError(_) => ClientStateEvent::CharacterError,
                    ClientError::LoginTimeout
                    | ClientError::Authentication(_)
                    | ClientError::ConnectionFailed(_) => ClientStateEvent::ConnectingFailed {
                        reason: error.error.to_string(),
                    },
                    ClientError::PatchingTimeout | ClientError::PatchingFailed(_) => {
                        ClientStateEvent::PatchingFailed {
                            reason: error.error.to_string(),
                        }
                    }
                };
                self.emit(ClientEvent::State(event));
            }
            Scene::CharacterCreate(_) => {
                // No specific event for character create yet
            }
        }
    }
}

// ============================================================================
// GameEventHandler implementations
// ============================================================================

use crate::client::game_event_handler::GameEventHandler;

/// Handle Communication_HearDirectSpeech game events
impl GameEventHandler<asheron_rs::gameevents::CommunicationHearDirectSpeech> for Client {
    fn handle(&mut self, event: asheron_rs::gameevents::CommunicationHearDirectSpeech) {
        let chat_text = format!("{} tells you, \"{}\"", event.sender_name, event.message);
        let message_type = event.type_ as u32;

        info!(target: "net", "Direct speech received - Type: {}, Text: {}", message_type, chat_text);
    }
}

/// Handle Communication_TransientString game events
impl GameEventHandler<asheron_rs::gameevents::CommunicationTransientString> for Client {
    fn handle(&mut self, event: asheron_rs::gameevents::CommunicationTransientString) {
        info!(target: "net", "Transient string: {}", event.message);
    }
}

/// Handle Communication_PopUpString game events. The protocol event is emitted
/// by the dispatcher; here we only make the text visible in the net log.
impl GameEventHandler<asheron_rs::gameevents::CommunicationPopUpString> for Client {
    fn handle(&mut self, event: asheron_rs::gameevents::CommunicationPopUpString) {
        info!(target: "net", "Pop-up string: {}", event.message);
    }
}

// ============================================================================
// Trade game event handlers
// ============================================================================

impl GameEventHandler<TradeRegisterTrade> for Client {
    fn handle(&mut self, event: TradeRegisterTrade) {
        info!(target: "net", "Trade registered: initiator=0x{:08X}, partner=0x{:08X}, stamp={}",
            event.initiator_id.0, event.partner_id.0, event.stamp);
        self.follow_trade(trade_register_trade_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeOpenTrade> for Client {
    fn handle(&mut self, event: TradeOpenTrade) {
        info!(target: "net", "Trade window opened: object_id=0x{:08X}", event.object_id.0);
    }
}

impl GameEventHandler<TradeCloseTrade> for Client {
    fn handle(&mut self, event: TradeCloseTrade) {
        info!(target: "net", "Trade closed");
        self.follow_trade(trade_close_trade_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeAddToTrade> for Client {
    fn handle(&mut self, event: TradeAddToTrade) {
        info!(target: "net", "Item added to trade: item_id=0x{:08X}", event.object_id.0);
        self.follow_trade(trade_add_to_trade_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeRemoveFromTrade> for Client {
    fn handle(&mut self, event: TradeRemoveFromTrade) {
        info!(target: "net", "Item removed from trade: item_id=0x{:08X}", event.object_id.0);
        self.follow_trade(trade_remove_from_trade_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeAcceptTradeEvent> for Client {
    fn handle(&mut self, event: TradeAcceptTradeEvent) {
        info!(target: "net", "Trade accepted by 0x{:08X}", event.object_id.0);
        self.follow_trade(trade_accept_trade_event_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeDeclineTradeEvent> for Client {
    fn handle(&mut self, event: TradeDeclineTradeEvent) {
        info!(target: "net", "Trade declined by 0x{:08X}", event.object_id.0);
        self.follow_trade(trade_decline_trade_event_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeResetTradeEvent> for Client {
    fn handle(&mut self, event: TradeResetTradeEvent) {
        info!(target: "net", "Trade reset");
        self.follow_trade(trade_reset_trade_event_to_game_event_msg(event));
    }
}

impl GameEventHandler<TradeTradeFailure> for Client {
    fn handle(&mut self, event: TradeTradeFailure) {
        info!(target: "net", "Trade failure: {:?}", event);
        self.follow_trade(trade_failure_to_game_event_msg(event));
    }
}

// ============================================================================
// Spell / enchantment game event handlers
// ============================================================================

impl GameEventHandler<MagicUpdateEnchantment> for Client {
    fn handle(&mut self, event: MagicUpdateEnchantment) {
        info!(target: "net", "Enchantment updated: spell_id={}", event.enchantment.id.id.0);
    }
}

impl GameEventHandler<MagicRemoveEnchantment> for Client {
    fn handle(&mut self, event: MagicRemoveEnchantment) {
        info!(target: "net", "Enchantment removed: spell_id={}", event.spell_id.id.0);
    }
}

/// Parse a Communication_TurbineChat (0xF7DE) message, including its opcode. Returns
/// `None` for messages that aren't a line of chat, such as replies to the client's own.
fn parse_turbine_chat(data: &[u8]) -> Result<Option<TurbineChatLine>, Box<dyn std::error::Error>> {
    let payload = data.get(4..).ok_or("no opcode")?;
    let CommunicationTurbineChat::Type1(chat) =
        CommunicationTurbineChat::read(&mut Cursor::new(payload))?
    else {
        return Ok(None);
    };
    let TurbineChatEvent::Type1(line) = chat.blob_dispatch_type;
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::event_queue::{EventReceiver, event_queue};
    use crate::client::message_handlers::parse_boot_reason;
    use crate::transport::TransportFuture;
    use asheron_rs::enums::TradeSide;
    use asheron_rs::gameactions::TradeAcceptTrade as TradeAcceptTradeAction;
    use asheron_rs::gameevents::TradeClearTradeAcceptance;
    use asheron_rs::message::GameEventMessage;
    use asheron_rs::network::packet::PacketHeader;
    use asheron_rs::types::{ContentProfile, ObjectId, PackableList};

    /// A transport that never talks to the network.
    struct NoopTransport;

    impl ClientTransport for NoopTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a ServerInfo,
            _channel: TransportChannel,
            _bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, _buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(async { Ok((0, "127.0.0.1:1".parse().unwrap())) })
        }
    }

    #[tokio::test]
    async fn packet_handles_all_trailing_fragments() {
        // Include both a partial header and a full header with a truncated payload.
        for (trailing_bytes, invalid_trailing_size) in
            [(0, false), (8, false), (18, false), (16, true)]
        {
            let (event_tx, _event_rx) = event_queue();
            let (mut client, _action_tx) = Client::new_with_transport(
                1,
                "127.0.0.1:9000".to_string(),
                "acct".to_string(),
                "pw".to_string(),
                None,
                event_tx,
                false,
                Box::new(NoopTransport),
            )
            .await;

            let mut body = Cursor::new(Vec::new());
            for sequence in 1..=4 {
                let fragment = BlobFragments {
                    sequence,
                    id: 0x8000_0000,
                    count: 1,
                    size: 20,
                    index: 0,
                    group: GameMessageGroup::Database,
                    data: 0xF7DCu32.to_le_bytes().to_vec(),
                };
                fragment.write(&mut body).unwrap();
            }
            let mut body = body.into_inner();
            body.truncate(60 + trailing_bytes);
            if invalid_trailing_size {
                body[70..72].copy_from_slice(&0u16.to_le_bytes());
            }
            let mut header = PacketHeader::with_flags(PacketHeaderFlags::BLOB_FRAGMENTS);
            header.size = body.len() as u16;
            let mut packet = Cursor::new(Vec::new());
            header.write(&mut packet).unwrap();
            let mut packet = packet.into_inner();
            packet.extend(body);
            let size = packet.len();
            // Unused receive-buffer capacity must not be parsed as packet data.
            packet.resize(size + 64, 0);
            client
                .process_packet(&packet, size, &"127.0.0.1:9000".parse().unwrap())
                .await;

            assert_eq!(client.message_queue.len(), 3);
            for sequence in 1..=3 {
                let message = client.message_queue.pop_front().unwrap();
                assert_eq!(message.sequence, sequence);
                assert_eq!(message.opcode, 0xF7DC);
            }
            assert!(client.pending_fragments.is_empty());
        }
    }

    async fn fragment_test_client() -> Client {
        let (event_tx, _event_rx) = event_queue();
        let (client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;
        client
    }

    fn fragment(sequence: u32, count: u16, index: u16, data: Vec<u8>) -> BlobFragments {
        BlobFragments {
            sequence,
            id: 0x8000_0000,
            count,
            size: (FRAGMENT_HEADER_SIZE + data.len()) as u16,
            index,
            group: GameMessageGroup::Database,
            data,
        }
    }

    /// Each connection's messages are numbered from 1, so clients sharing a process
    /// reassemble the same fragment sequences at the same time.
    #[tokio::test]
    async fn clients_reassemble_the_same_sequence_independently() {
        let mut first = fragment_test_client().await;
        let mut second = fragment_test_client().await;
        let mut start = vec![0xAA; 448];
        start[..4].copy_from_slice(&0xF7DCu32.to_le_bytes());

        first.handle_fragment(fragment(1, 2, 0, start));
        second.handle_fragment(fragment(1, 1, 0, 0xF7DCu32.to_le_bytes().to_vec()));
        first.handle_fragment(fragment(1, 2, 1, vec![0xBB; 4]));

        assert_eq!(second.message_queue.len(), 1);
        assert_eq!(first.message_queue.len(), 1);
        let message = first.message_queue.pop_front().unwrap();
        assert_eq!(message.data[447..452], [0xAA, 0xBB, 0xBB, 0xBB, 0xBB]);
        assert!(first.pending_fragments.is_empty());
    }

    /// Append an AC-protocol string (u16 length prefix + bytes).
    fn push_ac_string(data: &mut Vec<u8>, text: &str) {
        data.extend_from_slice(&(text.len() as u16).to_le_bytes());
        data.extend_from_slice(text.as_bytes());
    }

    fn ordered_game_event_message() -> RawMessage {
        let mut data = Vec::new();
        for value in [
            0xF7B0u32,
            0x5000_0001, // wrapper object ID
            0x1234_5678, // sequence (deliberately not an event opcode)
            GameEventType::TradeOpenTrade as u32,
            0x5000_0002, // payload object ID
        ] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        RawMessage {
            id: 0x8000_0000,
            opcode: 0xF7B0,
            message_type: "OrderedGameEvent".to_string(),
            direction: "Recv".to_string(),
            queue: None,
            data,
            sequence: 2,
            iteration: None,
            header_flags: None,
        }
    }

    fn raw_message(opcode: u32, data: Vec<u8>) -> RawMessage {
        let mut message = RawMessage {
            id: 0x8000_0000,
            opcode,
            message_type: String::new(),
            direction: "Recv".to_string(),
            queue: None,
            data,
            sequence: 7,
            iteration: None,
            header_flags: None,
        };
        message.message_type = message.message_type_name();
        message
    }

    fn ordered_game_event_message_for(event_type: GameEventType) -> RawMessage {
        let mut data = Vec::new();
        for value in [
            S2CMessage::OrderedGameEvent as u32,
            0x5000_0001,
            0x1234_5678,
            event_type as u32,
            0x5000_0002,
        ] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        raw_message(S2CMessage::OrderedGameEvent as u32, data)
    }

    /// Build a wire message from a generated S2C message (opcode + payload).
    fn s2c_wire_message(message: asheron_rs::message::S2CMessage, opcode: u32) -> RawMessage {
        let mut data = Vec::new();
        message.write(&mut Cursor::new(&mut data)).unwrap();
        raw_message(opcode, data)
    }

    /// Build an OrderedGameEvent wrapper around a generated game event.
    fn game_event_wire_message(
        event: asheron_rs::message::GameEventMessage,
        event_type: GameEventType,
    ) -> RawMessage {
        let mut payload = Vec::new();
        event.write(&mut Cursor::new(&mut payload)).unwrap();
        assert_eq!(
            u32::from_le_bytes(payload[..4].try_into().unwrap()),
            event_type as u32
        );

        let mut data = Vec::new();
        for value in [
            S2CMessage::OrderedGameEvent as u32,
            0x5000_0001,
            0x1234_5678,
        ] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.extend_from_slice(&payload);
        raw_message(S2CMessage::OrderedGameEvent as u32, data)
    }

    #[tokio::test]
    async fn ordered_game_event_reads_opcode_metadata_and_payload_at_correct_offsets() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        client.handle_message(ordered_game_event_message());

        let mut found = false;
        while let Ok(event) = event_rx.try_recv() {
            if let ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) = event {
                assert_eq!(event.object_id, 0x5000_0001);
                assert_eq!(event.sequence, 0x1234_5678);
                assert_eq!(event.message_sequence, 2);
                match event.event {
                    gromnie_events::GameEventMsg::TradeOpened { object_id } => {
                        assert_eq!(object_id, 0x5000_0002);
                    }
                    other => panic!("expected TradeOpened, got {:?}", other),
                }
                found = true;
            }
        }
        assert!(found, "expected an ordered game event");

        // Neither entry point may parse or emit a typed event from an incomplete
        // header. Both must surface the gap as an Unhandled event instead.
        for len in 0..16 {
            let mut message = ordered_game_event_message();
            message.data.truncate(len);
            client.handle_message(message.clone());
            client.handle_game_event(GameEventType::TradeOpenTrade, message);

            for _ in 0..2 {
                match event_rx.try_recv().expect("expected an Unhandled event") {
                    ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                        assert!(
                            unhandled.reason.contains("header"),
                            "unexpected reason: {}",
                            unhandled.reason
                        );
                    }
                    other => panic!("expected Unhandled, got {:?}", other),
                }
            }
            assert!(event_rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn unparseable_s2c_message_is_surfaced_as_unhandled() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        let opcode = S2CMessage::ItemServerSaysRemove as u32;
        client.handle_message(raw_message(opcode, opcode.to_le_bytes().to_vec()));

        match event_rx.try_recv().expect("expected an Unhandled event") {
            ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                assert_eq!(unhandled.opcode, opcode);
                assert_eq!(unhandled.data, opcode.to_le_bytes());
                assert!(
                    unhandled.reason.contains("S2C parse error"),
                    "unexpected reason: {}",
                    unhandled.reason
                );
            }
            other => panic!("expected Unhandled, got {:?}", other),
        }
        assert!(event_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn unknown_s2c_opcode_is_surfaced_as_unhandled() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        let opcode = 0xDEAD_BEEF;
        client.handle_message(raw_message(opcode, vec![0x42; 12]));

        match event_rx.try_recv().expect("expected an Unhandled event") {
            ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                assert_eq!(unhandled.opcode, opcode);
                assert_eq!(unhandled.data, vec![0x42; 12]);
                assert_eq!(unhandled.reason, "unknown S2C opcode");
            }
            other => panic!("expected Unhandled, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn unparseable_game_event_is_surfaced_as_unhandled() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        client.handle_message(ordered_game_event_message_for(
            GameEventType::AllegianceAllegianceUpdate,
        ));

        match event_rx.try_recv().expect("expected an Unhandled event") {
            ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                assert!(
                    unhandled.reason.contains("game event parse error"),
                    "unexpected reason: {}",
                    unhandled.reason
                );
            }
            other => panic!("expected Unhandled, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn unknown_game_event_opcode_is_surfaced_as_unhandled() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        let mut message = ordered_game_event_message_for(GameEventType::TradeOpenTrade);
        let event_type_offset = 12;
        message.data[event_type_offset..event_type_offset + 4]
            .copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        client.handle_message(message);

        match event_rx.try_recv().expect("expected an Unhandled event") {
            ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                assert!(
                    unhandled.reason.contains("unknown game event opcode"),
                    "unexpected reason: {}",
                    unhandled.reason
                );
            }
            other => panic!("expected Unhandled, got {:?}", other),
        }
    }

    /// Receive these messages one after the other, and return what the client says
    /// about each: how it was handled, and its number or that of its event.
    async fn handled(messages: Vec<Vec<u8>>) -> Vec<(&'static str, u32)> {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;
        let number = |data: &[u8], at: usize| {
            u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
        };
        for (sequence, data) in (1..).zip(&messages) {
            client.handle_fragment(fragment(sequence, 1, 0, data.clone()));
        }
        client.process_messages();
        let kinds: Vec<u32> = messages
            .iter()
            .map(|data| match number(data, 0) {
                0xF7B0 => number(data, 12),
                opcode => opcode,
            })
            .collect();
        std::iter::from_fn(|| event_rx.try_recv().ok())
            .filter_map(|event| match event {
                ClientEvent::Protocol(ProtocolEvent::Parsed(parsed)) => {
                    Some(("parsed", kinds[parsed.sequence as usize - 1]))
                }
                ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                    Some(("unhandled", kinds[unhandled.sequence as usize - 1]))
                }
                _ => None,
            })
            .collect()
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// Who may enter a house: the sequence, the house and the rules, with no players
    fn house_restrictions() -> Vec<u8> {
        let rules = words(&[0x78DE_3097, 0x1000_0002, 0, 0, 0x0300_0000]);
        [vec![0], rules].concat()
    }

    /// An item that couldn't be moved, as an event, for `reason`
    fn failed_attempt(reason: u32) -> Vec<u8> {
        words(&[0xF7B0, 0x5000_0001, 7, 0xA0, 0x8000_0001, reason])
    }

    /// Retail servers sent it as a message of its own, but ACE sends an event, which
    /// asheron-rs doesn't know.
    #[tokio::test]
    async fn aces_house_restrictions_dont_stop_the_next_message() {
        let from_ace = words(&[0xF7B0, 0x5000_0001, 7, 0x0248]);
        let from_ace = [from_ace, house_restrictions()].concat();
        assert_eq!(
            handled(vec![from_ace, failed_attempt(0)]).await,
            [("unhandled", 0x0248), ("parsed", 0xA0)]
        );
    }

    #[tokio::test]
    async fn retails_house_restrictions_are_read() {
        let message = [words(&[0x0248]), house_restrictions()].concat();
        assert_eq!(handled(vec![message]).await, [("parsed", 0x0248)]);
    }

    /// The second reason is `CannotCarryAnymore`, which comes with a text in an event of
    /// its own.
    #[tokio::test]
    async fn failed_attempts_with_items_are_read() {
        let messages = vec![failed_attempt(0x1D), failed_attempt(0x2B)];
        assert_eq!(
            handled(messages).await,
            [("parsed", 0xA0), ("parsed", 0xA0)]
        );
    }

    #[test]
    fn unhandled_message_log_line_is_stable() {
        let message = raw_message(0xDEAD_BEEF, vec![0x42; 3]);

        assert_eq!(UNHANDLED_LOG_TARGET, "net");
        assert_eq!(
            unhandled_log_message(&message, "detection test"),
            "Unhandled message opcode=0xDEADBEEF type=Unknown seq=7 bytes=3 reason=detection test"
        );
    }

    #[tokio::test]
    async fn custom_s2c_handler_still_emits_its_typed_event() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        let opcode = S2CMessage::LoginLogOffCharacter as u32;
        client.handle_message(raw_message(opcode, opcode.to_le_bytes().to_vec()));

        match event_rx.try_recv().expect("expected a typed S2C event") {
            ClientEvent::Protocol(ProtocolEvent::S2C(
                gromnie_events::S2CEvent::CharacterLogOff,
            )) => {}
            other => panic!("expected CharacterLogOff, got {:?}", other),
        }
        assert!(event_rx.try_recv().is_err());
    }

    async fn test_client() -> (
        Client,
        EventReceiver,
        mpsc::UnboundedSender<gromnie_events::SimpleClientAction>,
    ) {
        let (event_tx, event_rx) = event_queue();
        let (client, action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;
        (client, event_rx, action_tx)
    }

    #[tokio::test]
    async fn a_refused_character_creation_says_why() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let mut data = 0xF643u32.to_le_bytes().to_vec();
        data.extend_from_slice(&3u32.to_le_bytes()); // NameInUse, and nothing else
        client.handle_message(raw_message(0xF643, data));

        let event = event_rx.try_recv().unwrap();
        assert!(
            matches!(
                event,
                ClientEvent::Protocol(ProtocolEvent::S2C(
                    gromnie_events::S2CEvent::CharacterCreationFailed { reason: 3 }
                ))
            ),
            "{event:?}"
        );
    }

    /// ACE doesn't send a new list, so the client has to add it.
    #[tokio::test]
    async fn a_created_character_joins_the_list() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        client.ui_delay = std::time::Duration::ZERO;
        let mut data = 0xF643u32.to_le_bytes().to_vec();
        data.extend_from_slice(&1u32.to_le_bytes()); // OK
        data.extend_from_slice(&0x5000_0007u32.to_le_bytes());
        push_ac_string(&mut data, "Shadow"); // 8 bytes, so it needs no padding
        data.extend_from_slice(&0u32.to_le_bytes());
        // Hearing about it twice doesn't add it twice.
        client.handle_message(raw_message(0xF643, data.clone()));
        client.handle_message(raw_message(0xF643, data));

        for _ in 0..2 {
            let listed = loop {
                let event =
                    tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv());
                if let ClientEvent::Protocol(ProtocolEvent::S2C(
                    gromnie_events::S2CEvent::LoginCharacterSet { characters, .. },
                )) = event.await.expect("a character list").unwrap()
                {
                    break characters;
                }
            };
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].name, "Shadow");
            assert_eq!(listed[0].character_id.0, 0x5000_0007);
        }
    }

    /// Observers such as the TUI rely on these to follow an auto-login, which
    /// they didn't start themselves.
    #[tokio::test]
    async fn entering_the_world_emits_state_events() {
        use crate::client::ClientStateEvent;
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        client.transition_to_char_select(Vec::new());
        client
            .attempt_character_login(1, "Hero".to_string(), "acct".to_string())
            .unwrap();
        client.send_login_complete_notification();

        let states: Vec<_> = std::iter::from_fn(|| event_rx.try_recv().ok())
            .filter_map(|event| match event {
                ClientEvent::State(state) => Some(state),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                states[..],
                [
                    ClientStateEvent::CharacterSelect,
                    ClientStateEvent::EnteringWorld,
                    ClientStateEvent::InWorld,
                ]
            ),
            "{states:?}"
        );
    }

    /// A packet from the server with only a header and `body`.
    fn server_packet(flags: PacketHeaderFlags, sequence: u32, body: &[u8]) -> Vec<u8> {
        let mut header = PacketHeader::with_flags(flags);
        header.sequence = sequence;
        header.size = body.len() as u16;
        let mut packet = Cursor::new(Vec::new());
        header.write(&mut packet).unwrap();
        [packet.into_inner(), body.to_vec()].concat()
    }

    /// Retail clients dropped them as a whole. Mag-nus/acclient-AI-RE at 6d74cf58,
    /// 2013 build: `SharedNet::ReadNextPacket` and `SharedNet::SplitPacketData`.
    #[tokio::test]
    async fn broken_packets_are_ignored() {
        let server = "127.0.0.1:9000".parse().unwrap();
        let (mut client, _event_rx, _action_tx) = test_client().await;
        client.set_ui_delay(std::time::Duration::ZERO);
        let connect_request = server_packet(PacketHeaderFlags::CONNECT_REQUEST, 0, &[0; 32]);
        let mut broken: Vec<_> = (0..connect_request.len())
            .map(|length| connect_request[..length].to_vec())
            .collect();
        for flags in [
            PacketHeaderFlags::ACK_SEQUENCE,
            PacketHeaderFlags::TIME_SYNC,
            PacketHeaderFlags::REQUEST_RETRANSMIT,
            PacketHeaderFlags::BLOB_FRAGMENTS,
            PacketHeaderFlags::ACK_SEQUENCE | PacketHeaderFlags::TIME_SYNC,
        ] {
            broken.push(server_packet(flags, 7, &[]));
            broken.push(server_packet(flags, 7, &[0; 3]));
        }
        // What the flags say is there, but the length in the header is wrong.
        for size in [0u16, 7, 9, 16, u16::MAX] {
            let mut packet = server_packet(PacketHeaderFlags::TIME_SYNC, 7, &[0; 8]);
            packet[16..18].copy_from_slice(&size.to_le_bytes());
            broken.push(packet);
        }
        for packet in &broken {
            client.process_packet(packet, packet.len(), &server).await;
            client.process_messages();
            assert!(client.session.connection.is_none(), "{packet:02x?}");
            assert_eq!(client.recv_count, 0, "{packet:02x?}");
            assert!(client.last_receive_time.is_none(), "{packet:02x?}");
        }
        // There's less than the caller says.
        client.process_packet(&connect_request, 53, &server).await;
        assert!(client.session.connection.is_none());

        let size = connect_request.len();
        client.process_packet(&connect_request, size, &server).await;
        assert!(client.session.connection.is_some(), "it still works");
    }

    #[tokio::test]
    async fn answering_without_a_session_is_an_error() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        assert!(client.do_connect_response().await.is_err());
    }

    #[tokio::test]
    async fn a_timeout_says_how_far_the_login_got() {
        for answered in [false, true] {
            stall(answered).await;
        }
    }

    /// Times out after the ConnectResponse, which the server may have answered.
    async fn stall(answered: bool) {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        client.set_ui_delay(std::time::Duration::ZERO);
        let mut packet = vec![0; PACKET_HEADER_SIZE + 32];
        packet[4..8].copy_from_slice(&PacketHeaderFlags::CONNECT_REQUEST.bits().to_le_bytes());
        packet[16..18].copy_from_slice(&32u16.to_le_bytes());

        client
            .process_packet(&packet, packet.len(), &"127.0.0.1:9000".parse().unwrap())
            .await;
        let connecting = client.scene.as_connecting().unwrap();
        assert_eq!(
            connecting.connect_progress,
            ConnectingProgress::ConnectResponseSent
        );
        assert_eq!(connecting.patch_progress, PatchingProgress::WaitingForDDD);

        if answered {
            let mut packet = vec![0; PACKET_HEADER_SIZE + 8];
            packet[4..8].copy_from_slice(&PacketHeaderFlags::TIME_SYNC.bits().to_le_bytes());
            packet[16..18].copy_from_slice(&8u16.to_le_bytes());
            client
                .process_packet(&packet, packet.len(), &"127.0.0.1:9000".parse().unwrap())
                .await;
        }
        client.login_timeout = std::time::Duration::ZERO;
        client.check_state_timeout();
        let Scene::Error(error) = &client.scene else {
            panic!("expected an error, got {:?}", client.scene);
        };
        let expected = if answered {
            "patching timed out"
        } else {
            "login timed out"
        };
        assert_eq!(error.error.to_string(), expected);
    }

    #[tokio::test]
    async fn parsed_s2c_message_preserves_all_fields() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let opcode = S2CMessage::DDDErrorMessage as u32;
        client.handle_message(s2c_wire_message(
            asheron_rs::message::S2CMessage::DDDErrorMessage(
                asheron_rs::messages::s2c::DDDErrorMessage {
                    resource_type: 7,
                    resource_id: asheron_rs::types::DataId(9),
                    r_error: 11,
                },
            ),
            opcode,
        ));

        match event_rx.try_recv().expect("expected a parsed event") {
            ClientEvent::Protocol(ProtocolEvent::Parsed(parsed)) => {
                assert_eq!(parsed.opcode, opcode);
                assert_eq!(parsed.message_type, "DDDErrorMessage");
                assert_eq!(parsed.sequence, 7);
                assert!(parsed.game_event.is_none());
                let fields = &parsed.fields["DDDErrorMessage"];
                assert_eq!(fields["ResourceType"].as_u64(), Some(7));
                assert_eq!(fields["ResourceId"].as_u64(), Some(9));
                assert_eq!(fields["RError"].as_u64(), Some(11));
            }
            other => panic!("expected Parsed, got {:?}", other),
        }
        assert!(event_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn parsed_game_event_keeps_ordered_game_event_metadata() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        client.handle_message(game_event_wire_message(
            asheron_rs::message::GameEventMessage::CharacterReturnPing(
                asheron_rs::gameevents::CharacterReturnPing {},
            ),
            GameEventType::CharacterReturnPing,
        ));

        match event_rx.try_recv().expect("expected a parsed event") {
            ClientEvent::Protocol(ProtocolEvent::Parsed(parsed)) => {
                assert_eq!(parsed.message_type, "CharacterReturnPing");
                let context = parsed.game_event.expect("expected game event metadata");
                assert_eq!(context.object_id, 0x5000_0001);
                assert_eq!(context.sequence, 0x1234_5678);
                assert!(parsed.fields["CharacterReturnPing"].is_object());
            }
            other => panic!("expected Parsed, got {:?}", other),
        }
    }

    /// asheron-rs doesn't know this status code.
    #[tokio::test]
    async fn fellowship_and_status_events_are_typed() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        client.handle_message(ordered_game_event_message_for(
            GameEventType::FellowshipQuit,
        ));
        client.handle_message(ordered_game_event_message_for(
            GameEventType::CommunicationWeenieError,
        ));

        for expected in [
            "FellowshipMemberQuit { member_id: 1342177282 }",
            "WeenieError { code: 1342177282 }",
        ] {
            match event_rx.try_recv().expect("expected an event") {
                ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) => {
                    assert_eq!(event.object_id, 0x5000_0001);
                    assert_eq!(event.sequence, 0x1234_5678);
                    assert_eq!(event.message_sequence, 7);
                    assert_eq!(format!("{:?}", event.event), expected);
                }
                other => panic!("expected {expected}, got {:?}", other),
            }
        }
        assert!(event_rx.try_recv().is_err(), "each arrives once");
    }

    /// A client in a trade the server has just opened.
    async fn trading_client() -> (Client, EventReceiver) {
        let (mut client, event_rx, _action_tx) = test_client().await;
        client.handle_message(game_event_wire_message(
            GameEventMessage::TradeRegisterTrade(TradeRegisterTrade {
                initiator_id: ObjectId(0x5000_0001),
                partner_id: ObjectId(0x5000_0002),
                stamp: 42.5,
            }),
            GameEventType::TradeRegisterTrade,
        ));
        assert!(client.pending_trade().is_some(), "the trade is open");
        (client, event_rx)
    }

    /// The retail client does, so that a server can check that both players mean the
    /// same items.
    #[tokio::test]
    async fn accepting_a_trade_lists_what_both_players_offer() {
        let (mut client, _event_rx) = trading_client().await;
        let mut hear = |event, event_type| {
            client.handle_message(game_event_wire_message(event, event_type));
            client.pending_trade().unwrap().accept().contents
        };
        let mut add = |id, side| {
            let event = GameEventMessage::TradeAddToTrade(TradeAddToTrade {
                object_id: ObjectId(id),
                side,
                slot: 0,
            });
            hear(event, GameEventType::TradeAddToTrade)
        };
        let ids = |list: &PackableList<ContentProfile>| -> Vec<u32> {
            assert_eq!(list.count as usize, list.list.len());
            list.list.iter().map(|item| item.object_id.0).collect()
        };
        add(0x8000_0001, TradeSide::Self_);
        add(0x8000_0002, TradeSide::Self_);
        add(0x8000_0002, TradeSide::Self_);
        let trade = add(0x8000_0003, TradeSide::Partner);
        assert_eq!(ids(&trade.items), [0x8000_0001, 0x8000_0002]);
        assert_eq!(ids(&trade.partner_items), [0x8000_0003]);
        assert_eq!(trade.partner_id, ObjectId(0x5000_0002));
        assert_eq!(trade.stamp, 42.5);
        assert_eq!(trade.status, 2);
        assert_eq!(trade.initiator_id, ObjectId(1));
        assert!(trade.accepted);

        let failure = TradeTradeFailure {
            object_id: ObjectId(0x8000_0001),
            reason: 0,
        };
        let trade = hear(
            GameEventMessage::TradeTradeFailure(failure),
            GameEventType::TradeTradeFailure,
        );
        assert_eq!(ids(&trade.items), [0x8000_0002]);
        let removed = TradeRemoveFromTrade {
            object_id: ObjectId(0x8000_0003),
            side: TradeSide::Partner,
        };
        let trade = hear(
            GameEventMessage::TradeRemoveFromTrade(removed),
            GameEventType::TradeRemoveFromTrade,
        );
        assert!(ids(&trade.partner_items).is_empty());
    }

    /// Retail servers only said that nobody agrees anymore when a swap failed. The retail
    /// client then empties the window, but remembers the trade until it's reset or closed.
    #[tokio::test]
    async fn only_a_reset_takes_everything_out_of_a_trade() {
        let (mut client, mut event_rx) = trading_client().await;
        for (id, side) in [
            (0x8000_0001, TradeSide::Self_),
            (0x8000_0002, TradeSide::Partner),
        ] {
            let added = TradeAddToTrade {
                object_id: ObjectId(id),
                side,
                slot: 0,
            };
            client.handle_message(game_event_wire_message(
                GameEventMessage::TradeAddToTrade(added),
                GameEventType::TradeAddToTrade,
            ));
        }
        client.handle_message(game_event_wire_message(
            GameEventMessage::TradeAcceptTrade(TradeAcceptTradeEvent {
                object_id: ObjectId(0x5000_0002),
            }),
            GameEventType::TradeAcceptTrade,
        ));

        for (event, event_type, left) in [
            (
                GameEventMessage::TradeClearTradeAcceptance(TradeClearTradeAcceptance {}),
                GameEventType::TradeClearTradeAcceptance,
                (1, 1, true),
            ),
            (
                GameEventMessage::TradeResetTrade(TradeResetTradeEvent {
                    object_id: ObjectId(0),
                }),
                GameEventType::TradeResetTrade,
                (0, 0, false),
            ),
        ] {
            while event_rx.try_recv().is_ok() {}
            client.handle_message(game_event_wire_message(event, event_type.clone()));
            let trade = client.pending_trade().unwrap().accept().contents;
            let (own, partner) = (trade.items.count, trade.partner_items.count);
            assert_eq!(
                (own, partner, trade.partner_accepted),
                left,
                "{event_type:?}"
            );
            assert!(event_rx.try_recv().is_ok(), "scripts hear of it");
        }
    }

    /// Retail servers and ACE keep the trade open after these, and players go on to
    /// accept it without opening it again.
    #[tokio::test]
    async fn a_trade_stays_open_until_the_server_closes_it() {
        for (event, event_type) in [
            (
                GameEventMessage::TradeDeclineTrade(TradeDeclineTradeEvent {
                    object_id: ObjectId(0x5000_0002),
                }),
                GameEventType::TradeDeclineTrade,
            ),
            (
                GameEventMessage::TradeTradeFailure(TradeTradeFailure {
                    object_id: ObjectId(0x8000_0001),
                    reason: 0,
                }),
                GameEventType::TradeTradeFailure,
            ),
        ] {
            let (mut client, _event_rx) = trading_client().await;
            let name = format!("{event_type:?}");
            client.handle_message(game_event_wire_message(event, event_type));
            let trade = client
                .pending_trade()
                .unwrap_or_else(|| panic!("{name} closed the trade"));
            assert_eq!(trade.initiator_id, 0x5000_0001);
            assert_eq!(trade.partner_id, 0x5000_0002);
            assert_eq!(trade.stamp, 42.5);
        }

        let (mut client, _event_rx) = trading_client().await;
        client.handle_message(game_event_wire_message(
            GameEventMessage::TradeCloseTrade(TradeCloseTrade {
                reason: asheron_rs::enums::EndTradeReason::Normal,
            }),
            GameEventType::TradeCloseTrade,
        ));
        assert!(client.pending_trade().is_none());
    }

    /// ACE sends 0x1 for a normal close, and retail servers sent 0x451 for most closes.
    /// These are the bytes on the wire, since a reason that can't be read leaves the
    /// trade open.
    #[tokio::test]
    async fn every_close_reason_ends_the_trade() {
        for reason in [0x0_u32, 0x1, 0x2, 0x51, 0x451] {
            let (mut client, mut event_rx) = trading_client().await;
            while event_rx.try_recv().is_ok() {}

            let mut message = ordered_game_event_message_for(GameEventType::TradeCloseTrade);
            message.data.truncate(16);
            message.data.extend_from_slice(&reason.to_le_bytes());
            client.handle_message(message);

            assert!(client.pending_trade().is_none(), "reason {reason:#x}");
            match event_rx.try_recv().expect("expected an event") {
                ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) => {
                    assert!(
                        matches!(event.event, gromnie_events::GameEventMsg::TradeClosed),
                        "reason {reason:#x}: got {:?}",
                        event.event
                    );
                }
                other => panic!("reason {reason:#x}: expected TradeClosed, got {other:?}"),
            }
        }
    }

    /// Reads the state at the moment that an event arrives, as a script on another thread
    /// might.
    struct ReadsState {
        link: ClientLink,
        scene: std::sync::Mutex<Option<Scene>>,
    }

    impl std::task::Wake for ReadsState {
        fn wake(self: Arc<Self>) {
            *self.scene.lock().unwrap() = Some(self.link.snapshot().scene);
        }
    }

    #[tokio::test]
    async fn an_event_arrives_after_the_state_that_goes_with_it() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let script = Arc::new(ReadsState {
            link: client.link(),
            scene: Default::default(),
        });
        let waker = Arc::clone(&script).into();
        let event = std::pin::pin!(event_rx.recv());
        let waiting = event.poll(&mut std::task::Context::from_waker(&waker));
        assert!(waiting.is_pending());

        client.handle_message(s2c_wire_message(
            asheron_rs::message::S2CMessage::CharacterCharacterError(
                asheron_rs::messages::s2c::CharacterCharacterError {
                    reason: asheron_rs::enums::CharacterErrorType::LogonServerFull,
                },
            ),
            S2CMessage::CharacterCharacterError as u32,
        ));
        let scene = script.scene.lock().unwrap().take();
        assert!(matches!(scene, Some(Scene::Error(_))), "{scene:?}");
    }

    /// Scripts follow the trade by its events, and agree to what those told them.
    #[tokio::test]
    async fn the_events_of_a_trade_tell_what_the_client_knows() {
        let added = |id, side| {
            let added = TradeAddToTrade {
                object_id: ObjectId(id),
                side,
                slot: 0,
            };
            (
                GameEventMessage::TradeAddToTrade(added),
                GameEventType::TradeAddToTrade,
            )
        };
        let removed = TradeRemoveFromTrade {
            object_id: ObjectId(0x8000_0003),
            side: TradeSide::Partner,
        };
        let failure = TradeTradeFailure {
            object_id: ObjectId(0x8000_0001),
            reason: 0,
        };
        let (mut client, mut event_rx) = trading_client().await;
        let mut followed = None;
        let mut check = |client: &Client, items: Option<(usize, usize)>| {
            while let Ok(event) = event_rx.try_recv() {
                PendingTradeState::follow(&mut followed, &event);
            }
            assert_eq!(followed.as_ref(), client.pending_trade());
            let counts = followed
                .as_ref()
                .map(|trade| (trade.items.len(), trade.partner_items.len()));
            assert_eq!(counts, items);
        };
        check(&client, Some((0, 0)));
        for ((event, event_type), items) in [
            (added(0x8000_0001, TradeSide::Self_), (1, 0)),
            (added(0x8000_0002, TradeSide::Partner), (1, 1)),
            (added(0x8000_0003, TradeSide::Partner), (1, 2)),
            (
                (
                    GameEventMessage::TradeRemoveFromTrade(removed),
                    GameEventType::TradeRemoveFromTrade,
                ),
                (1, 1),
            ),
            (
                (
                    GameEventMessage::TradeTradeFailure(failure),
                    GameEventType::TradeTradeFailure,
                ),
                (0, 1),
            ),
            (
                (
                    GameEventMessage::TradeClearTradeAcceptance(TradeClearTradeAcceptance {}),
                    GameEventType::TradeClearTradeAcceptance,
                ),
                (0, 1),
            ),
            (added(0x8000_0001, TradeSide::Self_), (1, 1)),
            (
                (
                    GameEventMessage::TradeResetTrade(TradeResetTradeEvent {
                        object_id: ObjectId(0),
                    }),
                    GameEventType::TradeResetTrade,
                ),
                (0, 0),
            ),
        ] {
            client.handle_message(game_event_wire_message(event, event_type));
            check(&client, Some(items));
        }
        client.enter_disconnected();
        check(&client, None);

        let start = |client: &mut Client| {
            client.handle_message(game_event_wire_message(
                GameEventMessage::TradeRegisterTrade(TradeRegisterTrade {
                    initiator_id: ObjectId(0x5000_0001),
                    partner_id: ObjectId(0x5000_0002),
                    stamp: 43.5,
                }),
                GameEventType::TradeRegisterTrade,
            ));
        };
        start(&mut client);
        check(&client, Some((0, 0)));
        client.handle_message(raw_message(
            S2CMessage::LoginLogOffCharacter as u32,
            (S2CMessage::LoginLogOffCharacter as u32)
                .to_le_bytes()
                .to_vec(),
        ));
        check(&client, None);
        start(&mut client);
        check(&client, Some((0, 0)));
        client.handle_message(game_event_wire_message(
            GameEventMessage::TradeCloseTrade(TradeCloseTrade {
                reason: asheron_rs::enums::EndTradeReason::Normal,
            }),
            GameEventType::TradeCloseTrade,
        ));
        check(&client, None);

        // The server can start a new session without the old one being lost first.
        start(&mut client);
        check(&client, Some((0, 0)));
        let mut header = PacketHeader::with_flags(PacketHeaderFlags::CONNECT_REQUEST);
        header.size = 32;
        let mut packet = Vec::new();
        header.write(&mut Cursor::new(&mut packet)).unwrap();
        packet.extend([0; 32]);
        client.set_ui_delay(std::time::Duration::ZERO);
        let server = "127.0.0.1:9000".parse().unwrap();
        client.process_packet(&packet, packet.len(), &server).await;
        check(&client, None);
    }

    /// ACE ignores what an accept lists and agrees to whatever is offered by then.
    #[tokio::test]
    async fn an_accept_of_what_was_offered_before_is_not_sent() {
        let (mut client, _event_rx) = trading_client().await;
        let accept = |client: &Client| client.pending_trade().unwrap().accept();
        let sends = |client: &mut Client, accept: TradeAcceptTradeAction| {
            let before = client.outgoing_message_queue.len();
            client
                .game_action_tx
                .send(GameActionMessage::TradeAcceptTrade(accept))
                .unwrap();
            client.process_game_actions();
            client.outgoing_message_queue.len() > before
        };
        let empty = accept(&client);
        assert!(sends(&mut client, empty.clone()));

        for id in [0x8000_0001, 0x8000_0002] {
            client.handle_message(game_event_wire_message(
                GameEventMessage::TradeAddToTrade(TradeAddToTrade {
                    object_id: ObjectId(id),
                    side: TradeSide::Partner,
                    slot: 0,
                }),
                GameEventType::TradeAddToTrade,
            ));
        }
        assert!(!sends(&mut client, empty.clone()), "items were added");
        let mut current = accept(&client);
        assert!(sends(&mut client, current.clone()));
        current.contents.partner_items.list.reverse();
        assert!(sends(&mut client, current.clone()), "the order is the same");

        let mut other = current.clone();
        other.contents.stamp += 1.0;
        assert!(!sends(&mut client, other), "it's for another trade");
        let mut other = current.clone();
        other.contents.partner_id = ObjectId(0x5000_0003);
        assert!(!sends(&mut client, other), "it's for another player");

        // Scripts can send this as JSON, without the details, which is enough for ACE.
        let mut blank = empty;
        blank.contents.partner_id = ObjectId(0);
        assert!(sends(&mut client, blank));

        client.enter_disconnected();
        assert!(!sends(&mut client, current), "the trade is over");
    }

    /// Fails to send the first packet.
    #[derive(Default)]
    struct FailsOnce {
        failed: bool,
    }

    impl ClientTransport for FailsOnce {
        fn send<'a>(
            &'a mut self,
            _server: &'a ServerInfo,
            _channel: TransportChannel,
            _bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            let failed = std::mem::replace(&mut self.failed, true);
            Box::pin(async move {
                if failed {
                    Ok(())
                } else {
                    Err(std::io::Error::other("network down"))
                }
            })
        }

        fn recv<'a>(&'a mut self, _buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(async { Ok((0, "127.0.0.1:1".parse().unwrap())) })
        }
    }

    /// As in retail captures, where the partner's flag also stays when items are added.
    #[tokio::test]
    async fn an_accept_says_whether_the_partner_has_accepted() {
        let (own, partner) = (0x5000_0001, 0x5000_0002);
        let accept = |id| {
            let event = TradeAcceptTradeEvent {
                object_id: ObjectId(id),
            };
            game_event_wire_message(
                GameEventMessage::TradeAcceptTrade(event),
                GameEventType::TradeAcceptTrade,
            )
        };
        let decline = |id| {
            let event = TradeDeclineTradeEvent {
                object_id: ObjectId(id),
            };
            game_event_wire_message(
                GameEventMessage::TradeDeclineTrade(event),
                GameEventType::TradeDeclineTrade,
            )
        };
        let add = || {
            let event = TradeAddToTrade {
                object_id: ObjectId(0x8000_0001),
                side: TradeSide::Self_,
                slot: 0,
            };
            game_event_wire_message(
                GameEventMessage::TradeAddToTrade(event),
                GameEventType::TradeAddToTrade,
            )
        };
        let reset = || {
            let event = TradeResetTradeEvent {
                object_id: ObjectId(0),
            };
            game_event_wire_message(
                GameEventMessage::TradeResetTrade(event),
                GameEventType::TradeResetTrade,
            )
        };

        let (mut client, _event_rx) = trading_client().await;
        for (step, message, accepted) in [
            ("the player accepts", accept(own), false),
            ("the player's accept is withdrawn", accept(0), false),
            ("the partner accepts", accept(partner), true),
            ("the player accepts too", accept(own), true),
            ("the player declines", decline(own), true),
            ("an item is added", add(), true),
            ("the partner declines", decline(partner), false),
            ("the partner accepts again", accept(partner), true),
            ("the trade is reset", reset(), false),
        ] {
            client.handle_message(message);
            let trade = client.pending_trade().unwrap().accept().contents;
            assert_eq!(trade.partner_accepted, accepted, "after {step}");
        }
    }

    #[tokio::test]
    async fn a_failed_send_keeps_the_messages_that_wait_for_later() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        client.transport = Box::new(FailsOnce::default());
        client.session.connection = Some(ConnectionState {
            cookie: 0,
            client_id: 1,
            table: 1,
            seed: 0,
            keys: Isaac::new(0),
            unanswered_since: None,
        });
        let object = |id| {
            OutgoingMessageContent::C2S(Arc::new(C2SMessage::ObjectSendForceObjdesc(
                asheron_rs::messages::c2s::ObjectSendForceObjdesc {
                    object_id: ObjectId(id),
                },
            )))
        };
        let queue = &mut client.outgoing_message_queue;
        queue.push_back(OutgoingMessage::new(object(1)).with_delay_ms(60_000));
        queue.push_back(OutgoingMessage::new(object(2)));
        queue.push_back(OutgoingMessage::new(object(3)));

        let left = |client: &Client| -> Vec<u32> {
            let queue = client.outgoing_message_queue.iter();
            queue
                .map(|message| match &message.content {
                    OutgoingMessageContent::C2S(message) => match &**message {
                        C2SMessage::ObjectSendForceObjdesc(message) => message.object_id.0,
                        other => panic!("{other:?}"),
                    },
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        assert!(client.send_pending_messages().await.is_err());
        assert_eq!(left(&client), [1, 3], "only the one that failed is gone");
        client.send_pending_messages().await.unwrap();
        assert_eq!(left(&client), [1]);
    }

    /// The server doesn't send a close to a player who leaves.
    #[tokio::test]
    async fn leaving_the_world_ends_the_trade() {
        let (mut client, _event_rx) = trading_client().await;
        client.handle_message(raw_message(
            S2CMessage::LoginLogOffCharacter as u32,
            (S2CMessage::LoginLogOffCharacter as u32)
                .to_le_bytes()
                .to_vec(),
        ));
        assert!(client.pending_trade().is_none(), "after logging off");

        let (mut client, _event_rx) = trading_client().await;
        client.enter_disconnected();
        assert!(client.pending_trade().is_none(), "after disconnecting");
    }

    #[tokio::test]
    async fn truncated_fellowship_event_is_surfaced_as_unhandled() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        client.handle_message(ordered_game_event_message_for(
            GameEventType::FellowshipFullUpdate,
        ));

        match event_rx.try_recv().expect("expected an Unhandled event") {
            ClientEvent::Protocol(ProtocolEvent::Unhandled(unhandled)) => {
                assert!(unhandled.reason.contains("game event parse error"));
            }
            other => panic!("expected Unhandled, got {:?}", other),
        }
    }

    fn spawn_position_pack(teleport_sequence: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x04u32.to_le_bytes());
        out.extend_from_slice(&0xEDEE_0025u32.to_le_bytes());
        for value in [108.0f32, 108.0, 0.005, 0.945327, 0.0, 0.0, 0.326123] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0u16, 0, teleport_sequence, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    #[tokio::test]
    async fn server_position_event_preserves_quaternion_and_sequences() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let mut data = (S2CMessage::MovementPositionEvent as u32)
            .to_le_bytes()
            .to_vec();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&spawn_position_pack(0));
        client.handle_message(raw_message(S2CMessage::MovementPositionEvent as u32, data));

        match event_rx.try_recv().expect("expected position event") {
            ClientEvent::Protocol(ProtocolEvent::S2C(
                gromnie_events::S2CEvent::MovementPositionEvent {
                    object_id,
                    landcell,
                    quat_w,
                    quat_z,
                    object_teleport_sequence,
                    ..
                },
            )) => {
                assert_eq!(object_id, 1);
                assert_eq!(landcell, 0xEDEE_0025);
                assert_eq!(quat_w, Some(0.945327));
                assert_eq!(quat_z, Some(0.326123));
                assert_eq!(object_teleport_sequence, 0);
            }
            other => panic!("expected MovementPositionEvent, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn server_position_and_movement_event_parses_full_payload() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let mut data = (S2CMessage::MovementPositionAndMovementEvent as u32)
            .to_le_bytes()
            .to_vec();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&spawn_position_pack(1));
        for value in [1u16, 1, 0] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.push(0); // movement type
        data.push(0); // option flags
        data.extend_from_slice(&0x3Du16.to_le_bytes()); // stance NonCombat
        data.extend_from_slice(&0u32.to_le_bytes()); // state flags
        data.extend_from_slice(&[0, 0]); // alignment
        client.handle_message(raw_message(
            S2CMessage::MovementPositionAndMovementEvent as u32,
            data,
        ));

        match event_rx
            .try_recv()
            .expect("expected position+movement event")
        {
            ClientEvent::Protocol(ProtocolEvent::S2C(
                gromnie_events::S2CEvent::MovementPositionAndMovementEvent {
                    object_id,
                    landcell,
                    quat_w,
                    object_teleport_sequence,
                    movement_data,
                    ..
                },
            )) => {
                assert_eq!(object_id, 1);
                assert_eq!(landcell, 0xEDEE_0025);
                assert_eq!(quat_w, Some(0.945327));
                assert_eq!(object_teleport_sequence, 1);
                match movement_data {
                    asheron_rs::types::MovementData::Type0(movement) => {
                        assert_eq!(movement.stance, asheron_rs::enums::StanceMode::NonCombat);
                        assert_eq!(movement.state.flags, 0);
                        assert!(movement.state.commands.is_empty());
                    }
                    other => panic!("expected Type0 movement, got {other:?}"),
                }
            }
            other => panic!("expected MovementPositionAndMovementEvent, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retail_character_title_table_keeps_version_prefix() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let mut data = Vec::new();
        for value in [
            S2CMessage::OrderedGameEvent as u32,
            0x5000_0001,
            0x1234_5678,
            GameEventType::SocialCharacterTitleTable as u32,
            1,
            14,
            1,
            14,
        ] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        client.handle_message(raw_message(S2CMessage::OrderedGameEvent as u32, data));

        match event_rx.try_recv().expect("expected parsed title event") {
            ClientEvent::Protocol(ProtocolEvent::Parsed(parsed)) => {
                let fields = &parsed.fields["SocialCharacterTitleTable"];
                assert_eq!(fields["Version"].as_u64(), Some(1));
                assert_eq!(fields["DisplayTitle"].as_u64(), Some(14));
                assert_eq!(fields["Titles"]["Count"].as_u64(), Some(1));
                assert_eq!(fields["Titles"]["List"][0].as_u64(), Some(14));
            }
            other => panic!("expected Parsed title event, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn emote_messages_are_emitted_as_typed_chat_events() {
        let (mut client, mut event_rx, _action_tx) = test_client().await;
        let opcode = S2CMessage::CommunicationHearEmote as u32;
        client.handle_message(s2c_wire_message(
            asheron_rs::message::S2CMessage::CommunicationHearEmote(
                asheron_rs::messages::s2c::CommunicationHearEmote {
                    sender_id: asheron_rs::types::ObjectId(0x5000_0002),
                    sender_name: "Bob".to_string(),
                    text: "waves".to_string(),
                },
            ),
            opcode,
        ));

        match event_rx.try_recv().expect("expected a typed S2C event") {
            ClientEvent::Protocol(ProtocolEvent::S2C(event)) => {
                let chat = event.as_chat_message().expect("expected chat text");
                assert_eq!(chat.text, "Bob waves");
            }
            other => panic!("expected typed S2C event, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn queue_c2s_message_uses_the_generic_sender() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        client.queue_c2s_message(asheron_rs::message::C2SMessage::DDDOnEndDDD(
            asheron_rs::messages::c2s::DDDOnEndDDD {},
        ));

        let queued = client
            .outgoing_message_queue
            .front()
            .expect("queued message");
        match &queued.content {
            OutgoingMessageContent::C2S(message) => {
                assert!(matches!(message.as_ref(), C2SMessage::DDDOnEndDDD(_)));
            }
            other => panic!("expected generic C2S message, got {:?}", other),
        }
    }

    /// A transport that keeps the packets it's given.
    #[derive(Clone, Default)]
    struct RecordingTransport(Arc<std::sync::Mutex<Vec<Vec<u8>>>>);

    impl ClientTransport for RecordingTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a ServerInfo,
            _channel: TransportChannel,
            bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            self.0.lock().unwrap().push(bytes);
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, _buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(async { Ok((0, "127.0.0.1:1".parse().unwrap())) })
        }
    }

    fn connect_request(cookie: u64, incoming_seed: u32) -> Vec<u8> {
        let mut packet = vec![0; PACKET_HEADER_SIZE];
        let flags = PacketHeaderFlags::CONNECT_REQUEST.bits();
        packet[4..8].copy_from_slice(&flags.to_le_bytes());
        packet[16..18].copy_from_slice(&32u16.to_le_bytes());
        packet.extend_from_slice(&[0; 8]); // The time
        packet.extend_from_slice(&cookie.to_le_bytes());
        for value in [7, 0x5E44E4, incoming_seed, 0] {
            packet.extend_from_slice(&u32::to_le_bytes(value));
        }
        packet
    }

    fn assert_checksum(datagram: &[u8], key: u32) {
        let packet = C2SPacket::read(&mut Cursor::new(datagram)).unwrap();
        let (header, body) = datagram.split_at(PACKET_HEADER_SIZE);
        let mut header = header.to_vec();
        header[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
            .copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());
        let body_checksum = if packet.fragments.is_some() {
            let (fragment_header, data) = body.split_at(FRAGMENT_HEADER_SIZE);
            checksum(fragment_header).wrapping_add(checksum(data))
        } else {
            checksum(body)
        };
        let expected = checksum(&header).wrapping_add(body_checksum ^ key);
        assert_eq!(packet.checksum, expected, "{:?}", packet.flags);
    }

    /// Each of the 34 million encrypted packets that retail clients sent in
    /// captures of whole sessions used the key with the index of its sequence
    /// number, and the first one had number 2.
    #[tokio::test]
    async fn encrypts_checksums_like_retail_clients() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.set_ui_delay(std::time::Duration::ZERO);
        let peer = "127.0.0.1:9000".parse().unwrap();
        client.do_login().await.unwrap();
        client.do_login().await.unwrap(); // No answer yet, so try again
        let request = connect_request(1, 0xC1E27);
        client.process_packet(&request, request.len(), &peer).await;
        client
            .send_fragmented_message(vec![1; 500], GameMessageGroup::Weenie)
            .await
            .unwrap();
        // The answer to the second login. The keys must not start again.
        client.process_packet(&request, request.len(), &peer).await;
        client.recv_count = 5; // Something to acknowledge
        client.send_keepalive().await.unwrap();
        client.send_disconnect_packet().await.unwrap();

        let sent = transport.0.lock().unwrap().clone();
        let mut keys = Isaac::new(0xC1E27);
        let mut layout = Vec::new();
        for datagram in sent {
            let packet = C2SPacket::read(&mut Cursor::new(&datagram)).unwrap();
            let encrypted = packet.flags.contains(PacketHeaderFlags::ENCRYPTED_CHECKSUM);
            let key = if encrypted { keys.next_key() } else { 0 };
            assert_checksum(&datagram, key);
            let kind = packet.flags
                - PacketHeaderFlags::ENCRYPTED_CHECKSUM
                - PacketHeaderFlags::ACK_SEQUENCE;
            layout.push((packet.sequence, encrypted, kind));
        }
        assert_eq!(
            layout,
            [
                (0, false, PacketHeaderFlags::LOGIN_REQUEST),
                (0, false, PacketHeaderFlags::LOGIN_REQUEST),
                (0, false, PacketHeaderFlags::CONNECT_RESPONSE),
                (2, true, PacketHeaderFlags::BLOB_FRAGMENTS),
                (3, true, PacketHeaderFlags::BLOB_FRAGMENTS),
                (4, true, PacketHeaderFlags::TIME_SYNC),
                (5, true, PacketHeaderFlags::DISCONNECT),
            ]
        );
    }

    /// Has everything up to `acknowledged`, and asks for `lost`.
    fn request_for_lost(acknowledged: u32, lost: &[u32]) -> Vec<u8> {
        let mut packet = vec![0; PACKET_HEADER_SIZE];
        let flags = PacketHeaderFlags::REQUEST_RETRANSMIT | PacketHeaderFlags::ACK_SEQUENCE;
        packet[4..8].copy_from_slice(&flags.bits().to_le_bytes());
        for value in [&[lost.len() as u32], lost, &[acknowledged]].concat() {
            packet.extend_from_slice(&value.to_le_bytes());
        }
        let size = (packet.len() - PACKET_HEADER_SIZE) as u16;
        packet[16..18].copy_from_slice(&size.to_le_bytes());
        packet
    }

    #[tokio::test]
    async fn sends_lost_packets_again() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.set_ui_delay(std::time::Duration::ZERO);
        let peer = "127.0.0.1:9000".parse().unwrap();
        let request = connect_request(1, 0xC1E27);
        client.process_packet(&request, request.len(), &peer).await;
        client
            .send_fragmented_message(vec![1; 500], GameMessageGroup::Weenie)
            .await
            .unwrap();
        client.send_keepalive().await.unwrap();
        // Without the ConnectResponse. These have the numbers 2 to 4.
        let first = transport.0.lock().unwrap().split_off(1);
        let mut isaac = Isaac::new(0xC1E27);
        let keys: Vec<u32> = (0..4).map(|_| isaac.next_key()).collect();

        let request = request_for_lost(2, &[2, 4]);
        client.process_packet(&request, request.len(), &peer).await;
        let again = transport.0.lock().unwrap().split_off(1);
        assert_eq!(again.len(), 2);
        for (again, (first, key)) in again
            .iter()
            .zip([(&first[0], keys[0]), (&first[2], keys[2])])
        {
            assert_checksum(again, key);
            let mut expected = first.clone();
            let flags = u32::from_le_bytes(first[4..8].try_into().unwrap())
                | PacketHeaderFlags::RETRANSMISSION.bits();
            expected[4..8].copy_from_slice(&flags.to_le_bytes());
            expected[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
                .copy_from_slice(&again[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]);
            assert_eq!(*again, expected);
        }

        // Number 3 arrived, so it isn't kept anymore
        let request = request_for_lost(4, &[3, 4]);
        client.process_packet(&request, request.len(), &peer).await;
        let answer = transport.0.lock().unwrap().split_off(1);
        assert_eq!(answer.len(), 2);
        assert_eq!(answer[0], again[1]);
        assert_checksum(&answer[1], keys[3]);
        let rejection = C2SPacket::read(&mut Cursor::new(&answer[1])).unwrap();
        assert_eq!(rejection.sequence, 5);
        assert_eq!(rejection.reject_sequences.unwrap().list, [3]);
    }

    #[tokio::test]
    async fn a_server_that_acknowledges_nothing_does_not_use_up_memory() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.set_ui_delay(std::time::Duration::ZERO);
        let peer = "127.0.0.1:9000".parse().unwrap();
        let request = connect_request(1, 0xC1E27);
        client.process_packet(&request, request.len(), &peer).await;
        for _ in 0..=MOST_SENT_PACKETS {
            client.send_keepalive().await.unwrap();
        }
        assert_eq!(client.sent_packets.len(), MOST_SENT_PACKETS);
        transport.0.lock().unwrap().clear();

        // The oldest has number 2
        let request = request_for_lost(1, &[2, 3]);
        client.process_packet(&request, request.len(), &peer).await;
        let answer = transport.0.lock().unwrap().clone();
        let answer: Vec<_> = answer
            .iter()
            .map(|datagram| C2SPacket::read(&mut Cursor::new(datagram)).unwrap())
            .collect();
        assert_eq!(answer[0].sequence, 3);
        assert_eq!(answer[1].reject_sequences.as_ref().unwrap().list, [2]);
    }

    /// gromnie-server uses the same cookie when a player starts over.
    #[tokio::test]
    async fn a_new_seed_starts_the_keys_over() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.set_ui_delay(std::time::Duration::ZERO);
        let peer = "127.0.0.1:9000".parse().unwrap();
        for seed in [1, 2] {
            // Things from the session before
            client.recv_count = 5;
            client.fragment_sequence = 9;
            client.next_game_action_sequence = 9;
            let request = connect_request(1, seed);
            client.process_packet(&request, request.len(), &peer).await;
            client.send_keepalive().await.unwrap();
        }
        assert_eq!(client.fragment_sequence, 1);
        assert_eq!(client.next_game_action_sequence, 0);
        let mut sent = transport.0.lock().unwrap().clone();
        let flags = PacketHeaderFlags::CONNECT_RESPONSE.bits().to_le_bytes();
        assert_eq!(sent[0][4..8], flags);
        assert_eq!(sent[2][4..8], flags);
        let last = sent.pop().unwrap();
        let mut expected = last.clone();
        expected[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
            .copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());
        let (header, body) = expected.split_at(PACKET_HEADER_SIZE);
        let expected = checksum(header).wrapping_add(checksum(body) ^ Isaac::new(2).next_key());
        assert_eq!(last[..4], 2u32.to_le_bytes());
        assert_eq!(
            last[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4],
            expected.to_le_bytes()
        );
    }

    /// Chat sent while reconnecting, for example, is dropped.
    #[tokio::test]
    async fn sending_without_a_session_is_an_error() {
        let (mut client, _event_rx, action_tx) = test_client().await;
        action_tx
            .send(gromnie_events::SimpleClientAction::SendChatSay {
                message: "hello".to_string(),
            })
            .unwrap();

        assert!(client.send_queued().await.is_err());
        assert_eq!(client.fragment_sequence, 1, "nothing was sent");
        assert!(client.send_queued().await.is_ok(), "the chat is dropped");
    }

    /// Retail clients never sent a packet with more than 464 bytes after its
    /// header, and split longer messages into fragments with 448 bytes of data.
    #[tokio::test]
    async fn splits_long_messages_like_retail_clients() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.session.connection = Some(ConnectionState {
            cookie: 0,
            client_id: 1,
            table: 1,
            seed: 0,
            keys: Isaac::new(0),
            unanswered_since: None,
        });
        client.recv_count = 5; // Something to acknowledge
        let message: Vec<u8> = (0..1001u32).map(|i| i as u8).collect();

        client
            .send_fragmented_message(message.clone(), GameMessageGroup::Weenie)
            .await
            .unwrap();
        client
            .send_fragmented_message(vec![1; 448], GameMessageGroup::Weenie)
            .await
            .unwrap();

        let sent = transport.0.lock().unwrap().clone();
        let mut keys = Isaac::new(0);
        assert!(sent.iter().all(|p| p.len() <= PACKET_HEADER_SIZE + 464));
        for packet in &sent {
            let key = keys.next_key();
            // ACE adds up separate checksums for the header, any ACK, and the
            // fragment's header and data.
            let mut header = packet[..PACKET_HEADER_SIZE].to_vec();
            header[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4]
                .copy_from_slice(&CHECKSUM_PLACEHOLDER.to_le_bytes());
            let has_ack = C2SPacket::read(&mut Cursor::new(packet))
                .unwrap()
                .ack_sequence
                .is_some();
            let (ack, fragment) =
                packet[PACKET_HEADER_SIZE..].split_at(if has_ack { 4 } else { 0 });
            let (fragment_header, data) = fragment.split_at(FRAGMENT_HEADER_SIZE);
            let body = [ack, fragment_header, data].map(checksum);
            let body = body.into_iter().fold(0, u32::wrapping_add);
            let expected = checksum(&header).wrapping_add(body ^ key);
            assert_eq!(
                packet[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4],
                expected.to_le_bytes()
            );
        }
        let packets: Vec<C2SPacket> = sent
            .iter()
            .map(|p| C2SPacket::read(&mut Cursor::new(p)).unwrap())
            .collect();
        let sequences: Vec<u32> = packets.iter().map(|p| p.sequence).collect();
        assert!(sequences.windows(2).all(|pair| pair[1] == pair[0] + 1));
        let acks: Vec<_> = packets.iter().map(|p| p.ack_sequence).collect();
        assert_eq!(acks, [None, None, Some(5), None]);

        let fragments: Vec<_> = packets.into_iter().map(|p| p.fragments.unwrap()).collect();
        let layout: Vec<_> = fragments
            .iter()
            .map(|f| (f.sequence - fragments[0].sequence, f.count, f.index, f.size))
            .collect();
        assert_eq!(
            layout,
            [
                (0, 3, 0, 464),
                (0, 3, 1, 464),
                (0, 3, 2, 121),
                (1, 1, 0, 464)
            ]
        );
        let data: Vec<u8> = fragments[..3].iter().flat_map(|f| f.data.clone()).collect();
        assert_eq!(data, message);
    }

    /// Retail clients' first message had sequence 1, and every fragment's ID
    /// had the message's sequence in its low 24 bits and a high byte that
    /// depended on the group.
    #[tokio::test]
    async fn sends_fragment_ids_like_retail_clients() {
        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.session.connection = Some(ConnectionState {
            cookie: 0,
            client_id: 1,
            table: 1,
            seed: 0,
            keys: Isaac::new(0),
            unanswered_since: None,
        });

        for (group, len) in [
            (GameMessageGroup::Database, 4),
            (GameMessageGroup::Logon, 4),
            (GameMessageGroup::Weenie, 500), // Split into two fragments
            (GameMessageGroup::Control, 4),
        ] {
            client
                .send_fragmented_message(vec![0; len], group)
                .await
                .unwrap();
        }

        let sent: Vec<(u32, u32)> = transport
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|packet| {
                let packet = C2SPacket::read(&mut Cursor::new(packet)).unwrap();
                let fragment = packet.fragments.unwrap();
                (fragment.sequence, fragment.id)
            })
            .collect();
        assert_eq!(
            sent,
            [
                (1, 0x23000001),
                (2, 0x23000002),
                (3, 0x03000003),
                (3, 0x03000003),
                (4, 0x03000004),
            ]
        );
    }

    /// Retail clients sent each of these messages in only one group.
    #[tokio::test]
    async fn sends_messages_in_the_groups_retail_clients_used() {
        use crate::client::ace_protocol::{AceCharGenResult, tests::test_config};
        use crate::client::message_handler::MessageHandler;
        use asheron_rs::messages::c2s::{
            DDDOnEndDDD, LoginLogOffCharacter, ObjectSendForceObjdesc,
        };
        use asheron_rs::messages::s2c::DDDInterrogationMessage;
        use asheron_rs::types::PackableList;

        let (mut client, _event_rx, _action_tx) = test_client().await;
        let transport = RecordingTransport::default();
        client.transport = Box::new(transport.clone());
        client.set_ui_delay(std::time::Duration::ZERO);
        client.session.connection = Some(ConnectionState {
            cookie: 0,
            client_id: 1,
            table: 1,
            seed: 0,
            keys: Isaac::new(0),
            unanswered_since: None,
        });

        MessageHandler::handle(
            &mut client,
            DDDInterrogationMessage {
                servers_region: 1,
                name_rule_language: 1,
                product_id: 1,
                supported_languages: PackableList {
                    count: 0,
                    list: vec![],
                },
            },
        );
        client.queue_c2s_message(C2SMessage::DDDOnEndDDD(DDDOnEndDDD {}));
        client
            .outgoing_message_queue
            .push_back(OutgoingMessage::new(
                OutgoingMessageContent::CharacterCreationAce(
                    "acct".to_string(),
                    Box::new(AceCharGenResult::from_generic(test_config())),
                ),
            ));
        client.queue_c2s_message(C2SMessage::LoginSendEnterWorldRequest(
            LoginSendEnterWorldRequest {},
        ));
        client.queue_c2s_message(C2SMessage::ObjectSendForceObjdesc(ObjectSendForceObjdesc {
            object_id: asheron_rs::types::ObjectId(1),
        }));
        client.send_chat_say("hello".to_string());
        client.send_chat_tell("Bob".to_string(), "hello".to_string());
        client.send_stop_movement_command(0, 0);
        client.queue_c2s_message(C2SMessage::LoginLogOffCharacter(LoginLogOffCharacter {}));
        client.send_pending_messages().await.unwrap();

        let sent: Vec<(u32, u16)> = transport
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|packet| {
                let packet = C2SPacket::read(&mut Cursor::new(packet)).unwrap();
                let fragment = packet.fragments.unwrap();
                let opcode = u32::from_le_bytes(fragment.data[..4].try_into().unwrap());
                (opcode, fragment.group as u16)
            })
            .collect();
        assert_eq!(
            sent,
            [
                (0xF7E6, 5), // DDD_InterrogationResponseMessage
                (0xF7EA, 5), // DDD_OnEndDDD
                (0xF656, 4), // Character_SendCharGenResult
                (0xF7C8, 4), // Login_SendEnterWorldRequest
                (0xF6EA, 2), // Object_SendForceObjdesc
                (0xF7B1, 3), // Communication_Talk
                (0xF7B1, 3), // Communication_TalkDirectByName
                (0xF7B1, 3), // Movement_StopMovementCommand
                (0xF653, 4), // Login_LogOffCharacter
            ]
        );
    }

    #[test]
    fn boot_reason_tolerates_single_string_payload() {
        // The payload coldeve actually sends: one AC string (u16 length + bytes,
        // padded to 4 bytes) and nothing else.
        let mut payload = Vec::new();
        push_ac_string(
            &mut payload,
            " because the password entered for this account was not correct",
        );
        assert_eq!(
            parse_boot_reason(&payload),
            "because the password entered for this account was not correct"
        );

        // The generated two-field layout (additional_reason_text + empty
        // reason_text, each padded to 4 bytes) parses to the same reason.
        let mut padded = Vec::new();
        push_ac_string(
            &mut padded,
            " because the password entered for this account was not correct",
        );
        push_ac_string(&mut padded, "");
        assert_eq!(
            parse_boot_reason(&padded),
            "because the password entered for this account was not correct"
        );
    }

    #[tokio::test]
    async fn login_account_booted_fails_authentication_and_stops_retries() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        // Synthesize the LoginAccountBooted (0xF7DC) message exactly as a
        // server fragments it, using the payload captured from a real
        // wrong-password login: opcode + one AC-reason string.
        let mut data = Vec::new();
        data.extend_from_slice(&0xF7DCu32.to_le_bytes());
        push_ac_string(
            &mut data,
            " because the password entered for this account was not correct",
        );

        client.message_queue.push_back(RawMessage {
            id: 0x8000_0000,
            opcode: 0xF7DC,
            message_type: "Login_AccountBooted".to_string(),
            direction: "Recv".to_string(),
            queue: None,
            data,
            sequence: 2,
            iteration: Some(0x24),
            header_flags: Some(0x0006),
        });
        client.process_messages();

        // The scene must leave Connecting and be non-retryable so the running
        // loop stops re-sending LoginRequest (the pre-fix pinning behavior).
        match &client.scene {
            Scene::Error(error) => {
                assert!(!error.can_retry);
                match &error.error {
                    ClientError::Authentication(reason) => assert_eq!(
                        reason,
                        "because the password entered for this account was not correct"
                    ),
                    other => panic!("expected Authentication error, got {:?}", other),
                }
            }
            other => panic!("expected Error scene, got {:?}", other),
        }

        // The failure must be surfaced for the UI (the bridge maps this to an
        // authentication error that returns to the server-select form).
        let mut auth_reason = None;
        while let Ok(event) = event_rx.try_recv() {
            if let ClientEvent::System(ClientSystemEvent::AuthenticationFailed { reason }) = event {
                auth_reason = Some(reason);
            }
        }
        let auth_reason = auth_reason.expect("expected an AuthenticationFailed event");
        assert_eq!(
            auth_reason,
            "because the password entered for this account was not correct"
        );
    }

    #[tokio::test]
    async fn error_scenes_emit_phase_specific_state_events() {
        let (event_tx, mut event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        let cases = [
            (
                ClientError::Authentication("bad password".into()),
                "authentication rejected: bad password",
                true,
            ),
            (
                ClientError::ConnectionFailed("offline".into()),
                "connection failed: offline",
                true,
            ),
            (
                ClientError::PatchingFailed("bad patch".into()),
                "patching failed: bad patch",
                false,
            ),
        ];

        for (error, expected_reason, connecting) in cases {
            client.transition_to_error(error, false);
            let event = event_rx.try_recv().expect("state event emitted");
            match event {
                ClientEvent::State(crate::client::ClientStateEvent::ConnectingFailed {
                    reason,
                }) if connecting => {
                    assert_eq!(reason, expected_reason);
                }
                ClientEvent::State(crate::client::ClientStateEvent::PatchingFailed { reason })
                    if !connecting =>
                {
                    assert_eq!(reason, expected_reason);
                }
                other => panic!("unexpected event for {expected_reason}: {other:?}"),
            }
        }

        client.transition_to_error(ClientError::LoginTimeout, false);
        assert!(matches!(
            event_rx.try_recv().expect("login failure event emitted"),
            ClientEvent::State(crate::client::ClientStateEvent::ConnectingFailed { ref reason })
                if reason == "login timed out"
        ));

        client.transition_to_error(ClientError::PatchingTimeout, false);
        assert!(matches!(
            event_rx.try_recv().expect("patching failure event emitted"),
            ClientEvent::State(crate::client::ClientStateEvent::PatchingFailed { ref reason })
                if reason == "patching timed out"
        ));

        client.transition_to_error(
            ClientError::CharacterError(asheron_rs::enums::CharacterErrorType::LogonServerFull),
            true,
        );
        assert!(matches!(
            event_rx
                .try_recv()
                .expect("character failure event emitted"),
            ClientEvent::State(crate::client::ClientStateEvent::CharacterError)
        ));
    }

    #[tokio::test]
    async fn login_retry_is_off_by_default_and_opt_in() {
        let (event_tx, _event_rx) = event_queue();
        let (mut client, _action_tx) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            event_tx,
            false,
            Box::new(NoopTransport),
        )
        .await;

        // Force the Connecting scene to be "due" for a retry: auto-retry is
        // off by default, so `should_retry` must report false regardless.
        let connecting = client
            .scene
            .as_connecting_mut()
            .expect("a fresh client starts in Connecting");
        connecting.last_retry_at =
            crate::instant::Instant::now() - std::time::Duration::from_secs(5);
        assert!(
            !client.should_retry(),
            "auto retry must be off by default even when a retry is due"
        );

        // Opt in: once explicitly enabled, a due retry is reported so the
        // caller can re-send the LoginRequest.
        client.set_login_retry(true);
        assert!(client.should_retry(), "enabled retry should report due");

        // After retrying, the timer is refreshed and it is not due again.
        client.update_retry_time();
        assert!(
            !client.should_retry(),
            "a fresh retry must not be immediately due"
        );

        // And back off turns the gate off again.
        client.set_login_retry(false);
        assert!(!client.should_retry());
    }
}

#[cfg(test)]
mod turbine_chat_tests {
    use super::parse_turbine_chat;
    use asheron_rs::enums::ChatType;

    /// Mirror of ACE GameMessageTurbineChat (NETBLOB_EVENT_BINARY / SendToRoomChatEvent).
    fn ace_bytes(channel: u32, sender: &str, msg: &str, sender_id: u32, chat_type: u32) -> Vec<u8> {
        let mut w = Vec::new();
        w.extend(0xF7DEu32.to_le_bytes());
        w.extend(0u32.to_le_bytes()); // size (not checked)
        w.extend(1u32.to_le_bytes());
        w.extend(1u32.to_le_bytes());
        for v in [1u32, 0x000B00B5, 1, 0x000B00B5, 0, 0] {
            w.extend(v.to_le_bytes());
        }
        w.extend(channel.to_le_bytes());
        for s in [sender, msg] {
            let n = s.encode_utf16().count();
            if n < 128 {
                w.push(n as u8);
            } else {
                w.extend([0x80 | (n >> 8) as u8, n as u8]);
            }
            for u in s.encode_utf16() {
                w.extend(u.to_le_bytes());
            }
        }
        w.extend(0x0Cu32.to_le_bytes());
        w.extend(sender_id.to_le_bytes());
        w.extend(0u32.to_le_bytes());
        w.extend(chat_type.to_le_bytes());
        w
    }

    #[test]
    fn parses_general_line() {
        let b = ace_bytes(
            0x0B00_0002,
            "Example Player",
            "hello, anyone around?",
            0x5000_0001,
            2,
        );
        let line = parse_turbine_chat(&b).unwrap().unwrap();
        assert_eq!(line.room_id, 0x0B00_0002);
        assert_eq!(line.display_name.0, "Example Player");
        assert_eq!(line.text.0, "hello, anyone around?");
        assert_eq!(line.speaker_id.0, 0x5000_0001);
        assert_eq!(line.chat_type, ChatType::General);
        assert_eq!((line.extra_data_size, line.h_result), (0x0C, 0));
    }

    /// Lengths from 128 take 2 bytes, the high one first
    #[test]
    fn parses_a_long_line() {
        let text = "é".repeat(200);
        let b = ace_bytes(2, "a", &text, 1, 2);
        assert_eq!(parse_turbine_chat(&b).unwrap().unwrap().text.0, text);
    }

    #[test]
    fn a_reply_is_ignored() {
        // Size, reply, dispatch type, target, transport, cookie and payload size,
        // then context, response, method and result
        let b = [0xF7DE, 48, 5, 2, 1, 0, 1, 0, 0, 16, 7, 2, 2, 0].map(u32::to_le_bytes);
        assert_eq!(parse_turbine_chat(&b.concat()).unwrap(), None);
    }

    #[test]
    fn truncated_is_an_error() {
        let b = ace_bytes(1, "abc", "hello", 1, 3);
        assert!(parse_turbine_chat(&b[..b.len() - 3]).is_err());
        assert!(parse_turbine_chat(&b[..3]).is_err());
    }
}
