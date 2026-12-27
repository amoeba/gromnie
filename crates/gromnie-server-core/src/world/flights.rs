//! Bolts on their way. What they do is decided when they arrive.
//!
//! The caster's connection wakes up for that. `World::expire` does the rest.

use asheron_rs::enums::{AttackHeight, Sound};

use super::examine::roll;
use super::fights::{Fight, MAX_WAITING, is_due};
use super::player_deaths::Blow;
use super::{Presence, State};
use crate::bolts::{Bolt, Path, path};
use crate::combat::splatter;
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
    from: Position,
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
    /// Throw a bolt at a player or a living monster, and show that to everyone near,
    /// apart from whoever throws it. `None` if it isn't there.
    pub(super) fn launch(&mut self, now: f64, here: &Position, throw: Throw) -> Option<Flying> {
        let target = self.target(now, throw.target, throw.bolt.kind)?;
        let flying = Flying {
            id: FIRST_ID + self.flights.count % IDS,
            bolt: throw.bolt,
            spell: throw.spell.id,
            path: path(here, &target.place, target.height),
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
            from: *here,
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
                    self.hit(now, &flight.throw, &flight.from);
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
    /// the target or whoever threw it is dead or gone by now, or the target teleported
    /// away.
    fn hit(&mut self, now: f64, throw: &Throw, from: &Position) {
        let Throw { by, target, .. } = *throw;
        let kind = throw.bolt.kind;
        let (Some(session), Some(hit)) = (self.sessions.get(&by), self.target(now, target, kind))
        else {
            return;
        };
        if !from.can_see(&hit.place, true) {
            return;
        }
        let caster = session.avatar.name.clone();
        let (name, there) = (hit.name, hit.place);
        if let Err(refusal) = self.may_attack(by, target) {
            self.refuse_hit(by, target, refusal);
            return;
        }
        if self.is_shielded(target) {
            return;
        }
        if self.resists(&caster, target, throw.skill, hit.magic_defense) {
            let sound = Sound::ResistSpell;
            self.show_fight(&there, None, &Fight::Sound { by: target, sound });
            self.tell_caster(by, Fight::Magic(format!("{name} resists your spell")));
            return;
        }
        let is_critical = roll() < CRITICAL_CHANCE;
        let is_player = self.sessions.contains_key(&target);
        let extra = match (is_critical, is_player) {
            (false, _) => 0,
            (true, false) => throw.spell.most,
            (true, true) => throw.spell.least,
        };
        let damage = throw
            .spell
            .damage(roll(), extra, throw.skill, hit.resistance);
        // Whatever the spell was, the effect was in the middle, at this speed.
        let blood = Fight::Effect {
            on: target,
            script: splatter(&AttackHeight::Medium, there.side_of(from)),
            speed: 1.0,
        };
        self.show_fight(&there, None, &blood);
        let blow = Blow {
            by,
            name: &caster,
            kind,
            is_critical,
        };
        let verb = Bolt::verb(damage, hit.max_health);
        let critical = if is_critical { "Critical hit! " } else { "" };
        let rest = format!("for {damage} points with {}.", throw.spell.name);
        let (_, kill) = self.strike_with_magic(now, target, damage, &blow, |_| {
            // "bashes", but "grazes"
            let ending = if verb.ends_with("sh") { "es" } else { "s" };
            format!("{critical}{caster} {verb}{ending} you {rest}")
        });
        let news = kill.map_or_else(
            || Fight::Magic(format!("{critical}You {verb} {name} {rest}")),
            Fight::Killed,
        );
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::killers::KillerStatus;
    use crate::skills::ENDURANCE;
    use crate::spells::temporary;
    use crate::store::Played;
    use crate::world::World;

    /// How much health someone with this much endurance loses to a wave if they're at this
    /// place when it arrives.
    fn lost_at(place: Position, endurance: u32) -> u32 {
        let world = Arc::new(World::new());
        let players = [(1, "Ari"), (2, "Bo")].map(|(id, name)| {
            let mut stats = CharacterStats::new();
            stats.attributes[ENDURANCE].innate = endurance;
            stats.vitals[0].innate = 1_000_000;
            stats.vitals[0].current = 1_000_000;
            let fellow = Fellow::new(id, name, &stats);
            let setup = CharacterSetup::default();
            let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
            player.finish_loading(0.0);
            player
        });
        let mut state = world.lock();
        for session in state.sessions.values_mut() {
            session.avatar.killer_status = KillerStatus::Lite;
        }
        let mut spells = temporary().into_iter();
        let spell = spells.find_map(|it| Some((it.bolt()?, it)));
        let (bolt, spell) = spell.unwrap();
        let throw = Throw {
            by: 1,
            target: 2,
            spell,
            bolt,
            skill: 1_000_000,
        };
        let here = *state.sessions[&1].body.position();
        state.launch(0.0, &here, throw).unwrap();
        state.teleport(0.1, 2, place);
        drop(state);
        players[1].finish_loading(0.2);
        let mut state = world.lock();
        let before = state.sessions[&2].details.traits.vitals[0];
        assert!(state.go_on_with_bolts(5.0));
        before - state.sessions[&2].details.traits.vitals[0]
    }

    #[test]
    fn bolts_do_not_follow_those_who_teleport_away() {
        let mut near = Position::HOLTBURG;
        near.origin[1] += 10.0;
        assert!(lost_at(near, 10) > 0);
        let mut away = near;
        away.cell = 0x0101_0001;
        assert_eq!(lost_at(away, 10), 0);
    }

    #[test]
    fn bolts_hurt_the_enduring_less() {
        let mut near = Position::HOLTBURG;
        near.origin[1] += 10.0;
        // Most of it is from the caster's skill, so chance hardly matters.
        let share = f64::from(lost_at(near, 1000)) / f64::from(lost_at(near, 10));
        assert!((share - 0.5).abs() < 0.01, "{share}");
    }
}
