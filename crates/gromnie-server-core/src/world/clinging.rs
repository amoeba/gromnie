//! How monsters stay with their target at the start of a swing, as in retail.
//!
//! Clients do that by themselves after they hear whom a monster sticks to. The server works
//! out the same, as it has to know where the monster is afterwards.

use super::State;
use super::chases::PLAYER_RADIUS;
use super::fights::is_due;
use super::monsters::Living;
use crate::movement::Position;

/// How long a monster stays with its target, in seconds. That's from ACE
/// (`StickyManager.cs`), and fits the captures: whoever ran away then had the monster next to
/// them for about a second, and it stood still for the rest of the swing.
const LASTS: f64 = 1.0;
/// How much faster than at a run it can go then. It's from the same place. In the captures,
/// some went 50 to 70 m/s.
const HASTE: f64 = 5.0;
/// How much space it leaves between them, in meters. It's from there too.
const SPACE: f64 = 0.3;
/// Clients aren't told again where it is if it went less far than this, in meters.
const LEAST: f64 = 0.01;

/// A monster that stays with a player.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cling {
    target: u32,
    until: f64,
    /// When it was where it is.
    moved_at: f64,
    has_moved: bool,
}

impl Cling {
    pub(super) fn to(target: u32, now: f64) -> Self {
        Self {
            target,
            until: now + LASTS,
            moved_at: now,
            has_moved: false,
        }
    }
}

impl Living {
    /// Go to where clients have it by now, if the target is at `there`.
    fn keep_up(&mut self, cling: &mut Cling, mut there: Position, now: f64) {
        let here = self.monster.position;
        // It stays on the ground if they jump.
        there.origin[2] = here.origin[2];
        let legs = &self.monster.legs;
        let seconds = (now.min(cling.until) - cling.moved_at).max(0.0);
        let most = legs.run_speed * HASTE * seconds;
        let left = here.distance(&there) - (SPACE + legs.radius + PLAYER_RADIUS);
        let step = left.clamp(-most, most);
        cling.has_moved |= step.abs() > LEAST;
        let here = here.facing(&there);
        let next = here.ahead(step, 0.0);
        // Whoever steps up to it at the edge of its circle doesn't push it out.
        let stays = step < 0.0 && !self.has_room_at(&next);
        self.goes_to(if stays { here } else { next });
    }
}

impl State {
    /// Go on with staying with a player. Whoever leaves the open ground around the monster's
    /// home gets away. Clients have it go on for the rest of the second then, until
    /// they hear where it is.
    pub(super) fn cling(&mut self, id: u32, now: f64) {
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        let Some(mut cling) = living.cling else {
            return;
        };
        let target = self.sessions.get(&cling.target);
        let there = target.map(|session| *session.body.position());
        let there = there
            .filter(|there| living.may_go_to(there) && self.may_attack(id, cling.target).is_ok());
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        if let Some(there) = there {
            living.keep_up(&mut cling, there, now);
        } else {
            cling.has_moved = true;
        }
        cling.moved_at = now;
        let is_over = is_due(cling.until, now);
        living.cling = (!is_over).then_some(cling);
        if is_over && cling.has_moved {
            self.tell_where(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::monsters::temporary;
    use crate::store::MemoryStore;
    use crate::world::World;

    #[tokio::test]
    async fn nobody_pushes_a_monster_out_of_its_circle() {
        let [drudge, ..] = temporary();
        let id = drudge.id;
        let store = MemoryStore::new().with_monsters(vec![drudge]);
        let world = World::new();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut state = world.lock();
        let living = state.monsters.get_mut(id).unwrap();
        let home = living.placed.position;
        let edge = home.ahead(f64::from(living.monster.legs.home_radius) - 0.5, 0.0);
        let mut backs_off_from = |distance: f64| {
            Arc::make_mut(&mut living.monster).position = edge;
            let mut cling = Cling::to(1, 0.0);
            living.keep_up(&mut cling, edge.ahead(distance, 0.0), 0.2);
            let position = living.monster.position;
            assert!(living.may_go_to(&position), "{position:?}");
            // Clients have it back off either way, so they have to hear where it is.
            assert!(cling.has_moved);
            position.distance(&edge)
        };
        // From someone further out, it backs off toward its home.
        assert!(backs_off_from(0.4) > 1.0);
        // From someone between it and its home, it doesn't.
        assert_eq!(backs_off_from(-0.4), 0.0);
    }

    /// Next to a wall, it stands as far away from that as it's wide.
    #[tokio::test]
    async fn nobody_pushes_a_monster_into_a_wall() {
        let mut monsters = crate::monsters::all().into_iter();
        let shreth = monsters.rfind(|it| it.floor != 0).unwrap();
        let (id, x) = (shreth.id, shreth.x);
        let store = MemoryStore::new().with_monsters(vec![shreth]);
        let world = World::new();
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut state = world.lock();
        let living = state.monsters.get_mut(id).unwrap();
        let mut backs_off_from = |west: f32| {
            let home = living.placed.position;
            Arc::make_mut(&mut living.monster).position = home;
            let mut cling = Cling::to(1, 0.0);
            let mut there = home;
            there.origin[0] = x - west;
            living.keep_up(&mut cling, there, 0.2);
            living.monster.position.origin[0] - x
        };
        // Its corridor ends 0.72 m to the east.
        assert_eq!(backs_off_from(0.4), 0.0);
        assert!(backs_off_from(-0.4) < -1.0);
    }
}
