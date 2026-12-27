//! `/die`. What happens then is in `world::suicides`.

use super::Connection;

impl Connection {
    /// Whether the player used `/die`, and that isn't over. As in ACE, they can walk
    /// meanwhile and use things that take no time, but neither attack, recall nor move
    /// items. Also as in ACE, whoever is already on the way to pick up or give something
    /// still does that when they get there.
    pub(super) fn is_dying(&self) -> bool {
        self.presence.as_ref().is_some_and(|it| it.is_dying())
    }

    /// `/die`. Returns what the client is told.
    pub(super) fn handle_suicide(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let started = self.presence.as_ref().map(|it| it.start_dying(now));
        if let Some(Err(reason)) = started {
            return self.build_error(reason);
        }
        self.drain_mailbox()
    }
}
