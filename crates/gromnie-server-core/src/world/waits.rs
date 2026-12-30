//! What players can't do for a while after a fight with another one: get away.
//!
//! Every hit between players counts, for both of them. Nobody recalls or goes through a
//! portal for `ESCAPE_WAIT` after one, and whoever logs off within `CALM_AFTER` stands
//! frozen for `FREEZING_TIME` first, where everyone can still attack them.
//!
//! In the captures from Darktide, portals refused players for up to 19.8 seconds after a
//! hit, and those who logged off slowly did so 25.0 to 25.1 seconds after they asked. That
//! both players wait, and that recalls are refused too, is from ACE
//! (`Player_Combat.cs` and `Player_Location.cs`).

use tokio::sync::mpsc;

use super::fights::Fight;
use super::player_deaths::Life;
use super::{LEAVING_TIME, Presence, Session, State, World};
use crate::movement::{Snapshot, Visibility};
use crate::store::Played;

/// In seconds, like the others. ACE and GDLE have the same.
const ESCAPE_WAIT: f64 = 20.0;
/// How long after a hit logging off takes longer. It's ACE's (`PKLogoffTimer`). In the
/// captures, it still did after 110 seconds, and didn't after 152.
const CALM_AFTER: f64 = 120.0;
/// How long someone stands frozen before the animation for logging off starts.
pub(super) const FREEZING_TIME: f64 = 20.0;

/// How someone logs off, as their own client is told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LogOff {
    /// They aren't hidden anymore, or are frozen now, or aren't anymore.
    pub(crate) shown: Option<Visibility>,
    pub(crate) state: Snapshot,
    /// Whether they stand frozen first.
    pub(crate) is_delayed: bool,
}

impl Session {
    fn fought_within(&self, now: f64, seconds: f64) -> bool {
        // Not if the clock was set back since.
        let is_recent = |at: f64| (0.0..seconds).contains(&(now - at));
        self.fought_at.is_some_and(is_recent)
    }

    /// Whether the player has to wait before they can recall or go through a portal.
    pub(super) fn cannot_escape(&self, now: f64) -> bool {
        self.fought_within(now, ESCAPE_WAIT)
    }

    /// The player died, so there's no fight to get away from. In GDLE, that ends the wait
    /// too (`CPlayerWeenie::OnDeath` in `Player.cpp`). They fall until this time.
    ///
    /// The rest is as in ACE (`LogOut` in `Player.cs` and `ThreadSafeTeleportOnDeath` in
    /// `Player_Death.cs`): whoever is frozen stays that, so they come back first and log
    /// off from there. Whoever was logging off already is gone once they fell.
    pub(super) fn stop_waiting(&mut self, falls_until: f64) {
        self.fought_at = None;
        if self.frozen_until.is_none() && self.leaves_at.is_some() {
            self.leaves_at = Some(falls_until);
        }
    }
}

impl State {
    /// One player hit another one, whatever they did it with, or weakened them with a spell.
    pub(super) fn note_fight(&mut self, now: f64, by: u32, target: u32) {
        if by == target || !self.sessions.contains_key(&by) {
            return;
        }
        for id in [by, target] {
            if let Some(session) = self.sessions.get_mut(&id) {
                session.fought_at = Some(now);
            }
        }
    }

    /// Have a character log off: see `Presence::log_off`.
    fn log_off(&mut self, now: f64, character: u32) -> Option<LogOff> {
        let session = self.sessions.get_mut(&character)?;
        if session.leaves_at.is_some() {
            return None;
        }
        session.leave_fight();
        session.put_arrow_away();
        let is_delayed = session.fought_within(now, CALM_AFTER);
        let state = if is_delayed {
            session.frozen_until = Some(now + FREEZING_TIME);
            session.leaves_at = Some(now + FREEZING_TIME + LEAVING_TIME);
            session.body.freeze()
        } else {
            session.leaves_at = Some(now + LEAVING_TIME);
            session.body.log_out()
        };
        let shown = session.body.take_visibility();
        // What was played and not stored counts when the character comes back.
        session.clock.advance(now);
        let seconds = session.clock.take();
        self.keep_played(character, Played::for_seconds(seconds));
        self.end_trade(character);
        self.lose_services(now, character);
        self.announce(character, now);
        Some(LogOff {
            shown,
            state,
            is_delayed,
        })
    }

    /// Do what was due until then for those who stood frozen for long enough or are gone now: they
    /// still take ticks of curses, and hosts can be late.
    pub(super) fn regenerate_the_leaving(&mut self, now: f64) {
        let sessions = self.sessions.values();
        let mut ends = sessions.filter_map(|it| it.frozen_until.or(it.leaves_at));
        if ends.any(|at| at <= now) {
            self.regenerate(now);
        }
    }

    /// Start the animation for those who stood frozen for long enough.
    pub(super) fn thaw(&mut self, now: f64) {
        // It's never further ahead, unless the clock was set back.
        let is_due = |at: &mut f64| *at <= now || *at > now + FREEZING_TIME;
        let mut thawed = Vec::new();
        for (id, session) in &mut self.sessions {
            if session.frozen_until.take_if(is_due).is_some() {
                // As in ACE, there's no animation then.
                if let Life::Falling(until) = session.life {
                    session.leaves_at = Some(until);
                    continue;
                }
                let state = session.body.log_out();
                let shown = session.body.take_visibility();
                session.tell_own(Fight::LogsOff(LogOff {
                    shown,
                    state,
                    is_delayed: false,
                }));
                thawed.push(*id);
            }
        }
        for id in thawed {
            self.announce(id, now);
        }
    }
}

impl Presence {
    /// Start to log off. The character is gone after `LEAVING_TIME`, or later after a fight with
    /// another player, even if this is dropped. As in ACE, that time still counts as played.
    /// Returns what to tell the client, unless the character was leaving already or another
    /// connection plays it now.
    pub(crate) fn log_off(&self, now: f64) -> Option<LogOff> {
        self.world()?.log_off(now, self.character)
    }

    /// Whether the player has to wait before they can recall.
    pub(crate) fn cannot_escape(&self, now: f64) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        session.is_some_and(|session| session.cannot_escape(now))
    }
}

impl World {
    /// Whether nobody can bring this character into the world now, as it's still there
    /// after a fight with another player. As in ACE, coming back is no way out of that.
    /// If a connection still plays it, that one is replaced, and the character logs off.
    pub(crate) fn keeps_out(&self, now: f64, character: u32) -> bool {
        let mut state = self.lock();
        let state = &mut *state;
        // Hosts may not call `expire` while nobody is connected.
        state.finish_leaving(now);
        let Some(session) = state.sessions.get(&character) else {
            return false;
        };
        if session.leaves_at.is_some() {
            return session.frozen_until.is_some();
        }
        if !session.fought_within(now, CALM_AFTER) {
            return false;
        }
        // The connection before can't store this anymore.
        state.count_time(now, character);
        let Some(session) = state.sessions.get_mut(&character) else {
            return false;
        };
        state.last_token += 1;
        session.token = state.last_token;
        // Nobody listens to this one, so the other connection finds out.
        session.mailbox = mpsc::channel(1).0;
        let played = session.take_played();
        state.keep_played(character, played);
        state.log_off(now, character);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::DamageType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::world::player_deaths::Blow;

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let stored = Played::default();
        let mut player = world.enter(0.0, fellow, setup, format!("{id}"), stats, stored);
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    fn hurt(world: &World, now: f64, by: u32, target: u32, damage: u32) {
        let blow = Blow {
            by,
            name: "Someone",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        world.lock().hurt_player(now, target, damage, &blow);
    }

    #[test]
    fn only_hits_between_players_count_and_for_both() {
        let world = Arc::new(World::new());
        let [ari, bo, cy] = [1, 2, 3].map(|id| enter(&world, id));
        hurt(&world, 0.0, 9, 1, 1); // A monster
        assert!(!ari.cannot_escape(1.0));
        hurt(&world, 1.0, 1, 2, 1);
        for player in [&ari, &bo] {
            assert!(player.cannot_escape(1.0));
            assert!(player.cannot_escape(20.9));
            assert!(!player.cannot_escape(21.0));
            assert!(!player.cannot_escape(0.5), "the clock was set back");
        }
        assert!(!cy.cannot_escape(1.0));
    }

    #[test]
    fn logging_off_takes_longer_for_two_minutes_after_a_hit() {
        for (at, is_delayed) in [(119.9, true), (120.0, false)] {
            let world = Arc::new(World::new());
            let [ari, _bo] = [1, 2].map(|id| enter(&world, id));
            hurt(&world, 0.0, 1, 2, 1);
            assert_eq!(ari.log_off(at).unwrap().is_delayed, is_delayed);
        }
    }

    /// Two players who fought at 0, of whom the second logs off a second later.
    fn frozen() -> (Arc<World>, Presence, Presence) {
        let world = Arc::new(World::new());
        let [ari, bo] = [1, 2].map(|id| enter(&world, id));
        hurt(&world, 0.0, 1, 2, 1);
        assert!(bo.log_off(1.0).unwrap().shown.unwrap().frozen);
        (world, ari, bo)
    }

    #[test]
    fn a_frozen_player_who_dies_comes_back_and_waits_on() {
        let (world, ari, bo) = frozen();
        hurt(&world, 2.0, 1, 2, 1000);
        assert!(world.lock().sessions[&2].body.state().frozen);
        world.expire(3.2);
        assert!(!bo.is_falling());
        assert!(bo.vitals().unwrap()[0] > 0);
        assert!(world.lock().sessions[&2].body.state().frozen);
        assert!(world.keeps_out(20.9, 2));
        assert!(!world.keeps_out(21.0, 2), "only the animation is left");
        assert!(!world.lock().sessions[&2].body.state().frozen);
        world.expire(25.9);
        assert!(world.has(2));
        world.expire(26.0);
        assert!(!world.has(2));
        assert!(ari.cannot_escape(3.0));
    }

    /// Their connection stores what they lose. If it's gone, someone else has to.
    #[test]
    fn a_frozen_player_leaves_the_corpse_when_they_are_back() {
        let (world, _ari, bo) = frozen();
        hurt(&world, 2.0, 9, 2, 1000); // A monster
        assert!(!bo.has_died());
        world.expire(3.2);
        assert!(bo.has_died());
        assert!(world.lock().dead_who_left().is_empty());
        drop(bo);
        assert_eq!(world.lock().dead_who_left(), [2]);
    }

    /// As in ACE, there's no animation then.
    #[test]
    fn a_player_who_still_falls_when_the_wait_ends_is_gone_after_that() {
        let (world, _ari, bo) = frozen();
        hurt(&world, 20.5, 1, 2, 1000);
        world.expire(21.0);
        assert!(bo.is_falling() && world.has(2));
        world.expire(21.5);
        assert!(bo.is_falling() && world.has(2));
        world.expire(21.7);
        assert!(!world.has(2));
    }

    #[test]
    fn a_clock_that_is_set_back_does_not_keep_anyone_frozen() {
        let world = Arc::new(World::new());
        let [_ari, bo] = [1, 2].map(|id| enter(&world, id));
        hurt(&world, 1000.0, 1, 2, 1);
        bo.log_off(1000.0).unwrap();
        world.expire(10.0);
        assert!(!world.has(2));
    }

    /// Otherwise, curses would do nothing whenever that takes long, as if the clock had jumped.
    #[test]
    fn a_character_goes_on_getting_older_until_its_time_is_stored() {
        let world = Arc::new(World::new());
        let bo = enter(&world, 2);
        bo.set_age(0.0, 50);
        for now in 0..400 {
            bo.count_time(f64::from(now));
        }
        let age = world.lock().sessions[&2].details.exact_age(400.5);
        assert_eq!(age, Some(450.5));
    }

    /// The same for one whose connection ended.
    #[test]
    fn a_character_that_is_kept_out_goes_on_getting_older() {
        let world = Arc::new(World::new());
        let [_ari, bo] = [1, 2].map(|id| enter(&world, id));
        bo.count_time(0.0);
        bo.set_age(0.0, 50);
        bo.count_time(290.0);
        hurt(&world, 290.0, 1, 2, 1);
        assert!(world.keeps_out(290.0, 2));
        let age = |now| world.lock().sessions[&2].details.exact_age(now);
        assert_eq!([age(290.0), age(309.0)], [Some(340.0), Some(359.0)]);
    }

    /// Its connection can end meanwhile, and stores how long it was played until it logged off.
    #[test]
    fn a_frozen_player_goes_on_getting_older_without_a_client() {
        let (world, _ari, bo) = frozen();
        world.keep_age(2, 1.0, 50);
        drop(bo);
        world.keep_age(2, 15.0, 50);
        let age = |now| world.lock().sessions[&2].details.exact_age(now);
        assert_eq!([age(15.0), age(20.0)], [Some(64.0), Some(69.0)]);
    }

    /// However late the host is, and also if someone else asks before it's gone.
    #[test]
    fn the_time_until_someone_is_gone_counts_once() {
        for (asked, expected) in [(None, 5), (Some(3.0), 5), (Some(500.0), 5)] {
            let world = Arc::new(World::new());
            let bo = enter(&world, 2);
            bo.count_time(0.0);
            bo.take_played();
            bo.log_off(0.0).unwrap();
            let early = asked.map_or(0, |now| world.take_played(2, now).seconds);
            world.expire(500.0);
            assert!(!world.has(2));
            let left = world.take_played(2, 500.0).seconds;
            assert_eq!(early + left, expected, "{asked:?}");
        }
    }

    /// What the connection before didn't get to store isn't lost.
    #[test]
    fn a_character_that_is_kept_out_keeps_its_time_and_lifestone() {
        let world = Arc::new(World::new());
        let [_ari, mut bo] = [1, 2].map(|id| enter(&world, id));
        assert!(!world.keeps_out(0.0, 2));
        bo.count_time(0.0);
        bo.count_time(10.0);
        hurt(&world, 10.0, 1, 2, 1);
        // Its client has been silent for a while.
        assert!(world.keeps_out(14.0, 2));
        assert!(!bo.is_current());
        while bo.try_next().is_some() {}
        assert!(bo.is_replaced(), "its connection finds out");
        drop(bo);
        assert!(world.keeps_out(33.0, 2));
        assert!(!world.keeps_out(34.0, 2), "only the animation is left");
        assert!(world.has(2));
        world.expire(39.0);
        let left = world.take_played(2, 39.0);
        assert_eq!(left.seconds, 14 + 25, "with the time until it was gone");
        assert!(left.place.is_some() && left.vitals.is_some());
    }
}
