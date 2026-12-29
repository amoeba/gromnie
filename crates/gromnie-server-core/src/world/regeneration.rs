//! Give players and monsters back what they lost, bit by bit.

use super::State;
use super::fights::Fight;
use super::healing::{MANA, STAMINA};
use crate::monsters::Monster;
use crate::regeneration::{MONSTERS, Regeneration, rates};

impl State {
    /// Do what's due for all players and monsters.
    ///
    /// As in ACE, the curses on them come first.
    pub(super) fn regenerate(&mut self, now: f64) {
        self.go_on_with_curses(now);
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
            let mut rates = rates(&attributes, &motion);
            rates[0] *= f64::from(session.details.stats.enchantments.healing());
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
            let [rate, stamina, mana] = MONSTERS;
            let rate = rate * f64::from(living.affected_by(now).healing());
            living.health = living.regeneration.gain(0, rate, beats, [before, max]);
            if living.health > before {
                living.harm.heal(living.health - before, max - before);
            }
            let Monster {
                max_stamina,
                max_mana,
                ..
            } = *living.monster;
            let from = [living.stamina, max_stamina];
            living.stamina = living.regeneration.gain(STAMINA, stamina, beats, from);
            let from = [living.mana, max_mana];
            living.mana = living.regeneration.gain(MANA, mana, beats, from);
            let is_full =
                living.health >= max && living.stamina >= max_stamina && living.mana >= max_mana;
            if is_full && living.enchantments.next_curse_end().is_none() {
                // It starts to count when it loses something.
                living.regeneration = Regeneration::default();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::appearance::CharacterSetup;
    use crate::enchantments::Enchantment;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::temporary as monsters;
    use crate::spells::temporary as spells;
    use crate::store::{MemoryStore, Played};
    use crate::world::World;

    #[tokio::test]
    async fn spells_change_how_fast_health_comes_back() {
        let [mut monster, ..] = monsters();
        monster.health = 100_000;
        let id = monster.id;
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let played = Played::default();
        let _player = world.enter(0.0, fellow, setup, String::new(), stats, played);
        let [regeneration, fester] = [165, 171].map(|id| {
            let mut spell = spells().into_iter().find(|it| it.id == id).unwrap();
            spell.lasts = 86_400;
            spell
        });
        let mut state = world.lock();
        let mut gain = |from: f64| {
            let session = state.sessions.get_mut(&1).unwrap();
            session.details.traits.max_vitals[0] = 100_000;
            session.details.traits.vitals[0] = 1;
            state.monsters.get_mut(id).unwrap().health = 1;
            state.regenerate(from);
            state.regenerate(from + 10_000.0);
            let gained = [
                state.sessions[&1].details.traits.vitals[0] - 1,
                state.monsters.get(id).unwrap().health - 1,
            ];
            let session = state.sessions.get_mut(&1).unwrap();
            let spell = Enchantment::cast(&regeneration, 1, 0);
            session.details.stats.enchantments.add(spell);
            let monster = state.monsters.get_mut(id).unwrap();
            monster.enchant(from + 10_000.0, &fester, 1);
            gained
        };
        // 2,000 times 0.3 and 0.067, then with 1.1 and 0.91.
        let near = |[own, monsters]: [u32; 2], [first, second]: [u32; 2]| {
            own.abs_diff(first) <= 1 && monsters.abs_diff(second) <= 1
        };
        let gained = [gain(0.0), gain(10_000.0)];
        assert!(near(gained[0], [600, 134]), "{gained:?}");
        assert!(near(gained[1], [660, 122]), "{gained:?}");
    }
}
