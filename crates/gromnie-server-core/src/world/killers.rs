//! Becoming a Player Killer Lite: who can, and who sees and hears it.

use asheron_rs::enums::WeenieError;

use super::{News, Presence};
use crate::killers::KillerStatus;
use crate::movement::{Position, Snapshot};

/// Someone who starts to become a Player Killer Lite.
#[derive(Debug)]
pub(crate) struct Start {
    /// What to tell their own client about the motion.
    pub(crate) state: Snapshot,
    /// They have to be near here at the end.
    pub(crate) from: Position,
}

impl Presence {
    /// Start to become a Player Killer Lite. Everyone near sees it, and those in
    /// earshot are told. Returns why not if that's impossible, or `None` if another
    /// connection plays the character now.
    pub(crate) fn start_pk_lite(&self, now: f64) -> Option<Result<Start, WeenieError>> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        if session.avatar.killer_status != KillerStatus::Harmless {
            return Some(Err(WeenieError::OnlyNonPKsMayEnterPKLite));
        }
        // As in ACE. The client is still loading then.
        if session.body.state().hidden {
            return Some(Err(WeenieError::YoureTooBusy));
        }
        session.stop_fighting();
        let start = Start {
            state: session.body.start_pk_lite(now),
            from: *session.body.position(),
        };
        let name = session.avatar.name.clone();
        state.announce(self.character, now);
        if let Some(own) = state.sessions.get(&self.character) {
            for (id, session) in &state.sessions {
                if *id != self.character && session.is_near(own) {
                    session.chat(News::LooksForFight(name.clone()));
                }
            }
        }
        Some(Ok(start))
    }

    /// Become a Player Killer Lite, for someone who started that at `from`. Returns
    /// the new status and the number of the change, or why it didn't work.
    pub(crate) fn finish_pk_lite(
        &self,
        from: &Position,
    ) -> Option<Result<(KillerStatus, u8), WeenieError>> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        if !session.body.position().is_still_at(from) {
            return Some(Err(WeenieError::YouHaveMovedTooFar));
        }
        let status = KillerStatus::Lite;
        session.avatar.killer_status = status;
        session.killer_changes = session.killer_changes.wrapping_add(1);
        let number = session.killer_changes;
        let places = [*session.body.announced(), *session.body.position()];
        state.tell_near(places, Some(self.character));
        Some(Ok((status, number)))
    }

    /// Keep the player from getting ready to fight, and tell their client, which
    /// believes that they are.
    pub(crate) fn stay_calm(&self, now: f64) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            session.calm_down();
            state.announce(self.character, now);
        }
    }
}
