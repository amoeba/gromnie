//! Using a lifestone: who sees and hears it, what it costs, and what comes of it.

use asheron_rs::enums::WeenieError;

use super::fights::Fight;
use super::{News, Presence};
use crate::fixtures::Fixture;
use crate::movement::{Correction, Position, Snapshot};

/// The place of stamina among a character's vitals.
const STAMINA: usize = 1;

impl Presence {
    /// Take the character to where it comes back after dying. Returns the same as
    /// `recall`.
    pub(crate) fn recall_to_lifestone(&self, now: f64) -> Option<Correction> {
        let mut state = self.world()?;
        let place = state.sessions.get(&self.character)?.body.comes_back_to();
        state.teleport(now, self.character, place)
    }

    /// Start to use a lifestone. Everyone near sees and hears that. Someone who's ready to
    /// fight stops that first, as in ACE. Returns what to tell their own client about the
    /// motion, or `None` if they can't do it now.
    pub(crate) fn attune(&self, now: f64, lifestone: &Fixture) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        // The client is still loading then.
        if session.body.state().hidden {
            return None;
        }
        session.stop_fighting();
        let body = session.body.attune(now);
        state.announce(self.character, now);
        for (id, session) in &state.sessions {
            let here = session.body.position();
            if *id != self.character && here.can_see(&lifestone.position, true) {
                session.chat(News::Attunes(lifestone.id));
            }
        }
        Some(body)
    }

    /// Have the character come back to where it is now, if that's still near the
    /// lifestone, which is `at` this place. As in retail, that takes half of its stamina,
    /// and what's left is rounded down. Returns why it didn't work otherwise, or `None` if
    /// another connection plays the character now.
    pub(crate) fn finish_attuning(
        &self,
        now: f64,
        at: &Position,
    ) -> Option<Result<(), WeenieError>> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        // ACE's reason. In the captures, nobody was too far away.
        if !session.body.position().can_attune_to(at) {
            return Some(Err(WeenieError::YouHaveMovedTooFar));
        }
        let place = session.body.ground();
        session.body.set_lifestone(Some(place));
        let vitals = &mut session.details.traits.vitals;
        vitals[STAMINA] /= 2;
        let vitals = *vitals;
        session.tell_own(Fight::OwnVital(STAMINA, vitals[STAMINA]));
        let outbox = state.fellowships.set_vitals(now, self.character, vitals);
        state.deliver(outbox);
        Some(Ok(()))
    }
}
