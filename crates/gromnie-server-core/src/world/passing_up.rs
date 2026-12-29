//! Passing up experience from vassals to their patrons, in the world.

use super::{State, World};
use crate::store::{PassedUp, Store, StoreError};

impl State {
    /// Work out anew what these members have for passing up experience, as far as they're
    /// in the world.
    fn refresh_all_merits(&mut self, now: f64, members: Vec<u32>) {
        for id in members {
            if let Some(session) = self.sessions.get(&id) {
                let merits = session.details.merits(Some(now));
                self.allegiances.set_merits(id, merits);
            }
        }
    }

    /// The same for everyone whom this member sees in its allegiance.
    pub(super) fn refresh_merits(&mut self, now: f64, viewer: u32) {
        let members = self.allegiances.seen_by(viewer);
        self.refresh_all_merits(now, members);
    }

    /// A member earned experience. Its patron gets some of that, and so on. Returns what's
    /// to be stored about it.
    fn pass_up(&mut self, now: f64, earner: u32, experience: u64) -> Vec<PassedUp> {
        if self.doubts_oaths {
            return Vec::new();
        }
        self.refresh_all_merits(now, self.allegiances.involved(earner));
        let mut passed = self.allegiances.pass_up(now, earner, experience);
        for (step, received) in &mut passed {
            let session = self.sessions.get_mut(&step.patron);
            let Some(session) = session.filter(|it| it.leaves_at.is_none()) else {
                step.waits = *received;
                self.allegiances.wait(step.patron, *received);
                continue;
            };
            if *received > 0 {
                session.tell_about_players();
                let earned = self.earned.entry(step.patron).or_default();
                earned.receive(*received);
            }
        }
        passed.into_iter().map(|(step, _)| step).collect()
    }
}

impl World {
    /// A character left or is about to, after this many seconds in the world. Others in its
    /// allegiance still see that.
    pub(crate) fn keep_age(&self, character: u32, now: f64, seconds: u32) {
        let mut state = self.lock();
        match state.sessions.get_mut(&character) {
            Some(session) if session.leaves_at.is_none() => {} // It's back already.
            // It gets older while it stands frozen, also if this is stored again meanwhile.
            Some(session) => {
                let known = session.details.exact_age(now).unwrap_or(0.0);
                let age = known.max(seconds.into());
                session.details.age = Some((age as u32, now - age.fract()));
            }
            None => state.allegiances.set_played(character, seconds),
        }
    }

    /// This character earned experience, and that's stored. Give its patron some of that.
    /// If the store can't take that, it's lost for patrons who aren't in the world, and for
    /// the total that the vassal passed up. If it has to say first who swore to whom and
    /// can't, no patron gets anything.
    pub(crate) async fn pass_up(
        &self,
        store: &dyn Store,
        now: f64,
        earner: u32,
        experience: u64,
    ) -> Result<(), StoreError> {
        if experience == 0 {
            return Ok(());
        }
        self.load_oaths(store).await?;
        let passed = self.lock().pass_up(now, earner, experience);
        if passed.is_empty() {
            return Ok(());
        }
        let stored = store.pass_up(&passed).await;
        if stored.is_err() {
            for step in &passed {
                self.forget_waiting(step.patron, step.waits);
            }
        }
        stored
    }

    /// This much experience doesn't wait for the character anymore.
    pub(crate) fn forget_waiting(&self, character: u32, experience: u64) {
        let mut state = self.lock();
        state.allegiances.forget_waiting(character, experience);
    }
}
