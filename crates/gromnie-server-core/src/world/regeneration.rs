//! Give players and monsters back what they lost, bit by bit.

use super::State;
use super::fights::{Fight, MAX_WAITING};
use crate::regeneration::{MONSTERS, Regeneration, rates};

impl State {
    /// Do what's due for all players and monsters.
    pub(super) fn regenerate(&mut self, now: f64) {
        let mut changed = Vec::new();
        for (id, session) in &mut self.sessions {
            let beats = session.regeneration.beats(now);
            // What someone who logs off has is stored already.
            if beats == 0 || session.leaves_at.is_some() {
                continue;
            }
            let motion = session.body.state().motion;
            let traits = &mut session.details.traits;
            let before = traits.vitals;
            let rates = rates(&traits.attributes, &motion);
            for (index, rate) in rates.into_iter().enumerate() {
                let from = [before[index], traits.max_vitals[index]];
                traits.vitals[index] = session.regeneration.gain(index, rate, beats, from);
            }
            let vitals = traits.vitals;
            if vitals == before {
                continue;
            }
            for (index, vital) in vitals.into_iter().enumerate() {
                if vital != before[index] && session.fights.len() < MAX_WAITING {
                    session.tell_own(Fight::OwnVital(index, vital));
                }
            }
            changed.push((*id, vitals));
        }
        for (id, vitals) in changed {
            let outbox = self.fellowships.set_vitals(now, id, vitals);
            self.deliver(outbox);
        }
        for living in self.monsters.all_mut() {
            let max = living.monster.max_health;
            let beats = living.regeneration.beats(now);
            let from = [living.health, max];
            living.health = living.regeneration.gain(0, MONSTERS, beats, from);
            if living.health >= max {
                // It starts to count when something hurts it.
                living.regeneration = Regeneration::default();
            }
        }
    }
}
