//! What monsters do while they're calm: gestures, turns and short walks, as in retail.
//!
//! It only happens where a player can see it. For all other monsters, there's one look at
//! the clock each time, and one at where the players are every few seconds.

use std::sync::Arc;

use super::State;
use super::examine::roll;
use super::fights::{Fight, is_due};
use super::monsters::Living;
use crate::monsters::Idle;
use crate::movement::Position;

/// How much more or less than `Monster::idles_every` it takes until a monster does something
/// else, in seconds. Between what chickens did in the captures, it was mostly from 4 to 6,
/// and for The Chicken from 9 to 11.
const SPREAD: f64 = 1.0;

impl Living {
    /// Whether it's calm, and it's time for it to do something.
    fn is_bored(&self, now: f64) -> bool {
        is_due(self.idles_at, now)
            && self.monster.can_idle()
            && self.stage.is_none()
            && self.is_alive()
    }
}

impl State {
    /// Have calm monsters do something from time to time.
    pub(super) fn pass_time(&mut self, now: f64) {
        let mut bored: Vec<(u32, Position)> = Vec::new();
        for living in self.monsters.all_mut().filter(|it| it.is_bored(now)) {
            let spread = (2.0 * roll() - 1.0) * SPREAD;
            living.idles_at = now + living.monster.idles_every + spread;
            bored.push((living.monster.id, living.monster.position));
        }
        for (id, here) in bored {
            let mut players = self.sessions.values();
            if players.any(|it| it.body.position().can_see(&here, true)) {
                self.do_something(id, now);
            }
        }
    }

    fn do_something(&mut self, id: u32, now: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let Some(idle) = living.monster.idle(roll()).cloned() else {
            return;
        };
        let here = living.monster.position;
        let fight = match idle {
            Idle::Gesture(command) => {
                let state = living.moves(false);
                Fight::Gesture {
                    monster: id,
                    state,
                    command,
                }
            }
            Idle::Turn(degrees) => {
                Arc::make_mut(&mut living.monster).position = here.heading_to(degrees);
                let state = living.moves(false);
                Fight::Turned {
                    monster: id,
                    state,
                    degrees,
                }
            }
            Idle::Move(offset) => {
                let to = living.placed.position.beside(offset.map(f64::from), 0.0);
                if living.may_go_to(&to) {
                    self.stroll(id, &to, now);
                }
                return;
            }
            Idle::Cross(offset) => {
                self.cross(id, offset.map(f64::from), now);
                return;
            }
        };
        self.show_fight(&here, None, &fight);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{IdleRecord, MonsterRecord, temporary};
    use crate::store::{MemoryStore, Played};
    use crate::world::chases::{Course, STROLL_SPEED};
    use crate::world::foes::Stage;
    use crate::world::{Presence, World};

    /// A drudge that does nothing but take walks toward a point 5 m to the east. It lives
    /// this far north of where players enter.
    async fn world(north: f32) -> (Arc<World>, u32) {
        world_with(north, |_| {}).await
    }

    async fn world_with(north: f32, change: impl Fn(&mut MonsterRecord)) -> (Arc<World>, u32) {
        let [drudge, ..] = temporary();
        let [x, y, z] = Position::HOLTBURG.origin;
        let mut drudge = MonsterRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y: y + north,
            z,
            qw: 1.0,
            qz: 0.0,
            idles: vec![IdleRecord {
                kind: 6,
                chance: 1.0,
                x: 5.0,
                ..IdleRecord::default()
            }],
            ..drudge
        };
        change(&mut drudge);
        let id = drudge.id;
        let store = MemoryStore::new().with_monsters(vec![drudge]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        (world, id)
    }

    fn enter(world: &Arc<World>, now: f64) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Player 1", &stats);
        let setup = CharacterSetup::default();
        let mut player = world.enter(now, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(now);
        player.look(now);
        player
    }

    /// Let 10 seconds pass. Returns how far it got from where it was.
    fn pass(world: &World, id: u32, from: f64) -> f64 {
        let position = |state: &State| state.monsters.get(id).unwrap().monster.position;
        let before = position(&world.lock());
        let far = (1..=50).map(|step| {
            world.expire(from + f64::from(step) * 0.2);
            position(&world.lock()).distance(&before)
        });
        far.fold(0.0, f64::max)
    }

    #[tokio::test]
    async fn monsters_only_pass_the_time_where_someone_sees_them() {
        // The player is too far away for it to notice, but sees it.
        let (world, id) = world(11.0).await;
        assert_eq!(pass(&world, id, 0.0), 0.0);
        let player = enter(&world, 10.0);
        assert!(pass(&world, id, 10.0) > 1.0);
        drop(player);
        pass(&world, id, 20.0); // If it was on a stroll, it's back home.
        assert_eq!(pass(&world, id, 30.0), 0.0);

        let player = enter(&world, 40.0);
        let elsewhere = Position {
            cell: 0x0107_0102,
            ..Position::HOLTBURG
        };
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.teleport(40.0, elsewhere);
        drop(state);
        player.finish_loading(40.0);
        assert_eq!(pass(&world, id, 40.0), 0.0);
    }

    #[tokio::test]
    async fn a_monster_ends_its_stroll_when_it_notices_someone() {
        let (world, id) = world(11.0).await;
        let _player = enter(&world, 0.0);
        let strolls = |world: &World| {
            let state = world.lock();
            let stage = &state.monsters.get(id).unwrap().stage;
            matches!(stage, Some(Stage::Walking(walk)) if matches!(walk.course, Course::Stroll(_)))
        };
        let mut now = 0.0;
        while !strolls(&world) {
            now += 0.2;
            assert!(now < 10.0);
            world.expire(now);
        }
        let mut state = world.lock();
        let near = Position::HOLTBURG.beside([0.0, 3.0], 0.0);
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.jump_from(near, 0.0);
        drop(state);
        world.expire(now + 0.2);
        assert!(!strolls(&world));
        assert!(world.lock().monsters.get(id).unwrap().is_roused);
    }

    /// Monsters without any attacks don't fight.
    #[tokio::test]
    async fn a_monster_that_can_not_fight_finishes_its_stroll() {
        for north in [2.0, 8.0] {
            let (world, id) = world_with(north, |drudge| drudge.attacks.clear()).await;
            let _player = enter(&world, 0.0);
            for step in 1..=100 {
                world.expire(f64::from(step) * 0.2);
                let state = world.lock();
                let living = state.monsters.get(id).unwrap();
                let strolls = matches!(&living.stage, Some(Stage::Walking(walk)) if matches!(walk.course, Course::Stroll(_)));
                assert!(living.stage.is_none() || strolls);
                assert!(!living.is_roused);
            }
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let far = living.monster.position.distance(&living.placed.position);
            assert!(far > 1.0, "{far}");
        }
    }

    /// A world with a chicken that looks north, and only goes toward a point this far north
    /// of its home.
    async fn with_chicken(north: f32, y: f32) -> (Arc<World>, u32) {
        let [_, _, _, chicken, ..] = temporary();
        world_with(north, |monster| {
            *monster = MonsterRecord {
                cell: monster.cell,
                x: monster.x,
                y: monster.y,
                z: monster.z,
                qw: 1.0,
                qz: 0.0,
                idles: vec![IdleRecord {
                    kind: 6,
                    chance: 1.0,
                    y,
                    ..IdleRecord::default()
                }],
                ..chicken.clone()
            };
        })
        .await
    }

    /// Chickens in the captures walked 2.47 m/s, and took a second longer if they walked at
    /// all. They never did for points up to 2.55 m away, and then went 0.95 m or more.
    #[tokio::test]
    async fn a_chicken_strolls_as_in_the_captures() {
        for (y, way, takes) in [
            (1.0, 0.0, 0.0),
            (2.5, 0.0, 0.0),
            (2.8, 0.95, 1.38),
            (4.0, 1.715, 1.69),
        ] {
            let (world, id) = with_chicken(20.0, y).await;
            let _player = enter(&world, 0.0);
            let times = (1..400).map(|step| f64::from(step) * 0.01);
            let strolls = times.filter(|now| {
                world.expire(*now);
                world.lock().monsters.get(id).unwrap().stage.is_some()
            });
            let strolls: Vec<f64> = strolls.collect();
            let took = strolls.last().map_or(0.0, |last| last - strolls[0]);
            assert!((took - takes).abs() < 0.05, "{y}: {took}");
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let went = living.monster.position.distance(&living.placed.position);
            assert!((went - way).abs() < 0.01, "{y}: {went}");
        }
    }

    /// Clients have it walk on until they hear about something else, so it doesn't stand
    /// still first.
    #[tokio::test]
    async fn a_chicken_that_is_attacked_on_a_stroll_strikes_back_where_it_is() {
        let (world, id) = with_chicken(1.0, 4.0).await;
        let _player = enter(&world, 0.0);
        world.expire(0.2);
        world.expire(0.4);
        let position = |world: &World| world.lock().monsters.get(id).unwrap().monster.position;
        let before = position(&world);
        world.lock().provoke(id, 1, 0.4);
        world.expire(0.6);
        let step = position(&world).distance(&before);
        assert!((step - 0.494).abs() < 0.01, "{step}");
        let state = world.lock();
        let stage = &state.monsters.get(id).unwrap().stage;
        assert!(matches!(stage, Some(Stage::Swinging { .. })));
    }

    /// It notices players within 10 m by itself. Clients had it walk on since the host looked
    /// last.
    #[tokio::test]
    async fn a_monster_that_is_shot_at_on_a_stroll_goes_after_the_archer() {
        let (world, id) = world(15.0).await;
        let _player = enter(&world, 0.0);
        let position = |world: &World| world.lock().monsters.get(id).unwrap().monster.position;
        let home = position(&world);
        let mut now = 0.0;
        while position(&world).distance(&home) < 0.1 {
            now += 0.2;
            assert!(now < 10.0);
            world.expire(now);
        }
        let before = position(&world);
        world.lock().provoke(id, 1, now + 0.1);
        let step = position(&world).distance(&before);
        {
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let expected = living.monster.legs.walk_speed * f64::from(STROLL_SPEED) * 0.1;
            assert!((step - expected).abs() < 0.01, "{step}");
            assert!(living.is_roused && matches!(living.stage, Some(Stage::Waiting { .. })));
        }
        for step in 1..=30 {
            world.expire(now + 0.1 + f64::from(step) * 0.2);
        }
        let left = position(&world).distance(&Position::HOLTBURG);
        assert!(left < 3.0, "{left}");
    }

    /// It was attacked from too far away to fight back.
    #[tokio::test]
    async fn a_chicken_still_knows_who_attacked_it_after_a_stroll() {
        let (world, id) = with_chicken(20.0, 4.0).await;
        let _player = enter(&world, 0.0);
        world.expire(0.2);
        world.lock().provoke(id, 1, 0.4);
        for step in 2..20 {
            world.expire(f64::from(step) * 0.2);
        }
        let state = world.lock();
        let living = state.monsters.get(id).unwrap();
        assert!(living.stage.is_none() && living.may_fight(1));
    }
}
