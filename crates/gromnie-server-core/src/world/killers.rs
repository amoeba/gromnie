//! Becoming a Player Killer Lite: who can, and who sees and hears it.

use asheron_rs::enums::WeenieError;

use super::fights::Fight;
use super::recalls::Start;
use super::{Presence, Session, State};
use crate::emotes::Deed;
use crate::killers::{KillerStatus, is_recovering};
use crate::movement::Position;

impl Session {
    /// Returns the number of the change.
    pub(super) fn set_killer_status(&mut self, status: KillerStatus) -> u8 {
        self.avatar.killer_status = status;
        self.killer_changes = self.killer_changes.wrapping_add(1);
        self.killer_changes
    }

    /// Whether the character has a respite, as another Player Killer killed it.
    pub(super) fn is_recovering(&self, now: f64) -> bool {
        let age = self.details.age(now).unwrap_or(0);
        is_recovering(&self.details.stats, age)
    }

    /// Another player killed this one, who's back now, and isn't a player killer anymore.
    /// For a Player Killer, that's until `State::end_respites`.
    pub(super) fn pacify(&mut self) {
        let reason = match self.avatar.killer_status {
            KillerStatus::Harmless => return,
            KillerStatus::Killer => WeenieError::YouAreTemporarilyNoLongerPK,
            KillerStatus::Lite => WeenieError::YouAreNonPKAgain,
        };
        self.become_killer(KillerStatus::Harmless, reason);
    }

    fn become_killer(&mut self, status: KillerStatus, reason: WeenieError) {
        let number = self.set_killer_status(status);
        self.tell_own(Fight::Became {
            status,
            number,
            reason,
        });
    }
}

impl State {
    /// Those whose respite is over are Player Killers again.
    pub(super) fn end_respites(&mut self, now: f64) {
        let mut changed = Vec::new();
        for (id, session) in &mut self.sessions {
            let stats = &session.details.stats;
            let had_respite = stats.is_player_killer && stats.respite_until.is_some();
            let is_harmless = session.avatar.killer_status == KillerStatus::Harmless;
            let is_here = session.details.age(now).is_some() && !session.is_falling();
            if had_respite && is_harmless && is_here && !session.is_recovering(now) {
                session.become_killer(KillerStatus::Killer, WeenieError::YouArePKAgain);
                changed.push((*id, [*session.body.announced(), *session.body.position()]));
            }
        }
        for (id, places) in changed {
            self.tell_near(places, Some(id));
        }
    }
}

impl Presence {
    /// Start to become a Player Killer Lite. Everyone near sees it, and those in
    /// earshot are told. Returns why not if that's impossible, or `None` if another
    /// connection plays the character now.
    pub(crate) fn start_pk_lite(&self, now: f64) -> Option<Result<Start, WeenieError>> {
        let mut state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        // Those who have a respite are still Player Killers for this, as in ACE.
        let is_killer = session.details.stats.is_player_killer;
        if is_killer || session.avatar.killer_status != KillerStatus::Harmless {
            return Some(Err(WeenieError::OnlyNonPKsMayEnterPKLite));
        }
        state.start(now, self.character, Deed::ENTER_PK_LITE)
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
