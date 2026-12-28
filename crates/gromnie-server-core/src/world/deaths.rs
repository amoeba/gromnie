//! How monsters die and come back, and what players get for that.
//!
//! All of it is only in memory: after a restart, every monster is alive. Experience is
//! stored by the connections of those who earned it.

use std::collections::BTreeMap;

use super::fights::{Fight, is_due};
use super::monsters::Living;
use super::{Presence, State, World};
use crate::experience::CharacterStats;
use crate::regeneration::Regeneration;

/// Whether a monster is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fate {
    Alive,
    /// It falls, until this time.
    Dying(f64),
    /// It comes back at this time.
    Dead(f64),
}

/// How much of the health of a monster, or of a player, each player took.
#[derive(Debug, Default)]
pub(super) struct Harm(BTreeMap<u32, f64>);

impl Harm {
    /// A hit that took nothing doesn't count.
    pub(super) fn add(&mut self, by: u32, damage: u32) {
        if damage > 0 {
            *self.0.entry(by).or_default() += f64::from(damage);
        }
    }

    pub(super) fn is_by(&self, player: u32) -> bool {
        self.0.contains_key(&player)
    }

    /// It got this much back of what it was `missing`. That counts against
    /// everyone alike, as in ACE (`OnHealInternal` in `DamageHistory.cs`).
    pub(super) fn heal(&mut self, healed: u32, missing: u32) {
        if healed >= missing {
            self.0.clear();
            return;
        }
        let left = 1.0 - f64::from(healed) / f64::from(missing);
        for damage in self.0.values_mut() {
            *damage *= left;
        }
    }

    /// Who did it the most damage.
    pub(super) fn most(&self) -> Option<u32> {
        let mut all = self.0.iter();
        let first = all.next()?;
        let most = all.fold(
            first,
            |most, next| if next.1 > most.1 { next } else { most },
        );
        Some(*most.0)
    }

    /// What everyone gets of this much experience.
    fn split(&self, experience: u32) -> Vec<(u32, u64)> {
        let total: f64 = self.0.values().sum();
        let share = |damage: f64| (f64::from(experience) * damage / total).round() as u64;
        let shares = self.0.iter().map(|(player, damage)| (*player, *damage));
        let shares = shares.filter(|(_, damage)| *damage > 0.0);
        shares
            .map(|(player, damage)| (player, share(damage)))
            .collect()
    }
}

/// What a hit did to a monster.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Hurt {
    /// How much health it lost.
    pub(super) taken: u32,
    pub(super) is_fatal: bool,
}

/// What happened to a character in fights and isn't stored yet, in that order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Earned(Vec<Event>);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Experience(u64),
    /// It got this much experience from its vassals.
    Received(u64),
    /// It died, which ends its spells.
    Death {
        /// Player Killers Lite lose nothing to each other.
        is_weaker: bool,
        /// If a player killed a Player Killer: see `CharacterStats::respite_until`.
        respite_until: Option<u32>,
    },
    /// It killed a Player Killer at this time, in seconds.
    Kill(u64),
}

impl Earned {
    pub(super) fn gain(&mut self, experience: u64) {
        if let Some(Event::Experience(before)) = self.0.last_mut() {
            *before = before.saturating_add(experience);
        } else {
            self.0.push(Event::Experience(experience));
        }
    }

    pub(super) fn receive(&mut self, experience: u64) {
        if let Some(Event::Received(before)) = self.0.last_mut() {
            *before = before.saturating_add(experience);
        } else {
            self.0.push(Event::Received(experience));
        }
    }

    /// How much experience the character earned itself, or shared with fellows.
    pub(crate) fn own_experience(&self) -> u64 {
        let own = self.0.iter().map(|event| match event {
            Event::Experience(experience) => *experience,
            _ => 0,
        });
        own.fold(0, u64::saturating_add)
    }

    pub(super) fn die(&mut self, is_weaker: bool, respite_until: Option<u32>) {
        self.0.push(Event::Death {
            is_weaker,
            respite_until,
        });
    }

    pub(super) fn kill(&mut self, at: u64) {
        self.0.push(Event::Kill(at));
    }

    pub(super) fn has_died(&self) -> bool {
        let mut events = self.0.iter();
        events.any(|event| matches!(event, Event::Death { .. }))
    }

    /// What it does to a character's stats. Returns whether that ended any spells.
    pub(crate) fn apply(&self, stats: &mut CharacterStats) -> bool {
        for event in &self.0 {
            match event {
                Event::Experience(experience) => {
                    stats.gain_experience(*experience);
                }
                Event::Received(experience) => {
                    stats.receive_experience(*experience);
                }
                Event::Death { .. } | Event::Kill(_) => event.weaken(stats),
            }
        }
        self.has_died() && stats.enchantments.purge()
    }

    /// Only the part about deaths and kills, apart from the spells.
    pub(super) fn weaken(&self, stats: &mut CharacterStats) {
        for event in &self.0 {
            event.weaken(stats);
        }
    }
}

impl Event {
    fn weaken(&self, stats: &mut CharacterStats) {
        match self {
            Self::Death {
                is_weaker,
                respite_until,
            } => {
                if *is_weaker {
                    stats.weaken();
                }
                stats.respite_until = respite_until.or(stats.respite_until);
            }
            Self::Kill(at) => stats.killed_at = Some(*at),
            Self::Experience(_) | Self::Received(_) => {}
        }
    }
}

impl Living {
    pub(super) fn is_alive(&self) -> bool {
        self.fate == Fate::Alive
    }

    /// Come back as it was placed.
    fn revive(&mut self) {
        self.monster = self.placed.clone();
        self.health = self.monster.max_health;
        self.fate = Fate::Alive;
        self.stage = None;
        self.plan = None;
        self.put_arrow_away();
        self.cling = None;
        self.is_roused = false;
        self.provoked_by.clear();
        self.regeneration = Regeneration::default();
        self.harm = Harm::default();
        self.imperiled = None;
    }
}

impl State {
    /// The player `by` takes this much health from a monster, whatever does that. It
    /// dies if it has none left. Armor and resistance come before this, and whoever
    /// calls it tells players about the hit, or about the kill with `describe_kill`.
    pub(super) fn hurt_monster(&mut self, now: f64, by: u32, id: u32, damage: u32) -> Hurt {
        let living = self.monsters.get_mut(id).filter(|it| it.is_alive());
        let Some(living) = living else {
            return Hurt::default();
        };
        let taken = damage.min(living.health);
        living.health -= taken;
        living.harm.add(by, taken);
        let is_fatal = living.health == 0;
        if is_fatal {
            self.kill(now, id);
        }
        Hurt { taken, is_fatal }
    }

    /// The monster dies, and everyone who hurt it gets experience for their share. As
    /// in ACE, the shares of those who left are lost.
    /// They share it with their fellows.
    ///
    /// TODO: Patrons get some too.
    fn kill(&mut self, now: f64, id: u32) {
        // It falls where clients have it.
        self.cling(id, now);
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        living.fate = Fate::Dying(now + f64::from(living.monster.falls_for));
        living.stage = None;
        let shares = living.harm.split(living.monster.experience);
        let (here, state) = (living.monster.position, living.falls());
        self.show_fight(&here, None, &Fight::Died { monster: id, state });
        for (player, experience) in shares {
            self.share_out(player, experience, true);
        }
        for session in self.sessions.values_mut() {
            if session.watched.take_if(|it| it.target == id).is_some() {
                session.tell_own(Fight::Health {
                    target: id,
                    share: 0.0,
                });
            }
        }
    }

    /// A player earned this much experience with a monster. Their fellows get some of it, if
    /// they share that and are near enough. `with_earner` is whether this is also for the
    /// player, or only for the others.
    fn share_out(&mut self, earner: u32, experience: u64, with_earner: bool) {
        let session = self.sessions.get(&earner);
        let Some(session) = session.filter(|it| it.leaves_at.is_none()) else {
            return;
        };
        let here = *session.body.position();
        for (fellow, share) in self.fellowships.shares(earner) {
            if fellow == earner && !with_earner {
                continue;
            }
            let session = self.sessions.get_mut(&fellow);
            let Some(session) = session.filter(|it| it.leaves_at.is_none()) else {
                continue;
            };
            let share = share * here.share_at(session.body.position());
            let experience = (experience as f64 * share).round() as u64;
            if experience > 0 {
                session.tell_about_players();
                self.earned.entry(fellow).or_default().gain(experience);
            }
        }
    }

    /// Leave corpses instead of the monsters that have fallen, and bring back those that were gone for
    /// long enough.
    pub(super) fn go_on_with_the_dead(&mut self, now: f64) {
        let mut changed = Vec::new();
        let mut fallen = Vec::new();
        for living in self.monsters.all_mut() {
            if let Fate::Dying(until) = living.fate
                && is_due(until, now)
            {
                living.fate = Fate::Dead(now + f64::from(living.monster.respawn));
                changed.push(living.monster.position);
                fallen.push((living.monster.clone(), living.harm.most()));
            } else if let Fate::Dead(until) = living.fate {
                // It's never further ahead, unless the clock was set back.
                let longest = now + f64::from(living.monster.respawn);
                if until <= now || until > longest {
                    living.revive();
                    changed.push(living.monster.position);
                }
            }
        }
        for (monster, killer) in fallen {
            self.leave_corpse(now, monster, killer);
        }
        for place in changed {
            self.tell_near([place; 2], None);
        }
    }
}

impl World {
    /// Whether someone plays this character who isn't about to leave.
    pub(crate) fn is_played(&self, character: u32) -> bool {
        let state = self.lock();
        let session = state.sessions.get(&character);
        session.is_some_and(|session| session.leaves_at.is_none())
    }

    /// The respite of a character whose death isn't stored yet: see
    /// `CharacterStats::respite_until`.
    pub(crate) fn unstored_respite(&self, character: u32) -> Option<u32> {
        let state = self.lock();
        let events = state.earned.get(&character)?.0.iter();
        let mut respites = events.rev().filter_map(|event| match event {
            Event::Death { respite_until, .. } => *respite_until,
            _ => None,
        });
        respites.next()
    }

    /// Take what happened to a character in fights and isn't stored.
    pub(crate) fn take_earned(&self, character: u32) -> Earned {
        self.lock().earned.remove(&character).unwrap_or_default()
    }

    /// Give it back if it couldn't be stored. It counts for whoever plays the character
    /// now or next.
    pub(crate) fn return_earned(&self, character: u32, earned: Earned) {
        let mut state = self.lock();
        let since = state.earned.entry(character).or_default();
        // What happened since then comes after that.
        since.0.splice(0..0, earned.0);
    }
}

impl Presence {
    /// How much the character keeps of experience that it shares, from 0 to 1.
    pub(crate) fn own_share(&self) -> f64 {
        let Some(state) = self.world() else {
            return 1.0;
        };
        let shares = state.fellowships.shares(self.character);
        let own = shares.iter().find(|it| it.0 == self.character);
        own.map_or(1.0, |it| it.1)
    }

    /// Give its fellows their shares of this experience, as with that for monsters.
    pub(crate) fn share_with_fellows(&self, experience: u64) {
        if let Some(mut state) = self.world() {
            state.share_out(self.character, experience, false);
        }
    }

    /// Whether the character died, and that isn't stored yet.
    pub(crate) fn has_unstored_death(&self) -> bool {
        let state = self.world();
        state.is_some_and(|state| {
            let earned = state.earned.get(&self.character);
            earned.is_some_and(Earned::has_died)
        })
    }

    /// Whether there's experience to store, or a death.
    pub(crate) fn has_earned(&self) -> bool {
        let state = self.world();
        state.is_some_and(|state| state.earned.contains_key(&self.character))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::DamageType;

    use super::super::player_deaths::Blow;
    use super::*;
    use crate::appearance::CharacterSetup;

    use crate::fellowship::Fellow;
    use crate::monsters::temporary;
    use crate::store::MemoryStore;

    /// A world with a drudge that has 42 health, and with these players.
    async fn world(players: &[u32]) -> (Arc<World>, Vec<Presence>, u32) {
        let [mut drudge, ..] = temporary();
        drudge.idles.clear();
        let id = drudge.id;
        let world = Arc::new(World::new());
        world.load_npcs(&MemoryStore::new()).await.unwrap();
        let store = MemoryStore::new().with_monsters(vec![drudge]);
        world.load_monsters(&store).await.unwrap();
        let players = players.iter().map(|player| enter(&world, *player));
        let players = players.collect();
        (world, players, id)
    }

    fn experience(amount: u64) -> Earned {
        Earned(vec![Event::Experience(amount)])
    }

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("P{id}"), &stats);
        let setup = CharacterSetup::default();
        world.enter(
            0.0,
            fellow,
            setup,
            format!("a{id}"),
            stats,
            crate::store::Played::default(),
        )
    }

    #[tokio::test]
    async fn a_monster_loses_no_more_health_than_it_has() {
        let (world, _players, id) = world(&[1]).await;
        let mut state = world.lock();
        let hurt = |taken, is_fatal| Hurt { taken, is_fatal };
        assert_eq!(state.hurt_monster(0.0, 1, id, 2), hurt(2, false));
        assert_eq!(state.monsters.health(id), Some((40, 42)));
        assert_eq!(state.hurt_monster(0.0, 1, id, u32::MAX), hurt(40, true));
        // Nobody can hurt it while it falls, or attack it.
        assert_eq!(state.hurt_monster(0.0, 1, id, 1), Hurt::default());
        assert!(state.may_attack(1, id).is_err());
        assert!(state.may_attack(id, 1).is_err());
        assert_eq!(state.hurt_monster(0.0, 1, id + 1, 3), Hurt::default());
        drop(state);
        assert_eq!(world.take_earned(1), experience(1000), "only once");
        assert_eq!(world.take_earned(1), Earned::default());
    }

    #[tokio::test]
    async fn everyone_gets_experience_for_the_damage_that_they_did() {
        let (world, players, id) = world(&[1, 2, 3]).await;
        let mut state = world.lock();
        state.hurt_monster(0.0, 1, id, 21);
        state.hurt_monster(0.0, 3, id, 11);
        drop(state);
        // What someone did who left is lost, and nobody else gets that.
        players[2].log_off(0.0);
        let mut state = world.lock();
        state.hurt_monster(0.0, 2, id, 10);
        drop(state);
        assert!(players[0].has_earned() && !players[2].has_earned());
        assert_eq!(
            [1, 2, 3].map(|it| world.take_earned(it)),
            [experience(500), experience(238), Earned::default()]
        );
    }

    #[tokio::test]
    async fn fellows_get_a_share_if_they_are_near_enough() {
        for (distance, expected) in [(0.0, 750), (600.0, 750), (900.0, 375), (1200.0, 0)] {
            let (world, _players, id) = world(&[1, 2, 3]).await;
            let mut state = world.lock();
            state.fellowships.found(&[1, 2], true);
            let body = &mut state.sessions.get_mut(&2).unwrap().body;
            let mut place = *body.position();
            place.origin[0] += distance;
            body.jump_from(place, 0.0);
            state.hurt_monster(0.0, 1, id, 42);
            drop(state);
            let get = |amount| match amount {
                0 => Earned::default(),
                amount => experience(amount),
            };
            assert_eq!(
                [1, 2, 3].map(|it| world.take_earned(it)),
                [experience(750), get(expected), Earned::default()],
                "{distance}"
            );
        }
    }

    /// Neither the first one to hit it, nor the last.
    #[tokio::test]
    async fn whoever_did_the_most_damage_may_open_the_corpse_first() {
        let (world, _players, id) = world(&[1, 2, 3]).await;
        let mut state = world.lock();
        for (player, damage) in [(1, 10), (2, 20), (3, 12)] {
            state.hurt_monster(0.0, player, id, damage);
        }
        drop(state);
        world.expire(2.0);
        let state = world.lock();
        let corpse = 0x6000_0000;
        assert_eq!(
            state.corpses.get(corpse).unwrap().killer.as_deref(),
            Some("P2")
        );
        let may_loot = |player| state.corpses.may_loot(2.0, player, corpse).is_ok();
        assert_eq!([1, 2, 3].map(may_loot), [false, true, false]);
    }

    #[test]
    fn what_a_monster_got_back_counts_against_everyone() {
        let mut harm = Harm::default();
        harm.add(1, 30);
        harm.add(2, 10);
        harm.heal(20, 40);
        harm.add(2, 20);
        assert_eq!(harm.split(1000), [(1, 375), (2, 625)]);
        harm.heal(40, 40);
        assert_eq!(harm.split(1000), []);
    }

    #[tokio::test]
    async fn monsters_come_back_as_they_were() {
        let (world, _players, id) = world(&[1]).await;
        let before = world.lock().monsters.place(id);
        world.lock().hurt_monster(0.0, 1, id, 42);
        world.expire(1.3);
        assert!(matches!(
            world.lock().monsters.get_mut(id).unwrap().fate,
            Fate::Dying(_)
        ));
        world.expire(2.0);
        world.expire(61.9);
        assert!(!world.lock().monsters.is_alive(id));
        world.expire(62.0);
        assert_eq!(world.lock().monsters.health(id), Some((42, 42)));
        assert_eq!(world.lock().monsters.place(id), before);
        // Not if the clock was set back, or it'd be gone for ages.
        world.lock().hurt_monster(1e6, 1, id, 42);
        world.expire(1e6 + 2.0);
        world.expire(100.0);
        assert!(world.lock().monsters.is_alive(id));
    }

    #[tokio::test]
    async fn experience_waits_for_a_character_that_left_before_it_was_stored() {
        let (world, players, id) = world(&[1]).await;
        world.lock().hurt_monster(0.0, 1, id, 42);
        drop(players);
        world.expire(100.0);
        let player = enter(&world, 1);
        assert!(player.has_earned());
        let earned = world.take_earned(1);
        assert!(!player.has_earned());
        world.return_earned(1, earned);
        assert_eq!(world.take_earned(1), experience(1000));
    }

    fn slay(world: &World, id: u32) {
        let blow = Blow {
            by: 9,
            name: "Tan Rat",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        assert!(world.lock().hurt_player(0.0, id, 1000, &blow).is_fatal);
    }

    /// Someone else can kill the monster while they fall.
    #[tokio::test]
    async fn only_experience_from_after_a_death_makes_up_for_it() {
        // What they get before and after, and the vitae and pool that are left
        for (before, after, expected) in [(false, true, (1, 4)), (true, false, (5, 0))] {
            let (world, _players, id) = world(&[1, 2]).await;
            world.lock().hurt_monster(0.0, 1, id, 21);
            if before {
                world.lock().hurt_monster(0.0, 2, id, 21);
            }
            slay(&world, 1);
            if after {
                world.lock().hurt_monster(0.0, 2, id, 21);
            }
            // The store can fail.
            let earned = world.take_earned(1);
            world.return_earned(1, earned);
            let mut stats = CharacterStats::new();
            stats.level = 5;
            world.take_earned(1).apply(&mut stats);
            assert_eq!(stats.total_experience, 500);
            let left = (stats.enchantments.vitae(), stats.deaths.pool);
            assert_eq!(left, expected);
        }
    }

    #[tokio::test]
    async fn a_dead_monster_keeps_its_id() {
        let (world, _players, id) = world(&[1]).await;
        world.lock().hurt_monster(0.0, 1, id, 42);
        let [portal, ..] = crate::portals::temporary();
        let portals = vec![crate::portals::PortalRecord { id, ..portal }];
        let store = MemoryStore::new().with_portals(portals);
        let problems = world.load_portals(&store).await.unwrap();
        assert_eq!(problems, [format!("UNUSABLE_PORTAL 0x{id:08X}")]);
    }
}
