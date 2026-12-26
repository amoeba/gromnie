//! The client driver loop.
//!
//! Drives a native [`Client`] for the runner, the TUI and the headless facade.
//! Each iteration is a [`Pump::step`], which the web and iOS loops share, plus
//! the commands, reconnection and scene snapshots that only this loop has.
//!
//! Consumers interact through [`ClientHandle`], which exposes channels and a
//! [`Scene`] watch. It deliberately exposes no `Arc<RwLock<Client>>`: callers
//! that need direct access (the scripting host) keep their own clone of the
//! arc they already hold, and new callers are pushed toward channels, which
//! avoids contending on a lock that this loop holds across `recv_packet`.
//!
//! Note the module name: this is not `loop.rs`, since `loop` is a keyword.

use std::sync::Arc;

use asheron_rs::message::{C2SMessage, GameActionMessage};
use asheron_rs::messages::c2s::LoginLogOffCharacter;
use tokio::sync::{RwLock, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{error, info};

use crate::client::Client;
use crate::client::messages::{OutgoingMessage, OutgoingMessageContent};
use crate::client::pump::{Pump, PumpError, Step};
use crate::client::scene::{ClientError, ErrorScene, Scene};

/// How often to do what's due, such as sending queued actions, when no packets
/// arrive.
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

/// Session-level commands issued by a [`ClientHandle`].
///
/// Intentionally narrow. Game-level operations (`say`, `tell`, movement) are
/// sent as [`GameActionMessage`]s over `game_action_tx`; UI-level observation
/// happens on the event channel. This channel carries only the transitions
/// that are not game actions.
#[derive(Debug, Clone)]
pub enum ClientCommand {
    /// Request entry into the world for a character.
    EnterWorld {
        character_id: u32,
        character_name: String,
        account: String,
    },
    /// Send the `LoginComplete` notification once initial world state arrives.
    SendLoginComplete,
    /// Disconnect and stop the driver loop.
    Disconnect,
    /// Create a character (ACE wire format) while at character select.
    CreateCharacterAce {
        account: String,
        char_gen: crate::client::ace_protocol::AceCharGenResult,
    },
    /// Ask the server to log the in-world character off (C2S 0xF653).
    LogOff,
}

/// Why the driver loop stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopExit {
    /// Shutdown was requested through the shutdown channel.
    Shutdown,
    /// The client entered an unrecoverable error state (see `ClientError`).
    Failed,
    /// Reconnection is disabled or has exhausted its attempts.
    ReconnectUnavailable,
    /// The initial `LoginRequest` could not be sent.
    LoginRequestFailed,
    /// A [`ClientCommand::Disconnect`] was received.
    DisconnectRequested,
    /// The driver task unwound (panicked) or was cancelled. Carries the detail.
    ///
    /// Without this the loop would stop silently and anything waiting on
    /// [`ClientHandle::wait_for_exit`] would hang forever.
    TaskFailed(String),
}

/// The driver loop is gone, so the command was never queued.
///
/// Returned instead of handing the command back: there is nothing to retry
/// against, and it keeps the large `GameActionMessage` out of the error type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientLoopStopped;

impl std::fmt::Display for ClientLoopStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "client driver loop is no longer running")
    }
}

impl std::error::Error for ClientLoopStopped {}

/// Handle to a running client driver loop.
///
/// Obtained from [`spawn_client_loop`]. Dropping the handle does not stop the
/// loop; call [`ClientHandle::shutdown`] or send [`ClientCommand::Disconnect`].
pub struct ClientHandle {
    commands: mpsc::UnboundedSender<ClientCommand>,
    game_actions: mpsc::UnboundedSender<GameActionMessage>,
    scene: watch::Receiver<Scene>,
    exit: watch::Receiver<Option<LoopExit>>,
    shutdown: watch::Sender<bool>,
    join: JoinHandle<()>,
}

impl ClientHandle {
    /// A handle with a loop that only waits to shut down, and the game actions
    /// sent through it.
    #[cfg(test)]
    pub(crate) fn detached() -> (Self, mpsc::UnboundedReceiver<GameActionMessage>) {
        let (game_actions, sent) = mpsc::unbounded_channel();
        let (exit_tx, exit) = watch::channel(None);
        let (shutdown, mut shutdown_rx) = watch::channel(false);
        let handle = Self {
            commands: mpsc::unbounded_channel().0,
            game_actions,
            scene: watch::channel(Scene::Connecting(crate::client::ConnectingScene::new())).1,
            exit,
            shutdown,
            join: tokio::spawn(async move {
                let _ = shutdown_rx.changed().await;
                exit_tx.send_replace(Some(LoopExit::Shutdown));
            }),
        };
        (handle, sent)
    }

    /// Send a session-level command. Never blocks and never takes the client
    /// lock, so it is safe to call from any task.
    pub fn send(&self, command: ClientCommand) -> Result<(), ClientLoopStopped> {
        self.commands.send(command).map_err(|_| ClientLoopStopped)
    }

    /// Send a game action directly, bypassing `SimpleClientAction`.
    ///
    /// Prefer this over [`ClientHandle::send`] for anything expressible as a
    /// `GameActionMessage` (chat, movement, trade, magic).
    pub fn send_game_action(&self, action: GameActionMessage) -> Result<(), ClientLoopStopped> {
        self.game_actions
            .send(action)
            .map_err(|_| ClientLoopStopped)
    }

    /// Subscribe to scene snapshots. Updated at the end of every loop
    /// iteration and immediately when reconnection resets the scene.
    pub fn subscribe_scene(&self) -> watch::Receiver<Scene> {
        self.scene.clone()
    }

    /// The most recent scene snapshot. Cheap, and never blocks on the lock
    /// because it reads the watch channel rather than the client.
    pub fn scene(&self) -> Scene {
        self.scene.borrow().clone()
    }

    /// Why the loop stopped, or `None` while it is still running.
    pub fn exit_reason(&self) -> Option<LoopExit> {
        self.exit.borrow().clone()
    }

    /// Resolve once the loop has stopped, with the reason.
    ///
    /// Backed by a watch channel, so it resolves immediately if the loop has
    /// already stopped and cannot miss a wakeup. Also resolves if the task
    /// panicked, via [`ExitGuard`].
    pub async fn wait_for_exit(&self) -> Option<LoopExit> {
        let mut rx = self.exit.clone();
        rx.wait_for(|slot| slot.is_some()).await.ok()?;
        rx.borrow().clone()
    }

    /// Request shutdown. The loop stops on its next iteration.
    pub fn shutdown(&self) {
        let _ = self.shutdown.send(true);
    }

    /// A clone of the shutdown sender, for bridging an external signal (a
    /// Ctrl+C watcher, a UI quit button) into this loop.
    pub fn shutdown_sender(&self) -> watch::Sender<bool> {
        self.shutdown.clone()
    }

    /// A cheap cloneable sender for game actions, for the handler context.
    pub fn game_action_tx(&self) -> mpsc::UnboundedSender<GameActionMessage> {
        self.game_actions.clone()
    }

    /// A cheap cloneable snapshot source for the scene.
    pub fn scene_watch(&self) -> watch::Receiver<Scene> {
        self.scene.clone()
    }

    /// A cheap cloneable view of the loop's exit signal.
    pub fn exit_watch(&self) -> watch::Receiver<Option<LoopExit>> {
        self.exit.clone()
    }

    /// Wait for the loop to finish without requesting shutdown.
    ///
    /// This mirrors [`tokio::task::JoinHandle::join`]: it does not stop the
    /// client. Call [`ClientHandle::shutdown`] (or send a
    /// [`ClientCommand::Disconnect`]) first if you want the loop to stop;
    /// otherwise this waits until the client exits on its own.
    ///
    /// Returns `None` only if the task ended without recording a reason.
    pub async fn join(mut self) -> Option<LoopExit> {
        let outcome = (&mut self.join).await;
        let recorded = self.exit_reason();

        match outcome {
            Ok(()) => recorded,
            // Prefer the panic payload over `ExitGuard`'s generic message.
            Err(join_error) if join_error.is_panic() => {
                Some(LoopExit::TaskFailed(join_error.to_string()))
            }
            Err(_) => Some(
                recorded
                    .unwrap_or_else(|| LoopExit::TaskFailed("driver task was cancelled".into())),
            ),
        }
    }

    /// Request shutdown and wait for the loop to finish.
    ///
    /// Returns `None` only if the task ended without recording a reason.
    pub async fn shutdown_and_join(self) -> Option<LoopExit> {
        self.shutdown();
        self.join().await
    }
}

/// Spawn the driver loop for `client`.
///
/// The loop owns the only shutdown channel; use [`ClientHandle::shutdown`] or
/// [`ClientHandle::shutdown_sender`] to stop it. It exits when that channel
/// fires, when a [`ClientCommand::Disconnect`] arrives, when the client enters
/// an unrecoverable error state, or when reconnection becomes impossible.
///
/// `initial_login_delay` exists because the runner waits a beat before its
/// first `LoginRequest` to make its progress UI visible (`UI_DELAY_MS`).
/// Headless callers should pass `Duration::ZERO`.
pub async fn spawn_client_loop(
    client: Arc<RwLock<Client>>,
    initial_login_delay: std::time::Duration,
) -> ClientHandle {
    // Read the initial snapshot and the game-action sender once, before the
    // loop starts contending for the lock.
    let (game_actions, initial_scene) = {
        let guard = client.read().await;
        (guard.game_action_tx.clone(), guard.scene.clone())
    };

    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (scene_tx, scene_rx) = watch::channel(initial_scene);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (exit_tx, exit_rx) = watch::channel(None);

    let join = tokio::spawn(async move {
        run(
            client,
            command_rx,
            scene_tx,
            exit_tx,
            shutdown_rx,
            initial_login_delay,
        )
        .await;
    });

    ClientHandle {
        commands: command_tx,
        game_actions,
        scene: scene_rx,
        exit: exit_rx,
        shutdown: shutdown_tx,
        join,
    }
}

/// Record why the loop stopped. The first reason wins.
fn set_exit(exit: &watch::Sender<Option<LoopExit>>, reason: LoopExit) {
    exit.send_if_modified(|slot| {
        if slot.is_none() {
            *slot = Some(reason);
            true
        } else {
            false
        }
    });
}

/// Records a failure reason if [`run`] unwinds.
///
/// Every normal exit path calls [`set_exit`] first, and `set_exit` is
/// first-wins, so this only ever fires for a panic or a cancellation.
struct ExitGuard {
    exit: watch::Sender<Option<LoopExit>>,
}

impl Drop for ExitGuard {
    fn drop(&mut self) {
        set_exit(
            &self.exit,
            LoopExit::TaskFailed("driver task panicked or was cancelled".to_string()),
        );
    }
}

/// Apply a batch of queued commands. Returns an exit reason if the loop
/// should stop.
fn apply_commands(
    client: &mut Client,
    command_rx: &mut mpsc::UnboundedReceiver<ClientCommand>,
) -> Option<LoopExit> {
    while let Ok(command) = command_rx.try_recv() {
        match command {
            ClientCommand::EnterWorld {
                character_id,
                character_name,
                account,
            } => {
                if let Err(e) =
                    client.attempt_character_login(character_id, character_name, account)
                {
                    error!(target: "net", "ClientCommand::EnterWorld failed: {}", e);
                }
            }
            ClientCommand::SendLoginComplete => client.send_login_complete_notification(),
            ClientCommand::CreateCharacterAce { account, char_gen } => {
                client
                    .outgoing_message_queue
                    .push_back(OutgoingMessage::new(
                        OutgoingMessageContent::CharacterCreationAce(account, Box::new(char_gen)),
                    ));
            }
            ClientCommand::LogOff => {
                info!(target: "net", "ClientCommand::LogOff received");
                client.queue_c2s_message(C2SMessage::LoginLogOffCharacter(LoginLogOffCharacter {}));
            }
            ClientCommand::Disconnect => {
                info!(target: "net", "ClientCommand::Disconnect received");
                client.send_disconnect_on_exit = true;
                client.scene = Scene::Error(ErrorScene::new(
                    ClientError::ConnectionFailed("Disconnected by client action".to_string()),
                    true,
                ));
                return Some(LoopExit::DisconnectRequested);
            }
        }
    }
    None
}

async fn run(
    client: Arc<RwLock<Client>>,
    mut command_rx: mpsc::UnboundedReceiver<ClientCommand>,
    scene_tx: watch::Sender<Scene>,
    exit: watch::Sender<Option<LoopExit>>,
    mut shutdown_rx: watch::Receiver<bool>,
    initial_login_delay: std::time::Duration,
) {
    // Armed before anything can fail, so an early panic still unblocks anyone
    // waiting on the exit reason.
    let _exit_guard = ExitGuard { exit: exit.clone() };

    let client_id = client.read().await.client_id();
    info!(target: "net", "Client {} network loop started", client_id);

    if !initial_login_delay.is_zero() {
        // The runner delays the first LoginRequest so its progress UI is
        // visible. Headless callers pass Duration::ZERO.
        tokio::time::sleep(initial_login_delay).await;
    }

    if let Err(e) = client.write().await.do_login().await {
        error!(target: "net", "Failed to send initial LoginRequest: {}", e);
        set_exit(&exit, LoopExit::LoginRequestFailed);
        return;
    }
    info!(target: "net", "Initial LoginRequest sent - entering state machine loop");

    let mut pump = Pump::new();

    // `break` carries the reason out so the final scene is published and the exit
    // reason recorded exactly once, in a deterministic order.
    let reason = loop {
        // Apply queued session commands before servicing the socket, so a
        // command issued between iterations takes effect on this one.
        {
            let mut guard = client.write().await;
            if let Some(reason) = apply_commands(&mut guard, &mut command_rx) {
                break reason;
            }
        }

        let step = async {
            let tick = tokio::time::sleep(TICK_INTERVAL);
            pump.step(&mut *client.write().await, tick, |_| {}).await
        };
        let stepped = tokio::select! {
            biased;
            _ = shutdown_rx.changed() => {
                info!(target: "net", "Client task received shutdown signal");
                break LoopExit::Shutdown;
            }
            stepped = step => stepped,
        };

        let timed_out = match stepped {
            Ok(step) => step == Step::TimedOut,
            Err(PumpError::Recv(e)) => {
                error!(target: "net", "Error in receive loop: {}", e);
                // Always transition to disconnected state on transport error
                let mut guard = client.write().await;
                guard.enter_disconnected();
                guard.check_state_timeout()
            }
            Err(PumpError::Send(e)) => {
                error!(target: "net", "Failed to send: {}", e);
                false
            }
        };
        if timed_out {
            error!(target: "net", "Client entered Failed state - shutting down");
            break LoopExit::Failed;
        }

        {
            let mut guard = client.write().await;
            if guard.should_reconnect() {
                info!(target: "net", "Reconnection timer expired, attempting reconnection...");
                if !guard.start_reconnection() {
                    info!(target: "net", "Reconnection not available (max attempts or disabled), exiting loop");
                    break LoopExit::ReconnectUnavailable;
                }
                // Send initial LoginRequest for reconnection
                if let Err(e) = guard.do_login().await {
                    error!(target: "net", "Failed to send LoginRequest for reconnection: {}", e);
                }
            }
        }

        // Publish the state for observers. `send_replace` is synchronous and
        // non-blocking, so this adds no await while the client lock is held.
        let guard = client.read().await;
        scene_tx.send_replace(guard.scene.clone());
        guard.publish_snapshot();
    };

    {
        let mut guard = client.write().await;
        if guard.send_disconnect_on_exit {
            // Flush anything still queued (e.g. a LogOff), then tell the server we're gone.
            if guard.has_pending_outgoing_messages() {
                let _ = guard.send_pending_messages().await;
            }
            if let Err(e) = guard.send_disconnect_packet().await {
                error!(target: "net", "Failed to send Disconnect packet: {}", e);
            }
        }
    }

    // Publish the scene the client actually stopped in. Without this, a loop
    // that breaks out of `check_state_timeout` would leave observers watching a
    // stale scene, because the publication above is skipped on every `break`.
    {
        let guard = client.read().await;
        scene_tx.send_replace(guard.scene.clone());
        guard.publish_snapshot();
    }
    // Recorded last, so anything that observes an exit reason is guaranteed to
    // be able to read the final scene as well.
    set_exit(&exit, reason.clone());

    let client_id = client.read().await.client_id();
    info!(target: "net", "Client {} network loop stopped ({:?})", client_id, reason);
    info!(target: "net", "Client task shutting down - cleaning up network connections...");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{ClientTransport, TransportChannel, TransportFuture};
    use std::net::SocketAddr;
    use std::time::Duration;

    /// A transport that accepts sends but never delivers a server response.
    struct PendingTransport;

    impl ClientTransport for PendingTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a crate::client::ServerInfo,
            _channel: TransportChannel,
            _bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, _buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(std::future::pending())
        }
    }

    async fn spawn_test_handle() -> ClientHandle {
        let (raw_event_tx, _raw_event_rx) = crate::client::event_queue();
        let (client, _action_tx) = Client::new_with_transport(
            0,
            "127.0.0.1:9000".to_string(),
            "account".to_string(),
            "password".to_string(),
            None,
            raw_event_tx,
            false,
            Box::new(PendingTransport),
        )
        .await;
        let client = Arc::new(RwLock::new(client));
        spawn_client_loop(client, Duration::ZERO).await
    }

    /// The TUI logs in and chats through this channel.
    #[tokio::test]
    async fn handles_actions_while_the_server_is_quiet() {
        let (raw_event_tx, _raw_event_rx) = crate::client::event_queue();
        let (mut client, action_tx) = Client::new_with_transport(
            0,
            "127.0.0.1:9000".to_string(),
            "account".to_string(),
            "password".to_string(),
            None,
            raw_event_tx,
            false,
            Box::new(PendingTransport),
        )
        .await;
        client.session.connection = Some(crate::client::ConnectionState {
            cookie: 0,
            client_id: 1,
            table: 1,
            seed: 0,
            keys: asheron_rs::network::crypto::Isaac::new(0),
            unanswered_since: None,
        });
        client.transition_to_char_select(Vec::new());
        let handle = spawn_client_loop(Arc::new(RwLock::new(client)), Duration::ZERO).await;

        action_tx
            .send(gromnie_events::SimpleClientAction::LoginCharacter {
                character_id: 1,
                character_name: "Hero".to_string(),
                account: "account".to_string(),
            })
            .unwrap();
        let mut scene = handle.subscribe_scene();
        let entering = scene.wait_for(|scene| {
            scene
                .as_character_select()
                .is_some_and(|select| select.is_entering_world())
        });
        tokio::time::timeout(Duration::from_secs(2), entering)
            .await
            .expect("the login should start without waiting for a packet")
            .unwrap();
        handle.shutdown_and_join().await;
    }

    #[tokio::test]
    async fn join_waits_without_requesting_shutdown() {
        let handle = spawn_test_handle().await;
        let shutdown = handle.shutdown_sender();

        let joined = tokio::spawn(handle.join());
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            !joined.is_finished(),
            "join() stopped the loop instead of waiting for it"
        );

        shutdown.send(true).expect("shutdown receiver");
        let reason = tokio::time::timeout(Duration::from_secs(2), joined)
            .await
            .expect("join() did not resolve after shutdown")
            .expect("join task panicked");
        assert_eq!(reason, Some(LoopExit::Shutdown));
    }

    #[tokio::test]
    async fn shutdown_and_join_requests_shutdown() {
        let handle = spawn_test_handle().await;

        let reason = tokio::time::timeout(Duration::from_secs(2), handle.shutdown_and_join())
            .await
            .expect("shutdown_and_join() timed out");
        assert_eq!(reason, Some(LoopExit::Shutdown));
    }

    #[test]
    fn first_exit_reason_wins() {
        let (tx, rx) = watch::channel(None);

        set_exit(&tx, LoopExit::LoginRequestFailed);
        set_exit(&tx, LoopExit::Failed);

        assert_eq!(rx.borrow().clone(), Some(LoopExit::LoginRequestFailed));
    }

    /// The fail-safe that keeps `wait_for_exit` from hanging on a panic.
    #[test]
    fn exit_guard_reports_an_unwind() {
        let (tx, rx) = watch::channel(None);

        // Dropping the guard without recording a reason models `run` unwinding.
        drop(ExitGuard { exit: tx.clone() });

        assert!(matches!(rx.borrow().clone(), Some(LoopExit::TaskFailed(_))));
    }

    #[test]
    fn exit_guard_does_not_override_a_recorded_reason() {
        let (tx, rx) = watch::channel(None);
        set_exit(&tx, LoopExit::Shutdown);

        drop(ExitGuard { exit: tx.clone() });

        assert_eq!(rx.borrow().clone(), Some(LoopExit::Shutdown));
    }
}
