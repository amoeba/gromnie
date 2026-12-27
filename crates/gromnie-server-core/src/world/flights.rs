//! Bolts on their way. What they do is decided when they arrive.
//!
//! The caster's connection wakes up for that. `World::expire` does the rest.

use asheron_rs::enums::{AttackHeight, Sound};

use super::examine::roll;
use super::fights::{Fight, MAX_WAITING, is_due};
use super::monsters::share;
use super::{Presence, State};
use crate::bolts::{Bolt, Path, path};
use crate::combat::{hit_chance, splatter};
use crate::deaths::describe_kill;
use crate::items::LAST_ITEM_ID;
use crate::movement::Position;
use crate::spells::SpellRecord;

/// How often a spell of war magic does more damage: ACE's `defaultMagicCritFrequency`.
const CRITICAL_CHANCE: f64 = 0.05;
/// How long clients know a bolt after it hit, in seconds. It took 4.97 to 5.05 in the
/// captures.
const BURNT_OUT: f64 = 5.0;
/// The IDs of bolts come after those of items. They're used again when all were.
const FIRST_ID: u32 = LAST_ITEM_ID + 1;
const IDS: u32 = u32::MAX - FIRST_ID;

/// A bolt that clients are told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Flying {
    pub(crate) id: u32,
    pub(crate) bolt: &'static Bolt,
    pub(crate) spell: u16,
    pub(crate) path: Path,
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    /// It arrives then.
    Flies(f64),
    /// It hit something, and is gone then.
    Burst(f64),
}

/// Someone who throws a bolt, and what they need for that.
#[derive(Debug)]
pub(super) struct Throw {
    pub(super) by: u32,
    pub(super) target: u32,
    pub(super) spell: SpellRecord,
    pub(super) bolt: &'static Bolt,
    /// How good they are in the spell's school.
    pub(super) skill: u32,
}

#[derive(Debug)]
struct Flight {
    id: u32,
    throw: Throw,
    stage: Stage,
    /// Whose clients know the bolt.
    watchers: Vec<u32>,
}

#[derive(Debug, Default)]
pub(super) struct Flights {
    all: Vec<Flight>,
    /// How many there were.
    count: u32,
}

impl State {
    /// Throw a bolt at a living monster, and show that to everyone near, apart from
    /// whoever throws it. `None` if it isn't there.
    pub(super) fn launch(&mut self, now: f64, here: &Position, throw: Throw) -> Option<Flying> {
        let living = self.monsters.get_mut(throw.target);
        let monster = &living.filter(|it| it.is_alive())?.monster;
        let height = monster.height * monster.scale;
        let flying = Flying {
            id: FIRST_ID + self.flights.count % IDS,
            bolt: throw.bolt,
            spell: throw.spell.id,
            path: path(here, &monster.position, height),
        };
        self.flights.count = self.flights.count.wrapping_add(1);
        let mut watchers = vec![throw.by];
        for (id, session) in &mut self.sessions {
            let is_near = session.body.position().can_see(here, true);
            if *id != throw.by && is_near && session.fights.len() < MAX_WAITING {
                session.tell_own(Fight::Launched(flying.clone()));
                watchers.push(*id);
            }
        }
        self.flights.all.push(Flight {
            id: flying.id,
            throw,
            stage: Stage::Flies(now + flying.path.lasts),
            watchers,
        });
        Some(flying)
    }

    /// Have the bolts hit that arrived, and take away those that did a while ago.
    /// Returns whether any did either.
    pub(super) fn go_on_with_bolts(&mut self, now: f64) -> bool {
        let due = self.flights.all.extract_if(.., |flight| {
            let (Stage::Flies(at) | Stage::Burst(at)) = flight.stage;
            is_due(at, now)
        });
        let due: Vec<Flight> = due.collect();
        let is_any = !due.is_empty();
        for flight in due {
            let bolt = flight.id;
            match flight.stage {
                Stage::Flies(_) => {
                    self.tell_watchers(&flight, &Fight::Burst(bolt));
                    self.hit(now, &flight.throw);
                    self.flights.all.push(Flight {
                        stage: Stage::Burst(now + BURNT_OUT),
                        ..flight
                    });
                }
                Stage::Burst(_) => self.tell_watchers(&flight, &Fight::BurntOut(bolt)),
            }
        }
        is_any
    }

    fn tell_watchers(&mut self, flight: &Flight, fight: &Fight) {
        for id in &flight.watchers {
            if let Some(session) = self.sessions.get_mut(id) {
                session.tell_own(fight.clone());
            }
        }
    }

    /// See whether the target resists the bolt, and what it does otherwise. Nothing, if
    /// the target or whoever threw it is dead or gone by now.
    fn hit(&mut self, now: f64, throw: &Throw) {
        let Throw { by, target, .. } = *throw;
        if self.may_attack(by, target).is_err() {
            return;
        }
        let from = self.sessions.get(&by).map(|it| *it.body.position());
        let (Some(from), Some(living)) = (from, self.monsters.get_mut(target)) else {
            return;
        };
        let monster = living.monster.clone();
        let there = monster.position;
        // The same chance as for other spells: see `Presence::land_cast`.
        if roll() >= hit_chance(throw.skill, monster.magic_defense) {
            let sound = Sound::ResistSpell;
            self.show_fight(&there, None, &Fight::Sound { by: target, sound });
            let text = format!("{} resists your spell", monster.name);
            self.tell_caster(by, Fight::Magic(text));
            return;
        }
        let is_critical = roll() < CRITICAL_CHANCE;
        let kind = throw.bolt.kind;
        let resistance = monster.protection(kind).resistance;
        let damage = throw
            .spell
            .damage(roll(), is_critical, throw.skill, resistance);
        // Whatever the spell was, the effect was in the middle, at this speed.
        let blood = Fight::Effect {
            on: target,
            script: splatter(&AttackHeight::Medium, there.side_of(&from)),
            speed: 1.0,
        };
        self.show_fight(&there, None, &blood);
        let hurt = self.hurt_monster(now, by, target, damage);
        let news = if hurt.is_fatal {
            Fight::Killed(describe_kill(&monster.name, kind, is_critical, roll()))
        } else {
            let verb = Bolt::verb(f64::from(share(damage, monster.max_health)));
            let critical = if is_critical { "Critical hit! " } else { "" };
            Fight::Magic(format!(
                "{critical}You {verb} {} for {damage} points with {}.",
                monster.name, throw.spell.name
            ))
        };
        self.tell_caster(by, news);
    }

    fn tell_caster(&mut self, caster: u32, fight: Fight) {
        if let Some(session) = self.sessions.get_mut(&caster) {
            session.tell_own(fight);
        }
    }
}

impl Presence {
    /// How many seconds it is until the next of the player's bolts arrives.
    pub(crate) fn next_hit(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let own = state.flights.all.iter();
        let own = own.filter(|flight| flight.throw.by == self.character);
        let times = own.filter_map(|flight| match flight.stage {
            Stage::Flies(at) if is_due(at, now) => Some(0.0),
            Stage::Flies(at) => Some(at - now),
            Stage::Burst(_) => None,
        });
        times.min_by(f64::total_cmp)
    }

    /// Returns whether anything happened.
    pub(crate) fn go_on_with_bolts(&self, now: f64) -> bool {
        let state = self.world();
        state.is_some_and(|mut state| state.go_on_with_bolts(now))
    }
}
