//! Becoming a Player Killer Lite: who can, and who sees and hears it.

use asheron_rs::enums::WeenieError;

use super::fights::Fight;
use super::{News, Presence, Session};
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

impl Session {
    /// Returns the number of the change.
    fn set_killer_status(&mut self, status: KillerStatus) -> u8 {
        self.avatar.killer_status = status;
        self.killer_changes = self.killer_changes.wrapping_add(1);
        self.killer_changes
    }

    /// The player lost a fight with another one, and isn't a player killer anymore. In
    /// the captures, that was when they came back, and in ACE too
    /// (`SetMinimumTimeSincePK` in `Player_Death.cs`). Others see it when they look.
    pub(super) fn pacify(&mut self) {
        if self.avatar.killer_status != KillerStatus::Harmless {
            let status = KillerStatus::Harmless;
            let number = self.set_killer_status(status);
            self.tell_own(Fight::Pacified { status, number });
        }
    }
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
        let number = session.set_killer_status(status);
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
