//! What a character can do now, with its enchantments and what it lost by dying, and
//! the spells on monsters. Those on locks are in `locks`. `connection::enchantments` stores the former.

use super::deaths::Earned;
use super::examine::roll;
use super::fights::Fight;
use super::monsters::Living;
use super::{Presence, State};
use crate::enchantments::{Enchantment, Enchantments, Standing};
use crate::examine::Traits;
use crate::experience::CharacterStats;
use crate::fellowship::Fellow;
use crate::skills::STRENGTH;
use crate::spells::SpellRecord;

/// When something is for the enchantments of a monster or a lock: in seconds, like the age of a character.
pub(super) fn clock(time: f64) -> u32 {
    time as u32
}

impl Living {
    /// The spells that work on it now.
    pub(super) fn affected_by(&self, now: f64) -> Enchantments {
        self.enchantments.at(clock(now))
    }

    /// Put a spell on it that `caster` cast. Returns how that gets along with the others.
    pub(super) fn enchant(&mut self, now: f64, spell: &SpellRecord, caster: u32) -> Standing {
        self.enchantments = self.affected_by(now);
        let new = if spell.change().is_curse() {
            // One that has all it needs isn't on a beat. In the captures, the first tick came 0 to
            // 6 seconds after the curse, whatever the monster did before.
            self.regeneration.start(now, roll());
            Enchantment::curse(spell, caster, now)
        } else {
            // It never ends too early.
            Enchantment::cast(spell, caster, clock(now.ceil()))
        };
        self.enchantments.add(new).1
    }

    /// The strength behind its hits now. Its bow doesn't need any: see `Shot::by_monster`.
    pub(super) fn strength(&self, now: f64) -> u32 {
        let own = self.monster.strength;
        self.affected_by(now).attribute(STRENGTH, own)
    }

    /// How good it is at hitting with its body now. As for players, a third of its strength and
    /// coordination is a part of that (`GetFormula` in ACE's `AttributeFormula.cs`).
    pub(super) fn attack(&self, now: f64) -> u32 {
        let monster = &self.monster;
        let share = |strength: u32| {
            let sum = strength.saturating_add(monster.coordination);
            sum.saturating_add(1) / 3 // To the nearest
        };
        let raised = monster
            .melee_attack
            .saturating_add(share(self.strength(now)));
        raised.saturating_sub(share(monster.strength))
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

    /// Other stats are stored for a character now, as in `change_stats`.
    pub(super) fn set_stats(&mut self, now: f64, id: u32, stats: &CharacterStats) {
        let earned = self.earned.get(&id).cloned().unwrap_or_default();
        self.change_stats(now, id, |known| {
            let worn = known.enchantments.worn().to_vec();
            let cast = known.enchantments.cast().to_vec();
            *known = stats.clone();
            known.enchantments.keep_ends(&cast);
            // The store never knows about these.
            known.enchantments.set_worn(worn);
            // The store doesn't know about these yet.
            earned.weaken(known);
        });
    }
}

impl Presence {
    /// Other stats are stored for the character now, as in `State::change_stats`.
    pub(crate) fn set_stats(&self, now: f64, stats: &CharacterStats) {
        if let Some(mut state) = self.world() {
            state.set_stats(now, self.character, stats);
        }
    }

    /// How many seconds the character has been played.
    pub(crate) fn age(&self, now: f64) -> Option<u32> {
        let state = self.world()?;
        state.sessions.get(&self.character)?.details.age(now)
    }

    /// The same with the part of a second.
    pub(crate) fn exact_age(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        state.sessions.get(&self.character)?.details.exact_age(now)
    }

    /// How many seconds are left until one of the character's spells runs out.
    pub(crate) fn enchantment_left(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let details = &session.details;
        let enchantments = &details.stats.enchantments;
        let next = enchantments.next_end();
        let next = next.and_then(|end| details.time_until(now, end.into()));
        let curse = enchantments.next_curse_end();
        let curse = curse.and_then(|end| session.time_until_curse_ends(now, end));
        next.into_iter().chain(curse).min_by(f64::total_cmp)
    }

    /// How long the character had been played at its last beat, in seconds: see `regeneration`.
    pub(crate) fn last_beat(&self, now: f64) -> f64 {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        let beat = session.and_then(|session| session.last_beat(now));
        beat.unwrap_or(f64::NEG_INFINITY)
    }

    /// The character's heritage, or 0 if it isn't in the world.
    pub(crate) fn heritage(&self) -> u32 {
        let state = self.world();
        let state = state.as_ref();
        let session = state.and_then(|it| it.sessions.get(&self.character));
        session.map_or(0, |it| it.avatar.appearance.setup.heritage_group)
    }

    /// How many seconds are left of this cooldown. `None` if it's over.
    pub(crate) fn cooldown_left(&self, now: f64, cooldown: u16) -> Option<f64> {
        let state = self.world()?;
        let details = &state.sessions.get(&self.character)?.details;
        let end = details.stats.enchantments.cooldown_end(cooldown)?;
        // Clocks aren't more exact than this.
        let left = (details.time_until(now, end)? * 1000.0).round() / 1000.0;
        (left > 0.0).then_some(left)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::{DamageLocation, DamageType};

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::monsters::temporary as monsters;
    use crate::spells::temporary as spells;
    use crate::store::{MemoryStore, Played};
    use crate::world::World;
    use crate::world::casting::Cast;

    fn cast(spell: SpellRecord, target: u32) -> Cast {
        let (effect, pose) = spell.effect().unwrap();
        Cast {
            source: None,
            held: None,
            is_on_own_item: false,
            worn: None,
            mana: spell.mana,
            mana_if_fizzled: 0,
            spell,
            effect,
            pose,
            power_ups: Vec::new(),
            target,
            skill: 100,
            boost: 1.0,
            fizzles: false,
        }
    }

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

    #[test]
    fn spells_weaken_what_a_player_can_do() {
        let (world, player) = player();
        let mut stats = CharacterStats::new();
        for attribute in &mut stats.attributes {
            attribute.innate = 100;
        }
        player.set_stats(0.0, &stats);
        let abilities = |world: &World| {
            let state = world.lock();
            let session = &state.sessions[&1];
            let chest = DamageLocation::Chest;
            let from = *session.body.position();
            let [armor, ..] = session.protection(0.0, &chest, DamageType::FIRE, &from);
            let target = state.target(0.0, 1, DamageType::FIRE).unwrap();
            let stats = &session.details.stats;
            let healing = stats.enchantments.healing();
            let magic_defense = target.magic_defense;
            (
                armor,
                target.resistance,
                healing,
                magic_defense,
                stats.attribute(0),
            )
        };
        let (armor, fire, healing, magic_defense, strength) = abilities(&world);
        assert_eq!((armor, healing, strength), (0.0, 1.0, 100));
        for spell in spells() {
            if [25, 21, 171, 280, 3].contains(&spell.id) {
                stats.enchantments.add(Enchantment::cast(&spell, 2, 0));
            }
        }
        player.set_stats(0.0, &stats);
        let weaker = (-20.0, fire * 1.1, 0.91, magic_defense - 10, 90);
        assert_eq!(abilities(&world), weaker);
    }

    /// The store can take its time with the spell, and someone else kills the target or
    /// the caster meanwhile.
    #[test]
    fn a_spell_that_weakens_does_not_keep_the_dead_waiting() {
        for dead in [None, Some(1), Some(2)] {
            let (world, player) = player();
            let stats = CharacterStats::new();
            let fellow = Fellow::new(2, "Bo", &stats);
            let setup = CharacterSetup::default();
            let played = Played::default();
            let _bo = world.enter(0.0, fellow, setup, String::new(), stats.clone(), played);
            if let Some(dead) = dead {
                world.lock().earned.entry(dead).or_default().die(true, None);
            }
            let spell = spells().into_iter().find(|it| it.id == 3).unwrap();
            let enchantment = Enchantment::cast(&spell, 1, 0);
            let cast = cast(spell, 2);
            player.enchant_other(1.0, &cast, &stats, enchantment, String::new());
            let state = world.lock();
            let waits = [1, 2].map(|id| state.sessions[&id].cannot_escape(2.0));
            assert_eq!(waits, [dead != Some(1), dead != Some(2)]);
        }
    }

    /// The beat came while the curse was being stored.
    #[test]
    fn a_curse_that_takes_long_to_store_has_all_its_ticks() {
        let (world, player) = player();
        let mut stats = CharacterStats::new();
        stats.is_player_killer = true;
        let fellow = Fellow::new(2, "Bo", &stats);
        let setup = CharacterSetup::default();
        let played = Played::default();
        let bo = world.enter(0.0, fellow, setup, String::new(), stats.clone(), played);
        bo.set_age(0.0, 50);
        world.expire(0.0);
        let mut spell = spells().into_iter().find(|it| it.id == 5339).unwrap();
        spell.points = 2.0;
        // Bo's own, so that it doesn't matter who fights whom.
        let curse = Enchantment::curse(&spell, 2, 54.9);
        stats.enchantments.add(curse.clone());
        world.expire(5.0);
        let cast = cast(spell, 2);
        player.enchant_other(5.1, &cast, &stats, curse, String::new());
        // Something else is stored later, with the curse as it was.
        world.lock().set_stats(5.2, 2, &stats);
        let mut ticks = 0;
        for beat in 2..12 {
            let health = |world: &World| world.lock().sessions[&2].details.traits.vitals[0];
            let before = health(&world);
            world.lock().go_on_with_curses(f64::from(beat) * 5.0);
            ticks += before - health(&world);
            world.expire(f64::from(beat) * 5.0);
        }
        assert_eq!(ticks, 7);
    }

    /// Others can cast on someone again and again before the client is told.
    #[test]
    fn only_the_latest_cast_of_each_spell_waits_for_the_client() {
        let (world, _player) = player();
        let [weakness, magic_yield] = [3, 280].map(|id| {
            let mut spells = spells().into_iter();
            spells.find(|it| it.id == id).unwrap()
        });
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        let mut enchantments = Enchantments::default();
        let mut told = Vec::new();
        for (spell, caster) in [(&weakness, 2), (&magic_yield, 2), (&weakness, 3)] {
            let (new, _) = enchantments.add(Enchantment::cast(spell, caster, 0));
            session.tell_own(Fight::Enchanted(new.clone()));
            told.push(Fight::Enchanted(new));
        }
        assert_eq!(session.fights, told[1..]);
    }

    /// Whoever hears all of this at once has the last cast in the end, and nothing if that was
    /// dispelled too.
    #[test]
    fn dispels_wait_for_the_client_in_order_with_casts() {
        let (world, _player) = player();
        let weakness = spells().into_iter().find(|it| it.id == 3).unwrap();
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        let mut enchantments = Enchantments::default();
        let dispelled = Fight::Dispelled(vec![(3, 1)]);
        let mut begin = |caster| {
            let (new, _) = enchantments.add(Enchantment::cast(&weakness, caster, 0));
            assert_eq!(new.layer, 1);
            assert_eq!(enchantments.dispel(|_| true, None, || 0.0).len(), 1);
            Fight::Enchanted(new)
        };
        let [first, second] = [2, 3].map(&mut begin);
        session.tell_own(first.clone());
        session.tell_own(dispelled.clone());
        assert_eq!(session.fights, [first, dispelled.clone()]);
        // The client doesn't have to know the first one to hear that it's gone.
        session.tell_own(second.clone());
        assert_eq!(session.fights, [dispelled.clone(), second.clone()]);
        session.tell_own(dispelled.clone());
        assert_eq!(session.fights, [dispelled.clone(), second, dispelled]);
    }

    /// The skulker has 58 with a strength of 70 and a coordination of 90 in ACE World: 5, and
    /// a third of the sum. Its Magic Defense is 9.
    #[tokio::test]
    async fn spells_weaken_what_a_monster_can_do() {
        let store = MemoryStore::new().with_monsters(monsters().to_vec());
        let (world, _player) = player();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let [weakness, magic_yield] = [3, 280].map(|id| {
            let mut spells = spells().into_iter();
            spells.find(|it| it.id == id).unwrap()
        });
        let id = monsters()[0].id;
        let mut state = world.lock();
        let abilities = |state: &State, now| {
            let living = state.monsters.get(id).unwrap();
            let target = state.target(now, id, DamageType::FIRE).unwrap();
            (
                living.strength(now),
                living.attack(now),
                target.magic_defense,
            )
        };
        assert_eq!(abilities(&state, 0.0), (70, 58, 9));
        let living = state.monsters.get_mut(id).unwrap();
        assert_eq!(living.enchant(0.0, &weakness, 1), Standing::Alone);
        assert_eq!(living.enchant(0.0, &magic_yield, 1), Standing::Alone);
        assert_eq!(abilities(&state, 1.0), (60, 55, 0));
        assert_eq!(abilities(&state, 61.0), (70, 58, 9));
    }

    #[tokio::test]
    async fn spells_on_monsters_last_for_a_minute() {
        let store = MemoryStore::new().with_monsters(monsters().to_vec());
        let (world, _player) = player();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let [imperil, vulnerability] = [25, 21].map(|id| {
            let mut spells = spells().into_iter();
            spells.find(|it| it.id == id).unwrap()
        });
        let mut state = world.lock();
        let living = state.monsters.get_mut(monsters()[0].id).unwrap();
        let armor = |living: &Living, now| living.affected_by(now).armor();
        let fire = |living: &Living, now| living.affected_by(now).resistance(DamageType::FIRE, 1.0);
        assert_eq!((armor(living, 100.0), fire(living, 100.0)), (0.0, 1.0));
        assert_eq!(living.enchant(100.0, &imperil, 1), Standing::Alone);
        assert_eq!(living.enchant(100.5, &vulnerability, 1), Standing::Alone);
        assert_eq!((armor(living, 100.5), fire(living, 100.5)), (-20.0, 1.1));
        assert_eq!(armor(living, 159.9), -20.0);
        assert_eq!(living.enchant(110.0, &imperil, 1), Standing::Refreshes);
        assert_eq!((armor(living, 165.0), fire(living, 165.0)), (-20.0, 1.0));
        assert_eq!(armor(living, 170.0), 0.0);
        assert_eq!(armor(living, 0.0), 0.0, "someone set the clock back");
        assert_eq!(living.enchant(170.0, &imperil, 1), Standing::Alone);
        // Those that ran out aren't kept.
        assert_eq!(living.enchantments.spells().count(), 1);
    }
}
