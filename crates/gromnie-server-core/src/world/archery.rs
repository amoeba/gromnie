//! Archers in their stance: they raise the bow, and put an arrow on it, or take the next one
//! to throw.
//!
//! Nothing here runs by itself: `State::go_on_nocking` does what's due.

use asheron_rs::enums::{EquipMask, WeenieError};

use super::fights::{Fight, is_due, since};
use super::{Session, State};
use crate::bolts::Ballistics;
use crate::bows::{Launcher, ballistics, is_thrown};
use crate::items::Item;
use crate::skills::QUICKNESS;

/// What an archer does with the next arrow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Nocking {
    /// Nothing, as they aren't ready to shoot.
    #[default]
    Idle,
    /// They raise the bow until then. The number is that of `Body::actions` before.
    Raising(f64, u16),
    /// They put the arrow on it until then.
    Reloading(f64),
    /// One of the arrows with this ID is in their hand, or this stack to throw is.
    Nocked(u32),
    /// They threw one of this stack, and take the next one until then.
    Taking(f64, u32),
    /// They threw the last one, and notice that then.
    Last(f64),
}

impl Session {
    fn worn_in(&self, slots: EquipMask) -> Option<&Item> {
        let mut held = self.held.iter();
        held.find(|item| item.worn_in() == Some(slots))
    }

    /// The bow, crossbow or atlatl that the character holds.
    pub(super) fn bow(&self) -> Option<&Item> {
        self.worn_in(EquipMask::MISSILE_WEAPON)
    }

    /// How long that takes to use, with the spells on the character. In ACE, bows get faster by
    /// these like other weapons do (`GetAnimSpeed` in `Creature_Combat.cs`).
    pub(super) fn bow_time(&self) -> Option<u32> {
        let time = self.bow()?.stack.definition.weapon_time?;
        Some(self.details.traits.aura.time(time))
    }

    /// The arrows for that bow, or the same if it's something to throw.
    pub(super) fn arrows(&self) -> Option<&Item> {
        let bow = self.bow()?;
        if is_thrown(&bow.stack.definition) {
            return Some(bow);
        }
        let kind = bow.stack.definition.ammunition_type?;
        let ammunition = self.worn_in(EquipMask::AMMUNITION)?;
        (ammunition.stack.definition.ammunition_type == Some(kind)).then_some(ammunition)
    }

    /// How arrows fly from the bow. `None` if there's no bow, or if it can't shoot.
    pub(super) fn ballistics(&self) -> Option<Ballistics> {
        let speed = self.bow()?.stack.definition.missile_speed;
        speed.filter(|speed| *speed > 0.0).map(ballistics)
    }

    pub(super) fn launcher(&self) -> Option<Launcher> {
        Launcher::of(&self.bow()?.stack.definition)
    }

    pub(super) fn lacks_arrows(&self) -> bool {
        self.bow().is_some() && self.arrows().is_none()
    }

    /// The ID of the arrows of which one is in the character's hand.
    pub(super) fn nocked(&self) -> Option<u32> {
        match self.nocking {
            Nocking::Nocked(arrows) => Some(arrows),
            _ => None,
        }
    }

    /// The ID of the stack to throw that the character holds, while it's not in the hand.
    pub(super) fn out_of_hand(&self) -> Option<u32> {
        match self.nocking {
            Nocking::Taking(_, stack) => Some(stack),
            _ => None,
        }
    }

    pub(super) fn threw_last(&self) -> bool {
        matches!(self.nocking, Nocking::Last(_))
    }

    /// The character threw one of what it holds, of which this many are `left`. It has the
    /// next one then, `at`.
    pub(super) fn take_next_to_throw(&mut self, left: u16, at: f64) {
        let stack = self.bow().filter(|_| left > 0).map(|stack| stack.id);
        self.nocking = match stack {
            Some(stack) => {
                self.tell_own(Fight::HandEmptied(stack));
                Nocking::Taking(at, stack)
            }
            None => Nocking::Last(at),
        };
    }

    /// Start to get an arrow ready, if the character is in the stance for that and
    /// didn't yet.
    pub(super) fn raise_bow(&mut self, now: f64) {
        let launcher = self.body.state().motion.stance.launcher();
        if let Some(launcher) = launcher {
            self.raise_bow_until(now + launcher.raising_time());
        }
    }

    /// The same, but the character stands like that then.
    pub(super) fn raise_bow_until(&mut self, raised_at: f64) {
        let launcher = self.body.state().motion.stance.launcher();
        if launcher.is_some() && self.nocking == Nocking::Idle {
            self.nocking = Nocking::Raising(raised_at, self.body.actions());
        }
    }

    /// The arrow goes back to the others. What's thrown stays in the hand.
    pub(super) fn put_arrow_away(&mut self) {
        let holds = |stack| self.bow().is_some_and(|bow| bow.id == stack);
        let arrows = match self.nocking {
            Nocking::Nocked(arrows) if !holds(arrows) => Some(arrows),
            Nocking::Taking(_, stack) if holds(stack) => {
                self.tell_own(Fight::HandFilled(stack));
                None
            }
            _ => None,
        };
        self.nocking = Nocking::Idle;
        let Some(arrows) = arrows else {
            return;
        };
        // The arrows can be elsewhere by the time that the client hears of this, so it's
        // better if it never knew.
        let waiting = self.fights.len();
        self.fights.retain(|it| *it != Fight::Nocked(arrows));
        if self.fights.len() == waiting {
            self.tell_own(Fight::Unnocked(arrows));
        }
    }

    /// Stop aiming, and keep the arrow.
    pub(super) fn give_up_shot(&mut self) {
        self.give_up();
        self.stop_aiming();
    }

    pub(super) fn stop_aiming(&mut self) {
        if let Some(state) = self.body.end_reload() {
            self.tell_own(Fight::Stance {
                state,
                is_forced: false,
            });
        }
    }

    /// Do what's due with the next arrow. Returns whether it's in the hand now.
    fn go_on_nocking(&mut self, now: f64) -> bool {
        let launcher = self.body.state().motion.stance.launcher();
        let Some(launcher) = launcher.filter(|_| !self.is_falling()) else {
            self.put_arrow_away();
            return false;
        };
        if let Nocking::Raising(at, actions) = self.nocking
            && is_due(at, now)
        {
            let body = self.body.state();
            // Nobody does that in the air, or before the client has loaded the place.
            let Some(time) = self
                .bow_time()
                .filter(|_| body.jump.is_none() && !body.hidden)
            else {
                return false;
            };
            if launcher == Launcher::Thrown {
                // It's in the hand already.
                self.nocking = self
                    .bow()
                    .map_or(Nocking::Idle, |it| Nocking::Nocked(it.id));
                return false;
            }
            let quickness = self.details.traits.attributes[QUICKNESS];
            let (speed, seconds) = launcher.load(quickness, time);
            self.nocking = Nocking::Reloading(since(at, now) + seconds);
            // The motion would end a walk to something or reaching for a hook, or hide a
            // gesture. Then the arrow is just there after the same time.
            let is_free = !self.body.walks_on() && !self.body.reaches();
            if is_free && self.body.actions() == actions {
                let state = self.body.reload(speed);
                self.tell_own(Fight::Stance {
                    state,
                    is_forced: false,
                });
            }
        }
        match self.nocking {
            Nocking::Taking(at, stack) if is_due(at, now) => {
                self.nocking = Nocking::Nocked(stack);
                self.stop_aiming();
                self.tell_own(Fight::HandFilled(stack));
                return true;
            }
            Nocking::Last(at) if is_due(at, now) => {
                self.tell_own(Fight::Error(WeenieError::YouAreOutOfAmmunition));
                self.calm_down();
                return true;
            }
            _ => {}
        }
        if let Nocking::Reloading(at) = self.nocking
            && is_due(at, now)
            && let Some(arrows) = self.arrows().map(|arrows| arrows.id)
        {
            self.nocking = Nocking::Nocked(arrows);
            self.stop_aiming();
            self.tell_own(Fight::Nocked(arrows));
            return true;
        }
        false
    }
}

impl State {
    /// Do what's due with the arrows of everyone who's in the stance for a bow.
    pub(super) fn go_on_nocking(&mut self, now: f64) {
        let mut nocked = Vec::new();
        for (id, session) in &mut self.sessions {
            // Someone in a fighting stance may have just taken a bow.
            if session.arrows().is_some() {
                session.raise_bow(now);
            }
            let is_busy = matches!(
                session.nocking,
                Nocking::Raising(..)
                    | Nocking::Reloading(_)
                    | Nocking::Taking(..)
                    | Nocking::Last(_)
            );
            if is_busy && session.go_on_nocking(now) {
                nocked.push((*id, *session.body.announced(), *session.body.position()));
            }
        }
        for (id, announced, here) in nocked {
            self.tell_near([announced, here], Some(id));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::{CombatMode, DamageType};

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::bows::{TRAINING_ARROW, TRAINING_SHORTBOW};
    use crate::emotes::Pose;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::temporary;
    use crate::items::{Stack, WORN};
    use crate::movement::Forward;
    use crate::store::Played;
    use crate::world::player_deaths::Blow;
    use crate::world::{Presence, Sighting, World};

    pub(in crate::world) const ARROWS: u32 = 0x8000_0002;
    /// They put the arrow on the bow then.
    pub(in crate::world) const RELOADING: f64 = 0.6;
    pub(in crate::world) const READY: f64 = 1.2;

    pub(in crate::world) fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let played = Played::default();
        let mut player = world.enter(0.0, fellow, setup, id.to_string(), stats, played);
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    fn worn(id: u32, class: u32, slots: EquipMask) -> Item {
        let definition = temporary().into_iter().find(|it| it.class == class);
        Item {
            id,
            stack: Stack::new(definition.unwrap(), 1).unwrap(),
            container: WORN,
            place: slots.bits(),
        }
    }

    /// Player 1, who starts to raise a bow at 0.
    pub(in crate::world) fn archer(world: &Arc<World>) -> Presence {
        let archer = enter(world, 1);
        archer.hold(&[
            worn(0x8000_0001, TRAINING_SHORTBOW, EquipMask::MISSILE_WEAPON),
            worn(ARROWS, TRAINING_ARROW, EquipMask::AMMUNITION),
        ]);
        archer.change_stance(0.0, CombatMode::MISSLE);
        archer
    }

    fn forward(world: &World) -> Option<Forward> {
        world.lock().sessions[&1].body.state().motion.forward
    }

    fn nocks(archer: &mut Presence, now: f64) -> bool {
        let seen = archer.look(now);
        seen.contains(&Sighting::Fight(Fight::Nocked(ARROWS)))
    }

    #[test]
    fn the_dead_do_not_reload() {
        for died_at in [0.1, RELOADING] {
            let world = Arc::new(World::new());
            let mut archer = archer(&world);
            world.expire(died_at);
            let blow = Blow {
                by: 9,
                name: "Tan Rat",
                kind: DamageType::SLASHING,
                is_critical: false,
            };
            world.lock().hurt_player(died_at, 1, u32::MAX, &blow);
            for now in [RELOADING, 1.05] {
                world.expire(now);
                assert_eq!(forward(&world), Some(Forward::Dead), "{died_at}");
                assert!(!nocks(&mut archer, now), "{died_at}");
            }
        }
    }

    #[test]
    fn auras_make_bows_faster() {
        let speed = |haste| {
            let world = Arc::new(World::new());
            let _archer = archer(&world);
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.details.traits.aura.haste = haste;
            drop(state);
            world.expire(RELOADING);
            match forward(&world) {
                Some(Forward::Reload(speed)) => speed,
                other => panic!("{other:?}"),
            }
        };
        assert!(speed(10.0) > speed(0.0));
    }

    #[test]
    fn auras_bring_bows_into_the_hand_sooner() {
        let seconds = |haste| {
            let world = Arc::new(World::new());
            let archer = enter(&world, 1);
            archer.change_stance(0.0, CombatMode::MELEE);
            let mut state = world.lock();
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            traits.aura.haste = haste;
            let quickness = traits.attributes[QUICKNESS];
            drop(state);
            let bow = worn(0x8000_0001, TRAINING_SHORTBOW, EquipMask::MISSILE_WEAPON);
            let time = bow.stack.definition.weapon_time.unwrap() - haste as u32;
            let arrows = worn(ARROWS, TRAINING_ARROW, EquipMask::AMMUNITION);
            let seconds = archer.change_hands(5.0, &[bow, arrows]).unwrap();
            (seconds, Launcher::Bow.load(quickness, time).1)
        };
        let [(slow, loads_slowly), (fast, loads_fast)] = [0.0, 10.0].map(seconds);
        assert!(fast < slow);
        assert!((slow - fast - (loads_slowly - loads_fast)).abs() < 1e-9);
    }

    /// Healing and crafting have gestures of their own, which end other poses.
    #[test]
    fn an_archer_who_does_something_else_meanwhile_stops_reloading() {
        let world = Arc::new(World::new());
        let mut archer = archer(&world);
        world.expire(RELOADING);
        assert!(matches!(forward(&world), Some(Forward::Reload(_))));
        archer.clap(RELOADING).unwrap();
        world.expire(READY);
        assert!(nocks(&mut archer, READY));
        assert_eq!(forward(&world), None);
    }

    /// The motion would replace what the client shows already, and end a walk to something.
    #[test]
    fn reloading_does_not_interrupt_a_walk_or_a_gesture() {
        for walks in [true, false] {
            let world = Arc::new(World::new());
            let mut archer = archer(&world);
            if walks {
                let mut state = world.lock();
                state.sessions.get_mut(&1).unwrap().body.approach(0.2);
            } else {
                archer.clap(0.2).unwrap();
            }
            archer.look(0.2);
            world.expire(RELOADING);
            assert_eq!(forward(&world), None);
            world.expire(READY);
            let seen = archer.look(READY);
            assert!(seen.contains(&Sighting::Fight(Fight::Nocked(ARROWS))));
            let moves = |it: &Sighting| matches!(it, Sighting::Fight(Fight::Stance { .. }));
            assert!(!seen.iter().any(moves), "{seen:?}");
        }
    }

    /// Before the bow is up, and while the arrow is put on it
    #[test]
    fn an_archer_goes_on_reaching_for_a_hook() {
        for since in [0.2, RELOADING] {
            let world = Arc::new(World::new());
            let mut archer = archer(&world);
            world.expire(since);
            let reaches = Pose::reaching(2.0);
            let mut state = world.lock();
            state.sessions.get_mut(&1).unwrap().body.pose(reaches);
            drop(state);
            for now in [RELOADING, READY] {
                world.expire(now);
                assert_eq!(forward(&world), Some(Forward::Pose(reaches)), "{since}");
            }
            assert!(nocks(&mut archer, READY));
            archer.end_reach(READY).unwrap();
            assert_eq!(forward(&world), None);
        }
    }

    #[test]
    fn a_thrower_goes_on_reaching_when_the_next_one_is_in_the_hand() {
        let world = Arc::new(World::new());
        let archer = archer(&world);
        let reaches = Pose::reaching(2.0);
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.nocking = Nocking::Taking(READY, ARROWS);
        session.body.pose(reaches);
        drop(state);
        world.expire(READY);
        let nocking = world.lock().sessions[&1].nocking;
        assert_eq!(nocking, Nocking::Nocked(ARROWS));
        assert_eq!(forward(&world), Some(Forward::Pose(reaches)));
        archer.end_reach(READY).unwrap();
    }

    /// Shooting ends a reach. The end of that doesn't end the shot.
    #[test]
    fn an_archer_who_reached_goes_on_reloading() {
        let world = Arc::new(World::new());
        let archer = archer(&world);
        let mut state = world.lock();
        let body = &mut state.sessions.get_mut(&1).unwrap().body;
        body.pose(Pose::reaching(2.0));
        body.reload(1.0);
        drop(state);
        assert_eq!(archer.end_reach(0.1), None);
        assert_eq!(forward(&world), Some(Forward::Reload(1.0)));
    }

    /// The client would take them out of the world, even if they lie on the ground by then.
    #[test]
    fn nobody_hears_of_an_arrow_that_was_put_away_before() {
        let world = Arc::new(World::new());
        let mut archer = archer(&world);
        world.expire(RELOADING);
        world.expire(READY);
        archer.let_go(&[]);
        let seen = archer.look(READY);
        for fight in [Fight::Nocked(ARROWS), Fight::Unnocked(ARROWS)] {
            assert!(!seen.contains(&Sighting::Fight(fight)), "{seen:?}");
        }
    }

    #[test]
    fn whoever_logs_off_puts_the_arrow_away() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, 2);
        let archer = archer(&world);
        world.expire(RELOADING);
        world.expire(READY);
        let holds = |it: &Sighting| matches!(it, Sighting::Holds(held) if held.item.id == ARROWS);
        assert!(watcher.look(READY).iter().any(holds));
        archer.log_off(READY).unwrap();
        let seen = watcher.look(READY);
        assert!(seen.contains(&Sighting::PutAway(ARROWS)), "{seen:?}");
    }
}
