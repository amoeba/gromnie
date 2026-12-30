//! Shots with a bow, crossbow or atlatl, and throws: archers turn to the target, aim, let the arrow go,
//! and put the next one on. The arrow hits or misses when it gets there, wherever the target
//! is then, as the bolts of spells do.
//!
//! Whoever shoots has one arrow fewer, and that has to be stored before it flies. So
//! `State::go_on_fighting` only does what comes before that. The archer's connection wakes
//! up for the rest: `Presence::draw_arrow`, and then `Presence::release`.

use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, DamageType, SkillId, WeenieError};

use super::archery::Nocking;
use super::casting::{FACING, TURNING_SPEED};
use super::fights::{Attempt, Fight, Stage, is_due, since};
use super::flights::Load;
use super::monster_archery::Bow;
use super::{Presence, State};
use crate::bolts::{Ballistics, HUMAN, path};
use crate::bows::{Aim, Launcher, effective_skill, range};
use crate::combat::{Damage, USUAL_BLOW, coordination_factor};
use crate::items::Definition;
use crate::monsters::Monster;
use crate::movement::{Forward, Position};
use crate::skills::{COORDINATION, QUICKNESS, STRENGTH};

/// Arrows do the same damage whatever the accuracy bar says: ACE's `GetPowerMod` in
/// `Player_Combat.cs`.
const NO_POWER: f32 = 0.5;

/// An arrow on its way.
#[derive(Clone, Debug)]
pub(super) struct Shot {
    pub(super) by: u32,
    pub(super) target: u32,
    height: AttackHeight,
    skill: u32,
    damage: Damage,
    pub(super) kind: DamageType,
    /// What the archer's coordination or strength multiplies it by.
    factor: f32,
    /// What a critical hit adds with the bow that shot it: `Stack::blow`.
    blow: f32,
    pub(super) arrow: Arc<Definition>,
    pub(super) ballistics: Ballistics,
}

impl Shot {
    /// One by a monster. It has no accuracy bar.
    pub(super) fn by_monster(
        monster: &Monster,
        target: u32,
        height: AttackHeight,
        damage: Damage,
        bow: &Bow,
    ) -> Self {
        Self {
            by: monster.id,
            target,
            height,
            skill: monster.melee_attack,
            damage,
            kind: bow.kind,
            factor: coordination_factor(monster.strength),
            blow: USUAL_BLOW,
            arrow: bow.arrow.clone(),
            ballistics: bow.ballistics,
        }
    }

    /// The arrow that came `from` there arrives.
    pub(super) fn attempt(&self, from: Position) -> Attempt {
        Attempt {
            by: self.by,
            target: self.target,
            height: self.height.clone(),
            skill: self.skill,
            is_missile: true,
            weapon: self.damage,
            is_armed: true,
            kind: self.kind,
            power: NO_POWER,
            attribute: self.factor,
            blow: self.blow,
            from,
        }
    }
}

impl State {
    /// Where the target of an archer is, and how tall. `None` if it's gone or too
    /// far away. Then the next one is up, if there is one.
    fn aimed_at(&mut self, id: u32, at: f64, now: f64) -> Option<(Position, f32)> {
        let session = self.sessions.get(&id)?;
        let target = session.attack.as_ref()?.order.target;
        let here = *session.body.position();
        let found = self.may_attack(id, target).ok();
        let found = found.and_then(|()| self.target(now, target, DamageType::PIERCING));
        let session = self.sessions.get_mut(&id)?;
        let Some(found) = found else {
            session.take_next(at);
            return None;
        };
        let range = session.ballistics().map_or(0.0, range);
        if !here.is_in_range(&found.place, range) {
            let attack = session.attack.as_ref();
            if attack.is_some_and(|attack| attack.next.is_some()) {
                session.take_next(at);
                return None;
            }
            // As in ACE. The client would fill its bar again after an error here.
            session.attack = None;
            session.tell_own(Fight::Error(WeenieError::MissileOutOfRange));
            session.tell_own(Fight::Done(None));
            return None;
        }
        Some((found.place, found.height))
    }

    /// The accuracy bar has filled, so turn to the target. That counts from `at`. Returns
    /// whether there can be more to do now.
    pub(super) fn begin_shot(&mut self, id: u32, at: f64, now: f64) -> bool {
        let Some((there, _)) = self.aimed_at(id, at, now) else {
            // The next target can be due already.
            let session = self.sessions.get(&id);
            return session.is_some_and(|it| it.attack.is_some());
        };
        let Some(session) = self.sessions.get_mut(&id) else {
            return false;
        };
        // Nobody shoots in the air, or before the arrow is on the bow.
        let is_ready = session.body.state().jump.is_none() && session.nocked().is_some();
        let Some(attack) = session.attack.as_mut() else {
            return false;
        };
        if !is_ready {
            attack.stage = Stage::Waiting(now);
            return false;
        }
        let target = attack.order.target;
        let here = *session.body.position();
        let angle = here.angle_to(&there);
        let turns = angle >= FACING;
        let seconds = if turns { angle / TURNING_SPEED } else { 0.0 };
        attack.stage = Stage::Turning(at + seconds);
        if attack.is_repeated {
            session.tell_own(Fight::Began);
        }
        if turns {
            let turn = |state| Fight::Turn {
                by: id,
                state,
                target,
            };
            let [own, others] = session.body.turn_to().map(turn);
            session.tell_own(own);
            self.show_fight(&here, Some(id), &others);
        }
        true
    }

    /// The archer faces the target, and aims. A lot can have happened while they turned.
    pub(super) fn take_aim(&mut self, id: u32, at: f64, now: f64) {
        let Some((there, height)) = self.aimed_at(id, at, now) else {
            return;
        };
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        let Some((ballistics, launcher)) = session.ballistics().zip(session.launcher()) else {
            session.give_up();
            return;
        };
        let is_ready = session.body.state().jump.is_none() && session.nocked().is_some();
        let Some(attack) = session.attack.as_mut() else {
            return;
        };
        // Its client may not have said so yet.
        session.body.face(&there);
        if attack.is_cancelled {
            session.give_up();
            return;
        }
        if !is_ready {
            attack.stage = Stage::Turning(now);
            return;
        }
        let way = path(session.body.position(), HUMAN, &there, height, ballistics);
        let aim = Aim::along(way.velocity);
        attack.stage = Stage::Aiming(at + launcher.aiming_time(aim));
        session.give_up_protection();
        let state = session.body.aim(aim);
        session.tell_own(Fight::Stance {
            state,
            is_forced: false,
        });
        let cost = session.swing_cost(1.0);
        self.tire(now, id, cost);
        self.announce(id, now);
    }
}

impl Presence {
    /// How many seconds it is until the player's arrow leaves the bow.
    pub(crate) fn next_shot(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let attack = state.sessions.get(&self.character)?.attack.as_ref()?;
        match attack.stage {
            Stage::Aiming(at) if is_due(at, now) => Some(0.0),
            Stage::Aiming(at) => Some(at - now),
            _ => None,
        }
    }

    /// The ID of the arrows of which one leaves the bow now, if that's due. Once it's
    /// stored that there's one fewer, or not, call `release`.
    pub(crate) fn draw_arrow(&self, now: f64) -> Option<u32> {
        let mut state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let attack = session.attack.as_ref()?;
        let at = match attack.stage {
            Stage::Aiming(at) if is_due(at, now) => since(at, now),
            _ => return None,
        };
        let is_possible = state
            .may_attack(self.character, attack.order.target)
            .is_ok();
        let session = state.sessions.get_mut(&self.character)?;
        let arrows = session.nocked();
        let arrows = arrows.filter(|_| session.ballistics().is_some());
        let Some(arrows) = arrows.filter(|_| session.leaves_at.is_none()) else {
            session.give_up_shot();
            return None;
        };
        // The target can be gone by now.
        if !is_possible {
            session.take_next(at);
            session.stop_aiming();
            return None;
        }
        session.attack.as_mut()?.stage = Stage::Releasing(at);
        Some(arrows)
    }

    /// Shoot the arrow of which this many are `left`, and put the next one on the bow.
    /// `None` if there was none to shoot after all.
    pub(crate) fn release(&self, now: f64, left: Option<u16>) {
        let Some(mut state) = self.world() else {
            return;
        };
        let state = &mut *state;
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        let Some(attack) = &mut session.attack else {
            return; // They may have died in the meantime.
        };
        let Stage::Releasing(at) = attack.stage else {
            return;
        };
        let order = attack.order.clone();
        let bow = session.bow().map(|it| it.stack.definition.clone());
        let time = session.bow_time();
        let factor = bow.and_then(|bow| bow.damage_factor).unwrap_or(1.0);
        let bow = time.zip(session.ballistics()).zip(session.launcher());
        let arrow = session.arrows().map(|it| it.stack.definition.clone());
        let Some(((left, ((time, ballistics), launcher)), arrow)) = left.zip(bow).zip(arrow) else {
            session.give_up_shot();
            return;
        };
        let missile_weapons = SkillId::MissleWeapons as u32;
        let blow = session.bow();
        let blow = blow.map(|bow| bow.stack.blow(&session.details.stats, missile_weapons));
        let traits = &session.details.traits;
        let accuracy = if session.is_exhausted() {
            0.0
        } else {
            order.power
        };
        // As in ACE's `BaseDamageMod.cs`, this is about the bow and not about the arrow.
        let on_bow = session.bow().map(|bow| session.spells_on(now, bow.id));
        let bonus = traits.aura.and(&on_bow.unwrap_or_default()).damage;
        let shot = arrow.missile_damage().map(|(damage, kind)| Shot {
            by: self.character,
            target: order.target,
            height: order.height,
            skill: effective_skill(traits.missile_weapons, accuracy),
            damage: Damage {
                // Spells count before the bow: `MaxDamage` in ACE's `BaseDamageMod.cs`.
                most: (damage.most + bonus).max(0.0) * factor,
                ..damage
            },
            kind,
            factor: launcher
                .damage_factor(traits.attributes[STRENGTH], traits.attributes[COORDINATION]),
            blow: blow.unwrap_or(USUAL_BLOW),
            arrow,
            ballistics,
        });
        let (speed, seconds) = launcher.reload(traits.attributes[QUICKNESS], time);
        let is_ready_at = since(at, now) + seconds;
        // Someone who walks or does something else meanwhile goes on with that.
        if matches!(session.body.state().motion.forward, Some(Forward::Aim(_))) {
            let state = session.body.reload(speed);
            session.tell_own(Fight::Stance {
                state,
                is_forced: false,
            });
        }
        if let Some(attack) = &mut session.attack {
            attack.stage = Stage::Swinging([None; 2], is_ready_at + launcher.standing_time());
        }
        let here = *session.body.position();
        if let Some(sound) = launcher.sound() {
            let by = self.character;
            state.show_fight(&here, None, &Fight::Sound { by, sound });
        }
        let flying = shot.and_then(|shot| state.launch(now, &here, Load::Arrow(shot)).pop());
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        if let Some(flying) = flying {
            session.tell_own(Fight::Launched(flying));
        }
        if launcher == Launcher::Thrown {
            session.take_next_to_throw(left, is_ready_at);
            state.announce(self.character, now);
            return;
        }
        session.put_arrow_away();
        if left == 0 {
            session.tell_own(Fight::OutOfArrows);
        } else {
            session.nocking = Nocking::Reloading(is_ready_at);
        }
        state.announce(self.character, now);
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::{CombatMode, EquipMask};

    use std::collections::BTreeSet;

    use super::*;
    use crate::enchantments::WeaponAura;
    use crate::items::{Own, Stack};
    use crate::killers::KillerStatus;
    use crate::movement::Stance;
    use crate::world::archery::tests::{ARROWS, READY, RELOADING, archer, enter};
    use crate::world::player_deaths::Blow;
    use crate::world::{Sighting, World};

    /// The arrow leaves the bow then.
    const SHOT: f64 = READY + 0.1;
    const LATER: f64 = SHOT + 5.0;

    /// Player 1 aims at player 2, who stands 5 m ahead and always gets hit. Both are
    /// killers.
    fn aiming() -> (Arc<World>, Presence, Presence) {
        let world = Arc::new(World::new());
        let archer = archer(&world);
        let target = enter(&world, 2);
        {
            let mut state = world.lock();
            for session in state.sessions.values_mut() {
                session.avatar.killer_status = KillerStatus::Lite;
                session.details.traits.missile_weapons = 1_000_000;
                session.details.traits.vitals[0] = 1_000_000;
            }
            let here = *state.sessions[&1].body.position();
            let there = here.ahead(5.0, 0.0);
            state.teleport(0.0, 2, there);
        }
        target.finish_loading(0.0);
        world.expire(RELOADING);
        world.expire(READY);
        let mut archer = archer;
        archer.look(READY);
        archer.attack(READY, CombatMode::MISSLE, 2, AttackHeight::Medium, 0.0);
        (world, archer, target)
    }

    /// Player 3 stands 5 m ahead of player 1 too, and is a killer.
    fn another_target(world: &Arc<World>) -> Presence {
        let target = enter(world, 3);
        {
            let mut state = world.lock();
            let here = *state.sessions[&1].body.position();
            let session = state.sessions.get_mut(&3).unwrap();
            session.avatar.killer_status = KillerStatus::Lite;
            state.teleport(READY, 3, here.ahead(5.0, 0.0));
        }
        target.finish_loading(READY);
        target
    }

    fn health(world: &World) -> u32 {
        world.lock().sessions[&2].details.traits.vitals[0]
    }

    fn kill(world: &World, id: u32) {
        let blow = Blow {
            by: 9,
            name: "Tan Rat",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        world.lock().hurt_player(READY, id, u32::MAX, &blow);
    }

    fn fights(archer: &mut Presence, now: f64) -> Vec<Fight> {
        let seen = archer.look(now).into_iter();
        let fights = seen.filter_map(|it| match it {
            Sighting::Fight(fight) => Some(fight),
            _ => None,
        });
        fights.collect()
    }

    #[test]
    fn an_arrow_leaves_the_bow_once() {
        let (world, mut archer, _target) = aiming();
        assert!((archer.next_shot(READY).unwrap() - 0.067).abs() < 1e-6);
        assert_eq!(archer.draw_arrow(READY), None, "it's too early");
        assert_eq!(archer.draw_arrow(SHOT), Some(ARROWS));
        assert_eq!(archer.draw_arrow(SHOT), None);
        archer.release(SHOT, Some(7));
        archer.release(SHOT, Some(7));
        let launched = fights(&mut archer, SHOT);
        let launched = launched
            .iter()
            .filter(|it| matches!(it, Fight::Launched(_)));
        assert_eq!(launched.count(), 1);
        let before = health(&world);
        world.expire(LATER);
        assert!(health(&world) < before);
    }

    #[test]
    fn arrows_of_players_do_5_percent_more_damage() {
        // The second one is critical.
        assert_eq!(damage_of_arrows(false), [1050, 2100]);
    }

    /// It's the same for any weapon, and for arrows of monsters.
    #[test]
    fn those_who_log_off_only_take_critical_hits() {
        assert_eq!(damage_of_arrows(true), [2100]);
    }

    /// What arrows of 1,000 points take from another player.
    fn damage_of_arrows(leaves: bool) -> Vec<u32> {
        let (world, archer, target) = aiming();
        archer.draw_arrow(SHOT);
        archer.release(SHOT, Some(7));
        if leaves {
            target.log_off(SHOT).unwrap();
        }
        let mut state = world.lock();
        let from = *state.sessions[&1].body.position();
        let attempt = |state: &State| {
            let shot = state.flights.arrows().next().unwrap();
            Attempt {
                weapon: Damage {
                    most: 1000.0,
                    variance: 0.0,
                },
                attribute: 1.0,
                ..shot.attempt(from)
            }
        };
        let vital = |state: &State| state.sessions[&2].details.traits.vitals[0];
        let mut taken = BTreeSet::new();
        for _ in 0..300 {
            let before = vital(&state);
            let attempt = attempt(&state);
            state.try_to_hit(SHOT, attempt);
            taken.insert(before - vital(&state));
        }
        Vec::from_iter(taken)
    }

    /// Also if the archer puts the bow away while the arrow flies.
    #[test]
    fn a_shot_keeps_the_crippling_blow_of_its_bow() {
        for (is_imbued, expected, critical) in [(true, 3.5, 4725), (false, 1.0, 2100)] {
            let (world, archer, _target) = aiming();
            {
                let mut state = world.lock();
                let session = state.sessions.get_mut(&1).unwrap();
                // Missile Weapons is half of that, and 210 / 60 is 3.5.
                session.details.stats.attributes[COORDINATION].innate = 420;
                let mut bow = session.held.iter_mut();
                let bow = bow.find(|it| it.place == EquipMask::MISSILE_WEAPON.bits());
                let own = Own::parse(&"imbue=2".into()).filter(|_| is_imbued);
                let bow = &mut bow.unwrap().stack;
                *bow = Stack::with_own(&bow.definition, 1, None, own).unwrap();
            }
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            archer.hold(&[]);
            let mut state = world.lock();
            let from = *state.sessions[&1].body.position();
            let shot = state.flights.arrows().next().unwrap().clone();
            assert_eq!(shot.attempt(from).blow, expected);

            // What it does when it lands, with 1,000 points
            let shot = Shot {
                damage: Damage {
                    most: 1000.0,
                    variance: 0.0,
                },
                factor: 1.0,
                ..shot
            };
            state.go_on_with_bolts(LATER);
            let mut taken = BTreeSet::new();
            // Only 1 in 10 is critical.
            for round in 0..300 {
                let now = LATER + 10.0 * f64::from(round + 1);
                let vitals = |state: &State| state.sessions[&2].details.traits.vitals[0];
                let before = vitals(&state);
                state.launch(now, &from, Load::Arrow(shot.clone()));
                assert!(state.go_on_with_bolts(now + 5.0));
                taken.insert(before - vitals(&state));
            }
            assert_eq!(Vec::from_iter(taken), [1050, critical]);
        }
    }

    #[test]
    fn nobody_shoots_at_the_dead() {
        let (world, mut archer, _target) = aiming();
        kill(&world, 2);
        assert_eq!(archer.draw_arrow(SHOT), None);
        let fights = fights(&mut archer, SHOT);
        let cancelled = Fight::Done(Some(WeenieError::ActionCancelled));
        assert!(fights.contains(&cancelled), "{fights:?}");
        let forward = world.lock().sessions[&1].body.state().motion.forward;
        assert_eq!(forward, None, "they don't aim anymore");
    }

    #[test]
    fn archers_stop_aiming_to_heal() {
        let (world, archer, _target) = aiming();
        world
            .lock()
            .sessions
            .get_mut(&1)
            .unwrap()
            .details
            .traits
            .vitals[0] = 1;
        let start = archer.start_healing(READY, 1).unwrap().unwrap();
        assert_eq!(start.state.motion.forward, None);
        assert_eq!(start.state.motion.stance, Stance::Missiles(Launcher::Bow));
        assert_eq!(start.state.gestures.count(), 1);
        let state = world.lock();
        assert_eq!(state.sessions[&1].body.state().motion.forward, None);
        assert_eq!(state.sessions[&1].nocked(), Some(ARROWS));
    }

    /// They ask for the other one while the bar fills for another shot at the first.
    #[test]
    fn archers_go_on_with_the_next_target_if_one_is_too_far_away() {
        let (world, mut archer, target) = aiming();
        let here = *world.lock().sessions[&1].body.position();
        let _near = another_target(&world);
        archer.look(READY);
        archer.draw_arrow(SHOT);
        archer.release(SHOT, Some(7));
        let attack = |now, target| {
            archer.attack(now, CombatMode::MISSLE, target, AttackHeight::Medium, 1.0);
        };
        attack(SHOT, 2);
        let pauses = |world: &World| {
            let state = world.lock();
            let attack = state.sessions[&1].attack.as_ref();
            attack.is_some_and(|it| matches!(it.stage, Stage::Waiting(_)))
        };
        let steps = |from: f64| (1..100).map(move |i| from + f64::from(i) * 0.1);
        let pause = steps(SHOT).find(|now| {
            world.expire(*now);
            pauses(&world)
        });
        let pause = pause.unwrap();
        world.lock().teleport(pause, 2, here.ahead(60.0, 0.0));
        target.finish_loading(pause);
        attack(pause, 3);
        let aimed = steps(pause).find(|now| {
            world.expire(*now);
            archer.next_shot(*now).is_some()
        });
        let fights = fights(&mut archer, pause);
        assert!(aimed.is_some(), "{fights:?}");
        let state = world.lock();
        assert_eq!(state.sessions[&1].attack.as_ref().unwrap().order.target, 3);
    }

    #[test]
    fn archers_go_on_with_the_next_target_if_one_dies_while_they_aim() {
        let (world, mut archer, _target) = aiming();
        let _near = another_target(&world);
        archer.look(READY);
        archer.attack(READY, CombatMode::MISSLE, 3, AttackHeight::Medium, 0.0);
        kill(&world, 2);
        assert_eq!(archer.draw_arrow(SHOT), None);
        {
            let state = world.lock();
            let session = &state.sessions[&1];
            assert_eq!(session.attack.as_ref().map(|it| it.order.target), Some(3));
            assert_eq!(session.body.state().motion.forward, None);
            assert_eq!(session.nocked(), Some(ARROWS));
        }
        world.expire(SHOT + 0.1);
        assert!(archer.next_shot(SHOT + 0.1).is_some());
        // The client isn't told that the first shot begins, but that every later one does.
        let mut seen = fights(&mut archer, SHOT + 0.1);
        seen.retain(|it| matches!(it, Fight::Began | Fight::Done(_)));
        assert_eq!(seen, [Fight::Done(None), Fight::Began]);
    }

    /// The client was told that a shot began, and waits until it hears that it's over.
    #[test]
    fn a_shot_at_whoever_dies_is_over_before_the_next_one_begins() {
        let (world, mut archer, _target) = aiming();
        let _near = another_target(&world);
        archer.draw_arrow(SHOT);
        archer.release(SHOT, Some(7));
        let mut open = false;
        let mut switched = false;
        for step in 1..200 {
            let now = SHOT + f64::from(step) / 20.0;
            world.expire(now);
            for fight in fights(&mut archer, now) {
                match fight {
                    Fight::Began => {
                        assert!(!open, "the last one isn't over");
                        open = true;
                    }
                    Fight::Done(_) => open = false,
                    _ => {}
                }
            }
            if !switched && archer.next_shot(now).is_some() {
                assert!(open);
                archer.attack(now, CombatMode::MISSLE, 3, AttackHeight::Medium, 0.0);
                kill(&world, 2);
                switched = true;
            }
            if archer.draw_arrow(now).is_some() {
                archer.release(now, Some(6));
            }
        }
        assert!(switched);
    }

    #[test]
    fn logging_off_ends_a_shot() {
        let cancelled = Fight::Done(Some(WeenieError::ActionCancelled));
        let is_done = |it: &Fight| matches!(it, Fight::Done(_));
        // The arrow is still on the bow.
        let (world, mut archer, _target) = aiming();
        archer.look(READY);
        archer.log_off(READY).unwrap();
        let seen = fights(&mut archer, READY);
        assert!(seen.contains(&cancelled), "{seen:?}");
        assert_eq!(archer.draw_arrow(SHOT), None);
        world.expire(LATER);
        assert!(!fights(&mut archer, LATER).iter().any(is_done));

        // It has left.
        let (world, mut archer, _target) = aiming();
        archer.draw_arrow(SHOT);
        archer.release(SHOT, Some(7));
        archer.look(SHOT);
        archer.log_off(SHOT).unwrap();
        assert!(!fights(&mut archer, SHOT).iter().any(is_done));
        let end = SHOT + 4.8;
        world.expire(end);
        let seen = fights(&mut archer, end);
        let done: Vec<_> = seen.iter().filter(|it| is_done(it)).collect();
        assert_eq!(done, [&Fight::Done(None)], "{seen:?}");
    }

    /// While the store takes its time
    #[test]
    fn whoever_dies_before_the_arrow_flies_does_not_shoot() {
        let (world, archer, _target) = aiming();
        assert_eq!(archer.draw_arrow(SHOT), Some(ARROWS));
        kill(&world, 1);
        archer.release(SHOT, Some(7));
        let before = health(&world);
        world.expire(LATER);
        assert_eq!(health(&world), before);
    }

    #[test]
    fn arrows_do_not_follow_those_who_teleport_away() {
        let (world, archer, target) = aiming();
        assert_eq!(archer.draw_arrow(SHOT), Some(ARROWS));
        archer.release(SHOT, Some(7));
        let mut away = Position::HOLTBURG;
        away.cell = 0x0101_0001;
        world.lock().teleport(SHOT, 2, away);
        target.finish_loading(SHOT);
        let before = health(&world);
        world.expire(LATER);
        assert_eq!(health(&world), before);
    }

    /// Weapons get stronger with Blood Drinker, and that counts for what they shoot too.
    #[test]
    fn stronger_weapons_shoot_harder() {
        let lost = |bonus: f32| {
            let (world, archer, _target) = aiming();
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.details.traits.aura.damage = bonus;
            drop(state);
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            let before = health(&world);
            world.expire(LATER);
            before - health(&world)
        };
        assert!(lost(1000.0) > 10 * lost(0.0));
    }

    /// The bow is reloaded sooner after a shot, too. That Heart Seeker doesn't help shots is from
    /// ACE.
    #[test]
    fn auras_reload_faster_but_do_not_help_to_aim() {
        let shoot = |change: fn(&mut WeaponAura)| {
            let (world, archer, _target) = aiming();
            let mut state = world.lock();
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            traits.missile_weapons = 100;
            change(&mut traits.aura);
            drop(state);
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            let state = world.lock();
            let skill = state.flights.arrows().next().unwrap().skill;
            (skill, state.sessions[&1].body.state().motion.forward)
        };
        let (skill, forward) = shoot(|_| {});
        let Some(Forward::Reload(speed)) = forward else {
            panic!("{forward:?}");
        };
        let (same_skill, forward) = shoot(|aura| (aura.attack, aura.haste) = (0.5, 10.0));
        assert_eq!(same_skill, skill);
        assert!(matches!(forward, Some(Forward::Reload(faster)) if faster > speed));
    }

    #[test]
    fn spells_on_a_bow_change_the_damage_of_its_arrows() {
        const BLOOD_LOATHER: u16 = 36;
        let lost = |points| {
            let (world, archer, _target) = aiming();
            archer.set_age(0.0, 0);
            let mut state = world.lock();
            let held = &mut state.sessions.get_mut(&1).unwrap().held;
            let bow = held.iter_mut().find(|it| it.id != ARROWS).unwrap();
            crate::world::tests::enchant(bow, BLOOD_LOATHER, points);
            let held = held.clone();
            drop(state);
            archer.hold(&held);
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            let before = health(&world);
            world.expire(LATER);
            before - health(&world)
        };
        let [less, same, more] = [-1000.0, 0.0, 1000.0].map(lost);
        assert!(less < same && same * 10 < more, "{less} {same} {more}");
    }

    /// Change the archer's bow.
    fn change_bow(world: &World, change: impl FnOnce(&mut Definition)) {
        let mut state = world.lock();
        let held = &mut state.sessions.get_mut(&1).unwrap().held;
        let bow = held.iter_mut().find(|it| it.id != ARROWS).unwrap();
        change(Arc::make_mut(&mut bow.stack.definition));
    }

    #[test]
    fn bows_change_the_damage_of_their_arrows() {
        let lost = |factor| {
            let (world, archer, _target) = aiming();
            change_bow(&world, |bow| bow.damage_factor = factor);
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            let before = health(&world);
            world.expire(LATER);
            before - health(&world)
        };
        assert!(lost(Some(100.0)) > 10 * lost(None));
        assert!(lost(None) > lost(Some(0.0)));
    }

    #[test]
    fn faster_bows_shoot_faster() {
        let lasts = |speed| {
            let (world, mut archer, _target) = aiming();
            change_bow(&world, |bow| bow.missile_speed = Some(speed));
            archer.draw_arrow(SHOT);
            archer.release(SHOT, Some(7));
            let fights = fights(&mut archer, SHOT);
            let mut launched = fights.iter().filter_map(|it| match it {
                Fight::Launched(flying) => Some(flying.path.lasts),
                _ => None,
            });
            launched.next().unwrap()
        };
        assert!(lasts(45.0) < 0.6 * lasts(22.5));
    }

    /// Only a mistake in the database can make one.
    #[test]
    fn a_bow_without_a_speed_does_not_shoot() {
        for speed in [None, Some(0.0)] {
            let (world, mut archer, _target) = aiming();
            change_bow(&world, |bow| bow.missile_speed = speed);
            assert_eq!(archer.draw_arrow(SHOT), None);
            let fights = fights(&mut archer, SHOT);
            let cancelled = Fight::Done(Some(WeenieError::ActionCancelled));
            assert!(fights.contains(&cancelled), "{fights:?}");
            archer.attack(LATER, CombatMode::MISSLE, 2, AttackHeight::Medium, 0.0);
            assert_eq!(archer.next_shot(LATER), None);
        }
    }

    #[test]
    fn a_shot_costs_as_much_with_an_empty_bar() {
        let stamina = |world: &World| world.lock().sessions[&1].details.traits.vitals[1];
        let (world, _archer, _target) = aiming();
        let fresh = Arc::new(World::new());
        let _other = enter(&fresh, 1);
        assert_eq!(stamina(&fresh) - stamina(&world), 2);
    }
}
