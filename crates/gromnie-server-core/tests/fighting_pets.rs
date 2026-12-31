//! Integration tests for summoned golems that fight monsters. The messages and their order are those
//! that retail servers sent in January 2017. How often the golem hits, and how hard, isn't known.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::ops::Range;

use asheron_rs::enums::{Command, GameAction, GameEvent, S2CMessage, StanceMode};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject, MovementSetObjectMovement};
use asheron_rs::types::MovementData;
use common::examining::appraise;
use common::items::*;
use common::running::run;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{self, AttackRecord, MonsterRecord, temporary};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const ESSENCE: u32 = 48886;
const HEALTH: u32 = 135;
/// How far in front of its owner the golem comes, who looks north.
const AHEAD: f32 = 3.0;

/// This monster, so far north of where characters enter. It always hits, for this much, and never
/// evades.
fn placed(monster: MonsterRecord, north: f32, damage: f32) -> MonsterRecord {
    let hits = |attack| AttackRecord {
        damage,
        variance: 0.0,
        ..attack
    };
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + north,
        z: SPAWN[2],
        melee_defense: 0,
        melee_attack: 100_000,
        attacks: monster.attacks.into_iter().map(hits).collect(),
        idles: Vec::new(),
        ..monster
    }
}

fn drudge(north: f32, damage: f32) -> MonsterRecord {
    let [drudge, ..] = temporary();
    placed(drudge, north, damage)
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// Someone runs to someone else.
    Runs(u32, u32),
    /// Someone goes to a place this far north of where characters enter.
    Goes(u32, f32),
    Swings(u32),
    Stands(u32, StanceMode),
    Does(u32, Command),
    /// Something new comes: a bolt, an arrow or a corpse
    New(String),
    Gone(u32),
    /// A message about a fight that's only for one player
    Told(u32),
    Reads,
}
use Seen::*;

fn seen(received: &[Received]) -> Vec<Seen> {
    let events = [
        GameEvent::CombatHandleAttackerNotificationEvent,
        GameEvent::CombatHandleDefenderNotificationEvent,
        GameEvent::CombatHandleEvasionAttackerNotificationEvent,
        GameEvent::CombatHandleEvasionDefenderNotificationEvent,
        GameEvent::CombatHandleVictimNotificationEventOther,
    ];
    let events = events.map(|it| it as u32);
    let one = |(opcode, payload): &Received| {
        let is = |it: S2CMessage| *opcode == it as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let id = event.object_id.0;
            return Some(match event.movement_data {
                MovementData::Type0(motion) => {
                    match (
                        motion.state.forward_command,
                        motion.state.commands.is_empty(),
                    ) {
                        (_, false) => Swings(id),
                        (Some(command), _) => Does(id, command),
                        _ => Stands(id, motion.stance),
                    }
                }
                MovementData::Type6(run) => Runs(id, run.target.0),
                MovementData::Type7(walk) => Goes(id, (walk.origin.location.y - SPAWN[1]).round()),
                MovementData::Type8(_) => return None,
                other => panic!("{other:?}"),
            });
        }
        if is(S2CMessage::ItemCreateObject) {
            return Some(New(read::<ItemCreateObject>(payload)
                .weenie_description
                .name));
        }
        if is(S2CMessage::ItemDeleteObject) {
            return Some(Gone(read::<ItemDeleteObject>(payload).object_id.0));
        }
        if is(S2CMessage::CommunicationTextboxString) {
            return Some(Reads);
        }
        if *opcode == GAME_EVENT {
            let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            return events.contains(&event).then_some(Told(event));
        }
        None
    };
    received.iter().filter_map(one).collect()
}

async fn learn(test: &Test) {
    let mut stats = CharacterStats::new();
    stats.welcome();
    let summoning = skills::info(asheron_rs::enums::SkillId::Summoning as u32).unwrap();
    stats
        .train_skill(summoning, summoning.training_cost, 1)
        .unwrap();
    (stats.attributes[1].innate, stats.attributes[5].innate) = (90, 90);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
}

/// Ari, whose golem is in the world with these monsters. She's away from all of them, but sees them.
struct Hunt {
    test: Test,
    ari: Player,
    essence: u32,
    golem: u32,
    /// How far east she is.
    away: f32,
}

impl Hunt {
    async fn with(monsters: Vec<MonsterRecord>) -> Self {
        let records = monsters.into_iter().chain(monsters::pets()).collect();
        let test = Test::with_store(MemoryStore::new().with_monsters(records)).await;
        learn(&test).await;
        let essence = test.give(ESSENCE, 1).await;
        let mut ari = test.play().await;
        ari.send(stand_at(1, SPAWN)).await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        ari.send(action(loaded, &[])).await;
        let golem = summon(&mut ari, essence).await;
        let mut hunt = Self {
            test,
            ari,
            essence,
            golem,
            away: 0.0,
        };
        hunt.go(45.0).await;
        hunt
    }

    /// Ari runs to this far east. Nothing else happens meanwhile, though it takes her some seconds.
    async fn go(&mut self, east: f32) {
        run(&mut self.ari, &self.test.server, self.away, east).await;
        self.away = east;
        self.ari.pushed();
    }

    /// What Ari sees in these seconds, and when, in seconds from now.
    fn pass(&mut self, seconds: f64) -> Vec<(f64, Seen)> {
        let mut all = Vec::new();
        for tick in 1..=(seconds * 5.0).round() as u32 {
            self.test.server.wait_millis(200);
            self.test.server.world.expire(self.test.server.now());
            let seen = seen(&self.ari.pushed()).into_iter();
            all.extend(seen.map(|it| (f64::from(tick) * 0.2, it)));
        }
        all
    }

    async fn health(&mut self, id: u32) -> u32 {
        let info = appraise(&mut self.ari, id).await;
        info.creature_profile.unwrap().health
    }
}

async fn summon(player: &mut Player, essence: u32) -> u32 {
    let used = action(GameAction::InventoryUseEvent, &[essence]);
    let received = player.send(used).await;
    let created = received.iter().filter(|it| it.0 == CREATE_OBJECT);
    let mut objects = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let pet = objects.find(|it| it.weenie_description.pet_owner_id.is_some());
    pet.unwrap().object_id.0
}

fn when(seen: &[(f64, Seen)], what: &Seen) -> f64 {
    let found = seen.iter().find(|(_, it)| it == what);
    found.unwrap_or_else(|| panic!("no {what:?}: {seen:?}")).0
}

fn count(seen: &[(f64, Seen)], what: &Seen) -> usize {
    seen.iter().filter(|(_, it)| it == what).count()
}

/// Nobody ever reads anything about what a pet does, or what's done to it. In the captures, there
/// was nothing among 3.85 million events about fights.
fn assert_silent(seen: &[(f64, Seen)]) {
    assert!(
        !seen.iter().any(|(_, it)| matches!(it, Told(_) | Reads)),
        "{seen:?}"
    );
}

/// In the captures, pets went after the nearest monster in 224 of 232 cases, about 1.2 seconds after
/// they came, and went back once there was none. The golem took 45 such ways.
#[tokio::test]
async fn a_golem_kills_a_monster_and_goes_back() {
    let monster = drudge(12.0, 0.0);
    let mut hunt = Hunt::with(vec![monster.clone()]).await;
    let golem = hunt.golem;
    let seen = hunt.pass(32.0);
    assert_silent(&seen);
    let [ready, runs, swings] = [
        Stands(golem, StanceMode::HandCombat),
        Runs(golem, monster.id),
        Swings(golem),
    ]
    .map(|it| when(&seen, &it));
    let is_early: Range<f64> = 0.4..3.0;
    assert!(
        ready < runs && is_early.contains(&runs) && runs < swings,
        "{seen:?}"
    );
    let dies = when(&seen, &Does(monster.id, Command::Dead));
    let back = when(&seen, &Goes(golem, AHEAD));
    let calm = when(&seen, &Stands(golem, StanceMode::NonCombat));
    assert!(swings < dies && dies < back && back < calm, "{seen:?}");
    assert_eq!(hunt.health(golem).await, HEALTH);
}

/// It goes on until the first one is dead, also if another one is nearer by then.
#[tokio::test]
async fn a_golem_takes_one_monster_after_the_other() {
    let far = MonsterRecord {
        id: temporary()[0].id + 1,
        ..drudge(20.0, 0.0)
    };
    let near = drudge(9.0, 0.0);
    let mut hunt = Hunt::with(vec![far.clone(), near.clone()]).await;
    let golem = hunt.golem;
    let seen = hunt.pass(35.0);
    let of_golem = |it: &&(f64, Seen)| matches!(it.1, Runs(by, _) if by == golem);
    let first = seen.iter().find(of_golem).unwrap();
    assert_eq!(first.1, Runs(golem, near.id));
    let deaths = [near.id, far.id].map(|it| when(&seen, &Does(it, Command::Dead)));
    assert!(deaths[0] < deaths[1], "{seen:?}");
    assert_silent(&seen);
}

/// It was so for all 724 pets in the captures that were killed, 16 of them such golems.
#[tokio::test]
async fn a_golem_that_is_killed_leaves_no_corpse() {
    let monster = MonsterRecord {
        health: 1_000_000,
        ..drudge(8.0, 30.0)
    };
    let mut hunt = Hunt::with(vec![monster.clone()]).await;
    let golem = hunt.golem;
    let seen = hunt.pass(35.0);
    assert_silent(&seen);
    assert!(count(&seen, &Swings(monster.id)) > 0);
    let dies = when(&seen, &Does(golem, Command::Dead));
    let gone = when(&seen, &Gone(golem));
    assert!((1.9..2.5).contains(&(gone - dies)), "{dies} {gone}");
    assert!(!seen.iter().any(|(_, it)| matches!(it, New(_))), "{seen:?}");
    let last = seen
        .iter()
        .rposition(|(_, it)| matches!(it, Swings(id) | Runs(id, _) if *id == golem));
    assert!(seen[last.unwrap()].0 <= dies);
    // The drudge goes home.
    when(&seen, &Goes(monster.id, 8.0));
    // The next one can come as soon as the essence has cooled down.
    hunt.pass(12.0);
    assert_ne!(summon(&mut hunt.ari, hunt.essence).await, golem);
}

/// In the captures, monsters turned to pets and then cast spells 2,869 times, and shot 1,383 times.
#[tokio::test]
async fn monsters_cast_and_shoot_at_golems() {
    let [_, _, mut caster, _, archer, _] = temporary();
    caster.spells.retain(|it| it.spell == 64);
    caster.spells[0].chance = 1.0;
    caster.war_magic = 100_000;
    for (monster, missile) in [(caster, "Shockwave"), (archer, "Arrow")] {
        let monster = MonsterRecord {
            health: 1_000_000,
            ..placed(monster, 14.0, 0.0)
        };
        let mut hunt = Hunt::with(vec![monster]).await;
        let golem = hunt.golem;
        let mut left = HEALTH;
        for _ in 0..30 {
            let seen = hunt.pass(1.0);
            assert_silent(&seen);
            if seen.iter().any(|(_, it)| *it == Does(golem, Command::Dead)) {
                left = 0;
                break;
            }
            let has_flown =
                |(_, it): &(f64, Seen)| matches!(it, New(name) if name.contains(missile));
            if seen.iter().any(has_flown) {
                // Its owner's connection wakes up when it arrives.
                assert!(hunt.ari.conn.wakes_in().is_some());
            }
            left = left.min(hunt.health(golem).await);
        }
        assert!(left < HEALTH, "{missile}");
    }
}

/// The server doesn't know what's in the way there. That's our own limit.
#[tokio::test]
async fn a_golem_outside_of_all_circles_stands_still() {
    let monster = MonsterRecord {
        home_radius: 8.9,
        ..drudge(12.0, 0.0)
    };
    let mut hunt = Hunt::with(vec![monster]).await;
    let seen = hunt.pass(35.0);
    assert_eq!(seen, []);
}

/// Whoever still sees the golem sees it stop, and the monster go home.
#[tokio::test]
async fn a_fight_ends_when_the_owner_leaves() {
    let recall = action(GameAction::CharacterTeleToMarketplace, &[]);
    for logs_off in [false, true] {
        let monster = MonsterRecord {
            health: 1_000_000,
            ..drudge(12.0, 1.0)
        };
        let mut hunt = Hunt::with(vec![monster.clone()]).await;
        let golem = hunt.golem;
        let bo = hunt.test.server.add("bo", "Bo").await;
        let mut bo = hunt.test.server.enter("bo", bo).await;
        let seen_before = hunt.pass(8.0);
        assert!(
            count(&seen_before, &Swings(monster.id)) > 0,
            "{seen_before:?}"
        );
        bo.pushed();
        if logs_off {
            hunt.ari.send(message(LOG_OFF, &[])).await;
        } else {
            hunt.ari.send(recall.clone()).await;
        }
        let mut all = Vec::new();
        for _ in 0..100 {
            hunt.test.server.wait_millis(200);
            hunt.test.server.world.expire(hunt.test.server.now());
            all.extend(seen(&bo.pushed()));
        }
        let gone = all.iter().position(|it| *it == Gone(golem)).unwrap();
        let is_about = |it: &Seen| matches!(it, Runs(by, on) if [*by, *on].contains(&golem));
        assert!(!all[gone..].iter().any(is_about), "{all:?}");
        assert!(
            all[gone..].contains(&Goes(monster.id, 12.0))
                || all[..gone].contains(&Goes(monster.id, 12.0)),
            "{all:?}"
        );
        let calm = Stands(monster.id, StanceMode::NonCombat);
        assert!(all.contains(&calm), "{all:?}");
    }
}

/// As for monsters: clients only take a course that's newer than what they know about someone.
#[tokio::test]
async fn whoever_comes_into_sight_sees_where_a_golem_runs() {
    let monster = drudge(16.0, 0.0);
    let mut hunt = Hunt::with(vec![monster.clone()]).await;
    let golem = hunt.golem;
    while !hunt
        .pass(0.2)
        .iter()
        .any(|it| it.1 == Runs(golem, monster.id))
    {}
    hunt.pass(0.8);
    let bo = hunt.test.server.add("bo", "Bo").await;
    let received = hunt.test.server.log_in("bo").await.enter(bo).await;
    let is_golem = |it: &Received| {
        it.0 == CREATE_OBJECT && read::<ItemCreateObject>(&it.1).object_id.0 == golem
    };
    let at = received.iter().position(is_golem).unwrap();
    let created: ItemCreateObject = read(&received[at].1);
    let physics = created.physics_description;
    let north = physics.position.unwrap().frame.origin.y - SPAWN[1];
    assert!((AHEAD + 1.0..15.0).contains(&north), "{north}");
    let runs = received[at..]
        .iter()
        .find(|it| seen(std::slice::from_ref(it)) == [Runs(golem, monster.id)]);
    let runs: MovementSetObjectMovement = read(&runs.unwrap().1);
    let before = physics.object_movement_sequence;
    let MovementData::Type6(run) = runs.movement_data else {
        panic!("{runs:?}");
    };
    assert_eq!(run.object_movement_sequence, before.wrapping_add(1));
}
