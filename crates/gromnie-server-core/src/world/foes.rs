//! How monsters fight back: they attack players and pets who come close. How they get to them is in
//! `chases`.
//!
//! Pets fight them in the same way, but whom they take is in `pet_fights`. Whoever can fight whom is
//! up to `State::may_attack`. While there are no players, monsters do nothing.
//!
//! Like the rest of a fight, all of this happens in `World::expire`, and there's
//! nothing to do for a monster that nobody is near.
//!
//! TODO: In retail and in ACE, a monster only looks for another target from time to
//! time, and prefers those who are close or hurt it most. Here, it can be anyone in
//! reach each time.

use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, DamageLocation};

use super::State;
use super::chases::{GETTING_READY, Walk, Whereabouts};
use super::clinging::Cling;
use super::examine::roll;
use super::fights::{Attempt, Fight, MAX_WAITING, Strike, is_due, since};
use super::monster_archery::PAUSE;
use super::monster_magic::{KnownSpell, Plan};
use super::monsters::Living;
use super::player_deaths::Blow;
use crate::bows::Launcher;
use crate::cloaks::{self, Harm};
use crate::combat::{
    MONSTER_POWER, UNARMED_TIME, USUAL_BLOW, blood, cry, pick, strength_factor, swing_speed,
};
use crate::monsters::Attack;
use crate::movement::{Forward, Position, Snapshot, Stance};

/// The longest pause between two swings, in seconds. It's random. ACE has the same
/// unless a monster has another one, and it fits the captures of Drudge Skulkers: half
/// of their swings came up to half a second after the one before ended.
const LONGEST_PAUSE: f64 = 1.0;

/// A monster that looks this close to its target doesn't turn before it casts or shoots, in
/// radians. In the captures, they turned by as little as a few degrees.
pub(super) const SMALLEST_TURN: f64 = 0.02;

/// What a monster in a fight does.
#[derive(Clone, Debug)]
pub(super) enum Stage {
    /// It swings at this time, or runs after someone: the one whom it fought before, if
    /// it can.
    Waiting { until: f64, last: Option<u32> },
    /// It's on its way to a target, or home.
    Walking(Walk),
    /// It turns to its target until then, and casts or shoots as it has planned.
    Turning { target: u32, until: f64 },
    /// The hit lands at the first time, unless it did already, and the swing ends at
    /// the second one.
    Swinging {
        target: u32,
        attack: Attack,
        lands: Option<f64>,
        ends: f64,
    },
    /// It casts a spell. That works at the first time, unless it did already, and it's over at
    /// the second one.
    Casting {
        target: u32,
        spell: Arc<KnownSpell>,
        lands: Option<f64>,
        ends: f64,
    },
    /// It puts an arrow on its bow until then.
    Reloading { until: f64, last: Option<u32> },
    /// It aims at its target, and the arrow leaves the bow then.
    Aiming { target: u32, until: f64 },
}

/// A hit on a player.
pub(super) struct Hit {
    /// How much health it takes, and how much it would without the player's resistance
    pub(super) damage: u32,
    pub(super) unresisted: u32,
    pub(super) height: AttackHeight,
    /// The part of the body that it lands on.
    pub(super) location: DamageLocation,
    /// Where the attacker is.
    pub(super) from: Position,
}

fn pause() -> f64 {
    roll() * LONGEST_PAUSE
}

impl Living {
    pub(super) fn state(&self) -> Snapshot {
        let mut state = Snapshot::at(self.monster.position);
        if self.is_roused {
            state.motion.stance = match self.archer {
                Some(_) => Stance::Missiles(Launcher::Bow),
                None => Stance::BareHands,
            };
        }
        state.sequences.movement = self.motions;
        state.sequences.position = self.positions;
        state.run_rate = self.monster.legs.run_rate;
        state
    }

    /// Lose this much stamina. In the captures, each swing and each attack on it cost monsters
    /// about one point, and each shot two.
    pub(super) fn tire(&mut self, cost: u32) {
        self.stamina = self.stamina.saturating_sub(cost);
    }

    /// Start with another motion. Clients also hear where it is.
    pub(super) fn moves(&mut self, fights: bool) -> Snapshot {
        self.cling = None;
        self.is_roused = fights;
        self.motions = self.motions.wrapping_add(1);
        self.positions = self.positions.wrapping_add(1);
        self.state()
    }

    /// Fall down and die, in the stance that it's in.
    pub(super) fn falls(&mut self) -> Snapshot {
        let mut state = self.moves(self.is_roused);
        state.motion.forward = Some(Forward::Dead);
        state
    }

    /// Each height that the monster can attack at is as likely, and then each way to do
    /// that. That's as in ACE (`GetCombatManeuver` in `Monster_Melee.cs`), and as often
    /// as in the captures.
    fn pick_attack(&self) -> Option<Attack> {
        let mut heights: Vec<&AttackHeight> = Vec::new();
        for attack in &self.monster.attacks {
            if !heights.contains(&&attack.height) {
                heights.push(&attack.height);
            }
        }
        let height = *pick(&heights, roll())?;
        let attacks = self.monster.attacks.iter();
        let attacks: Vec<&Attack> = attacks.filter(|it| it.height == *height).collect();
        pick(&attacks, roll()).copied().cloned()
    }
}

impl State {
    /// Do what's due for all monsters.
    pub(super) fn go_on_with_monsters(&mut self, now: f64) {
        if self.sessions.is_empty() {
            self.monsters.all_mut().for_each(Living::settle);
            return;
        }
        let foes: Vec<Whereabouts> = self.foes().collect();
        let busy = self.monsters.in_a_fight_or_near(&foes);
        for id in busy {
            self.go_on_with_monster(id, now);
        }
        self.pass_time(now);
    }

    fn go_on_with_monster(&mut self, id: u32, now: f64) {
        // Each step makes the next one due later, so this ends. A spell with the pause and the
        // turn before it has four.
        const MOST_STEPS: usize = 6;
        self.cling(id, now);
        for _ in 0..MOST_STEPS {
            let Some(living) = self.monsters.get_mut(id) else {
                return;
            };
            match &mut living.stage {
                None => {
                    self.look_around(id, now);
                    return;
                }
                Some(Stage::Waiting { until, last }) if is_due(*until, now) => {
                    let (at, last) = (since(*until, now), *last);
                    self.fight_someone(id, last, at, now);
                }
                Some(Stage::Walking(_)) => {
                    self.go_on_walking(id, now);
                    return;
                }
                Some(Stage::Turning { target, until }) if is_due(*until, now) => {
                    let (at, target) = (since(*until, now), *target);
                    if self.may_attack(id, target).is_ok() {
                        self.begin_attack(id, target, at);
                    } else {
                        self.wait(id, at, None);
                    }
                }
                Some(Stage::Swinging {
                    target,
                    attack,
                    lands,
                    ..
                }) if lands.is_some_and(|at| is_due(at, now)) => {
                    *lands = None;
                    let (target, attack) = (*target, attack.clone());
                    self.land_swing(id, target, &attack, now);
                }
                Some(Stage::Casting {
                    target,
                    spell,
                    lands,
                    ..
                }) if lands.is_some_and(|at| is_due(at, now)) => {
                    *lands = None;
                    let (target, spell) = (*target, spell.clone());
                    self.throw_at(id, target, &spell, now);
                }
                Some(
                    Stage::Swinging {
                        target,
                        lands: None,
                        ends,
                        ..
                    }
                    | Stage::Casting {
                        target,
                        lands: None,
                        ends,
                        ..
                    },
                ) if is_due(*ends, now) => {
                    let last = *target;
                    // Those with a bow always stand there as long as before a shot.
                    let pause = living.archer.as_ref().map_or_else(pause, |_| PAUSE);
                    let next = since(*ends, now) + pause;
                    self.wait(id, next, Some(last));
                }
                Some(Stage::Reloading { until, last }) if is_due(*until, now) => {
                    let (at, last) = (since(*until, now), *last);
                    self.nock(id, last, at);
                }
                Some(Stage::Aiming { target, until }) if is_due(*until, now) => {
                    let (at, target) = (since(*until, now), *target);
                    self.shoot(id, target, at, now);
                }
                _ => return,
            }
        }
    }

    pub(super) fn is_archer(&self, id: u32) -> bool {
        self.monsters.get(id).is_some_and(|it| it.archer.is_some())
    }

    /// Turn to the foes who are near, if there are any to fight.
    fn look_around(&mut self, id: u32, now: f64) {
        if self.monsters.is_pet(id) {
            if self.sees_monster(id, now) {
                self.get_ready(id, None, now);
            }
        } else if !self.is_archer(id) && !self.in_reach_of(id).is_empty() {
            self.wait(id, now + pause(), None);
        } else if !self.noticed_by(id).is_empty() {
            self.get_ready(id, None, now);
        }
    }

    /// Do something else at this time.
    pub(super) fn wait(&mut self, id: u32, until: f64, last: Option<u32>) {
        if let Some(living) = self.monsters.get_mut(id) {
            living.stage = Some(Stage::Waiting { until, last });
        }
    }

    /// Attack someone in reach, or run after someone.
    pub(super) fn fight_someone(&mut self, id: u32, last: Option<u32>, at: f64, now: f64) {
        if self.monsters.is_pet(id) {
            self.fight_for_owner(id, last, at, now);
            return;
        }
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let target = match living.plan() {
            Plan::Swing => pick(&self.in_reach_of(id), roll()).copied(),
            Plan::Shoot => self.pick_near(id, last, |_| true),
            Plan::Cast(spell) => {
                self.pick_near(id, last, |target| self.is_in_range(id, target, &spell))
            }
        };
        // Someone with a bow doesn't come any closer, so it shoots at whom its spell can't reach.
        let target = target.or_else(|| {
            let target = self.pick_near(id, last, |_| true)?;
            let living = self.monsters.get_mut(id)?;
            living.archer.as_ref()?;
            living.plan = Some(Plan::Shoot);
            Some(target)
        });
        match target {
            Some(target) => self.attack(id, target, at),
            None => self.chase_someone(id, last, now),
        }
    }

    /// Swing at a target, shoot at it or cast a spell at it, as the monster has planned.
    pub(super) fn attack(&mut self, id: u32, target: u32, at: f64) {
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        if living.archer.as_ref().is_some_and(|it| !it.is_ready()) {
            // In the captures, it also did that before spells: 121 of 121 times.
            self.reload(id, Some(target), at);
        } else if !self.turns_to(id, target, at) {
            self.begin_attack(id, target, at);
        }
    }

    /// Turn to a target, if the monster needs to before it can do what it has planned. Returns
    /// whether it does.
    fn turns_to(&mut self, id: u32, target: u32, at: f64) -> bool {
        let there = self.place_of(target);
        let Some((living, there)) = self.monsters.get_mut(id).zip(there) else {
            return false;
        };
        // Clients turn it during a swing.
        let turns_first = !matches!(living.plan(), Plan::Swing);
        let here = living.monster.position;
        let angle = here.angle_to(&there);
        if !turns_first || angle < SMALLEST_TURN {
            return false;
        }
        let until = at + angle / living.turn_speed();
        living.stage = Some(Stage::Turning { target, until });
        let state = living.moves(true);
        let turn = Fight::Turn {
            by: id,
            state,
            target,
        };
        self.show_fight(&here, None, &turn);
        true
    }

    /// The same as `attack`, once the monster has turned.
    fn begin_attack(&mut self, id: u32, target: u32, at: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let plan = living.plan();
        living.plan = None;
        match plan {
            Plan::Swing => self.swing_at(id, target, at),
            Plan::Shoot => self.shoot_at(id, target, at),
            Plan::Cast(spell) => self.cast_at(id, target, spell, at),
        }
    }

    /// Whom to attack from afar: the one whom the monster fought, or someone else whom it
    /// notices.
    fn pick_near(&self, id: u32, last: Option<u32>, fits: impl Fn(u32) -> bool) -> Option<u32> {
        let last = last.filter(|last| self.chased(id, *last).is_some() && fits(*last));
        last.or_else(|| {
            let noticed = self.noticed_by(id).into_iter();
            let near: Vec<u32> = noticed.filter(|target| fits(*target)).collect();
            pick(&near, roll()).copied()
        })
    }

    /// The monster noticed someone who isn't in reach, or this player attacked it.
    pub(super) fn get_ready(&mut self, id: u32, attacker: Option<u32>, now: f64) {
        self.wait(id, now + GETTING_READY, attacker);
        if let Some(living) = self.monsters.get_mut(id) {
            if living.archer.is_some() {
                let until = now + Launcher::Bow.raising_time();
                let last = attacker;
                living.stage = Some(Stage::Waiting { until, last });
            }
            let (here, state) = (living.monster.position, living.moves(true));
            self.show_fight(&here, None, &Fight::Roused { monster: id, state });
        }
    }

    /// The foes whom this monster can attack from where it stands.
    pub(super) fn in_reach_of(&self, id: u32) -> Vec<u32> {
        let living = self.monsters.get(id).filter(|it| it.is_alive());
        let Some(living) = living else {
            return Vec::new();
        };
        let near = self.foes().filter(|it| living.reaches(it)).map(|it| it.id);
        near.filter(|target| self.may_attack(id, *target).is_ok())
            .collect()
    }

    /// Swing at a target.
    fn swing_at(&mut self, id: u32, target: u32, at: f64) {
        let there = self.place_of(target);
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let here = living.monster.position;
        let Some(attack) = living.pick_attack() else {
            living.stage = None;
            return;
        };
        if let Some(there) = there {
            Arc::make_mut(&mut living.monster).position = here.facing(&there);
        }
        // Near walls, it stays where it is, as the server doesn't know about those.
        let clings = there.is_some_and(|there| living.may_go_to(&there));
        let speed = swing_speed(living.monster.quickness, UNARMED_TIME);
        let after = |seconds: f64| at + seconds / f64::from(speed);
        let strike = Strike {
            by: id,
            target,
            command: attack.swing.command.clone(),
            speed,
            state: living.moves(true),
            clings,
        };
        living.tire(1);
        living.cling = clings.then(|| Cling::to(target, at));
        living.stage = Some(Stage::Swinging {
            target,
            lands: Some(after(attack.swing.lands)),
            ends: after(attack.swing.lasts),
            attack,
        });
        self.show_fight(&here, None, &Fight::MonsterSwing(strike));
    }

    /// See whether the monster hits the target, and what that does to it.
    fn land_swing(&mut self, id: u32, target: u32, attack: &Attack, now: f64) {
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        let attempt = Attempt {
            by: id,
            target,
            height: attack.target_height.clone(),
            skill: living.attack(now),
            is_missile: false,
            weapon: attack.damage,
            is_armed: false,
            kind: attack.kind,
            power: MONSTER_POWER,
            attribute: strength_factor(living.strength(now)),
            blow: USUAL_BLOW,
            from: living.monster.position,
        };
        self.try_to_hit(now, attempt);
    }

    /// Tell a player that they evaded an attack. Someone with a lot of news waiting
    /// misses it.
    pub(super) fn tell_evaded(&mut self, id: u32, attacker: String) {
        if let Some(session) = self.sessions.get_mut(&id)
            && session.fights.len() < MAX_WAITING
        {
            session.tell_own(Fight::Evaded(attacker));
        }
    }

    /// Hit a player, whom that can kill. Everyone near sees it, and those who fight
    /// read about it. If the attacker is a player, that's them too.
    pub(super) fn strike_player(&mut self, now: f64, target: u32, blow: &Blow, mut hit: Hit) {
        let whole = hit.damage;
        hit.damage = self.soften(Harm::Hit, blow.by, target, whole);
        // In the captures, there was only the sound of the hit when nothing was left.
        hit.unresisted = cloaks::scaled(hit.unresisted, hit.damage, whole);
        let Some(session) = self.sessions.get(&target) else {
            return;
        };
        let has_room = session.fights.len() < MAX_WAITING;
        let there = *session.body.position();
        let name = session.avatar.name.clone();
        let max = session.health().1;
        let share = f64::from(hit.damage) / f64::from(max.max(1));
        let sound = session.hit_sound(&hit.location);
        let left = session.health().0.saturating_sub(hit.damage);
        let (kind, damage, is_critical) = (blow.kind, hit.damage, blow.is_critical);
        let hurt = self.hurt_player(now, target, damage, blow);
        if !hurt.is_fatal {
            // The next one says how much health is left too.
            if has_room && let Some(session) = self.sessions.get_mut(&target) {
                session.tell_own(Fight::Hurt {
                    health: session.details.traits.vitals[0],
                    attacker: blow.name.into(),
                    kind,
                    damage,
                    share,
                    is_critical,
                    location: hit.location,
                });
            }
            if let Some(attacker) = self.sessions.get_mut(&blow.by) {
                attacker.tell_own(Fight::Hit {
                    name,
                    kind,
                    damage,
                    share,
                    is_critical,
                });
            }
            self.weave(Harm::Hit, target, damage);
        }
        let struck = Fight::Struck {
            target,
            height: hit.height,
            side: there.side_of(&hit.from),
            sound,
            blood: blood(hit.damage, left, max),
            wound: cry(hit.unresisted, max)
                .filter(|_| !hurt.is_fatal)
                .map(|volume| (kind, volume)),
        };
        self.show_fight(&there, None, &struck);
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::{CombatMode, DamageType, SkillAdvancementClass};

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::examine::Traits;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::{CHEVRON_CLOAK, PLAIN_CLOAK};
    use crate::monsters::{MonsterRecord, temporary};
    use crate::skills::{CREATION_SKILLS, ENDURANCE, MELEE_DEFENSE, QUICKNESS, STRENGTH, Skills};
    use crate::store::{MemoryStore, Played};
    use crate::world::chases::PLAYER_RADIUS;
    use crate::world::player_deaths::Life;
    use crate::world::{Presence, Sighting, World};

    /// A world with this monster, which doesn't walk. It stands 1 m from where players enter and always
    /// hits them.
    async fn world(change: impl Fn(&mut MonsterRecord)) -> Arc<World> {
        let [mut monster, ..] = temporary();
        monster.idles.clear();
        monster.cell = Position::HOLTBURG.cell;
        monster.home_radius = 0.0;
        monster.x = Position::HOLTBURG.origin[0] + 1.0;
        monster.y = Position::HOLTBURG.origin[1];
        monster.z = Position::HOLTBURG.origin[2];
        monster.melee_attack = 1000;
        change(&mut monster);
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        world
    }

    /// Enter with 1050 health.
    fn enter(world: &Arc<World>, now: f64, id: u32) -> Presence {
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 1045;
        stats.vitals[0].current = 1050;
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        world.enter(
            now,
            fellow,
            setup,
            String::new(),
            stats,
            crate::store::Played::default(),
        )
    }

    fn play(world: &Arc<World>, now: f64, id: u32) -> Presence {
        let mut player = enter(world, now, id);
        player.finish_loading(now);
        player.look(now);
        player
    }

    fn fights(player: &mut Presence, now: f64) -> Vec<Fight> {
        let sightings = player.look(now).into_iter();
        let fights = sightings.filter_map(|sighting| match sighting {
            Sighting::Fight(fight) => Some(fight),
            _ => None,
        });
        fights.collect()
    }

    fn targets(fights: &[Fight]) -> Vec<u32> {
        let targets = fights.iter().filter_map(|fight| match fight {
            Fight::MonsterSwing(strike) => Some(strike.target),
            _ => None,
        });
        targets.collect()
    }

    /// Let time pass from `from` to `to`, as a host does that looks this often.
    fn pass(world: &World, player: &mut Presence, from: f64, to: f64, interval: f64) -> Vec<Fight> {
        let mut seen = Vec::new();
        for step in 0..((to - from) / interval) as u32 {
            let now = from + f64::from(step) * interval;
            world.expire(now);
            let fights = fights(player, now).into_iter();
            seen.extend(fights.filter(|it| !matches!(it, Fight::OwnVital(..))));
        }
        seen
    }

    #[tokio::test]
    async fn the_pace_does_not_depend_on_the_host() {
        for interval in [0.02, 0.2] {
            // One attack that takes 1 s
            let world = world(|monster| {
                monster.quickness = 0;
                monster.attacks.truncate(1);
                monster.attacks[0].lasts = 1.0;
            });
            let world = world.await;
            let mut player = play(&world, 0.0, 1);
            let seen = pass(&world, &mut player, 0.0, 600.0, interval);
            // And then half a second on average
            let swings = targets(&seen).len();
            assert!((360..=440).contains(&swings), "{swings} at {interval}");
        }
    }

    #[tokio::test]
    async fn monsters_do_not_catch_up_after_a_pause() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        pass(&world, &mut player, 0.0, 5.0, 0.2);
        world.expire(1000.0);
        assert!(targets(&fights(&mut player, 1000.0)).len() <= 1);
        // The clock can also go back.
        let seen = pass(&world, &mut player, 0.0, 5.0, 0.2);
        assert!((2..=9).contains(&targets(&seen).len()), "{seen:?}");
    }

    #[tokio::test]
    async fn nobody_is_attacked_while_their_client_loads() {
        let world = world(|_| {}).await;
        let mut player = enter(&world, 0.0, 1);
        player.look(0.0);
        assert_eq!(pass(&world, &mut player, 0.0, 20.0, 0.2), []);
        player.finish_loading(20.0);
        let seen = pass(&world, &mut player, 20.0, 40.0, 0.2);
        assert!(!targets(&seen).is_empty());
    }

    #[tokio::test]
    async fn a_monster_attacks_everyone_in_reach() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        let _other = play(&world, 0.0, 2);
        let targets = targets(&pass(&world, &mut player, 0.0, 60.0, 0.2));
        assert!(targets.contains(&1) && targets.contains(&2), "{targets:?}");
    }

    #[tokio::test]
    async fn monsters_without_attacks_are_peaceful() {
        let world = world(|monster| monster.attacks.clear()).await;
        let mut player = play(&world, 0.0, 1);
        assert_eq!(pass(&world, &mut player, 0.0, 20.0, 0.2), []);
    }

    /// How often a player with these stats evaded and how often they were hit, and how
    /// much stamina they lost. They have `stamina` again before each step.
    async fn defend(change: impl Fn(&mut CharacterStats), stamina: u32) -> [usize; 3] {
        let world = world(|monster| monster.melee_attack = 100).await;
        let mut player = play(&world, 0.0, 1);
        player.change_stance(0.0, CombatMode::MELEE);
        {
            let mut state = world.lock();
            let details = &mut state.sessions.get_mut(&1).unwrap().details;
            details.stats.vitals[0].innate = 100_000;
            details.stats.vitals[0].current = 100_000;
            change(&mut details.stats);
            details.traits = Traits::of(&details.stats);
        }
        let mut result = [0; 3];
        for step in 0..3000 {
            let vitals = |world: &World| {
                let mut state = world.lock();
                let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
                std::mem::replace(&mut traits.vitals[1], stamina)
            };
            vitals(&world);
            let now = f64::from(step) * 0.2;
            // Nothing comes back in between.
            world.lock().go_on_with_monsters(now);
            result[2] += (stamina - vitals(&world)) as usize;
            for fight in fights(&mut player, now) {
                match fight {
                    Fight::Evaded(_) => result[0] += 1,
                    Fight::Hurt { .. } => result[1] += 1,
                    _ => {}
                }
            }
        }
        result
    }

    fn train_melee_defense(stats: &mut CharacterStats) {
        let mut classes = [0; CREATION_SKILLS];
        classes[MELEE_DEFENSE as usize] = SkillAdvancementClass::Trained as u32;
        stats.skills = Skills::choose(&classes, 1).unwrap();
    }

    #[tokio::test]
    async fn the_exhausted_do_not_evade() {
        let quick = |stats: &mut CharacterStats| stats.attributes[QUICKNESS].innate = 600;
        let [evaded, hit, _] = defend(quick, 10).await;
        assert!(evaded > 100 && hit < evaded / 4, "{evaded} {hit}");
        let [evaded, hit, lost] = defend(quick, 0).await;
        assert!(hit > 100 && evaded < hit / 4, "{evaded} {hit}");
        assert_eq!(lost, 0);
    }

    #[tokio::test]
    async fn some_attacks_cost_those_who_trained_nothing() {
        let endure = |stats: &mut CharacterStats| stats.attributes[ENDURANCE].innate = 290;
        let [evaded, hit, lost] = defend(endure, 10).await;
        assert_eq!(evaded + hit, lost, "untrained");
        let trained = |stats: &mut CharacterStats| {
            train_melee_defense(stats);
            endure(stats);
        };
        let [evaded, hit, lost] = defend(trained, 10).await;
        let share = lost as f64 / (evaded + hit) as f64;
        assert!((0.17..0.41).contains(&share), "{share}");
    }

    #[tokio::test]
    async fn heavy_hits_wound_players() {
        let world = world(|monster| {
            monster.attacks.truncate(1);
            monster.attacks[0].damage = 200.0;
            monster.attacks[0].variance = 0.0;
            monster.attacks[0].kind = DamageType::PIERCING.bits();
        });
        let world = world.await;
        let mut player = play(&world, 0.0, 1);
        let seen = pass(&world, &mut player, 0.0, 10.0, 0.2);
        let hits = seen.iter().filter_map(|fight| match fight {
            Fight::Hurt { health, share, .. } => Some((*health, *share)),
            _ => None,
        });
        let hits: Vec<(u32, f64)> = hits.collect();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|(_, share)| *share >= 0.2));
        let wounds = seen.iter().filter_map(|fight| match fight {
            Fight::Struck { wound, .. } => Some(*wound),
            _ => None,
        });
        let wounds: Vec<Option<(DamageType, f32)>> = wounds.collect();
        // Later ones can kill them.
        let (kind, volume) = wounds[0].unwrap();
        assert_eq!(kind, DamageType::PIERCING);
        assert!((f64::from(volume) - (0.5 + hits[0].1 / 2.0)).abs() < 1e-6);
    }

    /// The chance is 25% each time.
    #[tokio::test]
    async fn a_hit_that_kills_does_not_set_off_the_spell_of_a_cloak() {
        let world = world(|_| ()).await;
        let player = play(&world, 0.0, 1);
        player.wear_cloak(CHEVRON_CLOAK, 5);
        let strike = |health| {
            let mut state = world.lock();
            let ari = state.sessions.get_mut(&1).unwrap();
            ari.life = Life::Mortal;
            ari.details.traits.max_vitals[0] = 200;
            ari.details.traits.vitals[0] = health;
            ari.fights.clear();
            let blow = Blow {
                by: 7,
                name: "Drudge",
                kind: DamageType::SLASHING,
                is_critical: false,
            };
            let hit = Hit {
                damage: 200,
                unresisted: 200,
                height: AttackHeight::Medium,
                location: DamageLocation::Chest,
                from: Position::HOLTBURG,
            };
            state.strike_player(0.0, 1, &blow, hit);
            drop(state);
            player.take_woven()
        };
        assert!((0..200).all(|_| strike(200).is_none()));
        assert!((0..200).any(|_| strike(201).is_some()));
    }

    /// The player's resistance leaves half here.
    #[tokio::test]
    async fn nobody_cries_out_if_a_cloak_left_nothing() {
        let world = world(|_| ()).await;
        let player = play(&world, 0.0, 1);
        player.wear_cloak(PLAIN_CLOAK, 5);
        let mut state = world.lock();
        let wounds = (0..500).find_map(|_| {
            let ari = state.sessions.get_mut(&1).unwrap();
            ari.details.traits.max_vitals[0] = 200;
            ari.details.traits.vitals[0] = 200;
            ari.fights.clear();
            let blow = Blow {
                by: 7,
                name: "Drudge",
                kind: DamageType::SLASHING,
                is_critical: false,
            };
            let hit = Hit {
                damage: 150,
                unresisted: 300,
                height: AttackHeight::Medium,
                location: DamageLocation::Chest,
                from: Position::HOLTBURG,
            };
            state.strike_player(0.0, 1, &blow, hit);
            let fights = &state.sessions[&1].fights;
            let wounds = fights.iter().filter_map(|it| match it {
                Fight::Struck { wound, .. } => Some(wound.is_some()),
                _ => None,
            });
            let is_reduced = fights.iter().any(|it| matches!(it, Fight::Magic(_)));
            is_reduced.then(|| wounds.collect::<Vec<_>>())
        });
        assert_eq!(wounds, Some(vec![false]));
    }

    #[tokio::test]
    async fn how_loud_players_cry_out_does_not_depend_on_their_resistance() {
        let world = world(|monster| {
            monster.attacks.truncate(1);
            // 30% of their health
            monster.attacks[0].damage = 315.0;
            monster.attacks[0].variance = 0.0;
            monster.strength = 10;
        });
        let world = world.await;
        let mut player = play(&world, 0.0, 1);
        // That leaves half of any damage.
        world.lock().change_stats(0.0, 1, |stats| {
            stats.attributes[STRENGTH].innate = 490;
        });
        let seen = pass(&world, &mut player, 0.0, 10.0, 0.2);
        let hit = seen.iter().position(|fight| match fight {
            Fight::Hurt { is_critical, .. } => !is_critical,
            _ => false,
        });
        let [Fight::Hurt { damage, .. }, Fight::Struck { wound, .. }, ..] = &seen[hit.unwrap()..]
        else {
            panic!("{seen:?}");
        };
        assert_eq!(*damage, 158);
        assert_eq!(wound.as_ref().unwrap().1, 0.65);
    }

    #[tokio::test]
    async fn blood_never_plays_faster_than_in_retail() {
        let world = world(|monster| {
            for attack in &mut monster.attacks {
                attack.damage = 10_000.0;
            }
        });
        let world = world.await;
        let mut player = play(&world, 0.0, 1);
        let seen = pass(&world, &mut player, 0.0, 5.0, 0.2).into_iter();
        let blood = seen.filter_map(|fight| match fight {
            Fight::Struck { blood, .. } => Some(blood),
            _ => None,
        });
        assert_eq!(blood.collect::<Vec<_>>(), [Some(1.0)]);
    }

    #[tokio::test]
    async fn someone_who_does_not_look_misses_hits_but_still_gets_them() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        // Not for so long that they die
        for step in 0..1500 {
            world.expire(f64::from(step) * 0.2);
        }
        assert!(world.lock().sessions[&1].fights.len() <= MAX_WAITING + 1);
        fights(&mut player, 300.0);
        let seen = pass(&world, &mut player, 300.0, 310.0, 0.2);
        let told = seen.iter().rev().find_map(|fight| match fight {
            Fight::Hurt { health, .. } => Some(*health),
            _ => None,
        });
        assert_eq!(told, player.vitals().map(|vitals| vitals[0]));
    }

    /// How much health a player has who logged off after a fight, and what was taken
    /// then in order to store it.
    fn log_off(world: &World, mut player: Presence) -> (u32, Played) {
        pass(world, &mut player, 0.0, 10.0, 0.2);
        let played = player.take_played().unwrap();
        player.log_off(10.0).unwrap();
        let mut health = 0;
        for step in 0..200 {
            health = player.vitals().map_or(health, |vitals| vitals[0]);
            world.expire(10.0 + f64::from(step) * 0.1);
        }
        assert!(!world.has(1));
        (health, played)
    }

    /// Also while they stand frozen after a fight. Usually, it's 1 in 10.
    #[tokio::test]
    async fn monsters_only_make_critical_hits_on_those_who_log_off() {
        for (leaves, fought_at) in [(false, None), (true, None), (true, Some(0.0))] {
            let world = world(|_| {}).await;
            let mut player = play(&world, 0.0, 1);
            world.lock().sessions.get_mut(&1).unwrap().fought_at = fought_at;
            if leaves {
                let is_delayed = player.log_off(0.0).unwrap().is_delayed;
                assert_eq!(is_delayed, fought_at.is_some());
            }
            let mut critical = Vec::new();
            for _ in 0..100 {
                let mut state = world.lock();
                let session = state.sessions.get_mut(&1).unwrap();
                session.details.traits.vitals[0] = 1050;
                let (id, attack) = {
                    let living = state.monsters.all_mut().next().unwrap();
                    (living.monster.id, living.monster.attacks[0].clone())
                };
                state.land_swing(id, 1, &attack, 0.0);
                drop(state);
                critical.extend(fights(&mut player, 0.0).iter().filter_map(|it| match it {
                    Fight::Hurt { is_critical, .. } => Some(*is_critical),
                    _ => None,
                }));
            }
            assert!(critical.len() > 50, "{critical:?}");
            assert_eq!(critical.iter().all(|it| *it), leaves, "{critical:?}");
        }
    }

    #[tokio::test]
    async fn hits_while_someone_leaves_count_when_they_come_back() {
        // Fast enough to hit them before they're gone
        let world = world(|monster| monster.quickness = 1000).await;
        let (health, played) = log_off(&world, play(&world, 0.0, 1));
        let stored = played.vitals.unwrap()[0];
        assert!(health < stored, "{health} {stored}");
        // If that couldn't be stored, the newer ones still count.
        world.return_played(1, played);
        let mut player = enter(&world, 100.0, 1);
        assert_eq!(player.vitals().unwrap()[0], health);
        // The client only knew what was stored.
        let [_, stamina, mana] = player.vitals().unwrap();
        let own = [(0, health), (1, stamina), (2, mana)];
        let own = own.map(|(index, vital)| Fight::OwnVital(index, vital));
        assert_eq!(fights(&mut player, 100.0), own);
        let state = world.lock();
        let fellow = state.fellowships.vitals_of(1);
        assert_eq!(fellow.unwrap()[0], health);
    }

    #[tokio::test]
    async fn a_monster_without_strength_hits_less_and_not_as_hard() {
        // All of its skill is from its strength. That's so much that it can't miss by chance.
        let world = world(|monster| {
            monster.melee_attack = 1000;
            (monster.strength, monster.coordination) = (3000, 0);
        });
        let world = world.await;
        let mut player = play(&world, 0.0, 1);
        {
            // Enough to survive the first fight.
            let mut state = world.lock();
            let details = &mut state.sessions.get_mut(&1).unwrap().details;
            details.stats.vitals[0].innate = 100_000;
            details.stats.vitals[0].current = 100_000;
            details.traits = Traits::of(&details.stats);
        }
        let mut fight = |from: f64| {
            let seen = pass(&world, &mut player, from, from + 30.0, 0.2);
            let evaded = seen.iter().filter(|it| matches!(it, Fight::Evaded(_)));
            let damage = seen.iter().filter_map(|it| match it {
                Fight::Hurt { damage, .. } => Some(*damage),
                _ => None,
            });
            (evaded.count(), damage.max())
        };
        let (evaded, most) = fight(0.0);
        assert_eq!(evaded, 0);
        assert!(most > Some(10), "{most:?}");
        let mut weakness = crate::spells::temporary()
            .into_iter()
            .find(|it| it.id == 3)
            .unwrap();
        weakness.points = -2990.0;
        for living in world.lock().monsters.all_mut() {
            living.enchant(30.0, &weakness, 2);
        }
        let (evaded, most) = fight(30.0);
        assert!(evaded > 0);
        assert!(most < Some(10), "{most:?}");
    }

    /// Two monsters that don't fight each other yet: the second is this far north of the first,
    /// which looks north.
    async fn two_monsters(north: f32) -> (Arc<World>, [u32; 2]) {
        let start = Position::HOLTBURG;
        let [mut first, mut second, ..] = temporary();
        for (monster, north) in [(&mut first, 0.0), (&mut second, north)] {
            monster.idles.clear();
            monster.cell = start.cell;
            [monster.x, monster.y, monster.z] = start.origin;
            monster.y += north;
            (monster.qw, monster.qz) = (1.0, 0.0);
        }
        let ids = [first.id, second.id];
        let store = MemoryStore::new().with_monsters(vec![first, second]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        assert!(world.load_monsters(&store).await.unwrap().is_empty());
        (world, ids)
    }

    #[tokio::test]
    async fn a_monster_can_swing_at_a_creature() {
        let (world, [first, second]) = two_monsters(-2.0).await;
        let mut state = world.lock();
        state.attack(first, second, 0.0);
        let there = state.place_of(second).unwrap();
        let living = state.monsters.get(first).unwrap();
        assert!(living.monster.position.angle_to(&there) < 0.001);
        assert!(living.cling.is_some());
        let stage = living.stage.clone();
        assert!(matches!(stage, Some(Stage::Swinging { target, .. }) if target == second));
    }

    /// Only pets and players are foes of a monster.
    #[tokio::test]
    async fn monsters_do_not_hurt_each_other() {
        let (world, [first, second]) = two_monsters(1.0).await;
        let _player = play(&world, 0.0, 1);
        let mut state = world.lock();
        let health = state.health_of(second);
        assert!(!state.noticed_by(first).contains(&second));
        assert!(!state.in_reach_of(first).contains(&second));
        assert_eq!(state.chased(first, second), None);
        let attack = state.monsters.get(first).unwrap().monster.attacks[0].clone();
        for _ in 0..50 {
            state.land_swing(first, second, &attack, 0.0);
        }
        assert_eq!(state.health_of(second), health);
    }

    #[tokio::test]
    async fn how_wide_a_target_is_depends_on_what_it_is() {
        let (world, [first, _]) = two_monsters(1.0).await;
        let _player = play(&world, 0.0, 1);
        let state = world.lock();
        let radius = |id: u32| state.whereabouts(id).unwrap().radius;
        let own = state.monsters.get(first).unwrap().monster.legs.radius;
        assert_eq!([radius(1), radius(first)], [PLAYER_RADIUS, own]);
        assert_ne!(own, PLAYER_RADIUS);
        assert!(state.whereabouts(2).is_none());
    }

    /// With strength 155, it does 2.1 times what its fist does, and twice that if it's critical.
    /// The player has no armor, and resists nothing.
    #[tokio::test]
    async fn how_hard_a_monster_hits() {
        let world = world(|monster| {
            monster.attacks.truncate(1);
            monster.attacks[0].damage = 10.0;
            monster.attacks[0].variance = 0.0;
            monster.strength = 155;
            monster.melee_attack = 100_000;
        });
        let world = world.await;
        let mut player = play(&world, 0.0, 1);
        {
            let mut state = world.lock();
            let details = &mut state.sessions.get_mut(&1).unwrap().details;
            details.stats.vitals[0].innate = 1_000_000;
            details.stats.vitals[0].current = 1_000_000;
            details.traits = Traits::of(&details.stats);
        }
        let seen = pass(&world, &mut player, 0.0, 600.0, 0.2);
        let hits = seen.iter().filter_map(|it| match it {
            Fight::Hurt {
                damage,
                is_critical,
                ..
            } => Some((*damage, *is_critical)),
            _ => None,
        });
        let hits: std::collections::BTreeSet<_> = hits.collect();
        assert_eq!(hits, [(21, false), (42, true)].into());
    }

    #[tokio::test]
    async fn a_swing_does_nothing_to_someone_who_got_away() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        let mut now = 0.0;
        while targets(&pass(&world, &mut player, now, now + 0.1, 0.05)).is_empty() {
            now += 0.1;
            assert!(now < 10.0);
        }
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        let away = session.body.position().ahead(20.0, 0.0);
        session.body.teleport(now, away);
        session.body.finish_loading();
        drop(state);
        let seen = pass(&world, &mut player, now + 0.1, now + 10.0, 0.1);
        let is_attack = |it: &Fight| matches!(it, Fight::Hurt { .. } | Fight::Evaded(_));
        assert!(!seen.iter().any(is_attack), "{seen:?}");
    }

    #[tokio::test]
    async fn a_weakening_curse_makes_hits_of_monsters_weaker() {
        let world = world(|monster| monster.melee_attack = 100_000).await;
        let mut player = play(&world, 0.0, 1);
        {
            let mut state = world.lock();
            let details = &mut state.sessions.get_mut(&1).unwrap().details;
            details.stats.vitals[0].innate = 100_000;
            details.stats.vitals[0].current = 100_000;
            details.traits = Traits::of(&details.stats);
        }
        let mut most = |from: f64| {
            let seen = pass(&world, &mut player, from, from + 30.0, 0.2);
            let damage = seen.iter().filter_map(|it| match it {
                Fight::Hurt { damage, .. } => Some(*damage),
                _ => None,
            });
            damage.max()
        };
        assert!(most(0.0) > Some(0));
        let mut spells = crate::spells::temporary().into_iter();
        let mut curse = spells.find(|it| it.id == 5379).unwrap();
        (curse.points, curse.lasts) = (1_000_000.0, 60);
        for living in world.lock().monsters.all_mut() {
            living.enchant(30.0, &curse, 2);
        }
        assert_eq!(most(30.0), Some(0));
    }

    /// Only how long that took
    #[tokio::test]
    async fn nothing_else_is_kept_of_those_who_leave_unharmed() {
        let world = world(|monster| monster.melee_attack = 0).await;
        let mut player = play(&world, 0.0, 1);
        player.recall(0.0);
        player.look(0.0);
        player.take_played();
        player.log_off(0.0).unwrap();
        drop(player);
        let lately = |world: &World| world.lock().unsaved.get(&1).copied();
        world.expire(1000.0);
        assert!(!world.has(1));
        assert_eq!(lately(&world), Some(Played::for_seconds(5)));
    }

    /// The stored stats don't have the health that someone lost.
    #[tokio::test]
    async fn news_about_someone_does_not_heal_them() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        pass(&world, &mut player, 0.0, 10.0, 0.2);
        let vitals = player.vitals();
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 1045;
        player.set_stats(10.0, &stats);
        assert_eq!(player.vitals(), vitals);
        player.update(10.0, Fellow::new(1, "Player 1", &stats));
        assert_eq!(world.lock().fellowships.vitals_of(1), vitals);
    }

    #[tokio::test]
    async fn another_connection_goes_on_with_the_same_health() {
        let world = world(|_| {}).await;
        let mut player = play(&world, 0.0, 1);
        pass(&world, &mut player, 0.0, 10.0, 0.2);
        let vitals = player.vitals().unwrap();
        assert!(vitals[0] < 1050);
        let second = enter(&world, 10.0, 1);
        assert_eq!(second.vitals(), Some(vitals));
        assert_eq!(player.vitals(), None);
    }
}
