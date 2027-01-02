//! The curses of Void Magic, which take health again and again while they last.
//!
//! What's from the retail captures of January 2017:
//! - All curses on someone take health at once, on the same beat of about 5 seconds on which health
//!   comes back.
//! - The last tick is the first one at or after the end of the curse: 644 of 659 times.
//! - They go on while their target logs off: 4 ticks in 3 logoffs, up to 5.0 seconds after someone
//!   asked for it.
//! - Curses go on when their caster is gone, 224 of 224 times. ACE stops them.
//! - Players read how much they lost, but neither whose curse it was, nor what theirs did to others.
//! - Players take half from other players, whatever their strength and endurance are.
//!
//! The rest is ACE's (`ApplyDamageTick` in `EnchantmentManager.cs`).

use std::collections::BTreeMap;

use super::examine::roll;
use super::fights::Fight;
use super::healing::HEALTH;
use super::{Session, State};
use crate::cloaks::Harm;
use crate::combat::NETHER;
use crate::killers::KillerStatus;
use crate::spells::HEALTH_DOWN_VOID;
use crate::store::{FIRST_CHARACTER_ID, LAST_CHARACTER_ID};

/// A tick of all curses on someone.
struct Tick {
    target: u32,
    /// Who cast them, and how much health each takes.
    curses: Vec<(u32, f32)>,
}

/// How the seen effect of a tick is: 1.0 in all captures.
const INTENSITY: f32 = 1.0;
/// How soon to look again for a beat that's due, but hasn't come yet, in seconds.
const SOON: f64 = 0.05;
const BEAT: f64 = crate::regeneration::BEAT;

impl Session {
    /// How long the character had been played at its last beat, in seconds.
    pub(super) fn last_beat(&self, now: f64) -> Option<f64> {
        let age = self.details.exact_age(now)?;
        Some(age - (now - self.regeneration.last()?))
    }

    /// How many seconds are left until the last tick of a curse that ends at this age.
    pub(super) fn time_until_curse_ends(&self, now: f64, end: f64) -> Option<f64> {
        let age = self.details.exact_age(now)?;
        let last = self.last_beat(now).unwrap_or(age);
        if end <= last {
            return Some(0.0);
        }
        let beats = ((end - last) / BEAT).ceil();
        Some((last + beats * BEAT - age).max(SOON))
    }

    /// The curses that take health at a beat after which the character has been played for `age`
    /// seconds.
    fn curses(&self, id: u32, age: f64) -> Vec<(u32, f32)> {
        let mut curses = self.details.stats.enchantments.curses(age);
        // As in ACE, those of other players do nothing to someone who isn't a killer anymore.
        let is_harmless = self.avatar.killer_status == KillerStatus::Harmless;
        let players = FIRST_CHARACTER_ID..=LAST_CHARACTER_ID;
        curses.retain(|(by, _)| *by == id || !is_harmless || !players.contains(by));
        let share = self.resistance(NETHER);
        for (_, points) in &mut curses {
            *points *= share;
        }
        curses
    }
}

impl State {
    /// Do what the curses on all players and monsters do at the beats that are due.
    pub(super) fn go_on_with_curses(&mut self, now: f64) {
        let mut ticks = Vec::new();
        for (id, session) in &self.sessions {
            let enchantments = &session.details.stats.enchantments;
            if enchantments.next_curse_end().is_none() {
                continue;
            }
            let Some(age) = session.details.exact_age(now) else {
                continue;
            };
            // Beats at which the character wasn't played, as the clock jumped, don't count.
            let uncounted = session.details.uncounted(now);
            // Whoever logs off takes them until they're gone.
            let until = session.leaves_at.unwrap_or(now);
            for beat in session.regeneration.due(now).take_while(|at| *at <= until) {
                let then = age + uncounted - (now - beat);
                if then > age {
                    break;
                }
                let curses = session.curses(*id, then);
                ticks.push(Tick {
                    target: *id,
                    curses,
                });
            }
        }
        for living in self.monsters.all_mut().filter(|it| it.is_alive()) {
            if living.enchantments.next_curse_end().is_none() {
                continue;
            }
            let share = living.monster.protection(NETHER).resistance;
            let mut last = None;
            for beat in living.regeneration.due(now) {
                let mut curses = living.enchantments.curses(beat);
                for (_, points) in &mut curses {
                    *points *= share;
                }
                ticks.push(Tick {
                    target: living.monster.id,
                    curses,
                });
                last = Some(beat);
            }
            if let Some(last) = last {
                living.enchantments.expire_by(last as u32, last);
            }
        }
        for tick in ticks.into_iter().filter(|it| !it.curses.is_empty()) {
            self.tick(now, tick);
        }
    }

    fn tick(&mut self, now: f64, tick: Tick) {
        let Tick { target, mut curses } = tick;
        let is_player = self.sessions.contains_key(&target);
        let is_falling = self.sessions.get(&target).is_some_and(Session::is_falling);
        if is_falling || self.is_shielded(target) {
            return;
        }
        let Some(there) = self.place_of(target) else {
            return;
        };
        if is_player {
            self.soften_tick(roll(), target, &mut curses);
        }
        // Everyone's share is a whole number, and they add up to what the target loses.
        let mut whole = 0.0;
        let shares = curses.into_iter().map(|(by, points)| {
            let before = f32::round(whole);
            whole += points;
            (by, (whole.round() - before) as u32)
        });
        let shares: Vec<(u32, u32)> = shares.collect();
        if is_player {
            self.take_from_player(now, target, &shares);
        } else {
            if !self.monsters.is_alive(target) {
                return;
            }
            for (by, points) in shares {
                // In the captures, 51 of 53 players read nothing when their curse killed a monster.
                self.hurt_monster(now, by, target, points);
            }
        }
        let seen = Fight::Effect {
            on: target,
            script: HEALTH_DOWN_VOID as i32,
            speed: INTENSITY,
        };
        self.show_fight(&there, None, &seen);
    }

    /// The cloak of a player may take something from a tick.
    fn soften_tick(&mut self, roll: f64, target: u32, curses: &mut [(u32, f32)]) {
        let Some(session) = self.sessions.get(&target) else {
            return;
        };
        let total: f32 = curses.iter().map(|(_, points)| points).sum();
        let whole = (total / session.resistance(NETHER)).round() as u32;
        // TODO: No capture shows how much that is if only some of the curses are those of players.
        // Here, it's as much as if all were.
        let players = FIRST_CHARACTER_ID..=LAST_CHARACTER_ID;
        let by_player = curses.iter().find(|(by, _)| players.contains(by));
        let Some((by, _)) = by_player.or(curses.first()) else {
            return;
        };
        let left = self.soften_curses(roll, *by, target, (total.round() as u32, whole));
        if left < whole {
            for (_, points) in curses {
                *points = *points * left as f32 / whole as f32;
            }
        }
    }

    fn take_from_player(&mut self, now: f64, target: u32, shares: &[(u32, u32)]) {
        let total = shares.iter().map(|(_, points)| *points).sum();
        let Some(session) = self.sessions.get_mut(&target) else {
            return;
        };
        let cast = session.details.stats.enchantments.cast();
        let names = cast.iter().filter(|it| it.change.is_curse());
        let names = names.filter_map(|it| Some((it.caster, it.caster_name.clone()?)));
        let names: BTreeMap<u32, String> = names.collect();
        let mut left = session.details.traits.vitals[HEALTH];
        for (by, points) in shares {
            let taken = left.min(*points);
            left -= taken;
            let is_player = (FIRST_CHARACTER_ID..=LAST_CHARACTER_ID).contains(by);
            if *by != target && is_player {
                session.harm.add(*by, taken);
                if let Some(name) = names.get(by) {
                    session.attackers.insert(*by, name.clone());
                }
            }
        }
        let text = format!("You receive {total} points of periodic nether damage.");
        let hurt = self.hurt_with_curses(now, target, total, text.clone());
        if hurt.is_fatal {
            return;
        }
        if let Some(session) = self.sessions.get_mut(&target) {
            let health = session.details.traits.vitals[HEALTH];
            session.tell_own(Fight::OwnVital(HEALTH, health));
        }
        self.tell_target(target, text);
        self.weave(Harm::Curse, target, total);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::DamageType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::enchantments::Enchantment;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::{CHEVRON_CLOAK, PLAIN_CLOAK};
    use crate::spells::{SpellRecord, temporary as spells};
    use crate::stamps::Stamp;
    use crate::store::{MemoryStore, Played};
    use crate::world::player_deaths::Life;
    use crate::world::{Presence, World};

    const ARI: u32 = FIRST_CHARACTER_ID;
    const BO: u32 = ARI + 1;

    fn destructive() -> SpellRecord {
        spells().into_iter().find(|it| it.id == 5339).unwrap()
    }

    /// Bo's curse with just so many points, at this age of its target.
    fn curse_with(points: f32, age: f64) -> Enchantment {
        let mut curse = Enchantment::curse(&destructive(), BO, age);
        curse.change.points = points;
        curse
    }

    /// Two Player Killers.
    fn killers(world: &Arc<World>) -> [Presence; 2] {
        [(ARI, "Ari"), (BO, "Bo")].map(|(id, name)| {
            let mut stats = CharacterStats::new();
            stats.is_player_killer = true;
            let fellow = Fellow::new(id, name, &stats);
            let setup = CharacterSetup::default();
            let played = Played::default();
            let player = world.enter(0.0, fellow, setup, name.into(), stats, played);
            player.set_age(0.0, 50);
            player
        })
    }

    /// Ari has a curse that Bo cast, which takes this much, and this much health.
    fn cursed(points: f32, health: u32) -> (Arc<World>, [Presence; 2]) {
        let world = Arc::new(World::new());
        let players = killers(&world);
        world.expire(0.0);
        let mut state = world.lock();
        let ari = state.sessions.get_mut(&ARI).unwrap();
        let curse = Enchantment {
            caster_name: Some("Bo".into()),
            ..curse_with(points, 52.5)
        };
        ari.details.stats.enchantments.add(curse);
        ari.details.traits.vitals[HEALTH] = health;
        ari.details.traits.max_vitals[HEALTH] = 100_000;
        drop(state);
        (world, players)
    }

    fn health(world: &World) -> u32 {
        world.lock().sessions[&ARI].details.traits.vitals[HEALTH]
    }

    /// How much health a tick takes, without what comes back meanwhile.
    fn lost(world: &World, now: f64) -> u32 {
        let before = health(world);
        world.lock().go_on_with_curses(now);
        before - health(world)
    }

    /// 1,000 points make 125% more damage of 8 points each: then it's half.
    #[test]
    fn a_tick_takes_half_from_players_and_more_the_stronger_the_curses_are() {
        let (world, _players) = cursed(1000.0, 50_000);
        assert_eq!(lost(&world, 4.9), 0);
        assert_eq!(lost(&world, 5.0), 1125);
    }

    /// This tick is from the captures: the player was told of 261 down to 61, and of 31.
    #[test]
    fn a_cloak_takes_from_a_tick_what_it_would_be_without_resistance() {
        let (world, players) = cursed(0.0, 50_000);
        players[0].wear_cloak(PLAIN_CLOAK, 5);
        let mut state = world.lock();
        let mut curses = [(7, 130.5)];
        state.soften_tick(0.9, ARI, &mut curses);
        assert_eq!(curses, [(7, 130.5)]);
        state.soften_tick(0.0, ARI, &mut curses);
        assert_eq!(curses, [(7, 30.5)]);
        // Between players, it's 100.
        let mut curses = [(7, 30.5), (BO, 100.0)];
        state.soften_tick(0.0, ARI, &mut curses);
        let total: f32 = curses.iter().map(|it| it.1).sum();
        assert!((total - 80.5).abs() < 1e-4, "{total}");
    }

    #[test]
    fn a_tick_that_kills_does_not_set_off_the_spell_of_a_cloak() {
        let (world, players) = cursed(1000.0, 1000);
        players[0].wear_cloak(CHEVRON_CLOAK, 5);
        for beat in 1..200 {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&ARI).unwrap();
            session.life = Life::Mortal;
            session.details.traits.max_vitals[HEALTH] = 1000;
            session.details.traits.vitals[HEALTH] = 900;
            state.take_from_player(f64::from(beat), ARI, &[(BO, 900)]);
            drop(state);
            assert_eq!(players[0].take_woven(), None);
        }
    }

    #[test]
    fn a_tick_can_have_a_cloak_cast_its_spell() {
        let (world, players) = cursed(1000.0, 50_000_000);
        players[0].wear_cloak(CHEVRON_CLOAK, 5);
        let casts = (1..5000).any(|beat| {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&ARI).unwrap();
            session.details.traits.max_vitals[HEALTH] = 1000;
            state.take_from_player(f64::from(beat), ARI, &[(BO, 900)]);
            drop(state);
            players[0].take_woven() == Some(5753)
        });
        assert!(casts);
    }

    #[test]
    fn the_curses_on_someone_make_every_hit_worse() {
        let (world, _players) = cursed(80.0, 50_000);
        let state = world.lock();
        let resistance = |id| state.target(0.0, id, DamageType::FIRE).unwrap().resistance;
        let more = resistance(ARI) / resistance(BO);
        assert!((more - 1.1).abs() < 1e-5, "{more}");
    }

    /// Nothing hurts someone in the name of a player who can't hurt them anymore. That's ACE's.
    #[test]
    fn curses_of_players_leave_those_alone_who_are_no_killers_anymore() {
        let (world, _players) = cursed(100.0, 50_000);
        let status = |status| {
            let mut state = world.lock();
            state.sessions.get_mut(&ARI).unwrap().avatar.killer_status = status;
        };
        status(KillerStatus::Harmless);
        assert_eq!(lost(&world, 5.0), 0);
        status(KillerStatus::Killer);
        assert_ne!(lost(&world, 5.0), 0);
    }

    /// As in ACE, they go on while the client still loads the other place.
    #[test]
    fn curses_go_on_after_a_teleport() {
        let (world, _players) = cursed(100.0, 50_000);
        let mut state = world.lock();
        let there = state.sessions[&ARI].body.position().ahead(50.0, 0.0);
        state.teleport(1.0, ARI, there);
        drop(state);
        assert_ne!(lost(&world, 5.0), 0);
    }

    /// As in ACE, that goes for ticks as for attacks.
    #[test]
    fn the_lifestone_protects_from_curses() {
        let (world, _players) = cursed(100.0, 50_000);
        let live = |life| world.lock().sessions.get_mut(&ARI).unwrap().life = life;
        live(Life::Protected(60.0));
        assert_eq!(lost(&world, 5.0), 0);
        live(Life::Mortal);
        assert_ne!(lost(&world, 5.0), 0);
    }

    /// Then the lifestone protects them, and the curse is gone.
    #[test]
    fn a_death_ends_curses() {
        let (world, _players) = cursed(100.0, 3);
        assert_eq!(lost(&world, 5.0), 3);
        let has_curse = |world: &World| {
            let state = world.lock();
            let enchantments = &state.sessions[&ARI].details.stats.enchantments;
            enchantments.next_curse_end().is_some()
        };
        assert!(!has_curse(&world));
        world.expire(6.2);
        assert_eq!(lost(&world, 10.0), 0);
    }

    /// The same for someone who stands frozen after a fight.
    #[test]
    fn a_death_ends_curses_while_someone_logs_off() {
        let (world, [ari, _bo]) = cursed(100.0, 3);
        world.lock().sessions.get_mut(&ARI).unwrap().fought_at = Some(0.0);
        assert!(ari.log_off(0.0).unwrap().is_delayed);
        assert_eq!(lost(&world, 5.0), 3);
        let state = world.lock();
        let enchantments = &state.sessions[&ARI].details.stats.enchantments;
        assert_eq!(enchantments.next_curse_end(), None);
    }

    /// Whoever cast the curse killed them, even after they left.
    #[test]
    fn a_curse_kills_in_the_name_of_its_caster() {
        for has_left in [false, true] {
            let (world, players) = cursed(1000.0, 200);
            if has_left {
                players[1].log_off(0.0);
                world.lock().sessions.remove(&BO);
            }
            assert_eq!(lost(&world, 5.0), 200);
            let state = world.lock();
            assert_eq!(state.deaths[&ARI].looter, Some(BO), "{has_left}");
            assert_eq!(state.deaths[&ARI].killer, "Bo", "{has_left}");
            assert!(state.sessions[&ARI].details.stats.respite_until.is_some());
        }
    }

    /// As in ACE, the curse goes on until its target is gone, and so there's less of it left when
    /// they come back.
    #[test]
    fn logging_off_does_not_give_a_curse_more_ticks() {
        // With 20 seconds more after a fight
        does_not_give_more_ticks(None, 1);
        does_not_give_more_ticks(Some(0.0), 5);
    }

    fn does_not_give_more_ticks(fought_at: Option<f64>, expected: usize) {
        let (world, [ari, _bo]) = cursed(100.0, 50_000);
        let stats = {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&ARI).unwrap();
            session.fought_at = fought_at;
            session.details.stats.clone()
        };
        let ticks = |from: u32| {
            let times = (from + 1..=from + 8).map(|beat| f64::from(beat) * 5.0);
            times
                .filter(|now| {
                    let had = world.lock().sessions.contains_key(&ARI);
                    let is_hurt = had && lost(&world, *now) > 0;
                    world.expire(*now);
                    is_hurt
                })
                .count()
        };
        let is_delayed = ari.log_off(0.0).unwrap().is_delayed;
        assert_eq!(is_delayed, fought_at.is_some());
        let while_leaving = ticks(0);
        assert_eq!(while_leaving, expected);
        assert!(!world.has(ARI));

        let left = world.take_played(ARI, 40.0);
        let stored = Played::for_seconds(50 + left.seconds);
        let fellow = Fellow::new(ARI, "Ari", &stats);
        let setup = CharacterSetup::default();
        let ari = world.enter(40.0, fellow, setup, "Ari".into(), stats, stored);
        ari.set_age(40.0, stored.seconds);
        let mut state = world.lock();
        let session = state.sessions.get_mut(&ARI).unwrap();
        session.details.traits.vitals[HEALTH] = 50_000;
        session.details.traits.max_vitals[HEALTH] = 100_000;
        drop(state);
        world.expire(40.0);
        assert_eq!(while_leaving + ticks(8), 7);
    }

    /// Hosts can be late, and then the curse still takes health until the target is gone.
    #[test]
    fn no_tick_is_lost_while_someone_logs_off() {
        let one = lost(&cursed(100.0, 50_000).0, 5.0);
        let lost = |fought_at, go_on: fn(&World)| {
            let (world, [ari, _bo]) = cursed(100.0, 50_000);
            world.lock().sessions.get_mut(&ARI).unwrap().fought_at = fought_at;
            let is_delayed = ari.log_off(0.0).unwrap().is_delayed;
            assert_eq!(is_delayed, fought_at.is_some());
            let before = health(&world);
            go_on(&world);
            before - health(&world)
        };
        // They leave on a beat: at 25, or at 5 without a fight.
        let fight = Some(0.0);
        assert_eq!(lost(fight, |world| world.expire(24.99)), 4 * one);
        let late: [fn(&World); 2] = [
            |world| world.lock().regenerate(60.0),
            |world| world.lock().regenerate_the_leaving(60.0),
        ];
        for go_on in late {
            assert_eq!(lost(fight, go_on), 5 * one);
            assert_eq!(lost(None, go_on), one);
        }
    }

    /// It gets 7 ticks as always, but none from a beat that was due before it was cast.
    #[test]
    fn a_beat_from_before_the_curse_does_nothing() {
        let (world, _players) = cursed(100.0, 50_000);
        let one = lost(&world, 5.0);
        let (world, _players) = cursed(100.0, 50_000);
        let mut state = world.lock();
        let ari = state.sessions.get_mut(&ARI).unwrap();
        // The beat at 5 seconds hasn't been looked at yet.
        ari.details.stats.enchantments.add(curse_with(100.0, 55.1));
        drop(state);
        assert_eq!(lost(&world, 5.1), 0);
        assert_eq!(lost(&world, 100.0), 7 * one);
    }

    /// The curse has 32.5 seconds left.
    #[test]
    fn a_clock_that_jumps_gives_a_curse_no_more_ticks() {
        for (seconds, ticks) in [(12.0, 2), (100.0, 7), (3600.0, 7), (1e6, 7)] {
            let (world, _players) = cursed(100.0, 50_000);
            let one = lost(&cursed(100.0, 50_000).0, 5.0);
            assert_eq!(lost(&world, seconds), ticks * one, "{seconds}");
        }
        // It doesn't matter whether the client is heard first.
        let left = [false, true].map(|client_is_first| {
            let (world, [ari, bo]) = cursed(100.0, 50_000);
            world.lock().sessions.get_mut(&BO).unwrap().fought_at = Some(0.0);
            bo.log_off(24.0).unwrap(); // Frozen until 44
            world.expire(25.0);
            if client_is_first {
                ari.count_time(3600.0);
            }
            world.expire(3600.0);
            health(&world)
        });
        assert_eq!(left[0], left[1]);
    }

    /// Only casting it counts, as in ACE.
    #[test]
    fn a_tick_is_no_fight() {
        let (world, _players) = cursed(100.0, 50_000);
        assert_ne!(lost(&world, 5.0), 0);
        let state = world.lock();
        assert_eq!(state.sessions[&ARI].fought_at, None);
        assert_eq!(state.sessions[&BO].fought_at, None);
    }

    /// It's as any other kill to quests, contracts and experience.
    #[tokio::test]
    async fn a_monster_that_a_curse_kills_counts() {
        let mut all = crate::monsters::all().into_iter();
        let mukkir = all.find(|it| !it.quests.is_empty()).unwrap();
        let (id, quest) = (mukkir.id, mukkir.quests[0].quest.clone());
        let world = Arc::new(World::new());
        world.load_npcs(&MemoryStore::new()).await.unwrap();
        let store = MemoryStore::new().with_monsters(vec![mukkir]);
        world.load_monsters(&store).await.unwrap();
        let players = killers(&world);
        let stamp = Stamp {
            times: 0,
            stamped_at: 0.0,
        };
        players[1].set_quests([(quest.clone(), stamp)].into());
        let mut state = world.lock();
        let living = state.monsters.get_mut(id).unwrap();
        living.enchant(0.5, &destructive(), BO);
        living.health = 8;
        state.go_on_with_curses(5.5);
        assert!(!state.monsters.is_alive(id));
        drop(state);
        let mut earned = world.take_earned(BO);
        assert!(earned.own_experience() > 0);
        assert_eq!(earned.take_slain()[0].name, quest);
    }

    /// Hosts can be late, and then several ticks are due.
    #[tokio::test]
    async fn no_tick_is_lost() {
        let [mut drudge, ..] = crate::monsters::temporary();
        drudge.health = 1000;
        let id = drudge.id;
        let world = Arc::new(World::new());
        let store = MemoryStore::new().with_monsters(vec![drudge]);
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut state = world.lock();
        let living = state.monsters.get_mut(id).unwrap();
        living.enchant(0.5, &destructive(), BO);
        state.go_on_with_curses(100.0);
        assert_eq!(state.monsters.health(id), Some((1000 - 56, 1000)));
        assert!(
            state
                .monsters
                .get(id)
                .unwrap()
                .enchantments
                .cast()
                .is_empty()
        );
    }
}
