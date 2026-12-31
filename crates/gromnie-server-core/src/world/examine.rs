//! Examining players, NPCs, monsters, portals and fixtures: what a player can see, and
//! whether it sees through others.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use super::corpses::Corpse;
use super::homes::Tenancy;
use super::hooks::Hung;
use super::{Door, News, Presence, Session, State};
use crate::examine::{Disclosure, Sheet, Traits, chance};
use crate::experience::CharacterStats;
use crate::experience::VITALS_COUNT;
use crate::fixtures::Fixture;
use crate::items::Stack;
use crate::monsters::Monster;
use crate::movement::Position;
use crate::npcs::Npc;
use crate::passing_up::Merits;
use crate::portals::Portal;
use crate::squelch;
use crate::time_played::{MAX_STEP, format_birthday};

/// How long a failure to see through someone lasts, in seconds, as in ACE. The
/// client can ask more often than that, and the other player is told once each
/// time. In retail, they were told every time that the client asked.
const FAILURE_LASTS: f64 = 5.0;

/// What there is to know about a character, apart from what others always see
/// and what's about its fellowship or allegiance.
pub(super) struct Details {
    pub(super) traits: Traits,
    disclosure: Disclosure,
    /// What the traits come from. Its vitals and its settings can be older ones.
    pub(super) stats: CharacterStats,
    /// When the character was created, in seconds.
    created_at: Option<f64>,
    /// How many seconds it had been played, and when that was.
    pub(super) age: Option<(u32, f64)>,
}

impl Details {
    pub(super) fn new(stats: CharacterStats) -> Self {
        Self {
            traits: Traits::of(&stats),
            disclosure: stats.disclosure,
            stats,
            created_at: None,
            age: None,
        }
    }

    pub(super) fn age(&self, now: f64) -> Option<u32> {
        let (seconds, more) = self.stored_age(now)?;
        Some(seconds.saturating_add(more as u32))
    }

    /// What it has for passing up experience. Without a time, how long it has been played
    /// is as it was stored last.
    pub(super) fn merits(&self, now: Option<f64>) -> Merits {
        let played = match now {
            Some(now) => self.age(now),
            None => self.age.map(|(seconds, _)| seconds),
        };
        Merits::of(&self.stats, played.unwrap_or(0))
    }

    /// How many seconds until the character has been played for `age` seconds.
    pub(super) fn time_until(&self, now: f64, age: f64) -> Option<f64> {
        Some((age - self.exact_age(now)?).max(0.0))
    }

    /// The same as `age`, with the part of a second.
    pub(super) fn exact_age(&self, now: f64) -> Option<f64> {
        let (seconds, more) = self.stored_age(now)?;
        Some(f64::from(seconds) + more)
    }

    /// The player is still there. However long it takes until the time is stored, it counts then: see
    /// `Clock::advance`.
    pub(super) fn count_time(&mut self, now: f64) {
        if let Some(age) = self.exact_age(now).filter(|_| now.is_finite()) {
            self.age = Some((age as u32, now - age.fract()));
        }
    }

    /// How many seconds until `now` don't count, as the host's clock was set or it slept.
    pub(super) fn uncounted(&self, now: f64) -> f64 {
        self.age
            .map_or(0.0, |(_, at)| (now - at - MAX_STEP).max(0.0))
    }

    /// When it was stored last, or counted, and the seconds since then.
    fn stored_age(&self, now: f64) -> Option<(u32, f64)> {
        let (seconds, at) = self.age?;
        // As much as will count when it's stored, so that it never goes back. The
        // time since then is negative if the clock was set back.
        Some((seconds, (now - at).clamp(0.0, MAX_STEP)))
    }
}

/// How a player did at seeing through others, by character. It only has those
/// that it sees.
#[derive(Default)]
pub(super) struct Attempts(BTreeMap<u32, Attempt>);

struct Attempt {
    /// The target's session. Someone who comes back is a new object.
    token: u64,
    at: f64,
    success: bool,
}

impl Attempts {
    /// Whether the player sees through `target` now, and whether that was
    /// decided just now. A success lasts as long as the player sees them.
    fn try_on(&mut self, target: &Session, assess_person: u32, now: f64) -> (bool, bool) {
        let last = self.0.get(&target.avatar.id);
        let last = last.filter(|last| last.token == target.token);
        // It's negative if the clock was set back.
        let lasts =
            |last: &Attempt| last.success || (0.0..FAILURE_LASTS).contains(&(now - last.at));
        if let Some(last) = last.filter(|last| lasts(last)) {
            return (last.success, false);
        }
        let success = roll() < chance(assess_person, target.details.traits.deception);
        let attempt = Attempt {
            token: target.token,
            at: now,
            success,
        };
        self.0.insert(target.avatar.id, attempt);
        (success, true)
    }

    pub(super) fn forget(&mut self, character: u32) {
        self.0.remove(&character);
    }
}

/// A random number from 0 to 1, without 1.
pub(crate) fn roll() -> f64 {
    // This is the standard library's only source of randomness.
    let bits = RandomState::new().hash_one(0) >> 11; // As many as an f64 can have
    bits as f64 / (1u64 << 53) as f64
}

impl State {
    fn sheet(&self, target: &Session, success: bool, now: f64) -> Sheet {
        let id = target.avatar.id;
        let details = &target.details;
        let shows = details.disclosure;
        let fellowship = self.fellowships.fellowship_name(id);
        // While nobody knows, it's better not to say anything.
        let allegiance = (!self.doubts_oaths).then(|| self.allegiances.bond(id));
        let birth = details.created_at.filter(|_| shows.shows_birth);
        Sheet {
            success,
            level: target.member.level,
            heritage: target.avatar.appearance.setup.heritage_group,
            gender: target.avatar.appearance.setup.gender,
            killer_status: target.avatar.killer_status,
            traits: details.traits.clone(),
            fellowship: fellowship.map(str::to_string),
            allegiance: allegiance.flatten(),
            age: details.age(now).filter(|_| shows.shows_age),
            birth: birth.and_then(format_birthday),
            titles: shows.shows_titles.then_some(details.traits.titles),
            deaths: shows.shows_deaths.then_some(details.stats.deaths.count),
        }
    }
}

/// What came of examining something.
#[derive(Debug, PartialEq)]
pub(crate) enum Examined {
    /// The player asked too often.
    TooOften,
    /// The player sees nothing with that ID. This says the same about those who
    /// are too far away, not in the world, or don't exist.
    Nothing,
    Player(Box<Sheet>),
    Npc(Arc<Npc>),
    /// The number is its health.
    Monster(Arc<Monster>, u32),
    Corpse(Arc<Corpse>),
    Portal(Arc<Portal>),
    Fixture(Arc<Fixture>, Door, Tenancy, Hung),
}

impl Session {
    /// The character's health, and the most that it can have.
    pub(super) fn health(&self) -> (u32, u32) {
        let traits = &self.details.traits;
        (traits.vitals[0], traits.max_vitals[0])
    }
}

impl Presence {
    /// Another player whom the client was told about, if someone at `here` sees
    /// them.
    pub(super) fn player_in_sight<'a>(
        &self,
        state: &'a State,
        here: &Position,
        id: u32,
    ) -> Option<&'a Session> {
        let known = self.seen.get(&id).filter(|seen| seen.gone_at.is_none())?;
        let target = state.sessions.get(&id)?;
        let sees = known.token == target.token && here.can_see(target.body.position(), true);
        sees.then_some(target)
    }

    /// Whether the player may examine something, or did so too often lately. If they may,
    /// this counts as once. `None` if another connection plays this character now.
    pub(crate) fn may_examine(&self, now: f64) -> Option<bool> {
        let mut state = self.world.lock();
        let examiner = state.sessions.get(&self.character);
        let examiner = examiner.filter(|session| session.token == self.token)?;
        let account = examiner.account.clone();
        Some(state.examinations.allow(now, &account))
    }

    /// Look closely at another player whom the client was told about, or at this
    /// character. Returns `None` if another connection plays it now.
    pub(crate) fn examine(&mut self, now: f64, target: u32) -> Option<Examined> {
        if !self.may_examine(now)? {
            return Some(Examined::TooOften);
        }
        let state = self.world.lock();
        let examiner = state.sessions.get(&self.character)?;
        if target == self.character {
            let sheet = state.sheet(examiner, true, now);
            return Some(Examined::Player(Box::new(sheet)));
        }
        let here = examiner.body.position();
        if let Some(npc) = self.npc_in_sight(here, target) {
            return Some(Examined::Npc(npc));
        }
        if let Some(portal) = self.portal_in_sight(&state, here, target) {
            return Some(Examined::Portal(portal));
        }
        if let Some(fixture) = self.fixture_in_sight(here, target) {
            let door = state.doors.of(&fixture, &state.chests);
            let tenancy = state.homes.get(fixture.house());
            let hung = state.hung(target);
            return Some(Examined::Fixture(fixture, door, tenancy, hung));
        }
        let seen = &self.seen_monsters;
        if let Some((monster, health)) = state.monsters.in_sight(here, seen, target) {
            return Some(Examined::Monster(monster, health));
        }
        if let Some(pet) = state.pets.in_sight(here, &self.seen_pets, target) {
            // Nothing hurts them yet.
            return Some(Examined::Monster(pet.clone(), pet.max_health));
        }
        if let Some(corpse) = self.corpse_in_sight(&state, here, target) {
            return Some(Examined::Corpse(corpse));
        }
        let Some(target) = self.player_in_sight(&state, here, target) else {
            return Some(Examined::Nothing);
        };
        let mut success = true;
        if target.details.disclosure.deceives {
            let skill = examiner.details.traits.assess_person;
            let (sees_through, is_new) = self.attempts.try_on(target, skill, now);
            success = sees_through;
            if !success && is_new && !target.blocks(examiner.person(), squelch::APPRAISAL) {
                target.chat(News::Assessed(examiner.avatar.name.clone()));
            }
        } else {
            self.attempts.forget(target.avatar.id);
        }
        let sheet = state.sheet(target, success, now);
        Some(Examined::Player(Box::new(sheet)))
    }

    /// An item that the player doesn't carry, but that the client was told about
    /// and still sees: on the ground, in someone's hand, offered in a trade, in the
    /// container that they look into, or what a vendor sells. Everyone in sight of a vendor can open its window, so it
    /// doesn't matter whether they did.
    pub(crate) fn item_in_sight(&self, id: u32, now: f64) -> Option<Stack> {
        let state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        let lying = state.ground.in_sight(&here, &self.seen_items, id);
        lying
            .or_else(|| {
                let held = self.held_in_sight(&state.sessions, &here, id);
                held.map(|(_, stack)| stack.clone())
            })
            .or_else(|| state.shown_item(self.character, id, now))
            .or_else(|| Some(self.item_inside(&state, id)?.stack.clone()))
            .or_else(|| self.good_in_sight(&state, &here, id))
    }

    fn change_details(&self, change: impl FnOnce(&mut Details)) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session
            .map(|session| change(&mut session.details))
            .is_some()
    }

    /// What the character's vitals are now.
    pub(crate) fn vitals(&self) -> Option<[u32; VITALS_COUNT]> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        Some(session.details.traits.vitals)
    }

    pub(crate) fn set_created_at(&self, created_at: f64) {
        self.change_details(|details| details.created_at = Some(created_at));
    }

    /// Set how many seconds the character has been played until `now`, apart from what its clock
    /// still has. So a part of a second isn't lost whenever it's stored.
    pub(crate) fn set_age(&self, now: f64, seconds: u32) {
        let mut state = self.world();
        let state = state.as_mut();
        if let Some(session) = state.and_then(|it| it.sessions.get_mut(&self.character)) {
            session.details.age = Some((seconds, session.clock.taken_until(now)));
        }
    }

    /// Change what the player chose about being examined. Returns the new choice,
    /// if it's still theirs to change.
    pub(crate) fn disclose(&self, change: impl FnOnce(&mut Disclosure)) -> Option<Disclosure> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        change(&mut session.details.disclosure);
        Some(session.details.disclosure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::world::World;

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        world.enter(
            0.0,
            fellow,
            CharacterSetup::default(),
            id.to_string(),
            stats,
            crate::store::Played::default(),
        )
    }

    fn deceive(presence: &Presence, deception: u32) {
        presence.disclose(|disclosure| disclosure.deceives = true);
        presence.change_details(|details| details.traits.deception = deception);
    }

    /// Whether the examiner saw everything, or `None` for nobody.
    fn success(presence: &mut Presence, now: f64, target: u32) -> Option<bool> {
        match presence.examine(now, target) {
            Some(Examined::Player(sheet)) => Some(sheet.success),
            Some(Examined::Nothing) => None,
            other => panic!("{other:?}"),
        }
    }

    fn walk(presence: &Presence, east: f32) {
        let mut to = Position::HOLTBURG;
        to.origin[0] += east;
        let mut state = presence.world.lock();
        let session = state.sessions.get_mut(&presence.character).unwrap();
        session.body.teleport(0.0, to);
    }

    #[test]
    fn only_those_in_sight_can_be_examined() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let target = enter(&world, 2);
        assert_eq!(success(&mut examiner, 0.0, 2), None, "not told about yet");
        examiner.look(0.0);
        assert_eq!(success(&mut examiner, 0.0, 2), Some(true));
        walk(&target, 80.0);
        assert_eq!(success(&mut examiner, 0.0, 2), Some(true));
        // The client hasn't been told that they left.
        walk(&target, 300.0);
        assert_eq!(success(&mut examiner, 0.0, 2), None);
        examiner.look(0.0);
        assert_eq!(success(&mut examiner, 0.0, 2), None);
        // They come back, but aren't there for the client until it's told.
        walk(&target, 0.0);
        assert_eq!(success(&mut examiner, 0.0, 2), None);
        examiner.look(0.0);
        assert_eq!(success(&mut examiner, 0.0, 2), Some(true));
    }

    #[test]
    fn someone_who_came_back_is_someone_else() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let _old = enter(&world, 2);
        examiner.look(0.0);
        let _new = enter(&world, 2);
        assert_eq!(success(&mut examiner, 0.0, 2), None);
    }

    #[test]
    fn a_failure_lasts_a_while_and_a_success_longer() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let target = enter(&world, 2);
        examiner.look(0.0);
        deceive(&target, 10_000);
        assert_eq!(success(&mut examiner, 100.0, 2), Some(false));
        deceive(&target, 0);
        assert_eq!(success(&mut examiner, 104.9, 2), Some(false));
        assert_eq!(success(&mut examiner, 105.0, 2), Some(true));
        deceive(&target, 10_000);
        assert_eq!(success(&mut examiner, 1000.0, 2), Some(true));
        // It's over once they're out of sight.
        walk(&target, 300.0);
        examiner.look(0.0);
        assert!(examiner.attempts.0.is_empty());
        walk(&target, 0.0);
        examiner.look(0.0);
        assert_eq!(success(&mut examiner, 1000.0, 2), Some(false));
        // A clock that was set back doesn't make it last.
        deceive(&target, 0);
        assert_eq!(examiner.examine(10.0, 2), Some(Examined::TooOften));
        assert_eq!(success(&mut examiner, 11.0, 2), Some(true));
    }

    #[test]
    fn assess_person_beats_deception() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let target = enter(&world, 2);
        examiner.look(0.0);
        deceive(&target, 10_000);
        assert_eq!(success(&mut examiner, 0.0, 2), Some(false));
        examiner.change_details(|details| details.traits.assess_person = 20_000);
        assert_eq!(success(&mut examiner, 5.0, 2), Some(true));
    }

    #[test]
    fn a_failure_is_over_when_the_target_stops_deceiving() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let target = enter(&world, 2);
        examiner.look(0.0);
        deceive(&target, 10_000);
        assert_eq!(success(&mut examiner, 0.0, 2), Some(false));
        target.disclose(|disclosure| disclosure.deceives = false);
        assert_eq!(success(&mut examiner, 1.0, 2), Some(true));
        deceive(&target, 0);
        assert_eq!(success(&mut examiner, 2.0, 2), Some(true));
    }

    #[test]
    fn the_target_is_told_once_for_each_failure() {
        let world = Arc::new(World::new());
        let mut examiner = enter(&world, 1);
        let mut target = enter(&world, 2);
        examiner.look(0.0);
        deceive(&target, 10_000);
        let mut told = |now| {
            assert_eq!(success(&mut examiner, now, 2), Some(false));
            std::iter::from_fn(|| target.try_next())
                .filter(|news| matches!(news, News::Assessed(name) if name == "Player 1"))
                .count()
        };
        for (now, times) in [(0.0, 1), (1.0, 0), (4.9, 0), (5.0, 1), (9.9, 0)] {
            assert_eq!(told(now), times, "at {now}");
        }
    }

    #[test]
    fn rolls_are_spread_out() {
        let rolls: Vec<f64> = (0..4000).map(|_| roll()).collect();
        assert!(rolls.iter().all(|roll| (0.0..1.0).contains(roll)));
        for tenth in 0..10 {
            let share = rolls.iter().filter(|roll| (*roll * 10.0) as u32 == tenth);
            assert!((250..550).contains(&share.count()));
        }
    }

    #[test]
    fn the_age_counts_no_more_than_the_clock_does() {
        let mut details = Details::new(CharacterStats::new());
        assert_eq!(details.age(5.0), None);
        details.age = Some((100, 50.0));
        assert_eq!(details.age(60.9), Some(110));
        assert_eq!(details.age(0.0), Some(100));
        assert_eq!(details.age(90_000.0), Some(400), "the server slept");
        details.age = Some((u32::MAX, 50.0));
        assert_eq!(details.age(60.0), Some(u32::MAX));
    }
}
