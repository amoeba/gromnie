//! How players die and come back.
//!
//! Whoever has no health left falls, and can't do anything. A moment later, they're where
//! they used a lifestone last, or where they started, and nothing hurts them for a while unless they attack. All of that is
//! what retail servers did in January 2017, from the 84 deaths in the captures. Whoever
//! leaves while they fall comes back like everyone else.
//!
//! What they lose, and their corpse, is in `player_corpses`. That they're weaker for a
//! while is in `vitae`.

use asheron_rs::enums::DamageType;

use super::deaths::Hurt;
use super::examine::roll;
use super::fights::{Fight, is_due};
use super::homes::Displaced;
use super::{Presence, Session, State, World};
use crate::appearance::Appearance;
use crate::combat::NETHER;
use crate::deaths::describe_death;
use crate::experience::{CharacterStats, VITALS_COUNT};
use crate::killers::{KillerStatus, RESPITE, describe_defeat};
use crate::movement::{Position, Snapshot};
use crate::vitae::Toll;

/// How long someone falls until they're somewhere else, in seconds: the median in the
/// captures, where it took from 0.3 to 1.9. ACE has the whole animation and a second.
const FALLING_TIME: f64 = 1.1;

/// How much of each vital players come back with, as in ACE (`Player_Death.cs`). In the
/// captures, it was 0.71 to 0.72 of their health: this, and the first 5% of vitae.
const LEFT: f64 = 0.75;

/// How long the lifestone protects someone, in seconds. In the captures, that ended 60.7
/// to 61.9 seconds after they died, and it's the same in ACE. In both, the time that they're
/// out of the world doesn't count.
const PROTECTION_TIME: f64 = 60.0;

/// Whether a player can be hurt.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Life {
    #[default]
    Mortal,
    /// They died, and fall until this time.
    Falling(f64),
    /// Nothing hurts them until this time.
    Protected(f64),
}

/// What hurts a player.
pub(super) struct Blow<'a> {
    pub(super) by: u32,
    pub(super) name: &'a str,
    pub(super) kind: DamageType,
    pub(super) is_critical: bool,
}

/// Someone died, and hasn't left a corpse yet.
#[derive(Clone, Debug)]
pub(crate) struct Death {
    pub(crate) name: String,
    pub(crate) appearance: Appearance,
    /// Where it was.
    pub(crate) position: Position,
    /// The name of who or what did it.
    pub(crate) killer: String,
    /// If a player killed a Player Killer: who did them the most damage, and may loot
    /// their corpse.
    pub(crate) looter: Option<u32>,
    /// How many seconds they had been played.
    pub(crate) age: Option<u32>,
}

/// What someone reads about their own death.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LastWords {
    /// Someone or something killed them.
    Killed(String),
    /// They used `/die`.
    Suicide,
    /// A curse killed them, and they only read this about its last tick. In the captures, 19 of 19
    /// didn't read who did it.
    Tick(String),
}

/// Someone died, as their own client is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fall {
    pub(crate) message: LastWords,
    pub(crate) state: Snapshot,
}

impl Session {
    pub(super) fn is_falling(&self) -> bool {
        matches!(self.life, Life::Falling(_))
    }

    /// Whether they come back if they die now. Whoever only plays the animation for logging
    /// off doesn't, and what they'd come back with is stored.
    fn gets_up(&self) -> bool {
        self.leaves_at.is_none() || self.frozen_until.is_some()
    }

    /// The vitals that they come back with after dying.
    pub(super) fn vitals_after_death(&self) -> [u32; VITALS_COUNT] {
        let max = self.details.traits.max_vitals;
        max.map(|max| (f64::from(max) * LEFT).round() as u32)
    }

    /// The player does something that ends the protection, if there is any.
    pub(super) fn give_up_protection(&mut self) {
        if matches!(self.life, Life::Protected(_)) {
            self.life = Life::Mortal;
            self.tell_own(Fight::Unprotected { by_acting: true });
        }
    }
}

impl State {
    /// Whether the lifestone protects this player from an attack. Everyone near sees it
    /// if so. Ask this before anything else about whether the attack hits.
    pub(super) fn is_shielded(&mut self, id: u32) -> bool {
        let Some(session) = self.sessions.get(&id) else {
            return false;
        };
        let there = *session.body.position();
        let is_protected = matches!(session.life, Life::Protected(_));
        if is_protected {
            self.show_fight(&there, None, &Fight::Shielded(id));
        }
        is_protected
    }

    /// A player loses this much health, whatever does that. They die if they have none
    /// left, and everyone near reads about that, and the killer too if that's a player.
    /// Whoever calls this tells them about the hit if it isn't fatal, and checks before
    /// whether it can hurt them at all.
    pub(super) fn hurt_player(&mut self, now: f64, id: u32, damage: u32, blow: &Blow) -> Hurt {
        self.take_health(now, id, damage, blow, None)
    }

    /// The same for a tick of the curses on a player, with what they read about it. The `blow` is
    /// their own, as that's no hit by anyone: it doesn't count as a fight, as in ACE. Whoever calls
    /// this has noted already whose curses these are.
    pub(super) fn hurt_with_curses(
        &mut self,
        now: f64,
        id: u32,
        damage: u32,
        text: String,
    ) -> Hurt {
        let blow = Blow {
            by: id,
            name: "",
            kind: NETHER,
            is_critical: false,
        };
        self.take_health(now, id, damage, &blow, Some(text))
    }

    fn take_health(
        &mut self,
        now: f64,
        id: u32,
        damage: u32,
        blow: &Blow,
        tick: Option<String>,
    ) -> Hurt {
        let by_player = blow.by != id && self.sessions.contains_key(&blow.by);
        let session = self.sessions.get_mut(&id);
        let Some(session) = session.filter(|it| !it.is_falling()) else {
            return Hurt::default();
        };
        let health = &mut session.details.traits.vitals[0];
        let taken = damage.min(*health);
        *health -= taken;
        let is_fatal = *health == 0;
        let vitals = session.details.traits.vitals;
        if by_player {
            session.harm.add(blow.by, taken);
            session.attackers.insert(blow.by, blow.name.into());
            session.attackers.retain(|id, _| session.harm.is_by(*id));
        }
        self.note_fight(now, blow.by, id);
        if is_fatal {
            self.fell(now, id, blow, tick);
        }
        // Dying can take some of the others too.
        let session = self.sessions.get(&id);
        let vitals = session.map_or(vitals, |it| it.details.traits.vitals);
        let outbox = self.fellowships.set_vitals(now, id, vitals);
        self.deliver(outbox);
        Hurt { taken, is_fatal }
    }

    /// `tick` is what they read if a curse killed them.
    fn fell(&mut self, now: f64, id: u32, blow: &Blow, tick: Option<String>) {
        self.end_trade(id);
        // With `/die`, or by a curse
        let by_themselves = blow.by == id;
        let struck_by_player = self.sessions.contains_key(&blow.by);
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        let status = session.avatar.killer_status;
        let harm = std::mem::take(&mut session.harm);
        let mut attackers = std::mem::take(&mut session.attackers);
        // As in ACE (`Die` in `Player_Death.cs`), `/die` is no way out for someone whom a
        // player hurt. Curses only take health in someone's name.
        let by_player = if by_themselves {
            harm.most().is_some()
        } else {
            struck_by_player
        };
        let is_beaten = by_player && status != KillerStatus::Harmless;
        // As in ACE. In the captures, 12 of those who killed someone couldn't loot them.
        let looter = harm
            .most()
            .filter(|_| by_player && status == KillerStatus::Killer);
        let respite_until = looter.map(|_| {
            let age = session.details.age(now).unwrap_or(0);
            age.saturating_add((FALLING_TIME + RESPITE).round() as u32)
        });
        if respite_until.is_some() {
            // `change_stats` does nothing for those who are logging off.
            session.details.stats.respite_until = respite_until;
        }
        if session.leaves_at.is_some() {
            // The same goes for this. They may still stand frozen, and curses would go on.
            session.details.stats.enchantments.purge();
        }
        let name = session.avatar.name.clone();
        let death = (!by_themselves)
            .then(|| describe_death(&name, blow.name, blow.kind, blow.is_critical, roll()));
        session.is_beaten = is_beaten;
        session.give_up();
        session.mode_after_meal = None;
        session.dying = None;
        session.life = Life::Falling(now + FALLING_TIME);
        session.stop_waiting(now + FALLING_TIME);
        let killer = looter
            .filter(|_| by_themselves)
            .and_then(|looter| attackers.remove(&looter));
        let died = Death {
            name,
            appearance: session.avatar.appearance.clone(),
            position: session.body.footing(),
            killer: killer.unwrap_or_else(|| blow.name.into()),
            looter,
            age: session.details.age(now),
        };
        let state = session.body.fall();
        // In ACE, nobody is said to have defeated someone who used `/die`, but whoever cast a curse
        // is.
        let is_cursed = tick.is_some();
        let defeated_by = looter.filter(|_| !by_themselves || is_cursed);
        if defeated_by.is_some() {
            let place = died.position.coordinates();
            // After a tick, nobody is named: that's how all 20 of these lines were in the captures.
            let line = describe_defeat(blow.name, &died.name, place.as_deref());
            for session in self.sessions.values_mut() {
                session.tell_own(Fight::Defeat(line.clone()));
            }
        }
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        session.tell_own(Fight::OwnVital(0, 0));
        // For `/die`, retail told everyone an empty text. After a tick, it was this one, and in 9 of
        // 9 cases on three servers, it came without the ID of a killer.
        let (for_victim, for_killer, for_others, killer) = match (death, tick) {
            (_, Some(text)) => {
                let for_others = format!("{} died!", died.name);
                (LastWords::Tick(text), None, for_others, 0)
            }
            (Some(it), None) => {
                let for_victim = LastWords::Killed(it.for_victim);
                (for_victim, Some(it.for_killer), it.for_others, blow.by)
            }
            (None, None) => (LastWords::Suicide, None, String::new(), blow.by),
        };
        session.tell_own(Fight::Fell(Fall {
            message: for_victim,
            state,
        }));
        let here = *session.body.position();
        if let Some(message) = for_killer
            && let Some(killer) = self.sessions.get_mut(&blow.by)
        {
            killer.tell_own(Fight::Killed(message));
        }
        let dies = Fight::PlayerDied {
            message: for_others,
            killed: id,
            killer,
        };
        self.show_fight(&here, None, &dies);
        self.announce(id, now);
        if let Some(looter) = defeated_by {
            // Even if they left: it's stored when they're back.
            self.earned.entry(looter).or_default().kill(now as u64);
            self.change_stats(now, looter, |stats| stats.killed_at = Some(now as u64));
            if let Some(session) = self.sessions.get_mut(&looter) {
                session.tell_about_players();
            }
        }
        let is_weaker = !(by_player && status == KillerStatus::Lite);
        let earned = self.earned.entry(id).or_default();
        earned.die(is_weaker, respite_until);
        // This ends its spells too. Player Killers Lite lose nothing else to each other.
        if !is_weaker {
            self.change_stats(now, id, |_| {});
            return;
        }
        self.change_stats(now, id, CharacterStats::weaken);
        self.deaths.insert(id, died);
        if let Some(session) = self.sessions.get_mut(&id) {
            let toll = Toll::of(&session.details.stats);
            session.tell_own(Fight::Weakened(toll));
        }
    }

    /// A character leaves the world. The lifestone goes on protecting it when it comes back.
    /// Whoever still falls comes back like everyone else, so they get all of it.
    pub(super) fn keep_protection(&mut self, now: f64, id: u32, life: Life) {
        let left = match life {
            Life::Mortal => return,
            Life::Falling(_) => PROTECTION_TIME,
            Life::Protected(until) => until - now,
        };
        // It's never more, unless the clock was set back.
        if left > 0.0 && left <= PROTECTION_TIME {
            self.protected.insert(id, left);
        }
    }

    /// A character enters the world: whether it's still protected from before.
    pub(super) fn life_after_leaving(&mut self, now: f64, id: u32) -> Life {
        let left = self.protected.remove(&id);
        left.map_or(Life::Mortal, |left| Life::Protected(now + left))
    }

    /// Those who died and have to leave a corpse, but have no connection anymore.
    pub(super) fn dead_who_left(&self) -> Vec<u32> {
        let is_alone = |id: &u32| match self.sessions.get(id) {
            Some(session) => session.mailbox.is_closed() && self.has_died(*id),
            None => true,
        };
        let ids = self.deaths.keys().copied();
        ids.filter(is_alone).collect()
    }

    /// Whether this character died and doesn't fall anymore, so its corpse is due.
    fn has_died(&self, id: u32) -> bool {
        let session = self.sessions.get(&id);
        let falls = session.is_some_and(|it| it.is_falling() && it.gets_up());
        self.deaths.contains_key(&id) && !falls
    }

    /// Take those who fell to where they come back, and end the protection of those who
    /// had it for long enough.
    pub(super) fn go_on_with_dead_players(&mut self, now: f64) {
        self.went_on_at = now;
        let mut back = Vec::new();
        for (id, session) in &mut self.sessions {
            match session.life {
                Life::Falling(until) if is_due(until, now) && session.gets_up() => {
                    back.push(*id);
                }
                // It's never further ahead, unless the clock was set back.
                Life::Protected(until) if until <= now || until > now + PROTECTION_TIME => {
                    session.life = Life::Mortal;
                    session.tell_own(Fight::Unprotected { by_acting: false });
                }
                _ => {}
            }
        }
        for id in back {
            self.come_back(now, id);
        }
    }

    fn come_back(&mut self, now: f64, id: u32) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        session.life = Life::Mortal;
        if std::mem::take(&mut session.is_beaten) {
            session.pacify();
        }
        let place = session.body.comes_back_to();
        let vitals = session.vitals_after_death();
        session.details.traits.vitals = vitals;
        session.tell_own_vitals();
        let correction = self.teleport(now, id, place);
        if let Some(session) = self.sessions.get_mut(&id) {
            session.displaced = correction.map(|correction| Displaced {
                evicted_by: None,
                correction,
            });
            session.life = Life::Protected(now + PROTECTION_TIME);
            session.calm_down();
        }
        self.announce(id, now);
        let outbox = self.fellowships.set_vitals(now, id, vitals);
        self.deliver(outbox);
    }
}

impl World {
    /// Take the death of a character that has to leave its corpse now.
    pub(crate) fn take_death(&self, id: u32) -> Option<Death> {
        let mut state = self.lock();
        let has_died = state.has_died(id);
        has_died.then(|| state.deaths.remove(&id)).flatten()
    }
}

impl Presence {
    /// Whether the character died and has to leave its corpse now.
    pub(crate) fn has_died(&self) -> bool {
        let state = self.world();
        state.is_some_and(|state| state.has_died(self.character))
    }

    /// Whether the character died since the last look.
    pub(crate) fn has_news_of_death(&self) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        let is_death = |fight: &Fight| matches!(fight, Fight::Fell(_));
        session.is_some_and(|session| session.fights.iter().any(is_death))
    }

    /// Whether the character just died, and can't do anything until it's back.
    pub(crate) fn is_falling(&self) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        session.is_some_and(Session::is_falling)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::WeenieError;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::fellowship::Fellow;
    use crate::items::definitions::temporary;
    use crate::items::{Item, Stack};
    use crate::movement::{Forward, Position};
    use crate::store::Played;
    use crate::world::containers::Reached;
    use crate::world::fights::MAX_WAITING;
    use crate::world::{Sighting, World};

    const AWAY: [f32; 3] = [100.0, 100.0, 20.0];

    fn after_death(world: &World) -> [u32; VITALS_COUNT] {
        world.lock().sessions[&1].vitals_after_death()
    }

    fn at(place: Position) -> Played {
        Played {
            place: Some(place),
            ..Played::default()
        }
    }

    /// Someone who isn't where they started.
    fn enter(world: &Arc<World>) -> Presence {
        enter_at(world, 0.0)
    }

    fn enter_at(world: &Arc<World>, now: f64) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let place = Position {
            origin: AWAY,
            ..Position::HOLTBURG
        };
        let mut player = world.enter(now, fellow, setup, String::new(), stats, at(place));
        player.finish_loading(now);
        player.look(now);
        player
    }

    fn hurt(world: &World, now: f64, damage: u32) -> Hurt {
        let blow = Blow {
            by: 9,
            name: "Tan Rat",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        world.lock().hurt_player(now, 1, damage, &blow)
    }

    #[test]
    fn fellows_never_see_more_than_the_highest_vitals() {
        let world = Arc::new(World::new());
        let _player = enter(&world);
        if let Some(session) = world.lock().sessions.get_mut(&1) {
            let traits = &mut session.details.traits;
            traits.vitals = traits.max_vitals;
        }
        hurt(&world, 0.0, 1000);
        let state = world.lock();
        let traits = &state.sessions[&1].details.traits;
        assert_eq!(traits.vitals[1], traits.max_vitals[1]);
        assert_eq!(state.fellowships.vitals_of(1), Some(traits.vitals));
    }

    fn fights(player: &mut Presence, now: f64) -> Vec<Fight> {
        let sightings = player.look(now).into_iter();
        let fights = sightings.filter_map(|sighting| match sighting {
            Sighting::Fight(fight) => Some(fight),
            _ => None,
        });
        fights.collect()
    }

    /// Where they come back, and with what.
    fn assert_is_back(world: &World, played: Played) {
        assert_eq!(played.place, Some(Position::HOLTBURG));
        assert_eq!(played.vitals, Some(after_death(world)));
    }

    #[test]
    fn nobody_dies_twice() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        let result = |taken, is_fatal| Hurt { taken, is_fatal };
        assert_eq!(hurt(&world, 0.0, 10), result(10, false));
        let left = player.vitals().unwrap()[0];
        assert_eq!(hurt(&world, 0.0, u32::MAX), result(left, true));
        assert_eq!(hurt(&world, 0.5, 1), Hurt::default());
        let died = fights(&mut player, 0.5);
        let falls = died.iter().filter(|it| matches!(it, Fight::Fell(_)));
        assert_eq!(falls.count(), 1);
        // Nothing comes back meanwhile, and nobody goes anywhere.
        assert!(player.recall(0.5).is_none());
        world.expire(1.0);
        assert!(player.is_falling());
        assert_eq!(player.vitals().unwrap()[0], 0);
        world.expire(1.1);
        assert!(!player.is_falling());
        assert_eq!(player.vitals(), Some(after_death(&world)));
        assert_eq!(player.position(), Some(Position::HOLTBURG));
    }

    #[test]
    fn the_dead_do_not_look_into_corpses() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        let [mut drudge, ..] = crate::monsters::temporary();
        drudge.idles.clear();
        let mut monster = drudge.monster().unwrap();
        monster.position = player.position().unwrap();
        world.lock().leave_corpse(0.0, Arc::new(monster), Some(1));
        player.look(0.0);
        let corpse = 0x6000_0000;
        assert!(player.open(0.0, corpse).is_some());
        world.expire(0.2);
        assert!(world.lock().opened.has(corpse));
        let apple = temporary().swap_remove(0);
        let apple = Item {
            id: 5,
            stack: Stack::new(apple, 1).unwrap(),
            container: 0,
            place: 0,
        };
        player.look_into(0.0, corpse, vec![apple]);
        let reached = Reached {
            container: corpse,
            room: None,
            hook: None,
        };
        assert_eq!(player.reach_into(5), Some(Ok(reached)));
        hurt(&world, 0.3, u32::MAX);
        world.expire(0.4);
        assert!(!world.lock().opened.has(corpse));
        // Someone else can have dropped it on the ground since then.
        assert_eq!(player.reach_into(5), None);
    }

    #[test]
    fn someone_with_a_lot_of_news_still_hears_that_they_died() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        for _ in 0..MAX_WAITING {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.tell_own(Fight::Began);
        }
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        let sightings = player.look(1.1);
        let fell = |it: &Sighting| matches!(it, Sighting::Fight(Fight::Fell(_)));
        assert!(sightings.iter().any(fell));
        let back = |it: &Sighting| matches!(it, Sighting::Displaced(_));
        assert!(sightings.iter().any(back));
    }

    #[test]
    fn another_connection_comes_back_after_the_death_too() {
        let world = Arc::new(World::new());
        let _player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        let played = world.take_played(1, 0.5);
        assert_is_back(&world, played);
    }

    /// Someone who attuned themselves at a lifestone comes back there, even if they leave
    /// or another connection takes over while they fall.
    #[test]
    fn those_who_used_a_lifestone_come_back_there() {
        let lifestone = Position {
            origin: [90.0, 20.0, 94.0],
            ..Position::HOLTBURG
        };
        for leaves in [false, true] {
            let world = Arc::new(World::new());
            let player = enter(&world);
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.body.set_lifestone(Some(lifestone));
            drop(state);
            hurt(&world, 0.0, u32::MAX);
            if leaves {
                let played = world.take_played(1, 0.5);
                assert_eq!(played.place, Some(lifestone));
                assert_eq!(played.lifestone, Some(lifestone));
            } else {
                world.expire(1.1);
                assert_eq!(player.position(), Some(lifestone));
            }
        }
    }

    #[test]
    fn nobody_who_fell_is_attuned() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        let here = player.position().unwrap();
        hurt(&world, 0.0, u32::MAX);
        let cancelled = Some(Err(WeenieError::ActionCancelled));
        assert_eq!(player.finish_attuning(0.5, &here), cancelled);
        assert_eq!(world.lock().sessions[&1].body.lifestone(), None);
    }

    #[test]
    fn someone_killed_while_they_leave_comes_back_the_next_time() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        let before = player.take_played().unwrap();
        player.log_off(0.0).unwrap();
        hurt(&world, 1.0, u32::MAX);
        let expected = after_death(&world);
        world.expire(2.0);
        assert!(player.is_falling(), "they don't get up anymore");
        world.expire(2.1);
        assert!(!world.has(1));
        // What was stored when they left is older, even if that comes later.
        world.return_played(1, before);
        let played = world.take_played(1, 2.1);
        assert_eq!(played.place, Some(Position::HOLTBURG));
        assert_eq!(played.vitals, Some(expected));
    }

    #[test]
    fn the_protection_ends_after_a_minute() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        hurt(&world, 100.0, u32::MAX);
        world.expire(101.5);
        fights(&mut player, 101.5);
        let ends = |player: &mut Presence, now| -> Vec<Fight> {
            world.expire(now);
            let fights = fights(player, now).into_iter();
            fights
                .filter(|it| matches!(it, Fight::Unprotected { .. }))
                .collect()
        };
        assert_eq!(ends(&mut player, 161.4), []);
        assert!(world.lock().is_shielded(1));
        let over = [Fight::Unprotected { by_acting: false }];
        assert_eq!(ends(&mut player, 161.5), over);
        assert!(!world.lock().is_shielded(1));
        assert_eq!(ends(&mut player, 200.0), []);

        // It doesn't last for ages if the clock was set back.
        hurt(&world, 200.0, u32::MAX);
        world.expire(201.5);
        assert_eq!(ends(&mut player, 10.0), over);
    }

    /// The time out of the world doesn't count, as in 3 of 3 captures where it ended after
    /// the player came back. They were away for between 7 seconds and 55 minutes.
    #[test]
    fn the_protection_goes_on_for_whoever_comes_back() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        player.log_off(16.1).unwrap();
        world.expire(21.1);
        assert!(!world.has(1));
        let mut player = enter_at(&world, 5000.0);
        world.expire(5039.9);
        assert!(world.lock().is_shielded(1));
        world.expire(5040.1);
        assert!(!world.lock().is_shielded(1));
        let over = Fight::Unprotected { by_acting: false };
        assert!(fights(&mut player, 5040.1).contains(&over));

        // Not once more
        drop(player);
        world.expire(5100.0);
        let _player = enter_at(&world, 5100.0);
        assert!(!world.lock().is_shielded(1));
    }

    /// Hosts may not call `expire` while nobody is connected.
    #[test]
    fn the_time_away_does_not_count_if_nobody_saw_them_leave() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        player.log_off(16.1).unwrap();
        let _player = enter_at(&world, 5000.0);
        world.expire(5039.9);
        assert!(world.lock().is_shielded(1));
        world.expire(5040.1);
        assert!(!world.lock().is_shielded(1));
    }

    #[test]
    fn the_protection_goes_on_for_a_new_client() {
        let world = Arc::new(World::new());
        let _old = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        let _new = enter_at(&world, 31.1);
        world.expire(61.0);
        assert!(world.lock().is_shielded(1));
        world.expire(61.2);
        assert!(!world.lock().is_shielded(1));
    }

    /// Such as when a host gives up on a connection
    #[test]
    fn the_protection_goes_on_after_a_connection_was_dropped() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        world.expire(41.1);
        drop(player);
        let _player = enter_at(&world, 100.0);
        world.expire(119.9);
        assert!(world.lock().is_shielded(1));
        world.expire(120.1);
        assert!(!world.lock().is_shielded(1));
    }

    #[test]
    fn whoever_gave_up_the_protection_comes_back_without_it() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        player.recall(2.0).unwrap();
        player.log_off(3.0).unwrap();
        world.expire(8.0);
        let _player = enter_at(&world, 9.0);
        assert!(!world.lock().is_shielded(1));
    }

    /// As in ACE, whose players get the protection before they're gone.
    #[test]
    fn whoever_leaves_while_they_fall_is_protected_when_they_come_back() {
        let world = Arc::new(World::new());
        let player = enter(&world);
        player.log_off(0.0).unwrap();
        hurt(&world, 1.0, u32::MAX);
        world.expire(2.1);
        assert!(!world.has(1));
        let _player = enter_at(&world, 500.0);
        world.expire(559.9);
        assert!(world.lock().is_shielded(1));
        world.expire(560.0);
        assert!(!world.lock().is_shielded(1));
    }

    #[test]
    fn going_somewhere_else_ends_the_protection() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        world.expire(1.1);
        fights(&mut player, 1.1);
        player.recall(2.0).unwrap();
        let ended = fights(&mut player, 2.0);
        assert!(ended.contains(&Fight::Unprotected { by_acting: true }));
        assert!(!world.lock().is_shielded(1));
    }

    #[test]
    fn nothing_gets_someone_up_who_fell() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        hurt(&world, 0.0, u32::MAX);
        player.halt(0.5);
        player.stay_calm(0.5);
        assert!(player.eat(0.5).is_none());
        assert!(!player.end_meal(0.5));
        assert_eq!(player.vitals_with(0, 10), None);
        assert_eq!(player.restore(0.5, 0, 10), None);
        assert_eq!(player.vitals().unwrap()[0], 0);
        let state = *world.lock().sessions[&1].body.state();
        assert_eq!(state.motion.forward, Some(Forward::Dead));
        let told = fights(&mut player, 0.5);
        let fell = told.iter().position(|it| matches!(it, Fight::Fell(_)));
        let after = &told[fell.unwrap()..];
        assert!(!after.iter().any(|it| matches!(it, Fight::Stance { .. })));
    }

    #[test]
    fn nobody_heals_the_dead_or_is_healed_by_them() {
        let world = Arc::new(World::new());
        let mut player = enter(&world);
        let stats = CharacterStats::new();
        let fellow = Fellow::new(2, "Bo", &stats);
        let setup = CharacterSetup::default();
        let place = *world.lock().sessions[&1].body.position();
        let mut other = world.enter(0.0, fellow, setup, "b".into(), stats, at(place));
        other.finish_loading(0.0);
        other.look(0.0);
        player.look(0.0);
        hurt(&world, 0.0, 1);
        assert!(other.treatment(1).is_some() && player.treatment(1).is_some());
        assert_eq!(other.refuses_to_heal(1), None);
        hurt(&world, 0.0, u32::MAX);
        assert_eq!(other.treatment(1), None);
        assert_eq!(player.treatment(1), None);
        assert!(other.refuses_to_heal(1).is_some());
        assert!(player.refuses_to_heal(1).is_some());
        assert_eq!(other.heal(0.0, 1, 10, 0), 0);
        assert_eq!(player.vitals().unwrap()[0], 0);
    }

    /// As in ACE. In the captures, all 14 who weren't player killers anymore after a
    /// death had been killed by a player.
    #[test]
    fn only_a_player_takes_away_that_someone_is_a_killer() {
        for (by, left) in [(9, KillerStatus::Lite), (2, KillerStatus::Harmless)] {
            let world = Arc::new(World::new());
            let _player = enter(&world);
            let stats = CharacterStats::new();
            let fellow = Fellow::new(2, "Bo", &stats);
            let setup = CharacterSetup::default();
            let _other = world.enter(0.0, fellow, setup, "b".into(), stats, Played::default());
            let status = || world.lock().sessions[&1].avatar.killer_status;
            {
                let mut state = world.lock();
                state.sessions.get_mut(&1).unwrap().avatar.killer_status = KillerStatus::Lite;
                let blow = Blow {
                    by,
                    name: "Someone",
                    kind: DamageType::SLASHING,
                    is_critical: false,
                };
                assert!(state.hurt_player(0.0, 1, u32::MAX, &blow).is_fatal);
            }
            assert_eq!(status(), KillerStatus::Lite, "they're still falling");
            world.expire(1.1);
            assert_eq!(status(), left);
        }
    }

    /// Three Player Killers: Ari, whom the others can hurt.
    fn killers(world: &Arc<World>) -> [Presence; 3] {
        [(1, "Ari"), (2, "Bo"), (3, "Cid")].map(|(id, name)| {
            let mut stats = CharacterStats::new();
            stats.is_player_killer = true;
            let fellow = Fellow::new(id, name, &stats);
            let setup = CharacterSetup::default();
            let place = Played::default();
            let player = world.enter(0.0, fellow, setup, name.into(), stats, place);
            player.set_age(0.0, 50);
            player
        })
    }

    fn hurt_by(world: &World, by: u32, damage: u32) -> bool {
        let blow = Blow {
            by,
            name: "Someone",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        world.lock().hurt_player(10.0, 1, damage, &blow).is_fatal
    }

    fn killed_at(world: &World) -> [Option<u64>; 3] {
        let state = world.lock();
        [1, 2, 3].map(|id| state.sessions[&id].details.stats.killed_at)
    }

    fn set_health(world: &World, health: u32) {
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.details.traits.max_vitals[0] = 100;
        session.details.traits.vitals[0] = health;
    }

    #[test]
    fn whoever_did_the_most_damage_counts_as_the_killer() {
        let world = Arc::new(World::new());
        let _players = killers(&world);
        set_health(&world, 100);
        hurt_by(&world, 2, 60);
        assert!(hurt_by(&world, 3, 60));
        let looter = world.lock().deaths[&1].looter;
        assert_eq!(looter, Some(2));
        assert_eq!(killed_at(&world), [None, Some(10), None]);
        // It's kept until it's stored, if they come back before that too.
        let mut stored = CharacterStats::new();
        world.take_earned(2).apply(&mut stored);
        assert_eq!(stored.killed_at, Some(10));
    }

    /// As with monsters, whether it comes back at once or bit by bit.
    #[test]
    fn what_was_healed_does_not_count() {
        for is_at_once in [true, false] {
            let world = Arc::new(World::new());
            let [ari, _bo, _cid] = killers(&world);
            set_health(&world, 100);
            hurt_by(&world, 2, 60);
            if is_at_once {
                assert_eq!(ari.restore(10.0, 0, 60), Some(60));
            } else {
                let seconds = (10..10_000).map(f64::from);
                let mut seconds = seconds.inspect(|now| world.expire(*now));
                assert!(seconds.any(|_| ari.vitals().unwrap()[0] == 100));
            }
            hurt_by(&world, 3, 10);
            hurt_by(&world, 9, 80);
            assert!(hurt_by(&world, 3, 10));
            assert_eq!(world.lock().deaths[&1].looter, Some(3), "{is_at_once}");
        }
    }

    /// In the captures, none of the 14 whom a monster struck last had a respite.
    #[test]
    fn a_monster_that_strikes_last_gives_no_respite() {
        let world = Arc::new(World::new());
        let _players = killers(&world);
        set_health(&world, 100);
        hurt_by(&world, 2, 60);
        assert!(hurt_by(&world, 9, 60));
        assert_eq!(world.lock().deaths[&1].looter, None);
        assert_eq!(killed_at(&world), [None; 3]);
        world.expire(11.1);
        let state = world.lock();
        assert_eq!(
            state.sessions[&1].avatar.killer_status,
            KillerStatus::Killer
        );
        assert_eq!(state.sessions[&1].details.stats.respite_until, None);
    }

    /// Whoever logs off after a fight comes back before they're gone.
    #[test]
    fn an_old_respite_does_not_end_the_next_one() {
        let world = Arc::new(World::new());
        let _players = killers(&world);
        set_health(&world, 1);
        {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            session.details.stats.respite_until = Some(20);
            session.frozen_until = Some(30.0);
            session.leaves_at = Some(35.0);
        }
        assert!(hurt_by(&world, 2, 1));
        world.expire(11.1);
        world.expire(12.0);
        let status = world.lock().sessions[&1].avatar.killer_status;
        assert_eq!(status, KillerStatus::Harmless);
    }

    /// An altar can work on someone who dies meanwhile.
    #[test]
    fn an_altar_does_not_end_a_respite() {
        let world = Arc::new(World::new());
        let [ari, _bo, _cid] = killers(&world);
        set_health(&world, 1);
        assert!(hurt_by(&world, 2, 1));
        world.expire(11.1);
        assert_eq!(ari.finish_altar(12.0, KillerStatus::Killer), None);
        let status = || world.lock().sessions[&1].avatar.killer_status;
        assert_eq!(status(), KillerStatus::Harmless);
        ari.set_age(300.0, 360);
        world.expire(300.5);
        assert_eq!(status(), KillerStatus::Harmless);
        world.expire(301.0);
        assert_eq!(status(), KillerStatus::Killer);
    }
}
