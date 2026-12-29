//! What a connection got from its client but still has to handle, when another connection
//! takes its character over.

use std::sync::Arc;

use tokio::sync::watch;

use super::{Presence, World, character_locks};

/// How long a connection can go on with this once another one wants the character, in
/// seconds. That's our own choice. It usually takes a moment, but a client can have a lot
/// waiting, and mustn't keep the player out with that.
const LONGEST: f64 = 5.0;

/// The world's side of a backlog: since when another connection wants the character.
pub(super) type Wanted = Arc<watch::Sender<Option<f64>>>;

/// A connection has this while messages from its client wait for a lost packet. Whoever
/// takes the character over waits until it's dropped, so also if the connection ends.
pub(crate) struct Backlog(watch::Receiver<Option<f64>>);

impl Backlog {
    /// Finish once another connection wants the character, but only once. It's safe to
    /// cancel this and call it again.
    pub(crate) async fn wanted(&mut self) {
        if self.0.changed().await.is_err() {
            // The session is over already.
            std::future::pending().await
        }
    }

    pub(crate) fn is_wanted(&self) -> bool {
        self.0.borrow().is_some()
    }

    /// Whether the other connection has waited for long enough.
    pub(crate) fn is_too_late(&self, now: f64) -> bool {
        // The clock can go backwards.
        self.0
            .borrow()
            .is_some_and(|since| (now - since).abs() >= LONGEST)
    }
}

impl Presence {
    /// Have others wait for this connection before they take its character over. `None`
    /// if one did already.
    pub(crate) fn begin_backlog(&self) -> Option<Backlog> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let (wanted, backlog) = watch::channel(None);
        session.backlog = Some(Arc::new(wanted));
        Some(Backlog(backlog))
    }
}

impl World {
    /// If another connection of `account` plays this character, wait until it has handled
    /// what arrived there. Call this before loading the character, and without its lock,
    /// which the other connection needs for that.
    ///
    /// The other connection stops after `LONGEST`, unless the store doesn't answer. Then
    /// it's the same as for `lock_characters`: whoever waits keeps waiting, but later ones
    /// don't.
    pub(crate) async fn finish_backlog(&self, account: &str, character: u32, now: f64) {
        let wanted = {
            let state = self.lock();
            let session = state.sessions.get(&character);
            let session = session.filter(|session| session.account == account);
            session.and_then(|session| session.backlog.clone())
        };
        let Some(wanted) = wanted else {
            return;
        };
        wanted.send_if_modified(|since| {
            let is_first = since.is_none();
            since.get_or_insert(now);
            is_first
        });
        let since = *wanted.borrow();
        if since.is_some_and(|since| character_locks::counts(since, now)) {
            wanted.closed().await;
        }
    }
}
