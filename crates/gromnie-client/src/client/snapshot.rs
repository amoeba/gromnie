//! What code outside the client's loop can use while the loop runs. The loop holds the
//! client's lock nearly all the time, so waiting for that would take long and trying to
//! get it would mostly fail.

use asheron_rs::message::GameActionMessage;
use tokio::sync::{mpsc, watch};

use crate::client::{Scene, SessionState};

/// The client's state as of its last event, or later.
#[derive(Debug, Clone)]
pub struct ClientSnapshot {
    pub session: SessionState,
    pub scene: Scene,
}

/// Reads a client's state and sends its game actions without its lock. Get one from
/// [`Client::link`](super::Client::link).
#[derive(Debug, Clone)]
pub struct ClientLink {
    pub(super) snapshot: watch::Receiver<ClientSnapshot>,
    pub(super) game_actions: mpsc::UnboundedSender<GameActionMessage>,
}

impl ClientLink {
    pub fn snapshot(&self) -> ClientSnapshot {
        self.snapshot.borrow().clone()
    }

    /// Queue a game action. Returns false if the client is gone.
    pub fn send_game_action(&self, action: GameActionMessage) -> bool {
        self.game_actions.send(action).is_ok()
    }
}
