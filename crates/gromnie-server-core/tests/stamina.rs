//! Integration tests for what fights cost in stamina. The numbers are those of retail
//! captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, CombatMode, CurVitalId, GameAction, GameEvent, S2CMessage};
use asheron_rs::gameevents::CommunicationTransientString;
use asheron_rs::messages::s2c::QualitiesPrivateUpdateAttribute2ndLevel;
use common::items::{BUCKLER, HAND, SHIELD, SPAWN, Test, action, read, wear};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::MemoryStore;

/// What a client is told about stamina, and about swings and attacks.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    Stamina(u32),
    Status(String),
    /// The player's next swing began.
    Began,
    /// The player hit something.
    Hit,
    /// Something attacked the player, and hit or missed.
    Attacked,
}
use Told::*;

fn told(received: &[Received]) -> Vec<Told> {
    received.iter().filter_map(one).collect()
}

fn one((opcode, payload): &Received) -> Option<Told> {
    if *opcode == S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32 {
        let level: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
        let is_stamina = level.key == CurVitalId::CurrentStamina;
        return is_stamina.then_some(Stamina(level.value));
    }
    if *opcode != GAME_EVENT {
        return None;
    }
    let (event, content) = payload[8..].split_at(4);
    let is = |kind: GameEvent| event == (kind as u32).to_le_bytes();
    if is(GameEvent::CommunicationTransientString) {
        let status: CommunicationTransientString = read(content);
        return Some(Status(status.message));
    }
    if is(GameEvent::CombatHandleCommenceAttackEvent) {
        return Some(Began);
    }
    if is(GameEvent::CombatHandleAttackerNotificationEvent) {
        return Some(Hit);
    }
    let attacked = is(GameEvent::CombatHandleDefenderNotificationEvent)
        || is(GameEvent::CombatHandleEvasionDefenderNotificationEvent);
    attacked.then_some(Attacked)
}

/// A drudge that stands 1 m north of where characters enter the world, never evades and
/// lives long. It doesn't fight back.
fn dummy() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        health: 100_000,
        melee_defense: 0,
        attacks: Vec::new(),
        ..drudge
    }
}

/// The same drudge, but it fights back.
fn fighter() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        attacks: drudge.attacks,
        ..dummy()
    }
}

/// Ari, with this much stamina, next to the monster.
async fn ari(monster: &MonsterRecord, stamina: u32) -> (Server, Player) {
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let server = Server::with_store(Arc::new(store));
    let id = server.add("ari", "Ari").await;
    let mut stats = CharacterStats::new();
    stats.vitals[1].current = stamina;
    server.store.save_stats(id, &stats).await.unwrap();
    let mut ari = server.enter("ari", id).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    (server, ari)
}

async fn get_ready(player: &mut Player) {
    let mode = [CombatMode::MELEE.bits()];
    player
        .send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
}

async fn attack(player: &mut Player, target: u32, power: f32) -> Vec<Told> {
    let attack = [target, AttackHeight::Medium as u32, power.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    told(&player.send(attack).await)
}

/// Let some time pass, as a host does.
fn pass(server: &Server, player: &mut Player, seconds: u64) -> Vec<Told> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        server.wait(1);
        server.world.expire(server.now());
        received.extend(player.pushed());
    }
    told(&received)
}

fn exhausted() -> Told {
    Status("You're exhausted!".into())
}

#[tokio::test]
async fn swings_cost_stamina_when_they_start() {
    for (power, left) in [(1.0, 18), (0.2, 19)] {
        let monster = dummy();
        let (_server, mut ari) = ari(&monster, 20).await;
        get_ready(&mut ari).await;
        // Only later swings have an event for their start too.
        let told = attack(&mut ari, monster.id, power).await;
        assert_eq!(told, [Stamina(left)], "power {power}");
    }
}

/// The captures have no weapon this heavy by itself, only with a shield. This is what
/// follows from their burden.
#[tokio::test]
async fn heavier_things_make_swings_cost_more() {
    const AXE: u32 = 5027;
    // Burden 940, 1360 and 0
    for (held, left) in [(&[AXE][..], 47), (&[AXE, BUCKLER], 47), (&[], 48)] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let mut items = Vec::new();
        for class in held {
            items.push(test.give(*class, 1).await);
        }
        let mut ari = test.play().await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        ari.send(action(loaded, &[])).await;
        for (item, slot) in items.into_iter().zip([HAND, SHIELD]) {
            ari.send(wear(item, slot)).await;
        }
        get_ready(&mut ari).await;
        let told = attack(&mut ari, monster.id, 1.0).await;
        assert_eq!(told, [Stamina(left)], "{held:?}");
    }
}

#[tokio::test]
async fn the_exhausted_go_on_fighting() {
    let monster = dummy();
    let (server, mut ari) = ari(&monster, 3).await;
    get_ready(&mut ari).await;
    let mut told = attack(&mut ari, monster.id, 1.0).await;
    told.extend(pass(&server, &mut ari, 60));
    let mut costs = told.clone();
    costs.retain(|it| *it != Hit);
    let start = [Stamina(1), Began, Stamina(0), exhausted()];
    assert_eq!(costs[..4], start, "{told:?}");
    // They read it each time that they've none left, and only then.
    for (index, it) in told.iter().enumerate() {
        let is_next = told.get(index + 1) == Some(&exhausted());
        assert_eq!(*it == Stamina(0), is_next, "{told:?}");
    }
    let swings = told.iter().filter(|it| **it == Began).count();
    let hits = told.iter().filter(|it| **it == Hit).count();
    assert!(swings > 20 && hits > 0, "{told:?}");
}

#[tokio::test]
async fn being_attacked_costs_stamina_too() {
    let monster = fighter();
    let (server, mut ari) = ari(&monster, 30).await;
    get_ready(&mut ari).await;
    let told = pass(&server, &mut ari, 4);
    // The client only hears the latest value, so two attacks at once cost 2.
    let attacks = told.iter().filter(|it| **it == Attacked).count() as u32;
    assert!(attacks > 0);
    let left = told.iter().rfind(|it| matches!(it, Stamina(_)));
    assert_eq!(left, Some(&Stamina(30 - attacks)), "{told:?}");
}

#[tokio::test]
async fn those_at_peace_lose_no_stamina() {
    let monster = fighter();
    let (server, mut ari) = ari(&monster, 30).await;
    let told = pass(&server, &mut ari, 20);
    assert!(told.contains(&Attacked));
    let lost = told.iter().any(|it| matches!(it, Stamina(..30)));
    assert!(!lost, "{told:?}");
}
