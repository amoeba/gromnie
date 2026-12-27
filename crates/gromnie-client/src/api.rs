//! A headless facade over [`Client`].
//!
//! The types in [`crate::client`] are deliberately low-level: you construct a
//! `Client`, pump it yourself, and poll its state. That is what the TUI, the
//! runner, and the iOS bridge need, and it is not what a script or a bot
//! wants. This module wraps the driver loop and the event stream so a caller
//! can do:
//!
//! ```no_run
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use gromnie_client::api::GromnieClient;
//!
//! let client = GromnieClient::builder()
//!     .with_server("play.example.com:9000")
//!     .with_account("account", "password")
//!     .connect()
//!     .await?;
//!
//! for character in client.list_characters() {
//!     println!("{}", character.name);
//! }
//!
//! client.enter_world("Character Name").await?;
//! client.say("hello").await?;
//! # Ok(())
//! # }
//! ```
//!
//! Two conventions worth knowing:
//!
//! * **Mutations never take the client lock.** The driver loop holds the write
//!   lock across `recv_packet` and across a one-second sleep in the handshake,
//!   so any method that locked would block for seconds. Commands go through
//!   unbounded channels instead.
//! * **`connect()` returns at character select**, not at socket-up. A rejected
//!   login is a `connect()` error rather than an empty character list.
//!
//! This module is native-only. The wasm build drives its own loop over a WISP
//! transport and does not use this.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use asheron_rs::enums::{
    Channel, CharGenResponseType, CharacterOptions1, ConfirmationType, ObjectDescriptionFlag,
};
use asheron_rs::gameactions::{
    CharacterConfirmationResponse, CharacterPlayerOptionChangedEvent, CharacterTeleToLifestone,
    CharacterTeleToMarketplace, CharacterTeleToPKArena, CharacterTeleToPKLArena,
    CommunicationChannelBroadcast, CommunicationEmote, CommunicationSetAFKMessage,
    CommunicationSetAFKMode, CommunicationSoulEmote, CommunicationTalk,
    CommunicationTalkDirectByName, FellowshipChangeFellowOpeness, FellowshipCreate,
    FellowshipDismiss, FellowshipQuit, FellowshipRecruit, HouseTeleToHouse, HouseTeleToMansion,
};
use asheron_rs::message::GameActionMessage;
use asheron_rs::types::{CharacterIdentity, ObjectId};
use tokio::sync::{RwLock, broadcast, watch};
use tokio::task::JoinHandle;

use gromnie_events::{ProtocolEvent, S2CEvent};
use tracing::warn;

use crate::client::ace_protocol::{AceCharGenConfig, AceCharGenResult};
use crate::client::{
    Client, ClientCommand, ClientError, ClientEvent, ClientHandle, ClientStateEvent,
    ClientSystemEvent, ErrorScene, EventReceiver, EventSender, InWorldScene, LoopExit, Scene,
    event_queue, spawn_client_loop,
};
use crate::handlers::{ClientControls, Ctx, EventHandler, dispatch_loop};
use crate::transport::ClientTransport;

const CREATE_CHARACTER_TIMEOUT: Duration = Duration::from_secs(20);

const NAME_IN_USE: u32 = CharGenResponseType::NameInUse as u32;
const NAME_BANNED: u32 = CharGenResponseType::NameBanned as u32;

/// Capacity of the broadcast handed to [`GromnieClient::subscribe`] callers.
const BROADCAST_CAPACITY: usize = 1024;

/// How long [`GromnieClient::run`] waits at the end for handlers to finish the
/// events that are waiting for them.
const HANDLER_EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Default ceiling on how long `connect()` waits for character select.
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Default ceiling on how long `enter_world()` waits for the world transition.
const DEFAULT_ENTER_WORLD_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything that can go wrong in the headless API.
///
/// Wraps [`ClientError`] rather than extending it: `ClientError` describes
/// protocol-level failures, while this also covers builder validation and
/// driver-loop lifecycle.
#[derive(Debug, Clone)]
pub enum ApiError {
    /// No server was configured. See [`GromnieClientBuilder::with_server`].
    MissingServer,
    /// No account name was configured.
    MissingAccount,
    /// No password was configured.
    MissingPassword,
    /// The server rejected the credentials.
    Authentication(String),
    /// The connection dropped and reconnection is disabled.
    ConnectionLost,
    /// The client entered an error scene.
    Client(ClientError),
    /// `connect()` did not reach character select in time.
    ConnectTimeout,
    /// `enter_world()` did not reach the world in time.
    EnterWorldTimeout,
    /// No character matched the given name.
    NoSuchCharacter(String),
    /// The server refused to create a character, with this
    /// `CharGenResponseType`.
    CharacterRejected(u32),
    /// `create_character()` got no answer in time.
    CreateCharacterTimeout,
    /// The driver loop stopped before the operation completed.
    LoopStopped(LoopExit),
    /// The connection dropped while entering the world and is reconnecting.
    Reconnecting,
    /// The driver task panicked or was cancelled.
    DriverFailed(String),
    /// A transport or channel error.
    Io(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::MissingServer => write!(f, "no server configured; call with_server()"),
            ApiError::MissingAccount => write!(f, "no account configured; call with_account()"),
            ApiError::MissingPassword => write!(f, "no password configured; call with_account()"),
            ApiError::Authentication(reason) => write!(f, "authentication rejected: {reason}"),
            ApiError::ConnectionLost => write!(f, "connection lost"),
            ApiError::Client(e) => write!(f, "{e}"),
            ApiError::ConnectTimeout => write!(f, "timed out waiting for character select"),
            ApiError::EnterWorldTimeout => {
                write!(f, "timed out waiting to enter the world")
            }
            ApiError::NoSuchCharacter(name) => write!(f, "no character named {name:?}"),
            ApiError::CharacterRejected(NAME_IN_USE) => {
                write!(f, "that name is already taken")
            }
            ApiError::CharacterRejected(NAME_BANNED) => write!(
                f,
                "that name isn't allowed. Use up to 32 letters, spaces, hyphens and apostrophes"
            ),
            ApiError::CharacterRejected(reason) => {
                write!(
                    f,
                    "the server couldn't create the character (reason {reason})"
                )
            }
            ApiError::CreateCharacterTimeout => {
                write!(f, "timed out waiting for the character to be created")
            }
            ApiError::LoopStopped(reason) => write!(f, "client loop stopped: {reason:?}"),
            ApiError::Reconnecting => {
                write!(f, "connection lost while entering the world; reconnecting")
            }
            ApiError::DriverFailed(msg) => write!(f, "client driver failed: {msg}"),
            ApiError::Io(msg) => write!(f, "io error: {msg}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ClientError> for ApiError {
    fn from(e: ClientError) -> Self {
        ApiError::Client(e)
    }
}

/// Builder for a [`GromnieClient`].
///
/// ```no_run
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// use gromnie_client::api::GromnieClient;
///
/// let client = GromnieClient::builder()
///     .with_server("localhost:9000")
///     .with_account("test", "test")
///     .connect()
///     .await?;
/// # Ok(())
/// # }
/// ```
pub struct GromnieClientBuilder {
    server: Option<String>,
    account: Option<String>,
    password: Option<String>,
    character: Option<String>,
    client_id: u32,
    reconnect: bool,
    login_timeout: Option<Duration>,
    ui_delay: Duration,
    connect_timeout: Duration,
    enter_world_timeout: Duration,
    transport: Option<Box<dyn ClientTransport>>,
}

impl Default for GromnieClientBuilder {
    fn default() -> Self {
        Self {
            server: None,
            account: None,
            password: None,
            character: None,
            client_id: 1,
            reconnect: false,
            login_timeout: None,
            ui_delay: Duration::ZERO,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            enter_world_timeout: DEFAULT_ENTER_WORLD_TIMEOUT,
            transport: None,
        }
    }
}

impl GromnieClientBuilder {
    /// Start a new builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the login server as `"host"` or `"host:port"` (default port 9000).
    pub fn with_server(mut self, server: impl Into<String>) -> Self {
        self.server = Some(server.into());
        self
    }

    /// Set the login server from a separate host and port.
    pub fn with_server_addr(mut self, host: impl Into<String>, port: u16) -> Self {
        self.server = Some(format!("{}:{}", host.into(), port));
        self
    }

    /// Set the account credentials.
    pub fn with_account(mut self, account: impl Into<String>, password: impl Into<String>) -> Self {
        self.account = Some(account.into());
        self.password = Some(password.into());
        self
    }

    /// Auto-login as this character as soon as the character list arrives.
    ///
    /// Equivalent to [`GromnieClient::enter_world`] but decided up front, and
    /// it cannot be used to switch characters after connecting.
    pub fn with_character(mut self, character: impl Into<String>) -> Self {
        self.character = Some(character.into());
        self
    }

    /// Set the client id reported in events. Defaults to 1.
    pub fn with_client_id(mut self, id: u32) -> Self {
        self.client_id = id;
        self
    }

    /// Enable automatic reconnection. Off by default.
    ///
    /// Note that reconnection resets the scene to `Connecting`, which discards
    /// character-select state; see [`crate::client::Scene`].
    pub fn with_reconnect(mut self, reconnect: bool) -> Self {
        self.reconnect = reconnect;
        self
    }

    /// Override how long the client waits for a handshake response before
    /// failing. Defaults to the client's own 20 seconds.
    pub fn with_login_timeout(mut self, timeout: Duration) -> Self {
        self.login_timeout = Some(timeout);
        self
    }

    /// Override the UI pacing delay (progress-bar animation pauses inside the
    /// handshake). Defaults to zero for headless operation; set it to
    /// `Duration::from_millis(1000)` to mimic the TUI.
    pub fn with_ui_delay(mut self, delay: Duration) -> Self {
        self.ui_delay = delay;
        self
    }

    /// Override how long [`GromnieClient::connect`] waits for character
    /// select. Defaults to 30 seconds.
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Override how long [`GromnieClient::enter_world`] waits for the world
    /// transition. Defaults to 30 seconds. If the connection drops during this
    /// operation, it returns [`ApiError::Reconnecting`] so it can be retried
    /// after reconnection.
    pub fn with_enter_world_timeout(mut self, timeout: Duration) -> Self {
        self.enter_world_timeout = timeout;
        self
    }

    /// Supply a custom transport instead of the default UDP socket.
    pub fn with_transport(mut self, transport: Box<dyn ClientTransport>) -> Self {
        self.transport = Some(transport);
        self
    }

    /// Connect and wait until the character list is available.
    ///
    /// Returns `Ok` once the client reaches `Scene::CharacterSelect`. A
    /// rejected login, a dropped connection, a handshake timeout, or a driver
    /// failure all return `Err`.
    ///
    pub async fn connect(self) -> Result<GromnieClient, ApiError> {
        let server = self.server.ok_or(ApiError::MissingServer)?;
        let account = self.account.clone().ok_or(ApiError::MissingAccount)?;
        let password = self.password.ok_or(ApiError::MissingPassword)?;

        let (raw_event_tx, raw_event_rx) = event_queue();

        let (mut client, _legacy_actions) = match self.transport {
            Some(transport) => {
                Client::new_with_transport(
                    self.client_id,
                    server,
                    account.clone(),
                    password,
                    self.character,
                    raw_event_tx,
                    self.reconnect,
                    transport,
                )
                .await
            }
            None => {
                Client::new_with_reconnect(
                    self.client_id,
                    server,
                    account.clone(),
                    password,
                    self.character,
                    raw_event_tx,
                    self.reconnect,
                )
                .await
            }
        };

        if let Some(timeout) = self.login_timeout {
            client.set_login_timeout(timeout);
        }
        client.set_ui_delay(self.ui_delay);

        // `Duration::ZERO` skips the runner's artificial pre-login pause: there
        // is no progress bar here to animate. The pauses inside the handshake
        // itself are unchanged.
        let handle = spawn_client_loop(Arc::new(RwLock::new(client)), Duration::ZERO).await;

        let (broadcast_tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (terminal_tx, terminal_rx) = watch::channel(None);
        let characters: Arc<Mutex<Vec<CharacterIdentity>>> = Arc::new(Mutex::new(Vec::new()));
        let nearby = Arc::default();
        let handler_events = HandlerEvents::default();
        let pump = tokio::spawn(pump_events(
            raw_event_rx,
            broadcast_tx.clone(),
            terminal_tx.clone(),
            Arc::clone(&characters),
            Arc::clone(&nearby),
            Arc::clone(&handler_events),
        ));

        let mut client = GromnieClient {
            handle,
            account,
            characters,
            nearby,
            enter_world_timeout: self.enter_world_timeout,
            broadcast_tx,
            _terminal_tx: terminal_tx,
            terminal_rx,
            pump: Some(pump),
            handlers: Vec::new(),
            handler_events,
        };

        client.await_character_select(self.connect_timeout).await?;
        Ok(client)
    }
}

/// Teleport targets the server understands. All are empty-payload game actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportTarget {
    /// Pocket Knife Leader arena (`Character_TeleToPKLArena`, 0x26).
    PKLArena,
    /// Pocket Knife arena (`Character_TeleToPKArena`, 0x27).
    PKArena,
    /// Lifestone (`Character_TeleToLifestone`, 0x63).
    Lifestone,
    /// House (`House_TeleToHouse`, 0x262).
    House,
    /// Mansion (`House_TeleToMansion`, 0x278).
    Mansion,
    /// Marketplace (`Character_TeleToMarketplace`, 0x28D).
    Marketplace,
}

/// A connected headless client.
///
/// Obtained from [`GromnieClientBuilder::connect`]. Dropping it shuts the driver
/// loop down.
pub struct GromnieClient {
    handle: ClientHandle,
    account: String,
    /// Character roster, kept up to date from roster events so later reads see
    /// characters created after the initial snapshot. `Scene` does not carry
    /// the list once the client enters the world, so we keep our own copy.
    characters: Arc<Mutex<Vec<CharacterIdentity>>>,
    nearby: Arc<Mutex<Nearby>>,
    enter_world_timeout: Duration,
    broadcast_tx: broadcast::Sender<ClientEvent>,
    /// Held so the terminal-error channel never closes while the client lives,
    /// which keeps `wait_for` from spinning on a disconnected sender. The
    /// leading underscore marks it as deliberately write-only.
    _terminal_tx: watch::Sender<Option<ApiError>>,
    terminal_rx: watch::Receiver<Option<ApiError>>,
    pump: Option<JoinHandle<()>>,
    /// User-registered event handlers.
    handlers: Vec<EventHandler>,
    /// Where the pump sends events for the handlers, once they're running.
    handler_events: HandlerEvents,
}

/// The handlers have a queue of their own because it has no limit, and
/// [`GromnieClient::subscribe`]'s does.
type HandlerEvents = Arc<Mutex<Option<EventSender>>>;

impl GromnieClient {
    /// Start building a client.
    pub fn builder() -> GromnieClientBuilder {
        GromnieClientBuilder::new()
    }

    /// Construct a builder from `GROMNIE_SERVER`, `GROMNIE_ACCOUNT`, and
    /// `GROMNIE_PASSWORD` (optionally `GROMNIE_CHARACTER`).
    ///
    /// Explicit opt-in: libraries should prefer the explicit
    /// [`GromnieClient::builder`] path; this exists for programs and
    /// scripts that genuinely want environment-driven configuration.
    pub fn builder_from_env() -> Result<GromnieClientBuilder, ApiError> {
        let server = std::env::var("GROMNIE_SERVER").map_err(|_| ApiError::MissingServer)?;
        let account = std::env::var("GROMNIE_ACCOUNT").map_err(|_| ApiError::MissingAccount)?;
        let password = std::env::var("GROMNIE_PASSWORD").map_err(|_| ApiError::MissingPassword)?;

        let mut builder = GromnieClientBuilder::new()
            .with_server(server)
            .with_account(account, password);

        if let Ok(character) = std::env::var("GROMNIE_CHARACTER")
            && !character.trim().is_empty()
        {
            builder = builder.with_character(character);
        }

        Ok(builder)
    }

    /// Register an event handler. Handlers are called in registration order,
    /// one event at a time. Register before [`GromnieClient::run`].
    ///
    /// The handler captures its own state; pass it along the closure, e.g.
    /// `move |event, ctx| async move { ... }`.
    ///
    /// The handler receives every event the client emits during
    /// [`GromnieClient::run`]. Events wait for a slow handler, with a warning
    /// in the log if there are very many. Dispatch is serial and errors are
    /// logged and swallowed; panics kill the dispatch task (not the client).
    pub fn on_event<F, Fut>(&mut self, mut handler: F) -> &mut Self
    where
        F: FnMut(ClientEvent, Ctx) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<(), ApiError>> + Send + 'static,
    {
        self.handlers
            .push(Box::new(move |event, ctx| Box::pin(handler(event, ctx))));
        self
    }

    /// A cheap, cloneable handle to the client's lifecycle.
    ///
    /// Use it to request shutdown from a second task (e.g. on `Ctrl+C`) or
    /// to observe the scene / exit reason. See [`ClientControls`].
    pub fn handle(&self) -> ClientControls {
        ClientControls::new(
            self.handle.shutdown_sender(),
            self.handle.scene_watch(),
            self.handle.exit_watch(),
        )
    }

    /// Run the event loop until the client shuts down or exits.
    ///
    /// Handlers registered with [`GromnieClient::on_event`] are driven by a
    /// per-client dispatch task. The client is consumed; the event loop ends
    /// when the driver loop stops (either via [`GromnieClient::disconnect`],
    /// a shutdown from [`ClientControls::shutdown`], or an unrecoverable
    /// error).
    ///
    /// Handlers then get a few seconds to finish the events that are waiting for
    /// them. After that, the rest are dropped, with a warning in the log.
    ///
    /// Returns the loop's exit reason.
    pub async fn run(mut self) -> Result<LoopExit, ApiError> {
        let handlers = std::mem::take(&mut self.handlers);
        let (event_tx, rx) = event_queue();
        *self.handler_events.lock().expect("handler events mutex") = Some(event_tx);
        let waiting = rx.waiting();
        let mut dispatch = tokio::spawn(dispatch_loop(
            handlers,
            rx,
            self.handle.game_action_tx(),
            self.handle.scene_watch(),
        ));

        let exit = self.handle.wait_for_exit().await;

        let finish = async {
            // The pump stops once it has passed on the last event
            if let Some(pump) = &mut self.pump {
                let _ = pump.await;
            }
            self.pump = None;
            // Closing the queue stops the dispatch task once it's empty
            *self.handler_events.lock().expect("handler events mutex") = None;
            let _ = (&mut dispatch).await;
        };
        if tokio::time::timeout(HANDLER_EXIT_TIMEOUT, finish)
            .await
            .is_err()
        {
            warn!(
                "stopping an event handler that's still busy, with {} more events waiting",
                waiting()
            );
            dispatch.abort();
        }
        Ok(exit.unwrap_or(LoopExit::Shutdown))
    }

    /// The characters on this account.
    ///
    /// Synchronous because the list is already known by the time `connect()`
    /// returns. Characters pending deletion are excluded, matching the
    /// auto-login rules in the client.
    pub fn list_characters(&self) -> Vec<CharacterIdentity> {
        let characters = self.characters.lock().expect("characters mutex");
        active_characters(&characters).cloned().collect()
    }

    /// Look up a character by name, case-insensitively.
    pub fn character(&self, name: &str) -> Option<CharacterIdentity> {
        let characters = self.characters.lock().expect("characters mutex");
        find_character(&characters, name).cloned()
    }

    /// The other players that the character can see, in order of appearance.
    /// Empty outside of the world.
    pub fn nearby_players(&self) -> Vec<NearbyPlayer> {
        self.nearby.lock().expect("nearby mutex").players.clone()
    }

    /// Create a character with default looks and attributes, and wait for the
    /// server to add it. Only valid at character select.
    ///
    /// The server decides which names are allowed, and can change their case.
    pub async fn create_character(&self, name: &str) -> Result<CharacterIdentity, ApiError> {
        let name = name.trim();
        let mut events = self.subscribe();
        let config = AceCharGenConfig::new(name.to_string());
        self.create_character_ace(AceCharGenResult::from_generic(config))?;
        let created = async {
            loop {
                match events.recv().await {
                    Ok(ClientEvent::Protocol(ProtocolEvent::S2C(event))) => match event {
                        S2CEvent::CharacterCreationFailed { reason } => {
                            return Err(ApiError::CharacterRejected(reason));
                        }
                        S2CEvent::LoginCharacterSet { characters, .. } => {
                            if let Some(character) = find_character(&characters, name) {
                                return Ok(character.clone());
                            }
                        }
                        _ => {}
                    },
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(ApiError::ConnectionLost);
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        };
        tokio::time::timeout(CREATE_CHARACTER_TIMEOUT, created)
            .await
            .unwrap_or(Err(ApiError::CreateCharacterTimeout))
    }

    /// Queue an ACE-format character creation request (only valid at character select).
    /// The new character appears in the list after reconnecting.
    pub fn create_character_ace(
        &self,
        char_gen: crate::client::ace_protocol::AceCharGenResult,
    ) -> Result<(), ApiError> {
        self.handle
            .send(ClientCommand::CreateCharacterAce {
                account: self.account.clone(),
                char_gen,
            })
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// The current scene snapshot. Cheap; does not touch the client lock.
    pub fn scene(&self) -> Scene {
        self.handle.scene()
    }

    /// Subscribe to protocol, state, and system events.
    ///
    /// Events are dropped for subscribers that fall behind; internal waits use
    /// the scene and terminal-error channels instead, so a lagging subscriber
    /// cannot wedge this client.
    pub fn subscribe(&self) -> broadcast::Receiver<ClientEvent> {
        self.broadcast_tx.subscribe()
    }

    /// Send a general chat message, equivalent to `/say`.
    pub async fn say(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationTalk(CommunicationTalk {
                message: message.into(),
            }))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Ask the server to log the current character off (back to character select).
    pub fn log_off(&self) -> Result<(), ApiError> {
        self.handle
            .send(ClientCommand::LogOff)
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Perform an emote. The server shows it to everyone nearby, including this
    /// character.
    pub async fn emote(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationEmote(CommunicationEmote {
                message: message.into(),
            }))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Perform a soul emote. The server shows it to everyone nearby, including
    /// this character.
    pub async fn soul_emote(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationSoulEmote(
                CommunicationSoulEmote {
                    message: message.into(),
                },
            ))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Teleport the actor. The server responds with an EffectsPlayerTeleport
    /// and then a MovementPositionEvent.
    pub async fn teleport_to(&self, target: TeleportTarget) -> Result<(), ApiError> {
        let action = match target {
            TeleportTarget::PKLArena => {
                GameActionMessage::CharacterTeleToPKLArena(CharacterTeleToPKLArena {})
            }
            TeleportTarget::PKArena => {
                GameActionMessage::CharacterTeleToPKArena(CharacterTeleToPKArena {})
            }
            TeleportTarget::Lifestone => {
                GameActionMessage::CharacterTeleToLifestone(CharacterTeleToLifestone {})
            }
            TeleportTarget::House => GameActionMessage::HouseTeleToHouse(HouseTeleToHouse {}),
            TeleportTarget::Mansion => GameActionMessage::HouseTeleToMansion(HouseTeleToMansion {}),
            TeleportTarget::Marketplace => {
                GameActionMessage::CharacterTeleToMarketplace(CharacterTeleToMarketplace {})
            }
        };
        self.handle
            .send_game_action(action)
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Mark the character AFK (or clear the AFK state). While it's AFK,
    /// whoever sends it a tell gets its AFK message.
    pub async fn set_afk_mode(&self, afk: bool) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationSetAFKMode(
                CommunicationSetAFKMode { afk },
            ))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Set the AFK message, which the server saves. A blank one stands for the
    /// default.
    pub async fn set_afk_message(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationSetAFKMessage(
                CommunicationSetAFKMessage {
                    message: message.into(),
                },
            ))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Send a private message to another player by name.
    pub async fn tell(
        &self,
        recipient: impl Into<String>,
        message: impl Into<String>,
    ) -> Result<(), ApiError> {
        self.handle
            .send_game_action(GameActionMessage::CommunicationTalkDirectByName(
                CommunicationTalkDirectByName {
                    message: message.into(),
                    target_name: recipient.into(),
                },
            ))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Create a fellowship led by this character. It starts closed, so only
    /// the leader can recruit.
    pub async fn create_fellowship(
        &self,
        name: impl Into<String>,
        share_xp: bool,
    ) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipCreate(FellowshipCreate {
            name: name.into(),
            share_xp,
        }))
    }

    /// Invite a character to the fellowship. They join if they accept.
    pub async fn recruit_fellow(&self, character_id: u32) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipRecruit(FellowshipRecruit {
            object_id: ObjectId(character_id),
        }))
    }

    /// Choose whether nobody can invite this character to a fellowship. The server keeps
    /// that. It's on for new characters.
    pub async fn ignore_fellowship_requests(&self, on: bool) -> Result<(), ApiError> {
        /// `IgnoreFellowshipRequests` in ACE's CharacterOption. The message has this number,
        /// although asheron-rs has the type of the flags there.
        const IGNORE_FELLOWSHIP_REQUESTS: u32 = 0x02;
        self.send_fellowship_action(GameActionMessage::CharacterPlayerOptionChangedEvent(
            CharacterPlayerOptionChangedEvent {
                option: CharacterOptions1::from_bits_retain(IGNORE_FELLOWSHIP_REQUESTS),
                value: on,
            },
        ))
    }

    /// Answer the fellowship invitation with this `context_id`, which comes
    /// from `GameEventMsg::ConfirmationRequested`.
    pub async fn respond_to_fellowship_invite(
        &self,
        context_id: u32,
        accept: bool,
    ) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::CharacterConfirmationResponse(
            CharacterConfirmationResponse {
                type_: ConfirmationType::Fellowship,
                context: context_id,
                accepted: accept,
            },
        ))
    }

    /// Leave the fellowship. If this character leads it, another member takes
    /// over.
    pub async fn leave_fellowship(&self) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipQuit(FellowshipQuit {
            disband: false,
        }))
    }

    /// End the fellowship for everyone. Only its leader can.
    pub async fn disband_fellowship(&self) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipQuit(FellowshipQuit {
            disband: true,
        }))
    }

    /// Remove a member from the fellowship. Only its leader can.
    pub async fn dismiss_fellow(&self, character_id: u32) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipDismiss(FellowshipDismiss {
            object_id: ObjectId(character_id),
        }))
    }

    /// Choose whether every member can recruit (open) or only the leader
    /// (closed). Only the leader can.
    pub async fn set_fellowship_open(&self, open: bool) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::FellowshipChangeFellowOpeness(
            FellowshipChangeFellowOpeness { open },
        ))
    }

    /// Say something to the fellowship. Everyone in it gets a
    /// `GameEventMsg::ChannelBroadcast`, including this character.
    pub async fn say_to_fellowship(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.send_fellowship_action(GameActionMessage::CommunicationChannelBroadcast(
            CommunicationChannelBroadcast {
                channel: Channel::FELLOW,
                message: message.into(),
            },
        ))
    }

    fn send_fellowship_action(&self, action: GameActionMessage) -> Result<(), ApiError> {
        self.handle
            .send_game_action(action)
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Enter the world as `name` and resolve once the client is in-world.
    ///
    /// The name match is case-insensitive. Resolves with the resulting
    /// [`InWorldScene`].
    pub async fn enter_world(&self, name: &str) -> Result<InWorldScene, ApiError> {
        let character = self
            .character(name)
            .ok_or_else(|| ApiError::NoSuchCharacter(name.to_string()))?;

        self.handle
            .send(ClientCommand::EnterWorld {
                character_id: character.character_id.0,
                character_name: character.name.clone(),
                account: self.account.clone(),
            })
            .map_err(|_| {
                ApiError::LoopStopped(
                    self.handle
                        .exit_reason()
                        .unwrap_or(LoopExit::DisconnectRequested),
                )
            })?;

        let target_id = character.character_id.0;
        self.wait_for_scene(self.enter_world_timeout, move |scene| match scene {
            Scene::InWorld(world) if world.character_id == target_id => Some(world.clone()),
            _ => None,
        })
        .await
    }

    /// Gracefully disconnect from the server and wait for the driver loop to stop.
    ///
    /// The client is unusable afterwards. Dropping the client without calling this
    /// performs a best-effort local shutdown instead.
    pub async fn disconnect(&self) -> Result<(), ApiError> {
        let _ = self.handle.send(ClientCommand::Disconnect);
        let exit =
            match tokio::time::timeout(Duration::from_secs(3), self.handle.wait_for_exit()).await {
                Ok(exit) => exit,
                Err(_) => {
                    // If the clean disconnect command could not complete, still stop the loop.
                    self.handle.shutdown();
                    self.handle.wait_for_exit().await
                }
            };

        match exit {
            Some(LoopExit::Shutdown) | Some(LoopExit::DisconnectRequested) | None => Ok(()),
            Some(reason) => Err(ApiError::LoopStopped(reason)),
        }
    }

    /// Wait for character select, then snapshot the character list.
    async fn await_character_select(&mut self, timeout: Duration) -> Result<(), ApiError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut scene = self.handle.subscribe_scene();
        let mut terminal = self.terminal_rx.clone();

        loop {
            match scene.borrow_and_update().clone() {
                Scene::CharacterSelect(select) => {
                    *self.characters.lock().expect("characters mutex") = select.characters.clone();
                    return Ok(());
                }
                Scene::Error(scene) => return Err(error_from_scene(scene)),
                _ => {}
            }

            if let Some(error) = terminal.borrow_and_update().clone() {
                return Err(error);
            }
            if let Some(reason) = self.handle.exit_reason() {
                return Err(ApiError::LoopStopped(reason));
            }

            tokio::select! {
                changed = scene.changed() => {
                    changed.map_err(|_| ApiError::DriverFailed("scene channel closed".into()))?;
                }
                _ = terminal.wait_for(|slot| slot.is_some()) => {}
                _ = tokio::time::sleep_until(deadline) => return Err(ApiError::ConnectTimeout),
            }
        }
    }

    /// Wait until `predicate` produces a value, or the timeout elapses.
    async fn wait_for_scene<T>(
        &self,
        timeout: Duration,
        predicate: impl Fn(&Scene) -> Option<T>,
    ) -> Result<T, ApiError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut scene = self.handle.subscribe_scene();
        let mut terminal = self.terminal_rx.clone();
        let mut saw_entering_world = false;

        loop {
            let current_scene = scene.borrow_and_update().clone();
            if let Some(value) = predicate(&current_scene) {
                return Ok(value);
            }
            saw_entering_world |= matches!(
                current_scene,
                Scene::CharacterSelect(ref select) if select.entering_world.is_some()
            );
            // A reset out of the active enter-world flow means the operation
            // cannot complete against this scene. Report reconnect explicitly
            // rather than waiting until the generic timeout.
            if saw_entering_world
                && matches!(current_scene, Scene::Connecting(_))
                && self.handle.exit_reason().is_none()
            {
                return Err(ApiError::Reconnecting);
            }
            // An error scene aborts the wait with the real cause rather than
            // the generic `LoopStopped` that the exit reason would give.
            if let Scene::Error(error) = scene.borrow_and_update().clone() {
                return Err(error_from_scene(error));
            }
            if let Some(error) = terminal.borrow_and_update().clone() {
                return Err(error);
            }
            if let Some(reason) = self.handle.exit_reason() {
                return Err(ApiError::LoopStopped(reason));
            }

            tokio::select! {
                changed = scene.changed() => {
                    changed.map_err(|_| ApiError::DriverFailed("scene channel closed".into()))?;
                }
                _ = terminal.wait_for(|slot| slot.is_some()) => {}
                _ = tokio::time::sleep_until(deadline) => return Err(ApiError::EnterWorldTimeout),
            }
        }
    }
}

impl std::fmt::Debug for GromnieClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Deliberately omits the channels and the client itself; both are
        // opaque, and the scene is the only useful summary.
        f.debug_struct("GromnieClient")
            .field("scene", &self.handle.scene())
            .field(
                "characters",
                &self.characters.lock().map(|c| c.len()).unwrap_or(0),
            )
            .field("running", &self.handle.exit_reason().is_none())
            .finish()
    }
}

impl Drop for GromnieClient {
    fn drop(&mut self) {
        self.handle.shutdown();
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}

/// Another player that the character can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NearbyPlayer {
    pub id: u32,
    pub name: String,
}

/// Keeps track of the players that the server shows to the client.
#[derive(Default)]
struct Nearby {
    /// The client's own character, which isn't one of the `players`.
    own_id: Option<u32>,
    players: Vec<NearbyPlayer>,
}

impl Nearby {
    fn update(&mut self, event: &ClientEvent) {
        match event {
            ClientEvent::Protocol(ProtocolEvent::S2C(event)) => match event {
                S2CEvent::LoginCreatePlayer { character_id } => {
                    self.own_id = Some(*character_id);
                    self.players.clear();
                }
                S2CEvent::ItemCreateObject {
                    object_id,
                    name,
                    weenie_desc: Some(description),
                    ..
                } if description.behavior.contains(ObjectDescriptionFlag::PLAYER)
                    && self.own_id != Some(*object_id) =>
                {
                    let name = name.clone();
                    match self.players.iter_mut().find(|p| p.id == *object_id) {
                        Some(player) => player.name = name,
                        None => self.players.push(NearbyPlayer {
                            id: *object_id,
                            name,
                        }),
                    }
                }
                S2CEvent::ItemDeleteObject { object_id } => {
                    self.players.retain(|player| player.id != *object_id);
                }
                _ => {}
            },
            ClientEvent::State(ClientStateEvent::CharacterSelect)
            | ClientEvent::System(ClientSystemEvent::Disconnected { .. }) => self.players.clear(),
            _ => {}
        }
    }
}

/// The characters that are eligible to be logged into.
///
/// A character with a non-zero `seconds_greyed_out` is pending deletion and
/// cannot be entered. This mirrors the client's own auto-login filter.
fn active_characters(characters: &[CharacterIdentity]) -> impl Iterator<Item = &CharacterIdentity> {
    characters.iter().filter(|c| c.seconds_greyed_out == 0)
}

/// Find an enterable character by name, ignoring ASCII case.
fn find_character<'a>(
    characters: &'a [CharacterIdentity],
    name: &str,
) -> Option<&'a CharacterIdentity> {
    active_characters(characters).find(|c| c.name.eq_ignore_ascii_case(name))
}

/// Drain the client's event channel, republish it, and record terminal errors.
///
/// Only `Disconnected` is turned into a terminal error here. Login rejections
/// are **not**: `ClientSystemEvent::AuthenticationFailed` is overloaded — the
/// client emits it both for a real rejection (`message_handlers.rs:153`) and for
/// a connect timeout (`client.rs:757`). Trusting it made an unreachable server
/// report as `Authentication("Connection timeout")`. Both paths set the scene
/// to `Scene::Error`, so [`error_from_scene`] is authoritative and unambiguous.
async fn pump_events(
    mut rx: EventReceiver,
    broadcast_tx: broadcast::Sender<ClientEvent>,
    terminal_tx: watch::Sender<Option<ApiError>>,
    characters: Arc<Mutex<Vec<CharacterIdentity>>>,
    nearby: Arc<Mutex<Nearby>>,
    handler_events: HandlerEvents,
) {
    while let Some(event) = rx.recv().await {
        if let ClientEvent::System(ClientSystemEvent::Disconnected {
            will_reconnect: false,
            ..
        }) = &event
        {
            record_terminal(&terminal_tx, ApiError::ConnectionLost);
        }

        // Keep the API-side roster up to date with the server's latest list.
        if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::LoginCharacterSet {
            characters: listed,
            ..
        })) = &event
        {
            *characters.lock().expect("characters mutex") = listed.clone();
        }

        nearby.lock().expect("nearby mutex").update(&event);

        if let Some(handlers) = &*handler_events.lock().expect("handler events mutex") {
            handlers.send(event.clone());
        }

        // No subscribers yet is normal and not an error.
        let _ = broadcast_tx.send(event);
    }
}

/// Convert an error scene into the most specific `ApiError` available.
///
/// A rejected login is by far the most common failure, so it gets its own
/// variant instead of being buried in [`ApiError::Client`].
fn error_from_scene(scene: ErrorScene) -> ApiError {
    match scene.error {
        ClientError::Authentication(reason) => ApiError::Authentication(reason),
        other => ApiError::Client(other),
    }
}

/// Record the first terminal failure; later ones do not overwrite it.
fn record_terminal(slot: &watch::Sender<Option<ApiError>>, error: ApiError) {
    slot.send_if_modified(|existing| {
        if existing.is_none() {
            *existing = Some(error);
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::protocol_conversions::ToProtocolEvent;
    use asheron_rs::writers::ACWritable;

    fn character(id: u32, name: &str, greyed_out: u32) -> CharacterIdentity {
        CharacterIdentity {
            character_id: ObjectId(id),
            name: name.to_string(),
            seconds_greyed_out: greyed_out,
        }
    }

    /// The facade must be usable from a spawned task, which is the whole point
    /// of not exposing the client lock.
    #[test]
    fn client_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<GromnieClient>();
        assert_send::<GromnieClientBuilder>();
    }

    /// A client without a loop, what sends its events, and the game actions it sends.
    fn detached_client() -> (
        GromnieClient,
        EventSender,
        tokio::sync::mpsc::UnboundedReceiver<GameActionMessage>,
    ) {
        let (handle, sent) = ClientHandle::detached();
        let (terminal_tx, terminal_rx) = watch::channel(None);
        let (event_tx, event_rx) = event_queue();
        let (broadcast_tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let handler_events = HandlerEvents::default();
        let pump = tokio::spawn(pump_events(
            event_rx,
            broadcast_tx.clone(),
            terminal_tx.clone(),
            Arc::default(),
            Arc::default(),
            Arc::clone(&handler_events),
        ));
        let client = GromnieClient {
            handle,
            account: String::new(),
            characters: Arc::default(),
            nearby: Arc::default(),
            enter_world_timeout: Duration::ZERO,
            broadcast_tx,
            _terminal_tx: terminal_tx,
            terminal_rx,
            pump: Some(pump),
            handlers: Vec::new(),
            handler_events,
        };
        (client, event_tx, sent)
    }

    /// Handlers often wait for something, such as a database or a web request.
    #[tokio::test]
    async fn a_slow_handler_gets_every_event() {
        const EVENTS: u32 = BROADCAST_CAPACITY as u32 * 2;
        let (mut client, event_tx, _sent) = detached_client();
        let (seen_tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
        client.on_event(move |event, _ctx| {
            let seen_tx = seen_tx.clone();
            async move {
                tokio::task::yield_now().await;
                if let ClientEvent::System(ClientSystemEvent::Reconnecting { attempt, .. }) = event
                {
                    // The first event is slow enough for all the others to arrive
                    if attempt == 0 {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    let _ = seen_tx.send(attempt);
                }
                Ok(())
            }
        });
        let run = tokio::spawn(client.run());
        // Handlers only get what arrives once they're running
        tokio::time::sleep(Duration::from_millis(50)).await;
        for attempt in 0..EVENTS {
            event_tx.send(ClientEvent::System(ClientSystemEvent::Reconnecting {
                attempt,
                delay_secs: 0,
            }));
        }

        for expected in 0..EVENTS {
            let attempt = tokio::time::timeout(Duration::from_secs(5), seen.recv())
                .await
                .expect("an event is missing");
            assert_eq!(attempt, Some(expected));
        }
        run.abort();
    }

    /// Sends five events to a handler that takes `delay` for each, shuts the client
    /// down, and returns how many events the handler finished before `run` returned.
    async fn events_handled_at_shutdown(delay: Duration) -> usize {
        let (mut client, event_tx, _sent) = detached_client();
        let handled = Arc::new(Mutex::new(0));
        client.on_event({
            let handled = Arc::clone(&handled);
            move |_event, _ctx| {
                let handled = Arc::clone(&handled);
                async move {
                    tokio::time::sleep(delay).await;
                    *handled.lock().unwrap() += 1;
                    Ok(())
                }
            }
        });
        let controls = client.handle();
        let run = tokio::spawn(client.run());
        tokio::time::sleep(Duration::from_millis(1)).await;
        for _ in 0..5 {
            event_tx.send(ClientEvent::State(ClientStateEvent::InWorld));
        }
        // The client goes away once its loop has stopped
        drop(event_tx);
        controls.shutdown();

        let exit = tokio::time::timeout(HANDLER_EXIT_TIMEOUT * 2, run).await;
        assert_eq!(
            exit.expect("run didn't return").unwrap().unwrap(),
            LoopExit::Shutdown
        );
        *handled.lock().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn handlers_finish_waiting_events_at_shutdown() {
        let delay = HANDLER_EXIT_TIMEOUT / 10;
        assert_eq!(events_handled_at_shutdown(delay).await, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stuck_handler_doesnt_stop_shutdown() {
        let delay = HANDLER_EXIT_TIMEOUT * 100;
        assert_eq!(events_handled_at_shutdown(delay).await, 0);
    }

    #[tokio::test]
    async fn fellowship_methods_send_retail_actions() {
        let (client, _event_tx, mut sent) = detached_client();
        let id = 0x5000_0002;
        client.create_fellowship("Road", true).await.unwrap();
        client.recruit_fellow(id).await.unwrap();
        client.respond_to_fellowship_invite(7, true).await.unwrap();
        client.respond_to_fellowship_invite(8, false).await.unwrap();
        client.leave_fellowship().await.unwrap();
        client.disband_fellowship().await.unwrap();
        client.dismiss_fellow(id).await.unwrap();
        client.set_fellowship_open(true).await.unwrap();
        client.say_to_fellowship("Road").await.unwrap();

        // The name's length and bytes, padded to a multiple of 4
        let name = [
            u32::from_le_bytes([4, 0, b'R', b'o']),
            u32::from_le_bytes([b'a', b'd', 0, 0]),
        ];
        for expected in [
            &[0xA2, name[0], name[1], 1][..],
            &[0xA5, id],
            &[0x275, 4, 7, 1],
            &[0x275, 4, 8, 0],
            &[0xA3, 0],
            &[0xA3, 1],
            &[0xA4, id],
            &[0x291, 1],
            &[0x147, 0x800, name[0], name[1]],
        ] {
            let mut bytes = Vec::new();
            sent.try_recv()
                .expect("an action")
                .write(&mut std::io::Cursor::new(&mut bytes))
                .unwrap();
            let words: Vec<u32> = bytes
                .chunks(4)
                .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
                .collect();
            assert_eq!(words, expected);
        }
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn builder_reports_missing_fields() {
        let error =
            block_on(GromnieClient::builder().connect()).expect_err("missing server should fail");
        assert!(matches!(error, ApiError::MissingServer));

        let error = block_on(
            GromnieClient::builder()
                .with_server("localhost:9000")
                .connect(),
        )
        .expect_err("missing account should fail");
        assert!(matches!(error, ApiError::MissingAccount));
    }

    #[test]
    fn with_server_addr_formats_host_port() {
        let builder = GromnieClientBuilder::new().with_server_addr("example.com", 9001);
        assert_eq!(builder.server.as_deref(), Some("example.com:9001"));
    }

    fn object(id: u32, name: &str, behavior: &str) -> ClientEvent {
        let message: asheron_rs::messages::s2c::ItemCreateObject =
            serde_json::from_value(serde_json::json!({
                "ObjectId": id,
                "ObjectDescription": {
                    "Version": 17, "PaletteCount": 0, "TextureCount": 0, "ModelCount": 0,
                    "Subpalettes": [], "TMChanges": [], "APChanges": []
                },
                "PhysicsDescription": {
                    "Flags": 0, "State": "STATIC",
                    "ObjectPositionSequence": 0, "ObjectMovementSequence": 0,
                    "ObjectStateSequence": 0, "ObjectVectorSequence": 0,
                    "ObjectTeleportSequence": 0, "ObjectServerControlSequence": 0,
                    "ObjectForcePositionSequence": 0, "ObjectVisualDescSequence": 0,
                    "ObjectInstanceSequence": 1
                },
                "WeenieDescription": {
                    "Header": 0, "Name": name, "WeenieClassId": 1, "Icon": 0,
                    "Type": "CREATURE", "Behavior": behavior
                }
            }))
            .unwrap();
        s2c(message.to_protocol_event())
    }

    fn s2c(event: S2CEvent) -> ClientEvent {
        ClientEvent::Protocol(ProtocolEvent::S2C(event))
    }

    #[test]
    fn nearby_players_come_and_go() {
        let mut nearby = Nearby::default();
        let player = "STUCK | PLAYER | ATTACKABLE";
        let names = |nearby: &Nearby| -> Vec<(u32, String)> {
            let players = nearby.players.iter();
            players.map(|p| (p.id, p.name.clone())).collect()
        };
        for event in [
            s2c(S2CEvent::LoginCreatePlayer { character_id: 1 }),
            object(1, "Me", player),
            object(9, "Bo", player),
            object(3, "Drudge", "STUCK | ATTACKABLE"),
            object(2, "Ari", player),
            object(9, "Bob", player), // An update
        ] {
            nearby.update(&event);
        }
        assert_eq!(names(&nearby), [(9, "Bob".into()), (2, "Ari".into())]);

        nearby.update(&s2c(S2CEvent::ItemDeleteObject { object_id: 9 }));
        assert_eq!(names(&nearby), [(2, "Ari".into())]);

        // Nobody is nearby outside of the world, or on entering it again.
        let select = ClientEvent::State(ClientStateEvent::CharacterSelect);
        let lost = ClientEvent::System(ClientSystemEvent::Disconnected {
            will_reconnect: true,
            reconnect_attempt: 0,
            delay_secs: 0,
        });
        let entered = s2c(S2CEvent::LoginCreatePlayer { character_id: 2 });
        for event in [select, lost, entered] {
            nearby.update(&object(5, "Cy", player));
            assert!(!nearby.players.is_empty());
            nearby.update(&event);
            assert_eq!(names(&nearby), []);
        }
    }

    #[test]
    fn greyed_out_characters_are_not_listed() {
        let characters = vec![
            character(1, "Alive", 0),
            character(2, "Pending", 42),
            character(3, "AlsoAlive", 0),
        ];

        let names: Vec<_> = active_characters(&characters)
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["Alive", "AlsoAlive"]);
    }

    #[test]
    fn character_lookup_ignores_case() {
        let characters = vec![character(7, "Ari", 0), character(8, "Bo", 0)];

        assert_eq!(
            find_character(&characters, "ari").unwrap().character_id.0,
            7
        );
        assert_eq!(
            find_character(&characters, "ARI").unwrap().character_id.0,
            7
        );
        assert_eq!(find_character(&characters, "Bo").unwrap().character_id.0, 8);
        assert!(find_character(&characters, "Cy").is_none());
    }

    #[test]
    fn character_lookup_skips_pending_deletion() {
        let characters = vec![character(7, "Ari", 60)];
        assert!(find_character(&characters, "Ari").is_none());
    }

    #[test]
    fn first_terminal_error_wins() {
        let (tx, mut rx) = watch::channel(None);

        record_terminal(&tx, ApiError::ConnectionLost);
        assert!(matches!(
            *rx.borrow_and_update(),
            Some(ApiError::ConnectionLost)
        ));

        // A later, more specific failure must not mask the original cause.
        record_terminal(&tx, ApiError::Authentication("bad password".into()));
        assert!(matches!(
            *rx.borrow_and_update(),
            Some(ApiError::ConnectionLost)
        ));
    }

    #[test]
    fn terminal_channel_resolves_waiters() {
        let (tx, rx) = watch::channel(None);

        let observed = block_on(async move {
            let mut rx = rx;
            let waiter = tokio::spawn(async move {
                rx.wait_for(|slot| slot.is_some()).await.unwrap();
                rx.borrow().clone()
            });

            record_terminal(&tx, ApiError::ConnectTimeout);
            waiter.await.unwrap()
        });

        assert!(matches!(observed, Some(ApiError::ConnectTimeout)));
    }

    #[test]
    fn terminal_channel_resolves_for_waiters_that_arrive_late() {
        let (tx, rx) = watch::channel(None);
        record_terminal(&tx, ApiError::Authentication("bad password".into()));

        // A waiter that starts after the fact must not block forever. This is
        // why the facade holds its own `watch::Sender` instead of relying on
        // the pump task staying alive.
        let observed = block_on(async move {
            let mut rx = rx;
            rx.wait_for(|slot| slot.is_some()).await.unwrap();
            rx.borrow().clone()
        });
        assert!(matches!(observed, Some(ApiError::Authentication(_))));
    }

    #[test]
    fn error_scenes_map_to_the_most_specific_error() {
        // A rejected login is common enough to deserve its own variant...
        let rejected = error_from_scene(ErrorScene::new(
            ClientError::Authentication("wrong password".into()),
            false,
        ));
        assert!(matches!(rejected, ApiError::Authentication(ref r) if r == "wrong password"));

        // ...but a timeout must NOT be reported as an auth failure. Live
        // testing showed `ClientSystemEvent::AuthenticationFailed` carrying
        // "Connection timeout - server not responding", which this mapping
        // deliberately ignores in favour of the scene.
        let timed_out = error_from_scene(ErrorScene::new(ClientError::LoginTimeout, false));
        assert!(matches!(
            timed_out,
            ApiError::Client(ClientError::LoginTimeout)
        ));

        let patching = error_from_scene(ErrorScene::new(ClientError::PatchingTimeout, false));
        assert!(matches!(
            patching,
            ApiError::Client(ClientError::PatchingTimeout)
        ));
    }

    #[test]
    fn api_error_messages_are_descriptive() {
        assert!(ApiError::MissingServer.to_string().contains("with_server"));
        assert!(
            ApiError::Authentication("nope".into())
                .to_string()
                .contains("nope")
        );
        assert!(
            ApiError::Client(ClientError::LoginTimeout)
                .to_string()
                .contains("login timed out")
        );
        assert!(
            ApiError::NoSuchCharacter("Ghost".into())
                .to_string()
                .contains("Ghost")
        );
        assert!(ApiError::Reconnecting.to_string().contains("reconnecting"));
    }

    /// Minimal blocking bridge so the builder-validation test stays a plain
    /// `#[test]` instead of needing `#[tokio::test]`.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }
}
