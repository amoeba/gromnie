//! Give players and monsters back what they lost, bit by bit.

use super::State;
use super::fights::Fight;
use crate::regeneration::{MONSTERS, Regeneration, rates};

impl State {
    /// Do what's due for all players and monsters.
    pub(super) fn regenerate(&mut self, now: f64) {
        let mut changed = Vec::new();
        for (id, session) in &mut self.sessions {
            let beats = session.regeneration.beats(now);
            // What someone who logs off has is stored already.
            if beats == 0 || session.leaves_at.is_some() || session.is_falling() {
                continue;
            }
            let motion = session.body.state().motion;
            // As in ACE, spells on attributes don't matter for this.
            let attributes = session.details.stats.base_attributes();
            let traits = &mut session.details.traits;
            let before = traits.vitals;
            let rates = rates(&attributes, &motion);
            for (index, rate) in rates.into_iter().enumerate() {
                let from = [before[index], traits.max_vitals[index]];
                traits.vitals[index] = session.regeneration.gain(index, rate, beats, from);
            }
            let vitals = traits.vitals;
            if vitals == before {
                continue;
            }
            if vitals[0] > before[0] {
                let missing = traits.max_vitals[0].saturating_sub(before[0]);
                session.harm.heal(vitals[0] - before[0], missing);
            }
            for (index, vital) in vitals.into_iter().enumerate() {
                if vital != before[index] {
                    session.tell_own(Fight::OwnVital(index, vital));
                }
            }
            changed.push((*id, vitals));
        }
        for (id, vitals) in changed {
            let outbox = self.fellowships.set_vitals(now, id, vitals);
            self.deliver(outbox);
        }
        for living in self.monsters.all_mut().filter(|it| it.is_alive()) {
            let max = living.monster.max_health;
            let beats = living.regeneration.beats(now);
            let before = living.health;
            living.health = living.regeneration.gain(0, MONSTERS, beats, [before, max]);
            if living.health > before {
                living.harm.heal(living.health - before, max - before);
            }
            if living.health >= max {
                // It starts to count when something hurts it.
                living.regeneration = Regeneration::default();
            }
        }
    }
}
