//! Closure-based event handling for a headless client.
//!
//! Register handlers with [`GromnieClient::on_event`] and drive the client
//! with [`GromnieClient::run`]. Handlers receive each [`ClientEvent`] the
//! client emits and may send actions back through their [`Ctx`]. A handler
//! that returns an error is logged and skipped; the event loop keeps going.
//! A handler that panics kills the dispatch task, so keep handlers small and
//! total.
//!
//! State lives in the closure's captured environment (e.g. `let mut lines =
//! 0; client.on_event(move |event, ctx| async move { ... })`). Handlers are
//! registered at most once each; there is no ordering guarantee beyond what
//! the event loop guarantees.

use std::future::Future;
use std::pin::Pin;

use asheron_rs::gameactions::{CommunicationTalk, CommunicationTalkDirectByName};
use asheron_rs::message::GameActionMessage;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};
use tracing::{error, warn};

use crate::api::ApiError;
use crate::client::{ClientEvent, InWorldScene, LoopExit, Scene};

/// Boxed handler future.
type HandlerFuture = Pin<Box<dyn Future<Output = Result<(), ApiError>> + Send + 'static>>;

/// A handler registered with [`GromnieClient::on_event`].
///
/// Receives an owned event and a [`Ctx`]; returns the [`ApiError`] the
/// handler wants to surface for that event (logged and swallowed by the
/// dispatch loop).
pub type EventHandler = Box<dyn FnMut(ClientEvent, Ctx) -> HandlerFuture + Send + Sync + 'static>;

/// Per-event context handed to a handler.
///
/// Owns a clone of the client's game-action sender and scene watch channel,
/// so it is `'static` and can be captured by spawned futures. It is read-only
/// over the client's scene; mutations happen by sending actions.
#[derive(Clone)]
pub struct Ctx {
    game_actions: mpsc::UnboundedSender<GameActionMessage>,
    scene: watch::Receiver<Scene>,
}

impl Ctx {
    pub(crate) fn new(
        game_actions: mpsc::UnboundedSender<GameActionMessage>,
        scene: watch::Receiver<Scene>,
    ) -> Self {
        Self {
            game_actions,
            scene,
        }
    }

    /// Send a chat message to everyone nearby (`CommunicationTalk`).
    pub async fn say(&self, message: impl Into<String>) -> Result<(), ApiError> {
        self.game_actions
            .send(GameActionMessage::CommunicationTalk(CommunicationTalk {
                message: message.into(),
            }))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// Send a private message to another player by name.
    pub async fn tell(
        &self,
        recipient: impl Into<String>,
        message: impl Into<String>,
    ) -> Result<(), ApiError> {
        self.game_actions
            .send(GameActionMessage::CommunicationTalkDirectByName(
                CommunicationTalkDirectByName {
                    message: message.into(),
                    target_name: recipient.into(),
                },
            ))
            .map_err(|_| ApiError::ConnectionLost)
    }

    /// The current scene snapshot. Cheap; never blocks on the client lock.
    pub fn scene(&self) -> Scene {
        self.scene.borrow().clone()
    }

    /// The character name if the client is in the world.
    pub fn character_name(&self) -> Option<String> {
        match self.scene.borrow().clone() {
            Scene::InWorld(InWorldScene { character_name, .. }) => Some(character_name),
            _ => None,
        }
    }

    /// Whether the client is in the world.
    pub fn in_world(&self) -> bool {
        matches!(self.scene.borrow().clone(), Scene::InWorld(_))
    }
}

/// Controls for a running client, obtained from [`GromnieClient::handle`].
///
/// Cheap to clone and share; it can trigger shutdown and observe the scene
/// and exit reason of the client the handle was derived from.
#[derive(Clone)]
pub struct ClientControls {
    shutdown: watch::Sender<bool>,
    scene: watch::Receiver<Scene>,
    exit: watch::Receiver<Option<LoopExit>>,
}

impl ClientControls {
    pub(crate) fn new(
        shutdown: watch::Sender<bool>,
        scene: watch::Receiver<Scene>,
        exit: watch::Receiver<Option<LoopExit>>,
    ) -> Self {
        Self {
            shutdown,
            scene,
            exit,
        }
    }

    /// Request shutdown. The loop stops on its next iteration.
    pub fn shutdown(&self) {
        let _ = self.shutdown.send(true);
    }

    /// Why the loop stopped, or `None` while it is still running.
    pub fn exit_reason(&self) -> Option<LoopExit> {
        self.exit.borrow().clone()
    }

    /// Resolve once the loop stops, with the reason.
    pub async fn wait_for_exit(&self) -> Option<LoopExit> {
        let mut exit = self.exit.clone();
        exit.wait_for(|slot| slot.is_some()).await.ok()?;
        exit.borrow().clone()
    }

    /// Resolve with the [`InWorldScene`] once the client enters the world.
    /// Returns `None` if the loop exits first.
    pub async fn when_in_world(&self) -> Option<InWorldScene> {
        let mut scene = self.scene.clone();
        loop {
            if let Scene::InWorld(world) = scene.borrow().clone() {
                return Some(world);
            }
            if self.exit_reason().is_some() {
                return None;
            }
            scene.changed().await.ok()?;
        }
    }
}

/// Spawn the dispatch loop for `handlers`, consuming `rx`.
///
/// Handlers are called in registration order, one event at a time. A handler
/// error is logged and skipped; a handler panic aborts this task (the
/// client itself keeps running). Handlers that fall too far behind miss the
/// oldest events, which is logged, and carry on with the rest.
pub(crate) async fn dispatch_loop(
    mut handlers: Vec<EventHandler>,
    mut rx: tokio::sync::broadcast::Receiver<ClientEvent>,
    game_actions: mpsc::UnboundedSender<GameActionMessage>,
    scene: watch::Receiver<Scene>,
) {
    loop {
        let event = match rx.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(missed)) => {
                warn!("event handlers are too slow and missed {missed} events");
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        let ctx = Ctx::new(game_actions.clone(), scene.clone());
        for handler in handlers.iter_mut() {
            let ctx = ctx.clone();
            let result = handler(event.clone(), ctx).await;
            if let Err(e) = result {
                error!("event handler failed: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::types::ObjectId;

    fn character(name: &str) -> asheron_rs::types::CharacterIdentity {
        asheron_rs::types::CharacterIdentity {
            character_id: ObjectId(1),
            name: name.to_string(),
            seconds_greyed_out: 0,
        }
    }

    fn scene_watch(scene: Scene) -> watch::Receiver<Scene> {
        let (tx, rx) = watch::channel(scene);
        // Keep the sender alive for the duration of the test.
        std::mem::forget(tx);
        rx
    }

    #[test]
    fn ctx_reads_in_world_scene() {
        let scene = Scene::InWorld(InWorldScene {
            character_id: 1,
            character_name: "Alice".to_string(),
        });
        let (sender, _guard) = mpsc::unbounded_channel();
        let ctx = Ctx::new(sender, scene_watch(scene));
        assert!(ctx.in_world());
        assert_eq!(ctx.character_name().as_deref(), Some("Alice"));
    }

    #[test]
    fn ctx_reports_character_select_as_not_in_world() {
        let scene = Scene::CharacterSelect(crate::client::CharacterSelectScene {
            account_name: "acct".to_string(),
            characters: vec![character("Alice")],
            entering_world: None,
        });
        let (sender, _guard) = mpsc::unbounded_channel();
        let ctx = Ctx::new(sender, scene_watch(scene));
        assert!(!ctx.in_world());
        assert_eq!(ctx.character_name(), None);
    }

    #[tokio::test]
    async fn dispatch_loop_calls_handlers_in_registration_order() {
        let (tx, rx) = tokio::sync::broadcast::channel::<ClientEvent>(8);
        let (game_actions, _actions) = mpsc::unbounded_channel();
        let scene = scene_watch(Scene::CharacterSelect(
            crate::client::CharacterSelectScene {
                account_name: "acct".to_string(),
                characters: Vec::new(),
                entering_world: None,
            },
        ));

        let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

        let first_order = order.clone();
        let second_order = order.clone();
        let handlers: Vec<EventHandler> = vec![
            Box::new(move |_event, _ctx| {
                let order = first_order.clone();
                Box::pin(async move {
                    order.lock().unwrap().push(1);
                    Ok(())
                })
            }),
            Box::new(move |_event, _ctx| {
                let order = second_order.clone();
                Box::pin(async move {
                    order.lock().unwrap().push(2);
                    Ok(())
                })
            }),
        ];

        let dispatch = tokio::spawn(dispatch_loop(handlers, rx, game_actions, scene));

        // Send two events from the "client" side.
        let _ = tx.send(ClientEvent::State(
            crate::client::ClientStateEvent::Connected,
        ));
        let _ = tx.send(ClientEvent::State(
            crate::client::ClientStateEvent::Connected,
        ));

        // Wait until both handlers have run twice.
        for _ in 0..100 {
            if order.lock().unwrap().len() >= 4 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        dispatch.abort();
        let order = order.lock().unwrap().clone();
        assert_eq!(order, vec![1, 2, 1, 2]);
    }

    #[tokio::test]
    async fn dispatch_loop_skips_failed_handler_and_keeps_going() {
        let (tx, rx) = tokio::sync::broadcast::channel::<ClientEvent>(8);
        let (game_actions, _actions) = mpsc::unbounded_channel();
        let scene = scene_watch(Scene::CharacterSelect(
            crate::client::CharacterSelectScene {
                account_name: "acct".to_string(),
                characters: Vec::new(),
                entering_world: None,
            },
        ));

        let ran = std::sync::Arc::new(std::sync::Mutex::new(false));
        let handlers: Vec<EventHandler> = vec![
            Box::new(|_event, _ctx| Box::pin(async move { Err(ApiError::ConnectionLost) })),
            Box::new({
                let ran = ran.clone();
                move |_event, _ctx| {
                    let ran = ran.clone();
                    Box::pin(async move {
                        *ran.lock().unwrap() = true;
                        Ok(())
                    })
                }
            }),
        ];

        let dispatch = tokio::spawn(dispatch_loop(handlers, rx, game_actions, scene));
        let _ = tx.send(ClientEvent::State(
            crate::client::ClientStateEvent::Connected,
        ));

        for _ in 0..100 {
            if *ran.lock().unwrap() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        dispatch.abort();
        assert!(*ran.lock().unwrap());
    }

    #[tokio::test]
    async fn dispatch_loop_keeps_going_after_missing_events() {
        let (tx, rx) = tokio::sync::broadcast::channel::<ClientEvent>(2);
        let (game_actions, _actions) = mpsc::unbounded_channel();
        let scene = scene_watch(Scene::CharacterSelect(
            crate::client::CharacterSelectScene {
                account_name: "acct".to_string(),
                characters: Vec::new(),
                entering_world: None,
            },
        ));

        let handled = std::sync::Arc::new(std::sync::Mutex::new(0));
        let handlers: Vec<EventHandler> = vec![Box::new({
            let handled = handled.clone();
            move |_event, _ctx| {
                *handled.lock().unwrap() += 1;
                Box::pin(async { Ok(()) })
            }
        })];

        // Three events don't fit in the channel, so the loop misses the first.
        for _ in 0..3 {
            let _ = tx.send(ClientEvent::State(
                crate::client::ClientStateEvent::Connected,
            ));
        }
        drop(tx);

        // The loop ends by itself, now that the channel is closed.
        dispatch_loop(handlers, rx, game_actions, scene).await;
        assert_eq!(*handled.lock().unwrap(), 2);
    }
}
