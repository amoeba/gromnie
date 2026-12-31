//! How pets fight: they take the nearest monster, without waiting for their owner, and stay with it
//! until it's dead. Then they take the next one that's nearest. If there's none, they go back to
//! where they came into the world. All of that is as in the retail captures of January 2017. The rest
//! of a fight is that of monsters: see `foes` and `chases`.
//!
//! The server doesn't know where walls are. So pets only go where they and the monster are both
//! on the open ground around that monster's home, which it doesn't leave either. A pet that goes
//! from the ground of one monster to that of another remembers where, and goes back the same way.
//! Outdoors, they also fight whoever they can strike from where they stand, as monsters do.
//!
//! TODO: In retail, they also went where no monster lives, and up to 58 m away.

use std::sync::Arc;

use super::State;
use super::chases::{Course, ROUNDING};
use super::monsters::Living;
use crate::monsters::Monster;
use crate::movement::Position;

/// How far away the nearest monster can be, in meters. That's ACE's
/// (`VisualAwarenessRange_Default` in `Monster_Awareness.cs`), and in the captures, the farthest one
/// was 18.7 m away.
const AWARENESS: f32 = 18.0;
/// How often a pet that has nobody to fight looks for someone, in seconds.
const LOOKS_EVERY: f64 = 1.0;

/// How a pet got to where it fights.
#[derive(Clone, Debug, Default)]
pub(super) struct Trail {
    /// The latest is the last.
    legs: Vec<Leg>,
    /// When it looks for a monster again.
    looks_at: f64,
}

/// The part of the way on the ground of one monster.
#[derive(Clone, Debug)]
struct Leg {
    /// Where the pet came onto it. It's also on the ground of the leg before.
    from: Position,
    /// The monster at its home.
    ground: Arc<Monster>,
}

impl Trail {
    /// The monster on whose ground the pet is, at its home.
    pub(super) fn ground(&self) -> Option<&Arc<Monster>> {
        self.legs.last().map(|leg| &leg.ground)
    }

    /// The pet at `here`, which came into the world at `home`, goes on on this ground. Whatever
    /// part of the way is on it can be left out on the way back.
    fn step_onto(&mut self, ground: &Arc<Monster>, here: Position, home: Position) {
        if self.ground().is_some_and(|it| it.id == ground.id) {
            return;
        }
        let known = self.legs.iter().map(|leg| leg.from);
        let known = known
            .enumerate()
            .find(|(_, from)| ground.has_ground_at(from));
        let from = match known {
            Some((index, from)) => {
                self.legs.truncate(index);
                from
            }
            None if self.legs.is_empty() => home,
            None => here,
        };
        let ground = ground.clone();
        self.legs.push(Leg { from, ground });
    }

    /// Where to go from `here` to get back to `home`, in a straight line.
    fn way_back(&mut self, here: &Position, home: Position) -> Position {
        while let Some(Leg { from, ground }) = self.legs.last() {
            if !is_above(here, from) {
                // On a floor, it's as high as that.
                let floor = ground.floor.as_ref();
                return floor.map_or(*from, |floor| floor.put(*from));
            }
            self.legs.pop();
        }
        if is_above(here, &home) { *here } else { home }
    }
}

/// Whether one place is right above the other, or the same.
fn is_above(one: &Position, other: &Position) -> bool {
    let [x, y, _] = one.offset_to(other);
    x.hypot(y) < ROUNDING
}

impl Living {
    /// Where it goes if there's nobody to fight.
    pub(super) fn way_home(&mut self) -> Position {
        let home = self.placed.position;
        match &mut self.bond {
            Some(bond) => bond.trail.way_back(&self.monster.position, home),
            None => home,
        }
    }
}

impl State {
    /// Whether this pet can fight this monster where both are now. If the monster has a floor,
    /// there can be a wall between it and those who aren't on it.
    pub(super) fn may_fight_for_owner(&self, pet: u32, monster: u32) -> bool {
        let both = self.monsters.get(pet).zip(self.monsters.get(monster));
        both.is_some_and(|(pet, monster)| {
            let ground = &monster.placed;
            let places = [pet, monster].map(|it| it.monster.position);
            places.iter().all(|it| ground.has_ground_at(it))
                || ground.floor.is_none() && places[0].can_strike(&places[1])
        }) && self.may_attack(pet, monster).is_ok()
    }

    /// The nearest monster that this pet can fight. This looks at all monsters.
    fn nearest_to(&self, pet: u32) -> Option<u32> {
        let here = self.monsters.living(pet)?.position;
        let monsters = self.monsters.all().map(|it| &it.monster);
        let near = monsters.filter(|it| here.is_in_range(&it.position, AWARENESS));
        let near = near.filter(|it| self.may_fight_for_owner(pet, it.id));
        let near = near.map(|it| (here.distance(&it.position), it.id));
        let nearest = near.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        nearest.map(|(_, id)| id)
    }

    /// Whether this pet, which has nobody to fight, sees a monster. It only looks from time to
    /// time.
    pub(super) fn sees_monster(&mut self, pet: u32, now: f64) -> bool {
        let living = self.monsters.get_mut(pet);
        let Some(bond) = living.and_then(|it| it.bond.as_mut()) else {
            return false;
        };
        // If it's any further ahead, the clock was set back.
        let looks_at = bond.trail.looks_at;
        if looks_at > now && looks_at <= now + LOOKS_EVERY {
            return false;
        }
        bond.trail.looks_at = now + LOOKS_EVERY;
        self.nearest_to(pet).is_some()
    }

    /// Go on with the `last` monster, or with the nearest one if that's dead or out of reach. It
    /// swings at `at`, or runs there now.
    pub(super) fn fight_for_owner(&mut self, pet: u32, last: Option<u32>, at: f64, now: f64) {
        let last = last.filter(|last| self.may_fight_for_owner(pet, *last));
        let next = last.or_else(|| self.nearest_to(pet));
        let target = next.and_then(|id| self.monsters.get(id));
        let Some((target, there, ground)) =
            target.map(|it| (it.monster.id, it.monster.position, it.placed.clone()))
        else {
            self.go_home(pet, now);
            return;
        };
        let Some(living) = self.monsters.get_mut(pet) else {
            return;
        };
        let (here, home) = (living.monster.position, living.placed.position);
        // Else it only strikes from where it stands.
        if let Some(bond) = &mut living.bond
            && ground.has_ground_at(&here)
        {
            bond.trail.step_onto(&ground, here, home);
        }
        if here.can_strike(&there) {
            self.attack(pet, target, at);
            return;
        }
        let legs = living.monster.legs;
        let course = Course::After {
            target,
            at: there,
            stops_at: legs.stops_at,
        };
        self.set_out(pet, course, &there, legs.run_speed, now);
    }
}

#[cfg(test)]
mod tests {
    use super::super::foes::Stage;
    use super::super::pets::tests::{enter, placed, summon, world};
    use super::*;
    use crate::monsters::{MonsterRecord, TileRecord, temporary};
    use crate::stamps::Stamp;

    /// It has 42 health and gives 1,000 experience.
    fn drudge(north: f32) -> MonsterRecord {
        let [drudge, ..] = temporary();
        placed(drudge, north)
    }

    const FIRST_CORPSE: u32 = 0x6000_0000;

    /// Who did the damage decides about the corpse, one by one, as in ACE.
    #[tokio::test]
    async fn an_owner_gets_what_their_pet_earns() {
        const PET: usize = 0;
        // The damage in this order, who are fellows, what players 1 and 2 earn, who killed it, and
        // who may open the corpse
        type Case = (&'static [(usize, u32)], bool, [u64; 2], &'static str, u32);
        let cases: [Case; 8] = [
            (&[(PET, 42)], false, [1000, 0], "Player 1's Golem", 1),
            (
                &[(1, 20), (PET, 22)],
                false,
                [1000, 0],
                "Player 1's Golem",
                1,
            ),
            (&[(PET, 20), (1, 22)], false, [1000, 0], "Player 1", 1),
            // It's only rounded once.
            (
                &[(PET, 3), (1, 3), (2, 36)],
                false,
                [143, 857],
                "Player 2",
                2,
            ),
            (
                &[(PET, 14), (1, 13), (2, 15)],
                false,
                [643, 357],
                "Player 2",
                2,
            ),
            (&[(PET, 42)], true, [750, 750], "Player 1's Golem", 1),
            (&[(1, 21), (PET, 21)], true, [750, 750], "Player 1", 1),
            (&[(2, 21), (PET, 21)], true, [750, 750], "Player 2", 2),
        ];
        for (blows, are_fellows, expected, killer, looter) in cases {
            let drudge = drudge(10.0);
            let id = drudge.id;
            let world = world(vec![drudge]).await;
            let players = [1, 2].map(|id| enter(&world, id));
            let pet = summon(&world, &players[0]);
            let mut state = world.lock();
            state.fellowships.found(&[1, 2], are_fellows);
            for (by, damage) in blows {
                let by = if *by == PET { pet } else { *by as u32 };
                state.hurt_monster(0.0, by, id, *damage);
            }
            assert!(!state.monsters.is_alive(id));
            drop(state);
            let earned = [1, 2].map(|it| world.take_earned(it).own_experience());
            assert_eq!(earned, expected, "{blows:?} {are_fellows}");
            world.expire(3.0);
            let state = world.lock();
            let corpse = state.corpses.get(FIRST_CORPSE).unwrap();
            assert_eq!(corpse.killer.as_deref(), Some(killer), "{blows:?}");
            let may_loot = |player| state.corpses.may_loot(3.0, player, FIRST_CORPSE).is_ok();
            assert_eq!([1, 2].map(may_loot), [1, 2].map(|it| it == looter));
        }
    }

    /// What it did still counts for its owner, unless they're gone too.
    #[tokio::test]
    async fn a_pet_that_is_gone_still_earned_something() {
        for (is_owner_gone, expected) in [(false, [500, 500]), (true, [0, 500])] {
            let drudge = drudge(10.0);
            let id = drudge.id;
            let world = world(vec![drudge]).await;
            let mut players = [1, 2].map(|id| Some(enter(&world, id)));
            let owner = players[0].as_ref().unwrap();
            let pet = summon(&world, owner);
            world.lock().hurt_monster(0.0, pet, id, 21);
            owner.dismiss_pet();
            if is_owner_gone {
                players[0] = None;
                world.expire(0.1);
            }
            let mut state = world.lock();
            assert!(!state.monsters.has(pet));
            assert_eq!(state.sessions.contains_key(&1), !is_owner_gone);
            state.hurt_monster(0.2, 2, id, 21);
            drop(state);
            let earned = [1, 2].map(|it| world.take_earned(it).own_experience());
            assert_eq!(earned, expected);
            world.expire(3.0);
            let state = world.lock();
            let corpse = state.corpses.get(FIRST_CORPSE).unwrap();
            // It only takes the most damage to be first, and they did the same.
            assert_eq!(corpse.killer.as_deref(), Some("Player 2"));
        }
    }

    #[tokio::test]
    async fn a_kill_by_a_pet_counts_once_for_its_owner_and_their_fellows() {
        for is_by_both in [false, true] {
            let mut all = crate::monsters::all().into_iter();
            let mukkir = all.find(|it| !it.quests.is_empty()).unwrap();
            let mukkir = placed(mukkir, 10.0);
            let (id, quest) = (mukkir.id, mukkir.quests[0].quest.clone());
            let world = world(vec![mukkir]).await;
            let players = [1, 2, 3].map(|id| enter(&world, id));
            for player in &players {
                let stamp = Stamp {
                    times: 0,
                    stamped_at: 0.0,
                };
                player.set_quests([(quest.clone(), stamp)].into());
            }
            let pet = summon(&world, &players[0]);
            let mut state = world.lock();
            state.fellowships.found(&[1, 2], false);
            if is_by_both {
                state.hurt_monster(0.0, 1, id, 1);
            }
            state.hurt_monster(0.0, pet, id, u32::MAX);
            drop(state);
            let slain = [1, 2, 3].map(|it| world.take_earned(it).take_slain().len());
            assert_eq!(slain, [1, 1, 0], "{is_by_both}");
        }
    }

    /// The same with a circle that reaches this far, and another ID.
    fn in_circle(number: u32, north: f32, home_radius: f32) -> MonsterRecord {
        let drudge = drudge(north);
        MonsterRecord {
            id: drudge.id + number,
            home_radius,
            ..drudge
        }
    }

    fn at(north: f64) -> Position {
        Position::HOLTBURG.ahead(north, 0.0)
    }

    fn target(state: &State, id: u32) -> Option<u32> {
        match state.monsters.get(id)?.stage.as_ref()? {
            Stage::Walking(walk) => match walk.course {
                Course::After { target, .. } => Some(target),
                _ => None,
            },
            Stage::Swinging { target, .. } => Some(*target),
            _ => None,
        }
    }

    /// The pet is 3 m north.
    #[tokio::test]
    async fn both_have_to_be_on_the_ground_of_the_monster() {
        for (north, radius, expected) in [
            (12.0, 9.1, true),
            (12.0, 8.9, false),
            (-4.0, 7.1, true),
            (-4.0, 6.9, false),
        ] {
            let world = world(vec![in_circle(0, north, radius)]).await;
            let player = enter(&world, 1);
            let pet = summon(&world, &player);
            let mut state = world.lock();
            let id = drudge(0.0).id;
            assert_eq!(state.may_fight_for_owner(pet, id), expected, "{north}");
            assert_eq!(state.sees_monster(pet, 0.0), expected);
            // The monster can be led out of it, here to more than 4 m from the pet.
            Arc::make_mut(&mut state.monsters.get_mut(id).unwrap().monster).position =
                at(f64::from(north + radius) + 5.0);
            assert!(!state.may_fight_for_owner(pet, id));
        }
    }

    /// Else such a monster could hit the pet, which would never hit back. Many don't walk at all, such as
    /// the Mukkirs. The pet is 3 m north, and reaches 4 m.
    #[tokio::test]
    async fn a_pet_fights_whoever_it_can_strike_from_where_it_stands() {
        let mut all = crate::monsters::all().into_iter();
        let mukkir = all.find(|it| !it.quests.is_empty()).unwrap();
        assert!(mukkir.home_radius == 0.0 && mukkir.floor == 0);
        for (monster, expected) in [
            (placed(mukkir.clone(), 5.0), true),
            (placed(mukkir, 9.0), false),
            // It walks, but not as far as to the pet.
            (in_circle(0, 6.0, 2.0), true),
            (in_circle(0, 9.0, 2.0), false),
        ] {
            let monster = MonsterRecord {
                health: 1,
                melee_defense: 0,
                attacks: Vec::new(),
                spells: Vec::new(),
                ..monster
            };
            let id = monster.id;
            let world = world(vec![monster]).await;
            let player = enter(&world, 1);
            let pet = summon(&world, &player);
            let home = world.lock().place_of(pet).unwrap();
            for step in 1..150 {
                world.expire(f64::from(step) / 5.0);
                let here = world.lock().place_of(pet).unwrap();
                assert!(home.distance(&here) < 0.1, "{here:?}");
            }
            let state = world.lock();
            assert_eq!(!state.monsters.is_alive(id), expected);
            assert!(state.monsters.get(pet).unwrap().stage.is_none());
        }
    }

    /// There can be a wall in between.
    #[tokio::test]
    async fn a_pet_does_not_strike_monsters_on_floors_where_it_is_not() {
        for (south, expected) in [(2.0, true), (4.0, false)] {
            let tile = TileRecord {
                cell: 0x0107_0100,
                west: -8.0,
                south,
                east: 8.0,
                north: 12.0,
            };
            let drudge = MonsterRecord {
                cell: tile.cell,
                x: 0.0,
                y: 5.0,
                z: 0.0,
                home_radius: 0.0,
                floor: 1,
                tiles: vec![tile],
                ..drudge(0.0)
            };
            let id = drudge.id;
            let world = world(vec![drudge]).await;
            let player = enter(&world, 1);
            let place = Position::new(0x0107_0100, [0.0; 3], [1.0, 0.0, 0.0, 0.0]);
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.body.teleport(0.0, place.unwrap());
            session.body.finish_loading();
            drop(state);
            let pet = summon(&world, &player);
            assert_eq!(world.lock().may_fight_for_owner(pet, id), expected);
        }
    }

    #[tokio::test]
    async fn a_pet_stays_with_its_monster_until_that_is_dead() {
        let monsters = [9.0, 5.0, 12.0].into_iter().zip(0..);
        let monsters = monsters.map(|(north, number)| in_circle(number, north, 30.0));
        let world = world(monsters.collect()).await;
        let player = enter(&world, 1);
        let pet = summon(&world, &player);
        let [second, first, third] = [0, 1, 2].map(|it| drudge(0.0).id + it);
        let mut state = world.lock();
        state.fight_for_owner(pet, Some(third), 0.0, 0.0);
        assert_eq!(target(&state, pet), Some(third), "not the nearest one");
        for next in [first, second, third] {
            state.fight_for_owner(pet, None, 0.0, 0.0);
            assert_eq!(target(&state, pet), Some(next));
            state.hurt_monster(0.0, pet, next, u32::MAX);
            assert_eq!(state.chased(pet, next), None);
        }
        assert_eq!(state.nearest_to(pet), None);
    }

    /// 18 m from the pet, which is 3 m north
    #[tokio::test]
    async fn a_pet_does_not_see_monsters_that_are_far_away() {
        for (north, expected) in [(20.9, true), (21.1, false)] {
            let world = world(vec![in_circle(0, north, 50.0)]).await;
            let player = enter(&world, 1);
            let pet = summon(&world, &player);
            assert_eq!(world.lock().sees_monster(pet, 0.0), expected, "{north}");
        }
    }

    #[tokio::test]
    async fn a_pet_only_looks_around_once_a_second() {
        let world = world(vec![drudge(12.0)]).await;
        let player = enter(&world, 1);
        let pet = summon(&world, &player);
        let mut state = world.lock();
        let looks = [100.0, 100.9, 101.0, 101.5, 102.0].map(|now| state.sees_monster(pet, now));
        assert_eq!(looks, [true, false, true, false, true]);
        assert!(state.sees_monster(pet, 50.0), "the clock was set back");
        assert!(!state.sees_monster(drudge(0.0).id, 200.0), "that's no pet");
    }

    #[test]
    fn a_pet_goes_back_the_way_that_it_came() {
        // From 0 to 20 m north, and from 16 to 44 m
        let ground =
            |number, north, radius| Arc::new(in_circle(number, north, radius).monster().unwrap());
        let (near, far) = (ground(0, 10.0, 10.0), ground(1, 30.0, 14.0));
        let home = at(3.0);
        let mut trail = Trail::default();
        assert_eq!(trail.way_back(&home, home), home);
        trail.step_onto(&near, home, home);
        trail.step_onto(&near, at(12.0), home);
        assert_eq!(trail.way_back(&at(18.0), home), home);
        trail.step_onto(&far, at(18.0), home);
        assert_eq!(trail.ground().unwrap().id, far.id);
        assert_eq!(trail.way_back(&at(40.0), home), at(18.0));
        // From there on, it's on the ground of the first one again.
        let mut back = trail.clone();
        assert_eq!(back.way_back(&at(18.0), home), home);
        assert_eq!(back.ground().unwrap().id, near.id);
        assert_eq!(back.way_back(&home, home), home);
        assert!(back.ground().is_none());
        // Someone else is there meanwhile.
        trail.step_onto(&near, at(17.0), home);
        assert_eq!(trail.way_back(&at(17.0), home), home);
        assert_eq!(trail.legs.len(), 1);
    }

    /// The second one is only in reach from where it fights the first one.
    #[tokio::test]
    async fn a_pet_never_leaves_the_circles() {
        let mut monsters = [in_circle(0, 12.0, 9.1), in_circle(1, 12.0, 10.8)];
        monsters[1].x += 10.0;
        for monster in &mut monsters {
            (monster.health, monster.attacks) = (1, Vec::new());
            monster.melee_defense = 0;
        }
        let world = world(monsters.to_vec()).await;
        let player = enter(&world, 1);
        let pet = summon(&world, &player);
        let homes = monsters.map(|it| it.monster().unwrap());
        let home = world.lock().place_of(pet).unwrap();
        let mut farthest: f64 = 0.0;
        for step in 1..190 {
            world.expire(f64::from(step) / 5.0);
            let here = world.lock().place_of(pet).unwrap();
            assert!(homes.iter().any(|it| it.has_ground_at(&here)), "{here:?}");
            farthest = farthest.max(home.distance(&here));
        }
        let state = world.lock();
        assert!(homes.iter().all(|it| !state.monsters.is_alive(it.id)));
        assert!(farthest > 11.0, "{farthest}");
        let pet = state.monsters.get(pet).unwrap();
        assert!(home.distance(&pet.monster.position) < 0.1);
        assert!(!pet.is_roused && pet.stage.is_none());
    }

    #[tokio::test]
    async fn pets_and_monsters_can_attack_each_other() {
        let world = world(vec![drudge(6.0)]).await;
        let id = drudge(0.0).id;
        let players = [1, 2].map(|it| enter(&world, it));
        let pet = summon(&world, &players[0]);
        let may =
            |state: &State| [(pet, id), (id, pet)].map(|it| state.may_attack(it.0, it.1).is_ok());
        let mut state = world.lock();
        assert_eq!(may(&state), [true; 2]);
        assert!(state.foes().any(|it| it.id == pet));
        state.leave_pet_behind(1);
        assert_eq!(may(&state), [false; 2]);
        assert!(!state.foes().any(|it| it.id == pet));
        drop(state);
        let pet = summon(&world, &players[1]);
        let mut state = world.lock();
        state.hurt_monster(0.0, id, pet, u32::MAX);
        assert_eq!(
            [state.may_attack(pet, id), state.may_attack(id, pet)].map(|it| it.is_ok()),
            [false; 2]
        );
        assert!(!state.foes().any(|it| it.id == pet));
        assert!(state.corpses.get(FIRST_CORPSE).is_none());
    }

    /// Nobody else's does, and the monster has none.
    #[tokio::test]
    async fn the_connection_of_its_owner_wakes_up_for_a_bolt_at_a_pet() {
        let [_, _, mut golem, ..] = temporary();
        golem.spells.retain(|it| it.spell == 64);
        golem.spells[0].chance = 1.0;
        let golem = placed(golem, 14.0);
        let world = world(vec![golem]).await;
        let players = [1, 2].map(|id| enter(&world, id));
        summon(&world, &players[0]);
        for id in [1, 2] {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&id).unwrap();
            session.body.jump_from(at(-60.0), 0.0);
        }
        let mut wakes = 0;
        for step in 1..100 {
            let now = f64::from(step) / 5.0;
            world.expire(now);
            wakes += u32::from(players[0].next_hit(now).is_some());
            assert_eq!(players[1].next_hit(now), None);
        }
        assert!(wakes > 0);
    }

    /// Clients know nothing about it, and the server neither.
    #[tokio::test]
    async fn the_gestures_of_a_pet_that_is_gone_are_forgotten() {
        let drudge = MonsterRecord {
            health: 100_000,
            ..drudge(5.0)
        };
        let id = drudge.id;
        let world = world(vec![drudge]).await;
        let mut player = enter(&world, 1);
        let pet = summon(&world, &player);
        for step in 0..50 {
            let now = f64::from(step) / 5.0;
            world.expire(now);
            player.look(now);
        }
        assert!(player.seen_gestures.contains_key(&pet));
        player.dismiss_pet();
        player.look(10.0);
        assert!(!player.seen_gestures.contains_key(&pet));
        assert!(player.seen_gestures.contains_key(&id));
    }

    /// The floors of monsters can be a bit lower or higher than where players stand. The middle one in
    /// the Cave of Alabree is 1.5 cm lower.
    #[tokio::test]
    async fn a_pet_comes_home_on_a_floor_at_another_height() {
        for height in [0.015, -0.015, 1.0] {
            let tile = TileRecord {
                cell: 0x0107_0100,
                west: -8.0,
                south: -8.0,
                east: 8.0,
                north: 8.0,
            };
            let drudge = MonsterRecord {
                cell: tile.cell,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                home_radius: 0.0,
                floor: 1,
                tiles: vec![tile],
                health: 1,
                melee_defense: 0,
                attacks: Vec::new(),
                ..drudge(0.0)
            };
            let id = drudge.id;
            let world = world(vec![drudge]).await;
            let player = enter(&world, 1);
            let place = Position::new(0x0107_0100, [3.0, -6.0, height], [1.0, 0.0, 0.0, 0.0]);
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.body.teleport(0.0, place.unwrap());
            session.body.finish_loading();
            drop(state);
            let pet = summon(&world, &player);
            let home = world.lock().place_of(pet).unwrap();
            let mut farthest: f64 = 0.0;
            for step in 1..150 {
                world.expire(f64::from(step) / 5.0);
                farthest = farthest.max(home.distance(&world.lock().place_of(pet).unwrap()));
            }
            let state = world.lock();
            assert!(farthest > 1.5 && !state.monsters.is_alive(id), "{farthest}");
            let pet = state.monsters.get(pet).unwrap();
            let [x, y, _] = home.offset_to(&pet.monster.position);
            assert!(x.hypot(y) < 0.1);
            assert!(!pet.is_roused && pet.stage.is_none(), "{height}");
            // Nothing of the way is left for the next fight.
            assert!(pet.bond.as_ref().unwrap().trail.ground().is_none());
        }
    }
}
