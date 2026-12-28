//! What a character can do now, with its enchantments and what it lost by dying, and
//! monsters that a spell made weaker. `connection::enchantments` stores the former.

use super::deaths::Earned;
use super::fights::Fight;
use super::monsters::Living;
use super::{Presence, State};
use crate::examine::Traits;
use crate::experience::CharacterStats;
use crate::fellowship::Fellow;
use crate::spells::SpellRecord;

/// A monster's armor is less, or more, until this time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Imperiled {
    until: f64,
    lasts: f64,
    points: f32,
}

impl Living {
    /// What a spell adds to the armor now. It's below 0 if it takes some.
    pub(super) fn more_armor(&self, now: f64) -> f32 {
        let spell = self.imperiled.filter(|it| it.is_active(now));
        spell.map_or(0.0, |it| it.points)
    }

    /// Change its armor for some time. Returns whether the spell began again.
    ///
    /// TODO: This is only for one spell, as there's no other for armor yet.
    pub(super) fn imperil(&mut self, now: f64, spell: &SpellRecord) -> bool {
        let is_refreshed = self.imperiled.is_some_and(|it| it.is_active(now));
        let lasts = f64::from(spell.lasts);
        self.imperiled = Some(Imperiled {
            until: now + lasts,
            lasts,
            points: spell.points,
        });
        is_refreshed
    }
}

impl Imperiled {
    /// The end is never further ahead, unless the clock was set back.
    fn is_active(&self, now: f64) -> bool {
        now < self.until && self.until <= now + self.lasts
    }
}

impl State {
    /// A character's stats change, or its enchantments, or what it lost by dying. This
    /// brings everything in the world up to date that depends on them: what it can do,
    /// how fast it runs, and its highest vitals.
    ///
    /// Then it lowers current vitals that are more than the highest ones, and tells the
    /// client and the fellows. It never raises any, so someone with 0 health stays dead.
    ///
    /// This doesn't store anything. Whoever calls it does that, or has done it.
    pub(super) fn change_stats(
        &mut self,
        now: f64,
        id: u32,
        change: impl FnOnce(&mut CharacterStats),
    ) {
        let has_died = self.earned.get(&id).is_some_and(Earned::has_died);
        let session = self.sessions.get_mut(&id);
        let Some(session) = session.filter(|it| it.leaves_at.is_none()) else {
            return;
        };
        let details = &mut session.details;
        change(&mut details.stats);
        if has_died {
            // The store doesn't know yet.
            details.stats.enchantments.purge();
        }
        let traits = Traits::of(&details.stats);
        let before = details.traits.vitals;
        let vitals = std::array::from_fn(|index| before[index].min(traits.max_vitals[index]));
        details.traits = Traits { vitals, ..traits };
        session.body.run_rate = details.stats.run_rate();
        let fellow = Fellow {
            vitals,
            ..Fellow::new(id, &session.avatar.name, &details.stats)
        };
        for (index, vital) in vitals.into_iter().enumerate() {
            if vital != before[index] {
                session.tell_own(Fight::OwnVital(index, vital));
            }
        }
        let outbox = self.fellowships.change(now, fellow);
        self.deliver(outbox);
    }
}

impl Presence {
    /// Other stats are stored for the character now, as in `State::change_stats`.
    pub(crate) fn set_stats(&self, now: f64, stats: &CharacterStats) {
        if let Some(mut state) = self.world() {
            let earned = state.earned.get(&self.character);
            let earned = earned.cloned().unwrap_or_default();
            state.change_stats(now, self.character, |known| {
                let worn = known.enchantments.worn().to_vec();
                *known = stats.clone();
                // The store never knows about these.
                known.enchantments.set_worn(worn);
                // The store doesn't know about these yet.
                earned.weaken(known);
            });
        }
    }

    /// How many seconds the character has been played.
    pub(crate) fn age(&self, now: f64) -> Option<u32> {
        let state = self.world()?;
        state.sessions.get(&self.character)?.details.age(now)
    }

    /// How many seconds are left until one of the character's spells runs out.
    pub(crate) fn enchantment_left(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let details = &state.sessions.get(&self.character)?.details;
        details.time_until(now, details.stats.enchantments.next_end()?)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::enchantments::Enchantment;
    use crate::monsters::temporary as monsters;
    use crate::spells::temporary as spells;
    use crate::store::{MemoryStore, Played};
    use crate::world::World;

    fn player() -> (Arc<World>, Presence) {
        let world = Arc::new(World::new());
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let played = Played::default();
        let player = world.enter(0.0, fellow, setup, String::new(), stats, played);
        (world, player)
    }

    #[test]
    fn vitae_lowers_vitals_and_skills_at_once() {
        let (world, player) = player();
        let before = player.vitals().unwrap();
        let mut state = world.lock();
        let highest = state.sessions[&1].details.traits.max_vitals;
        let slower = state.sessions[&1].body.run_rate;
        state.change_stats(0.0, 1, |stats| stats.enchantments.set_vitae(40));
        let session = &state.sessions[&1];
        let traits = &session.details.traits;
        assert!(traits.max_vitals[0] < before[0]);
        assert_eq!(traits.vitals, traits.max_vitals);
        assert!(session.body.run_rate <= slower);
        let told = Fight::OwnVital(0, traits.vitals[0]);
        assert!(session.fights.contains(&told));
        let vitals = traits.vitals;
        assert_eq!(state.fellowships.vitals_of(1), Some(vitals));

        // Without it, they aren't given back.
        state.change_stats(0.0, 1, |stats| stats.enchantments.set_vitae(0));
        let traits = &state.sessions[&1].details.traits;
        assert_eq!((traits.max_vitals, traits.vitals), (highest, vitals));
    }

    #[test]
    fn the_dead_stay_dead() {
        let (world, _player) = player();
        let mut state = world.lock();
        if let Some(session) = state.sessions.get_mut(&1) {
            session.details.traits.vitals[0] = 0;
        }
        state.change_stats(0.0, 1, |stats| stats.enchantments.set_vitae(5));
        assert_eq!(state.sessions[&1].details.traits.vitals[0], 0);
    }

    /// Stats from the store can be from before a death that isn't stored yet.
    #[test]
    fn older_stats_do_not_bring_spells_back() {
        let (world, player) = player();
        let spell = spells().into_iter().find(|it| it.id == 18).unwrap();
        let mut stats = CharacterStats::new();
        let melee_defense = stats.melee_defense();
        stats.enchantments.add(Enchantment::cast(&spell, 1, 0));
        player.set_stats(0.0, &stats);
        let known = |world: &World| world.lock().sessions[&1].details.traits.melee_defense;
        assert_eq!(known(&world), melee_defense + 10);
        world.lock().earned.entry(1).or_default().die(false, None);
        player.set_stats(0.0, &stats);
        assert_eq!(known(&world), melee_defense);
    }

    /// The same for how weak the character is.
    #[test]
    fn older_stats_do_not_make_up_for_a_death() {
        let (world, player) = player();
        let mut stats = CharacterStats::new();
        stats.level = 5;
        for _ in 0..2 {
            world.lock().earned.entry(1).or_default().die(true, None);
        }
        for _ in 0..2 {
            player.set_stats(0.0, &stats);
            let known = world.lock().sessions[&1].details.stats.clone();
            assert_eq!((known.enchantments.vitae(), known.deaths.count), (10, 2));
        }
    }

    #[test]
    fn fellows_see_the_highest_vitals_after_a_death_that_is_not_stored() {
        let (world, player) = player();
        let mut stats = CharacterStats::new();
        stats.level = 5;
        world.lock().earned.entry(1).or_default().die(true, None);
        player.set_stats(0.0, &stats);
        player.update(0.0, Fellow::new(1, "Ari", &stats));
        let state = world.lock();
        let highest = state.sessions[&1].details.traits.max_vitals;
        assert!(highest[1] < stats.max_vital(1));
        assert_eq!(state.fellowships.max_vitals_of(1), Some(highest));
    }

    #[tokio::test]
    async fn imperil_takes_armor_for_a_minute() {
        let store = MemoryStore::new().with_monsters(monsters().to_vec());
        let (world, _player) = player();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let spell = spells().into_iter().find(|it| it.id == 25).unwrap();
        let mut state = world.lock();
        let living = state.monsters.get_mut(monsters()[0].id).unwrap();
        assert_eq!(living.more_armor(100.0), 0.0);
        assert!(!living.imperil(100.0, &spell));
        assert_eq!(living.more_armor(159.9), -20.0);
        assert!(living.imperil(110.0, &spell), "it was there already");
        assert_eq!(living.more_armor(165.0), -20.0);
        assert_eq!(living.more_armor(170.0), 0.0);
        assert_eq!(living.more_armor(0.0), 0.0, "someone set the clock back");
        assert!(!living.imperil(170.0, &spell));
    }
}
