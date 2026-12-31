//! How monsters get around: they run after players whom they notice, and go home once they
//! have lost them. While they're calm, some take short walks: see `idling`.
//!
//! As in retail, they don't look for a way around anything: they go straight ahead. Clients
//! walk them on their own after they hear where to, and keep them on the ground. The server
//! works out where they are from how fast they go.
//!
//! The server doesn't know where walls are. So each monster has a circle of open ground
//! around its home, and only goes after players in it. Then every straight line that it takes
//! is in the circle too. In dungeons, it's a rectangle of floor instead, which can lie in
//! several rooms: see `monsters::floors`. So monsters there don't follow anyone around a corner,
//! through most doorways or to another floor, and leave those alone who are behind a wall.
//!
//! TODO: In retail, monsters went much further, until they were stuck or 96 m or more away
//! from the player. That needs the heights of the ground, and somebody who looks where they
//! could go.

use std::sync::Arc;

use super::State;
use super::examine::roll;
use super::fights::{Fight, is_due};
use super::foes::Stage;
use super::monsters::Living;
use crate::combat::pick;
use crate::monsters::{Floor, Legs, Monster};
use crate::movement::{Body, Position, Snapshot};

/// How often clients hear where a monster is while it's on its way, in seconds. It's what
/// retail did.
const NEWS_INTERVAL: f64 = 1.0;
/// How long a monster stands in its stance for fighting before it runs, in seconds. In the
/// captures, it's from 0.1 to 2.8, and this is in the middle.
pub(super) const GETTING_READY: f64 = 1.3;
/// Those who are further away from home than this run there, in meters. It's what clients are
/// told about each way.
pub(crate) const WALKING_RANGE: f32 = 15.0;
/// How wide a player is from the middle, in meters. It's from the setups of humans in
/// client_portal.dat.
pub(super) const PLAYER_RADIUS: f64 = 0.6788;
/// Positions are rounded, so a monster can be this far away from where it stops, in meters.
pub(super) const ROUNDING: f64 = 0.01;
/// How much space a monster leaves to the point that it strolls toward, in meters. It's
/// what retail told clients about chickens.
pub(crate) const STROLL_SPACE: f32 = 2.0;
/// How far from its point The Chicken stopped at a run, in meters: from 2.48 to 2.60 in the
/// captures.
const CROSSING_SPACE: f64 = 2.55;
/// How much faster than in their animation monsters walk on a stroll. It's what retail told
/// clients about chickens, and how fast those were in the captures.
pub(crate) const STROLL_SPEED: f32 = 2.0;
/// The same for how they turn: clients add half of it to turns while something runs. That
/// fits how long chickens took in the captures.
const STROLL_TURN: f64 = RUNNING_TURN * STROLL_SPEED as f64;
/// How much faster than in their animation monsters turn when they run. The rate of their run
/// counts too: that fits how The Chicken turned in the captures. Those who ran at a player also
/// turned this much faster for the rest of the fight, before they cast.
const RUNNING_TURN: f64 = 1.5;
/// How much longer a stroll takes if there's any way to walk, in seconds: to start and to
/// stop. It's how much longer chickens took in the captures than their way and their turns.
const STOPPING: f64 = 1.0;
/// A monster on a stroll only walks if the way is longer than the first, and then goes at
/// least as far as the second, in meters. In the captures, chickens didn't walk for up to
/// 0.27 m, and went 0.95 m when it was from 0.46 m on.
const SHORT_WAYS: [f64; 2] = [0.36, 0.95];

/// Where a monster goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Course {
    /// To a player or a creature, who was `at` this place when it began, until there's only so
    /// much space between them.
    After {
        target: u32,
        at: Position,
        stops_at: f32,
    },
    Home(Position),
    /// Toward this point, just to pass the time. At the end, it looks north.
    Stroll(Position),
    /// The same at a run, for The Chicken. At the end, it looks back to where it came from.
    Crossing {
        to: Position,
        /// Where that is, in degrees clockwise from north.
        back: f32,
    },
}

impl Course {
    fn passes_time(&self) -> bool {
        matches!(self, Self::Stroll(_) | Self::Crossing { .. })
    }

    /// How fast a monster turns on its way, in radians per second.
    fn turn_speed(&self, legs: &Legs) -> f64 {
        let faster = match self {
            Self::Crossing { .. } => RUNNING_TURN * f64::from(legs.run_rate),
            _ => STROLL_TURN,
        };
        legs.turn_speed * faster
    }
}

/// A monster that's on its way.
#[derive(Clone, Debug)]
pub(super) struct Walk {
    pub(super) course: Course,
    /// Where it runs to now: whoever it runs after can move.
    to: Position,
    /// In m/s
    speed: f64,
    /// When it was where it is.
    /// On a stroll, it turns until then first.
    moved_at: f64,
    /// When clients heard where it is.
    told_at: f64,
    /// How far from there it stops, in meters. Home is 0. Whoever it runs after keeps some space
    /// around them, and this is from the middle of one to the middle of the other.
    space: f64,
    /// How long it takes to stop after a stroll, in seconds.
    stops_for: f64,
    /// When a stroll is over. It only turns until then.
    ends_at: Option<f64>,
}

/// What a client that sees a monster for the first time is told about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bearing {
    pub(crate) state: Snapshot,
    /// Where it goes at the moment.
    pub(crate) course: Option<Course>,
}

/// Where someone is whom a monster can fight: a player or a creature.
pub(super) struct Whereabouts {
    pub(super) id: u32,
    pub(super) position: Position,
    /// The same, or where they jumped.
    footing: Position,
    /// How wide they are from the middle, in meters.
    pub(super) radius: f64,
}

impl Whereabouts {
    fn of_player(id: u32, body: &Body) -> Self {
        Self {
            id,
            position: *body.position(),
            footing: body.footing(),
            radius: PLAYER_RADIUS,
        }
    }

    fn of_creature(monster: &Monster) -> Self {
        Self {
            id: monster.id,
            position: monster.position,
            footing: monster.position,
            radius: monster.legs.radius,
        }
    }
}

impl Living {
    pub(super) fn bearing(&self) -> Bearing {
        let course = match &self.stage {
            Some(Stage::Walking(walk)) => Some(walk.course),
            _ => None,
        };
        let state = self.state();
        Bearing { state, course }
    }

    /// How fast it turns to someone whom it fights, in radians per second.
    pub(super) fn turn_speed(&self) -> f64 {
        let faster = if self.has_run { RUNNING_TURN } else { 1.0 };
        self.monster.legs.turn_speed * faster
    }

    /// Whether it does nothing, or only passes the time.
    pub(super) fn is_calm(&self) -> bool {
        match &self.stage {
            None => true,
            Some(Stage::Walking(walk)) => walk.course.passes_time(),
            _ => false,
        }
    }

    fn goes_home(&self) -> bool {
        matches!(&self.stage, Some(Stage::Walking(walk)) if matches!(walk.course, Course::Home(_)))
    }

    /// Whether it would fight this target at all.
    pub(super) fn may_fight(&self, target: u32) -> bool {
        let attacks = !self.monster.attacks.is_empty() || self.archer.is_some();
        attacks && (!self.monster.is_peaceful || self.provoked_by.contains(&target))
    }

    /// The floor that it doesn't leave, if it's in a dungeon.
    fn floor(&self) -> Option<&Floor> {
        match &self.bond {
            Some(bond) => bond.trail.ground()?.floor.as_ref(),
            None => self.monster.floor.as_ref(),
        }
    }

    /// Whether it may go to this place.
    pub(super) fn may_go_to(&self, there: &Position) -> bool {
        match &self.bond {
            Some(bond) => bond
                .trail
                .ground()
                .is_some_and(|it| it.has_ground_at(there)),
            None => self.monster.has_ground_around(&self.placed.position, there),
        }
    }

    /// The same, without getting into a wall.
    pub(super) fn has_room_at(&self, there: &Position) -> bool {
        match self.floor() {
            Some(floor) => floor.has_room_at(there, self.monster.legs.radius as f32),
            None => self.may_go_to(there),
        }
    }

    /// Whether it can hit this target from where it stands. In a dungeon, there can be a wall
    /// between it and those who aren't on its floor. It only fights them if they attacked it.
    pub(super) fn reaches(&self, target: &Whereabouts) -> bool {
        let is_open = match &self.monster.floor {
            Some(floor) => floor.has(&target.footing) || self.provoked_by.contains(&target.id),
            None => true,
        };
        let here = &self.monster.position;
        is_open && self.may_fight(target.id) && here.can_strike(&target.position)
    }

    /// Whether it can hit this target from where it stands, or sees it and can run to it.
    fn notices(&self, target: &Whereabouts) -> bool {
        let there = &target.footing;
        let awareness = self.monster.legs.awareness;
        let sees = self.monster.position.is_in_range(there, awareness) && self.may_go_to(there);
        self.reaches(target) || sees && self.may_fight(target.id)
    }

    /// Whether it's worth a look at what it could do, with these foes.
    pub(super) fn is_busy(&self, foes: &[Whereabouts]) -> bool {
        // Pets have foes of their own.
        self.is_alive()
            && (self.stage.is_some()
                || self.bond.is_some()
                || foes.iter().any(|it| self.notices(it)))
    }

    /// Be back at home right away, and calm.
    pub(super) fn settle(&mut self) {
        self.provoked_by.clear();
        self.cling = None;
        if self.is_alive() && self.stage.take().is_some() {
            self.monster = self.placed.clone();
            self.plan = None;
            self.put_arrow_away();
            self.is_roused = false;
            self.has_run = false;
        }
    }

    /// Take it as far as it got by now on its way to this place, up to this far before it.
    /// Returns how far it still has to go, in meters.
    fn walk_on(&mut self, there: &Position, space: f64, now: f64) -> f64 {
        let Some(Stage::Walking(walk)) = &mut self.stage else {
            return 0.0;
        };
        walk.to = *there;
        // If the clock was set back, it stands still for a moment.
        let far = walk.speed * (now - walk.moved_at).max(0.0);
        walk.moved_at = now;
        let here = self.monster.position;
        let left = here.distance(there) - space;
        self.goes_to(here.facing(there).toward(there, far.min(left).max(0.0)));
        left - far
    }

    /// In a dungeon, that can be in another room.
    pub(super) fn goes_to(&mut self, position: Position) {
        let position = self.floor().map_or(position, |floor| floor.put(position));
        Arc::make_mut(&mut self.monster).position = position;
    }
}

impl Monster {
    /// Whether the open ground around `home`, where it lives, reaches this place.
    fn has_ground_around(&self, home: &Position, there: &Position) -> bool {
        if let Some(floor) = &self.floor {
            return floor.has(there);
        }
        let radius = self.legs.home_radius;
        radius > 0.0 && home.is_in_range(there, radius)
    }

    /// The same for one that's at home.
    pub(super) fn has_ground_at(&self, there: &Position) -> bool {
        self.has_ground_around(&self.position, there)
    }
}

impl State {
    /// Everyone whom monsters look for to fight: players and pets.
    pub(super) fn foes(&self) -> impl Iterator<Item = Whereabouts> {
        let players = self.sessions.iter();
        let players = players.map(|(id, it)| Whereabouts::of_player(*id, &it.body));
        let pets = self.monsters.pets();
        let pets = pets.filter(|(_, it, bond)| it.is_alive() && !bond.is_leaving);
        players.chain(pets.map(|(_, it, _)| Whereabouts::of_creature(&it.monster)))
    }

    /// Where a player or a living creature is.
    pub(super) fn whereabouts(&self, id: u32) -> Option<Whereabouts> {
        let player = self.sessions.get(&id);
        let player = player.map(|it| Whereabouts::of_player(id, &it.body));
        player.or_else(|| self.monsters.living(id).map(Whereabouts::of_creature))
    }

    /// Where a target stands that this monster could run to.
    pub(super) fn chased(&self, id: u32, target: u32) -> Option<Position> {
        self.may_attack(id, target).ok()?;
        let there = self.whereabouts(target)?.footing;
        let living = self.monsters.get(id)?;
        let is_possible = match living.bond {
            Some(_) => self.may_fight_for_owner(id, target),
            None => living.may_fight(target) && living.may_go_to(&there),
        };
        is_possible.then_some(there)
    }

    /// The foes whom this monster notices.
    pub(super) fn noticed_by(&self, id: u32) -> Vec<u32> {
        let Some(living) = self.monsters.get(id) else {
            return Vec::new();
        };
        let near = self.foes().filter(|it| living.notices(it)).map(|it| it.id);
        near.filter(|target| self.may_attack(id, *target).is_ok())
            .collect()
    }

    /// Nobody is in reach. Run after the one whom the monster fought, or after someone else
    /// whom it notices. If there's nobody, it goes home.
    pub(super) fn chase_someone(&mut self, id: u32, last: Option<u32>, now: f64) {
        if self.monsters.is_pet(id) {
            self.fight_for_owner(id, last, now, now);
            return;
        }
        if self.is_archer(id) {
            // It never comes any closer.
            self.go_home(id, now);
            return;
        }
        let last = last.and_then(|last| Some((last, self.chased(id, last)?)));
        let next = last.or_else(|| {
            let noticed = self.noticed_by(id).into_iter();
            let near: Vec<_> = noticed
                .filter_map(|target| Some((target, self.chased(id, target)?)))
                .collect();
            pick(&near, roll()).copied()
        });
        let Some((target, at)) = next else {
            self.go_home(id, now);
            return;
        };
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        let legs = living.monster.legs;
        let course = Course::After {
            target,
            at,
            stops_at: legs.stops_at,
        };
        self.set_out(id, course, &at, legs.run_speed, now);
    }

    pub(super) fn go_home(&mut self, id: u32, now: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let home = living.way_home();
        let left = living.monster.position.distance(&home);
        if left < ROUNDING {
            self.calm_down(id);
            return;
        }
        let legs = living.monster.legs;
        let runs = left > f64::from(WALKING_RANGE);
        let speed = if runs {
            legs.run_speed
        } else {
            legs.walk_speed
        };
        self.set_out(id, Course::Home(home), &home, speed, now);
    }

    /// The monster attacked by this player may fight them from now on. If it's calm or on its
    /// way home, it goes after them, even if they're too far away for it to notice them.
    ///
    /// In the captures, monsters ran at players who had shot at them from up to 80 m away. In
    /// ACE, one whose target is too far away goes home and forgets them. Here, that's anyone
    /// outside the circle or off the floor that it doesn't leave.
    ///
    /// Pets don't care who attacks them.
    pub(super) fn provoke(&mut self, id: u32, by: u32, now: f64) {
        if self.monsters.is_pet(id) {
            return;
        }
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        living.provoked_by.insert(by);
        let was_calm = living.is_calm();
        if !was_calm && !living.goes_home() {
            return;
        }
        // It sees by itself who's in reach.
        if !self.in_reach_of(id).contains(&by) && !self.go_after(id, by, now) {
            // It does nothing about them, so it forgets them, unless that's all that it
            // fights for.
            if let Some(living) = self.monsters.get_mut(id)
                && !living.monster.is_peaceful
            {
                living.provoked_by.remove(&by);
            }
            return;
        }
        if was_calm {
            self.call_others(id, by, now);
        }
    }

    /// A monster that's calm or on its way home goes after this player, even if it doesn't
    /// notice them. Returns whether it can.
    pub(super) fn go_after(&mut self, id: u32, player: u32, now: f64) -> bool {
        if self.chased(id, player).is_none() {
            return false;
        }
        let Some(living) = self.monsters.get_mut(id) else {
            return false;
        };
        let goes_home = living.goes_home();
        // Clients had it walk on since the host looked last.
        if let Some(Stage::Walking(walk)) = &living.stage
            && walk.ends_at.is_none()
        {
            let (there, space) = (walk.to, walk.space);
            living.walk_on(&there, space, now);
        }
        if goes_home {
            self.fight_someone(id, Some(player), now, now);
        } else {
            self.get_ready(id, Some(player), now);
        }
        true
    }

    /// Go a few steps toward this point.
    pub(super) fn stroll(&mut self, id: u32, to: &Position, now: f64) {
        if let Some(living) = self.monsters.get(id) {
            let speed = living.monster.legs.walk_speed * f64::from(STROLL_SPEED);
            self.set_out(id, Course::Stroll(*to), to, speed, now);
        }
    }

    /// Run toward the point that's this far to the right and ahead of the monster's home, or
    /// back if it's there already.
    ///
    /// In the captures, each point was as far from where The Chicken stood, so it went
    /// somewhere else each time. Here, it always stops at the same two places.
    pub(super) fn cross(&mut self, id: u32, offset: [f64; 2], now: f64) {
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        let (here, home) = (living.monster.position, living.placed.position);
        let legs = &living.monster.legs;
        let point = home.beside(offset, 0.0);
        let far_end = home.facing(&point);
        let far_end = far_end.ahead(home.distance(&point) - CROSSING_SPACE, 0.0);
        let is_there = here.distance(&far_end) < here.distance(&home);
        let end = if is_there { home } else { far_end };
        if !living.may_go_to(&end) {
            return;
        }
        let way = here.facing(&end);
        let to = way.ahead(here.distance(&end) + CROSSING_SPACE, 0.0);
        let back = (way.degrees() + 180.0).rem_euclid(360.0) as f32;
        let speed = legs.run_speed;
        self.set_out(id, Course::Crossing { to, back }, &to, speed, now);
    }

    pub(super) fn set_out(&mut self, id: u32, course: Course, to: &Position, speed: f64, now: f64) {
        let target = match course {
            Course::After { target, .. } => self.whereabouts(target),
            _ => None,
        };
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let before = living.monster.position;
        let strolls = course.passes_time();
        let turning = if strolls {
            before.angle_to(to) / course.turn_speed(&living.monster.legs)
        } else {
            0.0
        };
        let space = match course {
            Course::Crossing { .. } => CROSSING_SPACE,
            _ => f64::from(STROLL_SPACE) + living.monster.legs.radius,
        };
        let (left, [shortest, least]) = (before.distance(to), SHORT_WAYS);
        let way = if left - space > shortest {
            (left - space).max(least)
        } else {
            0.0
        };
        let space = match course {
            Course::After { stops_at, .. } => {
                living.has_run = true;
                let radius = target.map_or(PLAYER_RADIUS, |it| it.radius);
                f64::from(stops_at) + living.monster.legs.radius + radius
            }
            Course::Home(_) => 0.0,
            Course::Stroll(_) | Course::Crossing { .. } => left - way,
        };
        living.goes_to(before.facing(to));
        living.stage = Some(Stage::Walking(Walk {
            course,
            to: *to,
            speed,
            moved_at: now + turning,
            told_at: now,
            space,
            stops_for: if way > 0.0 { STOPPING } else { 0.0 },
            ends_at: None,
        }));
        let (here, mut state) = (living.monster.position, living.moves(!strolls));
        if strolls {
            // Clients turn it.
            state.position = before;
        }
        let walks = Fight::SetOut {
            monster: id,
            state,
            course,
        };
        self.show_walk(&here, &walks);
    }

    fn calm_down(&mut self, id: u32) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        if living.is_roused {
            living.provoked_by.clear();
        }
        living.plan = None;
        living.has_run = false;
        living.put_arrow_away();
        let walked = matches!(living.stage.take(), Some(Stage::Walking(_)));
        if living.is_roused || walked {
            let (here, state) = (living.monster.position, living.moves(false));
            self.show_fight(&here, None, &Fight::Calmed { monster: id, state });
            self.tell_near([here; 2], None);
        }
    }

    /// Go on with the way to a target or home, or with a stroll.
    pub(super) fn go_on_walking(&mut self, id: u32, now: f64) {
        let Some(living) = self.monsters.get(id) else {
            return;
        };
        let Some(Stage::Walking(walk)) = &living.stage else {
            return;
        };
        let (course, space) = (walk.course, walk.space);
        let to = match course {
            Course::After { target, .. } => self.chased(id, target),
            Course::Home(to) | Course::Stroll(to) | Course::Crossing { to, .. } => Some(to),
        };
        let strolls = course.passes_time();
        let is_alone = strolls && self.noticed_by(id).is_empty();
        if is_alone && self.is_turning(id, now) {
            return;
        }
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let Some(Stage::Walking(walk)) = &mut living.stage else {
            return;
        };
        // It ran on to where the target was last.
        let there = to.unwrap_or(walk.to);
        let is_news = !(0.0..NEWS_INTERVAL).contains(&(now - walk.told_at));
        if is_news {
            walk.told_at = now;
        }
        let has_arrived = living.walk_on(&there, space, now) < ROUNDING;
        // Clients hear where it is with whatever it does next.
        match course {
            Course::After { .. } if to.is_none() => {
                self.chase_someone(id, None, now);
                return;
            }
            Course::After { target, .. } if has_arrived => {
                self.attack(id, target, now);
                return;
            }
            Course::Home(_) if self.sees_someone(id, now) => {
                // It's ready to fight already.
                self.fight_someone(id, None, now, now);
                return;
            }
            _ if strolls && !is_alone => {
                if self.is_archer(id) || self.in_reach_of(id).is_empty() {
                    self.get_ready(id, None, now);
                } else {
                    // Clients would have it walk on if it waited first.
                    self.fight_someone(id, None, now, now);
                }
                return;
            }
            _ if strolls && has_arrived => {
                self.look_up(id, now);
                self.is_turning(id, now);
                return;
            }
            _ => {}
        }
        if is_news || has_arrived {
            self.tell_where(id);
        }
        if has_arrived && self.monsters.is_pet(id) {
            // There can be more than one straight line on its way.
            self.go_home(id, now);
        } else if has_arrived {
            self.calm_down(id);
        }
    }

    /// Whether there's someone to fight for a monster or a pet that isn't in a fight.
    pub(super) fn sees_someone(&mut self, id: u32, now: f64) -> bool {
        match self.monsters.is_pet(id) {
            true => self.sees_monster(id, now),
            false => !self.noticed_by(id).is_empty(),
        }
    }

    /// Whether a monster on a stroll only turns at the moment. Once it's done with that at the
    /// end, it stands still.
    fn is_turning(&mut self, id: u32, now: f64) -> bool {
        let Some(living) = self.monsters.get(id) else {
            return false;
        };
        let Some(Stage::Walking(walk)) = &living.stage else {
            return false;
        };
        let Some(ends_at) = walk.ends_at else {
            return !is_due(walk.moved_at, now);
        };
        if is_due(ends_at, now) {
            self.tell_where(id);
            self.calm_down(id);
        }
        true
    }

    /// The end of a stroll: turn to where it looks then.
    fn look_up(&mut self, id: u32, now: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let here = living.monster.position;
        let Some(Stage::Walking(walk)) = &living.stage else {
            return;
        };
        let degrees = match walk.course {
            Course::Crossing { back, .. } => back,
            _ => 0.0,
        };
        let turning = here.angle_to_heading(degrees);
        let turning = turning / walk.course.turn_speed(&living.monster.legs);
        living.goes_to(here.heading_to(degrees));
        if let Some(Stage::Walking(walk)) = &mut living.stage {
            walk.ends_at = Some(now + turning + walk.stops_for);
        }
    }

    pub(super) fn tell_where(&mut self, id: u32) {
        if let Some(living) = self.monsters.get_mut(id) {
            living.positions = living.positions.wrapping_add(1);
            let (here, state) = (living.monster.position, living.state());
            self.show_walk(&here, &Fight::OnItsWay { monster: id, state });
        }
    }

    /// Show this to everyone near. The monster can also have come into their sight, or have
    /// gone out of it.
    fn show_walk(&mut self, here: &Position, walk: &Fight) {
        self.show_fight(here, None, walk);
        self.tell_near([*here; 2], None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{MonsterRecord, TileRecord, temporary};
    use crate::store::{MemoryStore, Played};
    use crate::world::{Presence, World};

    /// A world with a drudge that lives this far north of where players enter, and a player
    /// whom it can't kill.
    async fn world(north: f32) -> (Arc<World>, u32, Presence) {
        let [mut drudge, ..] = temporary();
        drudge.idles.clear();
        let [x, y, z] = Position::HOLTBURG.origin;
        let drudge = MonsterRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y: y + north,
            z,
            respawn: 60,
            ..drudge
        };
        let id = drudge.id;
        let (world, player) = world_of(drudge).await;
        (world, id, player)
    }

    /// A world with this monster, and a player whom it can't kill.
    async fn world_of(mut monster: MonsterRecord) -> (Arc<World>, Presence) {
        monster.melee_attack = 0;
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let player = enter(&world, 0.0);
        (world, player)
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

    /// Let time pass. Returns how far the monster was from its home, and from the player,
    /// each time.
    fn pass(world: &World, id: u32, from: f64, to: f64) -> Vec<[f64; 2]> {
        let steps = ((to - from) * 5.0).round() as u32;
        let steps = (1..=steps).map(|step| {
            world.expire(from + f64::from(step) * 0.2);
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let here = living.monster.position;
            let player = state.sessions.get(&1).map(|it| *it.body.position());
            let player = player.map_or(f64::NAN, |there| here.distance(&there));
            [here.distance(&living.placed.position), player]
        });
        steps.collect()
    }

    /// Put the player this far north of where they entered.
    fn put(world: &World, player: &mut Presence, now: f64, north: f64) {
        let mut place = Position::HOLTBURG;
        place.heading = [1.0, 0.0];
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.teleport(now, place.ahead(north, 0.0));
        drop(state);
        player.finish_loading(now);
    }

    #[tokio::test]
    async fn monsters_leave_those_alone_who_are_too_far_away() {
        let (world, id, _player) = world(10.1).await;
        let way = pass(&world, id, 0.0, 20.0);
        assert!(way.iter().all(|[home, _]| *home == 0.0));
        assert!(world.lock().monsters.get(id).unwrap().stage.is_none());
    }

    #[tokio::test]
    async fn a_monster_walks_home_and_can_notice_someone_on_the_way() {
        let (world, id, mut player) = world(9.0).await;
        pass(&world, id, 0.0, 5.0);
        // To the other side, out of the circle
        put(&world, &mut player, 5.0, 60.0);
        let way = pass(&world, id, 5.0, 10.0);
        let [first, .., last] = way[..] else {
            panic!("{way:?}");
        };
        // It has less than 15 m to go, so it walks 0.84 m/s.
        assert!(first[0] > last[0] && last[0] > 2.0, "{first:?} {last:?}");
        put(&world, &mut player, 10.0, 0.0);
        let way = pass(&world, id, 10.0, 13.0);
        assert!(way.last().unwrap()[1] < 3.0, "{way:?}");
    }

    /// It notices players within 10 m by itself.
    #[tokio::test]
    async fn a_monster_on_its_way_home_turns_to_whoever_attacks_it() {
        let (world, id, mut player) = world(9.0).await;
        pass(&world, id, 0.0, 5.0);
        put(&world, &mut player, 5.0, 60.0);
        pass(&world, id, 5.0, 8.0);
        // 20 m from its home
        put(&world, &mut player, 8.0, 29.0);
        let goes_home = |world: &World| {
            let state = world.lock();
            let stage = &state.monsters.get(id).unwrap().stage;
            matches!(stage, Some(Stage::Walking(walk)) if matches!(walk.course, Course::Home(_)))
        };
        assert!(goes_home(&world));
        let from_home = |world: &World| {
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let far = living.monster.position.distance(&living.placed.position);
            (far, living.monster.legs.walk_speed)
        };
        let (before, speed) = from_home(&world);
        // Between two looks of the host. Clients had it walk on.
        world.lock().provoke(id, 1, 8.15);
        assert!(!goes_home(&world));
        let step = before - from_home(&world).0;
        assert!((step - speed * 0.15).abs() < 0.01, "{step}");
        let way = pass(&world, id, 8.15, 13.15);
        assert!(way.last().unwrap()[1] < 3.0, "{way:?}");
    }

    /// As it can't get to them, it stays at home. It doesn't go after them later either.
    #[tokio::test]
    async fn a_monster_leaves_those_alone_who_attack_it_from_outside_its_circle() {
        let (world, id, mut player) = world(26.0).await;
        world.lock().provoke(id, 1, 0.0);
        let way = pass(&world, id, 0.0, 10.0);
        put(&world, &mut player, 10.0, 6.0);
        let later = pass(&world, id, 10.0, 20.0);
        assert!(way.iter().chain(&later).all(|[home, _]| *home == 0.0));
    }

    /// How far a drudge stands from whom it ran to, in meters: from the middle of one to the
    /// middle of the other.
    fn stopping_distance(state: &State, id: u32) -> f64 {
        let legs = state.monsters.get(id).unwrap().monster.legs;
        f64::from(legs.stops_at) + legs.radius + PLAYER_RADIUS
    }

    #[tokio::test]
    async fn a_monster_stops_a_bit_before_whom_it_runs_after() {
        let (world, id, _player) = world(9.0).await;
        let distance = |now: f64| {
            world.expire(now);
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let there = state.sessions[&1].body.position();
            let swings = matches!(living.stage, Some(Stage::Swinging { .. }));
            swings.then(|| living.monster.position.distance(there))
        };
        // It swings as soon as it's there.
        let mut distances = (1..200).filter_map(|step| distance(f64::from(step) * 0.05));
        let stops_at = distances.next().unwrap();
        assert!((stops_at - stopping_distance(&world.lock(), id)).abs() < 0.01);
    }

    #[tokio::test]
    async fn how_close_a_monster_comes_to_a_creature_depends_on_how_wide_that_is() {
        let [mut drudge, _, mut golem, ..] = temporary();
        for (monster, north) in [(&mut drudge, 0.0), (&mut golem, 9.0)] {
            monster.idles.clear();
            monster.cell = Position::HOLTBURG.cell;
            [monster.x, monster.y, monster.z] = Position::HOLTBURG.origin;
            monster.y += north;
        }
        let (id, target) = (drudge.id, golem.id);
        let store = MemoryStore::new().with_monsters(vec![drudge, golem]);
        let world = World::new();
        world.load_npcs(&store).await.unwrap();
        assert!(world.load_monsters(&store).await.unwrap().is_empty());
        let mut state = world.lock();
        let at = state.place_of(target).unwrap();
        let course = Course::After {
            target,
            at,
            stops_at: 1.0,
        };
        state.set_out(id, course, &at, 5.0, 0.0);
        let [own, others] = [id, target].map(|id| state.whereabouts(id).unwrap().radius);
        assert!(others > PLAYER_RADIUS + 0.1, "{others}");
        let stage = &state.monsters.get(id).unwrap().stage;
        let space = match stage {
            Some(Stage::Walking(walk)) => walk.space,
            _ => panic!("{stage:?}"),
        };
        assert!((space - (1.0 + own + others)).abs() < 0.001, "{space}");
    }

    #[tokio::test]
    async fn a_monster_runs_to_where_someone_was_who_vanished() {
        let (world, id, _player) = world(9.0).await;
        pass(&world, id, 0.0, 2.0);
        let mut state = world.lock();
        let place = |state: &State| state.monsters.get(id).unwrap().monster.position;
        let there = *state.sessions[&1].body.position();
        let before = place(&state).distance(&there);
        assert!(before > stopping_distance(&state, id) + 1.0);
        // Nobody can be hurt while their client loads.
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.teleport(2.0, there.ahead(500.0, 0.0));
        state.go_on_with_monsters(20.0);
        let left = place(&state).distance(&there);
        assert!((left - stopping_distance(&state, id)).abs() < 0.01);
        let living = state.monsters.get(id).unwrap();
        assert!(living.goes_home());
    }

    /// Clients have it run on until they hear about something else, so it doesn't jump back.
    #[tokio::test]
    async fn nothing_of_the_way_is_lost_when_a_monster_turns_back() {
        let (world, id, mut player) = world(9.0).await;
        // It starts after 1.4 s, and runs for half a second.
        let way = pass(&world, id, 0.0, 1.8);
        let [ran, _] = *way.last().unwrap();
        put(&world, &mut player, 1.8, 60.0);
        world.expire(2.0);
        let state = world.lock();
        let living = state.monsters.get(id).unwrap();
        assert!(
            matches!(&living.stage, Some(Stage::Walking(walk)) if matches!(walk.course, Course::Home(_)))
        );
        let turns = living.monster.position.distance(&living.placed.position);
        let step = living.monster.legs.run_speed * 0.2;
        assert!((turns - ran - step).abs() < 0.01, "{ran} {turns}");
    }

    /// Someone who jumps next to a monster, but outside of its circle, is out of reach in the
    /// air. It can't run after them either.
    #[tokio::test]
    async fn nobody_can_hold_a_monster_up_by_jumping() {
        let (world, id, mut player) = world(9.0).await;
        pass(&world, id, 0.0, 5.0);
        put(&world, &mut player, 5.0, 60.0);
        // It finishes its swing first.
        pass(&world, id, 5.0, 8.0);
        {
            let mut state = world.lock();
            let living = state.monsters.get_mut(id).unwrap();
            // Its circle is so small now that the player is outside, 3 m away from it.
            let monster = Arc::make_mut(&mut living.monster);
            monster.legs.home_radius = 1.0;
            let below = monster.position;
            let session = state.sessions.get_mut(&1).unwrap();
            session.body.jump_from(below, 6.0);
        }
        let way = pass(&world, id, 8.0, 10.0);
        assert!(way.windows(2).all(|two| two[1][0] < two[0][0]), "{way:?}");
    }

    #[tokio::test]
    async fn a_monster_is_back_home_when_everyone_left() {
        let (world, id, player) = world(9.0).await;
        assert!(pass(&world, id, 0.0, 5.0).last().unwrap()[0] > 5.0);
        drop(player);
        let way = pass(&world, id, 5.0, 40.0);
        assert_eq!(way.last().unwrap()[0], 0.0);
        let state = world.lock();
        let living = state.monsters.get(id).unwrap();
        assert!(living.stage.is_none() && !living.is_roused);
    }

    #[tokio::test]
    async fn a_monster_dies_where_it_is_and_comes_back_at_home() {
        let (world, id, mut player) = world(9.0).await;
        pass(&world, id, 0.0, 5.0);
        world.lock().hurt_monster(5.0, 1, id, 1000);
        let fallen = pass(&world, id, 5.0, 8.0);
        assert!(fallen.iter().all(|[home, _]| *home > 5.0), "{fallen:?}");
        put(&world, &mut player, 8.0, 60.0);
        let way = pass(&world, id, 8.0, 70.0);
        assert_eq!(way.last().unwrap()[0], 0.0);
        assert!(world.lock().monsters.is_alive(id));
    }

    /// Nothing breaks if the host stops for a while, or its clock goes back.
    #[tokio::test]
    async fn odd_clocks_do_not_send_monsters_away() {
        let (world, id, _player) = world(9.0).await;
        for now in [0.0, 1.4, 2000.0, 2.0, 2.2, -50.0, f64::MAX, 3.0, 5.0, 7.0] {
            world.expire(now);
            let state = world.lock();
            let living = state.monsters.get(id).unwrap();
            let here = living.monster.position;
            assert!(here.distance(&living.placed.position) <= 9.0, "{here:?}");
        }
    }

    /// A dungeon with one monster, which has 8 m of floor to each side of its home, in two
    /// rooms. The player stands at this place in the same landblock.
    async fn dungeon(place: [f32; 3]) -> (Arc<World>, u32, Presence) {
        let [mut drudge, ..] = temporary();
        drudge.idles.clear();
        (drudge.x, drudge.y, drudge.z) = (0.0, 0.0, 0.0);
        drudge.home_radius = 0.0;
        drudge.floor = 1;
        let half = |cell: u32, west: f32, east: f32| TileRecord {
            cell,
            west,
            south: -8.0,
            east,
            north: 8.0,
        };
        drudge.tiles = vec![half(0x0107_0100, -8.0, 1.0), half(0x0107_0101, 1.0, 8.0)];
        drudge.cell = drudge.tiles[0].cell;
        let id = drudge.id;
        let (world, player) = world_of(drudge).await;
        stand(&world, 0.0, place);
        (world, id, player)
    }

    /// Put the player at this place in the dungeon.
    fn stand(world: &World, now: f64, place: [f32; 3]) {
        let place = Position::new(0x0107_0101, place, [1.0, 0.0, 0.0, 0.0]).unwrap();
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.teleport(now, place);
        session.body.finish_loading();
    }

    #[tokio::test]
    async fn a_monster_in_a_dungeon_goes_home_when_a_player_leaves_its_floor() {
        let (world, id, _player) = dungeon([7.9, 0.0, 0.0]).await;
        let way = pass(&world, id, 0.0, 5.0);
        assert!(way.last().unwrap()[0] > 4.0, "{way:?}");
        let cell = |world: &World| world.lock().monsters.get(id).unwrap().monster.position.cell;
        assert_eq!(cell(&world), 0x0107_0101);
        stand(&world, 5.0, [9.0, 0.0, 0.0]);
        let way = pass(&world, id, 5.0, 20.0);
        assert_eq!(way.last().unwrap()[0], 0.0, "{way:?}");
        assert_eq!(cell(&world), 0x0107_0100);
    }

    /// Players can hit monsters through walls, as the server doesn't know about those. So the
    /// monster may do that too, but it doesn't start.
    #[tokio::test]
    async fn a_monster_in_a_dungeon_only_fights_someone_beyond_its_floor_who_attacked_it() {
        let (world, id, _player) = dungeon([8.5, 0.0, 0.0]).await;
        let state = &mut *world.lock();
        let living = state.monsters.get_mut(id).unwrap();
        let near = Position::new(0x0107_0101, [7.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]).unwrap();
        let mut placed = (*living.placed).clone();
        placed.position = near;
        living.monster = Arc::new(placed);
        assert!(state.in_reach_of(id).is_empty());
        assert!(state.noticed_by(id).is_empty());
        state.provoke(id, 1, 0.0);
        assert_eq!(state.in_reach_of(id), [1]);
        assert_eq!(state.noticed_by(id), [1]);
        // It still can't go there.
        assert_eq!(state.chased(id, 1), None);
    }

    /// It did nothing about the attack, so it doesn't strike them through a wall later either.
    #[tokio::test]
    async fn a_monster_in_a_dungeon_forgets_an_attacker_whom_it_cannot_get_to() {
        let (world, id, _player) = dungeon([14.0, 0.0, 0.0]).await;
        let state = &mut *world.lock();
        state.provoke(id, 1, 0.0);
        let living = state.monsters.get_mut(id).unwrap();
        assert!(living.stage.is_none());
        // A step away from the player, who is still beyond its floor
        Arc::make_mut(&mut living.monster).position.origin[0] = 7.9;
        let body = &mut state.sessions.get_mut(&1).unwrap().body;
        let near = Position::new(0x0107_0101, [8.5, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]).unwrap();
        body.teleport(1.0, near);
        body.finish_loading();
        assert!(state.in_reach_of(id).is_empty());
    }

    /// Someone in the air is still on the floor that they jumped from.
    #[tokio::test]
    async fn a_monster_in_a_dungeon_fights_on_when_its_target_jumps() {
        let (world, id, _player) = dungeon([1.5, 0.0, 0.0]).await;
        let state = &mut *world.lock();
        let body = &mut state.sessions.get_mut(&1).unwrap().body;
        let below = *body.position();
        body.jump_from(below, 3.5);
        assert_eq!(state.in_reach_of(id), [1]);
    }
}
