//! How monsters get help: one that's calm and gets attacked calls others of its kind.
//!
//! In 9 servers' captures of January 2017, there's no sound or text about it: the others just
//! got ready to fight too, mostly within 0.3 seconds. When the capturing player had attacked a
//! calm monster, 14 of 24 others within 8 m of it came that fast, and none of 5 at 10 to 13 m,
//! with players too far away for them to notice. Those were shreths, golems and skulkers. TODO:
//! Why some didn't come isn't known. Here, they all do, as in ACE.
//!
//! When a monster only noticed someone who was clearly further away from the other one, that
//! one followed as fast in just 10 of 50 cases. In the low hall of the Cave of Alabree, the Hunter
//! Shreth never called the Blood Shreths then. Neither did monsters that were awake already when
//! they were attacked. So only an attack counts here, as in GDLE (`HandleAggro` in
//! `MonsterAI.cpp`). In ACE, noticing someone does too (`AlertFriendly` in
//! `Monster_Awareness.cs`).
//!
//! It's from ACE that those of the same type of creature come, and from as far as they notice
//! players. That fits the captures. In GDLE, it's 20 m for all.
//!
//! Monsters that only fight whoever attacked them don't come. ACE and GDLE disagree about
//! those, and the captures don't show any that were close enough to tell.
//!
//! TODO: In ACE World, some monsters also help one other type (`FriendType`). None of those here
//! do.

use super::State;
use super::monsters::{Living, Monsters};

impl Living {
    /// Whether it's close enough to hear this one, of its own kind, and has nothing else to do.
    fn hears(&self, caller: &Self) -> bool {
        // Pets fight for their owners, whatever they are.
        if self.bond.is_some() || caller.bond.is_some() {
            return false;
        }
        let (monster, caller) = (&self.monster, &caller.monster);
        let here = &monster.position;
        monster.id != caller.id
            && monster.kind == caller.kind
            && self.is_calm()
            && here.is_in_range(&caller.position, monster.legs.awareness)
    }
}

impl Monsters {
    fn that_hear(&self, id: u32) -> Vec<u32> {
        let Some(caller) = self.get(id) else {
            return Vec::new();
        };
        let others = self.all().filter(|it| it.hears(caller));
        others.map(|it| it.monster.id).collect()
    }
}

impl State {
    /// This monster was attacked while it was calm. Others of its kind go after the attacker
    /// too, if they can get there. They don't call anyone themselves.
    pub(super) fn call_others(&mut self, id: u32, attacker: u32, now: f64) {
        for other in self.monsters.that_hear(id) {
            self.go_after(other, attacker, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{MonsterRecord, temporary};
    use crate::movement::Position;
    use crate::store::{MemoryStore, Played};
    use crate::world::chases::Course;
    use crate::world::{Presence, World};

    /// The one that's attacked, and the one that could come.
    const FIRST: u32 = 0x7EDE_E100;
    const OTHER: u32 = FIRST + 1;

    /// A drudge this far north and east of where players enter.
    fn drudge(id: u32, north: f32, east: f32) -> MonsterRecord {
        let [mut drudge, ..] = temporary();
        drudge.idles.clear();
        let [x, y, z] = Position::HOLTBURG.origin;
        MonsterRecord {
            id,
            cell: Position::HOLTBURG.cell,
            x: x + east,
            y: y + north,
            z,
            ..drudge
        }
    }

    async fn world(monsters: Vec<MonsterRecord>) -> (Arc<World>, Presence) {
        let store = MemoryStore::new().with_monsters(monsters);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Player 1", &stats);
        let setup = CharacterSetup::default();
        let mut player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(0.0);
        player.look(0.0);
        (world, player)
    }

    fn is_roused(world: &World, id: u32) -> bool {
        world.lock().monsters.get(id).unwrap().is_roused
    }

    /// Whether the other one gets ready when the player attacks the first one from 20 m away.
    async fn comes(other: MonsterRecord) -> bool {
        let (world, _player) = world(vec![drudge(FIRST, 20.0, 0.0), other]).await;
        assert!(!is_roused(&world, OTHER));
        world.lock().provoke(FIRST, 1, 0.0);
        assert!(is_roused(&world, FIRST));
        is_roused(&world, OTHER)
    }

    #[tokio::test]
    async fn others_come_from_as_far_as_they_notice_players() {
        assert!(comes(drudge(OTHER, 20.0, 9.9)).await);
        assert!(!comes(drudge(OTHER, 20.0, 10.1)).await);
        let watchful = MonsterRecord {
            awareness: 12.0,
            ..drudge(OTHER, 20.0, 10.1)
        };
        assert!(comes(watchful).await);
    }

    #[tokio::test]
    async fn peaceful_ones_do_not_come() {
        let peaceful = MonsterRecord {
            peaceful: 1,
            ..drudge(OTHER, 20.0, 5.0)
        };
        assert!(!comes(peaceful).await);
    }

    /// The player is 21 m away from its home.
    #[tokio::test]
    async fn nobody_leaves_their_circle_for_others() {
        let near_walls = MonsterRecord {
            home_radius: 15.0,
            ..drudge(OTHER, 20.0, 5.0)
        };
        assert!(!comes(near_walls).await);
    }

    #[tokio::test]
    async fn dead_ones_do_not_come() {
        let monsters = vec![drudge(FIRST, 20.0, 0.0), drudge(OTHER, 20.0, 5.0)];
        let (world, _player) = world(monsters).await;
        world.lock().hurt_monster(0.0, 1, OTHER, 1000);
        world.lock().provoke(FIRST, 1, 0.0);
        assert!(is_roused(&world, FIRST) && !is_roused(&world, OTHER));
        assert!(world.lock().monsters.get(OTHER).unwrap().stage.is_none());
    }

    /// In the captures, monsters that only noticed someone rarely called others, and those
    /// that were awake already didn't when they were attacked.
    #[tokio::test]
    async fn a_monster_that_is_awake_calls_nobody() {
        // The first one notices the player by itself, and the other one doesn't.
        let monsters = vec![drudge(FIRST, 9.0, 0.0), drudge(OTHER, 12.0, 0.0)];
        let (world, _player) = world(monsters).await;
        world.expire(0.2);
        assert!(is_roused(&world, FIRST) && !is_roused(&world, OTHER));
        world.lock().provoke(FIRST, 1, 0.4);
        assert!(!is_roused(&world, OTHER));
    }

    /// It stays at home and forgets the attacker, so there's nothing to help with.
    #[tokio::test]
    async fn a_monster_that_does_nothing_about_an_attack_calls_nobody() {
        let near_walls = MonsterRecord {
            home_radius: 15.0,
            ..drudge(FIRST, 20.0, 0.0)
        };
        let (world, _player) = world(vec![near_walls, drudge(OTHER, 20.0, 5.0)]).await;
        world.lock().provoke(FIRST, 1, 0.0);
        assert!(!is_roused(&world, FIRST) && !is_roused(&world, OTHER));
    }

    /// The other one is on its way home, and its attacker is out of sight again. Wherever it is,
    /// both could hear each other.
    async fn on_a_way_home() -> (Arc<World>, Presence) {
        let first = MonsterRecord {
            awareness: 16.0,
            home_radius: 40.0,
            ..drudge(FIRST, 17.0, 0.0)
        };
        let other = MonsterRecord {
            awareness: 16.0,
            ..drudge(OTHER, 9.0, 0.0)
        };
        let (world, player) = world(vec![first, other]).await;
        let put = |north: f64, now: f64| {
            let mut place = Position::HOLTBURG;
            place.heading = [1.0, 0.0];
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.body.teleport(now, place.ahead(north, 0.0));
            drop(state);
            player.finish_loading(now);
        };
        let pass = |steps: std::ops::RangeInclusive<u32>| {
            for step in steps {
                world.expire(f64::from(step) * 0.2);
            }
        };
        pass(1..=25);
        put(-60.0, 5.0);
        pass(26..=40);
        put(-14.0, 8.0);
        assert!(is_roused(&world, OTHER) && !is_roused(&world, FIRST));
        assert!(matches!(course(&world), Some(Course::Home(_))));
        (world, player)
    }

    /// Where the other one goes.
    fn course(world: &World) -> Option<Course> {
        let state = world.lock();
        state.monsters.get(OTHER).unwrap().bearing().course
    }

    #[tokio::test]
    async fn a_monster_on_its_way_home_does_not_come() {
        let (world, _player) = on_a_way_home().await;
        world.lock().provoke(FIRST, 1, 8.0);
        assert!(is_roused(&world, FIRST));
        assert!(matches!(course(&world), Some(Course::Home(_))));
    }

    #[tokio::test]
    async fn a_monster_on_its_way_home_calls_nobody() {
        let (world, _player) = on_a_way_home().await;
        world.lock().provoke(OTHER, 1, 8.0);
        assert!(matches!(course(&world), Some(Course::After { .. })));
        assert!(!is_roused(&world, FIRST));
    }
}
