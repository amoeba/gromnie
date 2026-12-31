//! Integration tests for fights between players and monsters. The messages are those
//! that retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, CurVitalId, DamageType, FellowUpdateType, GameAction,
    GameEvent, MovementOption, PropertyDataId, PropertyInt, PropertyInt64, SkillId, Sound,
    StanceMode, WeenieError,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleDefenderNotificationEvent, CombatHandleEvasionAttackerNotificationEvent,
    CombatHandleEvasionDefenderNotificationEvent, CombatHandleVictimNotificationEventOther,
    CombatHandleVictimNotificationEventSelf, CombatQueryHealthResponse,
    CommunicationTransientString, CommunicationWeenieError, FellowshipUpdateFellow, ItemUseDone,
    LoginPlayerDescription,
};
use asheron_rs::messages::s2c::{
    CombatHandlePlayerDeathEvent, CommunicationTextboxString, EffectsPlayScriptType,
    EffectsSoundEvent, ItemCreateObject, ItemDeleteObject, MovementPositionEvent,
    MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2nd,
    QualitiesPrivateUpdateAttribute2ndLevel, QualitiesPrivateUpdateInt,
    QualitiesPrivateUpdateInt64,
};
use asheron_rs::types::{MovementData, MovementDataType0};
use common::allegiance::{
    Profile, SET_OPTION, TEXT, UPDATE, events, string, sworn, update, word, words,
};
use common::contracts::HIDEOUT_ITEM;
use common::fellows::found_fellowship;
use common::items::{
    APPLE, BOTH_HANDS, BUCKLER, DAGGER, HAND, SHIELD, SPADONE, SPAWN, SPAWN_CELL, Test, Told, give,
    put, read, stand_at, told, wanting, wear,
};
use common::looks::{self, CHOICE, Choice};
use common::*;
use common::{trading, vendors};
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::experience::{CharacterStats, level_for};
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const MOTION: u32 = 0xF74C;
const SOUND: u32 = 0xF750;
const SCRIPT: u32 = 0xF755;
const INT: u32 = 0x02CD;
const HIT: u32 = GameEvent::CombatHandleAttackerNotificationEvent as u32;
const MISS: u32 = GameEvent::CombatHandleEvasionAttackerNotificationEvent as u32;
const DESCRIPTION: u32 = GameEvent::LoginPlayerDescription as u32;
const HURT: u32 = GameEvent::CombatHandleDefenderNotificationEvent as u32;
const EVADED: u32 = GameEvent::CombatHandleEvasionDefenderNotificationEvent as u32;
const OWN_LEVEL: u32 = 0x02E9;
const KILLED: u32 = GameEvent::CombatHandleVictimNotificationEventOther as u32;
const SLAIN: u32 = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
const DEATH: u32 = 0x019E;
const TELEPORT: u32 = 0xF751;
const ERROR: u32 = GameEvent::CommunicationWeenieError as u32;
const INT64: u32 = 0x02CF;
const CREATE: u32 = 0xF745;
const DELETE: u32 = 0xF747;
const DONE: u32 = GameEvent::CombatHandleAttackDoneEvent as u32;
const BEGAN: u32 = GameEvent::CombatHandleCommenceAttackEvent as u32;

/// A drudge that stands 2 m north of where characters enter the world, and faces
/// north. Somebody without any training hits it about every other time. It doesn't
/// fight back.
fn dummy() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        qw: 1.0,
        qz: 0.0,
        health: 1000,
        melee_defense: 0,
        attacks: Vec::new(),
        ..drudge
    }
}

/// The same drudge, but it fights back. It hits somebody without any training about
/// every other time.
fn fighter() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        melee_attack: 7,
        attacks: drudge.attacks,
        ..dummy()
    }
}

fn server(monsters: &[MonsterRecord]) -> Server {
    Server::with_store(Arc::new(
        MemoryStore::new().with_monsters(monsters.to_vec()),
    ))
}

async fn enter(server: &Server, name: &str) -> (Player, u32) {
    let id = server.add(name, name).await;
    let mut player = server.enter(name, id).await;
    player.send(loaded()).await;
    (player, id)
}

/// Say that the client has loaded the world.
fn loaded() -> Vec<u8> {
    let kind = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(kind, &[])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    game_action(
        GameAction::CombatChangeCombatMode as u32,
        &words(&[mode.bits()]),
    )
}

fn attack(target: u32, height: AttackHeight, power: f32) -> Vec<u8> {
    let data = words(&[target, height as u32, power.to_bits()]);
    game_action(GameAction::CombatTargetedMeleeAttack as u32, &data)
}

/// Turn off repeating attacks (AutoRepeatAttacks in ACE's CharacterOption).
fn only_once() -> Vec<u8> {
    game_action(SET_OPTION, &words(&[0, 0]))
}

/// The motions of a character.
fn motions(received: &[Received], id: u32) -> Vec<MovementData> {
    let motions = received.iter().filter(|(opcode, _)| *opcode == MOTION);
    let motions = motions.map(|(_, payload)| read::<MovementSetObjectMovement>(payload));
    motions
        .filter(|motion| motion.object_id.0 == id)
        .map(|motion| motion.movement_data)
        .collect()
}

fn free_motions(received: &[Received], id: u32) -> Vec<MovementDataType0> {
    let free = motions(received, id)
        .into_iter()
        .map(|motion| match motion {
            MovementData::Type0(motion) => motion,
            other => panic!("{other:?}"),
        });
    free.collect()
}

/// The swings of a character: the stance, the command and its number, and how fast.
fn swings(received: &[Received], id: u32) -> Vec<(Command, u16, f32)> {
    let motions = motions(received, id).into_iter();
    let free = motions.filter_map(|motion| match motion {
        MovementData::Type0(motion) => Some(motion),
        _ => None,
    });
    let commands = free.flat_map(|motion| motion.state.commands);
    commands
        .map(|it| (it.command_id, it.packed_sequence, it.speed))
        .collect()
}

fn done(received: &[Received]) -> Vec<u32> {
    let events = events(received, DONE);
    let events = events.iter();
    events
        .map(|event| read::<CombatHandleAttackDoneEvent>(event).number)
        .collect()
}

/// Say that the client selected something, or nothing with 0.
async fn select(player: &mut Player, id: u32) -> Vec<Received> {
    let query = GameAction::CombatQueryHealth as u32;
    player.send(game_action(query, &words(&[id]))).await
}

/// The health that the client is told about, and whose.
fn healths(received: &[Received]) -> Vec<(u32, f32)> {
    let told = events(received, GameEvent::CombatQueryHealthResponse as u32);
    let told = told.iter().map(|it| read::<CombatQueryHealthResponse>(it));
    told.map(|it| (it.object_id.0, it.health)).collect()
}

async fn health(player: &mut Player, id: u32) -> f32 {
    healths(&select(player, id).await)[0].1
}

/// Let some time pass, as a host does.
fn pass(server: &Server, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        server.wait(1);
        server.world.expire(server.now());
        received.extend(player.pushed());
    }
    received
}

#[tokio::test]
async fn everyone_sees_who_is_ready_to_fight() {
    let server = server(&[]);
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    bo.pushed();

    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let own = &free_motions(&received, id)[0];
    assert_eq!(own.stance, StanceMode::HandCombat);
    assert_eq!(own.stance.clone() as u32, 0x3C);
    assert_eq!(own.state.flags, 1);
    assert_eq!(own.state.current_style, Some(StanceMode::HandCombat));
    assert_eq!(own.autonomous, 0);
    let seen = &free_motions(&bo.pushed(), id)[0];
    assert_eq!(seen.stance, StanceMode::HandCombat);

    // So does someone who comes later.
    let cy = server.add("cy", "cy").await;
    let mut late = server.log_in("cy").await;
    let received = late.enter(cy).await;
    let seen = &free_motions(&received, id)[0];
    assert_eq!(seen.stance, StanceMode::HandCombat);

    let received = ari.send(change_mode(CombatMode::NON_COMBAT)).await;
    let own = &free_motions(&received, id)[0];
    assert_eq!((&own.stance, own.state.flags), (&StanceMode::NonCombat, 0));
    let seen = &free_motions(&bo.pushed(), id)[0];
    assert_eq!(seen.stance, StanceMode::NonCombat);
}

/// Jump straight up from where characters enter the world.
fn jump() -> Vec<u8> {
    let place = [1.0, 0.0, 0.0, 5.0].into_iter().map(f32::to_le_bytes);
    let mut data = place.collect::<Vec<_>>().concat();
    data.extend(SPAWN_CELL.to_le_bytes());
    for value in SPAWN.into_iter().chain([1.0, 0.0, 0.0, 0.0]) {
        data.extend(value.to_le_bytes());
    }
    // Instance, server control, teleport and force position
    data.extend([1u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    game_action(GameAction::MovementJump as u32, &data)
}

#[tokio::test]
async fn jumping_does_not_change_the_stance() {
    let server = server(&[]);
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    bo.pushed();
    ari.send(jump()).await;
    let stances = |received: &[Received]| -> Vec<StanceMode> {
        let motions = free_motions(received, id).into_iter();
        motions.map(|motion| motion.stance).collect()
    };
    assert_eq!(stances(&bo.pushed()), [StanceMode::HandCombat]);
    // Nothing is left to tell.
    assert_eq!(stances(&pass(&server, &mut bo, 3)), []);

    // Nor for someone who comes during the jump.
    ari.send(jump()).await;
    let cy = server.add("cy", "cy").await;
    let mut late = server.log_in("cy").await;
    let received = late.enter(cy).await;
    assert_eq!(stances(&received), [StanceMode::HandCombat]);
}

#[tokio::test]
async fn a_swing_looks_as_in_retail() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    bo.pushed();
    server.wait(1);

    let received = ari.send(attack(monster.id, AttackHeight::Low, 0.5)).await;
    let own = free_motions(&received, id).remove(0);
    // Stance and one command, and how fast to turn to the target
    assert_eq!(own.state.flags, 0xC1);
    assert_eq!(own.state.turn_speed, Some(2.25));
    assert_eq!(own.option_flags, MovementOption::StickToObject);
    assert_eq!(own.sticky_object.map(|id| id.0), Some(monster.id));
    let swing = &own.state.commands[0];
    assert_eq!(swing.command_id, Command::AttackLow2);
    assert_eq!(swing.command_id.clone() as u16, 0x67);
    // Quickness is 10, and bare hands take no extra time.
    assert!((swing.speed - 1.0 / (1.0 - 10.0 / 300.0)).abs() < 1e-5);
    assert_eq!(swing.packed_sequence, 1);
    assert!(events(&received, BEGAN).is_empty());

    let seen = swings(&bo.pushed(), id);
    assert_eq!(seen, [(Command::AttackLow2, 1, swing.speed)]);
}

/// In the captures, someone kicked with 75.1% of the power bar, and nobody did with 73.4%.
#[tokio::test]
async fn bare_hands_kick_with_a_lot_of_power() {
    for (power, command) in [
        (0.734, Command::AttackMed2),
        (0.7511, Command::AttackMed3),
        (1.0, Command::AttackMed3),
    ] {
        let monster = dummy();
        let server = server(std::slice::from_ref(&monster));
        let (mut bo, _) = enter(&server, "bo").await;
        let (mut ari, id) = enter(&server, "ari").await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        bo.pushed();
        // Without a pause for the power bar
        server.wait(5);
        let mut received = ari
            .send(attack(monster.id, AttackHeight::Medium, power))
            .await;
        // They may miss for a while.
        for _ in 0..120 {
            if !events(&received, HIT).is_empty() {
                break;
            }
            received.extend(pass(&server, &mut ari, 1));
        }
        let swung = swings(&received, id);
        assert!(!swung.is_empty() && swung.iter().all(|it| it.0 == command));
        assert_eq!(swings(&bo.pushed(), id), swung);
        let hit: CombatHandleAttackerNotificationEvent = read(&events(&received, HIT)[0]);
        assert_eq!(hit.type_, DamageType::BLUDGEONING);
    }
}

/// A hit bleeds more the more health it took, and the less is left. That fits the hits in
/// the retail captures.
fn assert_blood(speed: f32, damage: u32, left: u32, max: u32) {
    let expected = 6.0 * damage as f32 / (max + 2 * left) as f32;
    assert!((speed - expected).abs() < 1e-4, "{speed} {expected}");
}

/// The client doesn't have to ask for each swing.
#[tokio::test]
async fn a_player_fights_until_they_stop() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let mut received = ari.send(attack(monster.id, AttackHeight::High, 1.0)).await;
    bo.pushed();
    let mut seen = Vec::new();
    for _ in 0..200 {
        received.extend(pass(&server, &mut ari, 1));
        seen.extend(bo.pushed());
    }

    let swung = swings(&received, id);
    assert!(swung.len() > 50, "{}", swung.len());
    let numbers: Vec<u16> = swung.iter().map(|swing| swing.1).collect();
    assert!(numbers.is_sorted_by(|a, b| a < b));
    let ended = done(&received);
    assert!(ended.len() + 1 >= swung.len());
    assert!(ended.iter().all(|error| *error == 0));
    assert_eq!(events(&received, BEGAN).len() + 1, swung.len());

    let hits = events(&received, HIT);
    let misses = events(&received, MISS);
    assert!(hits.len() > 10 && misses.len() > 10);
    assert!(hits.len() + misses.len() <= swung.len());
    let mut damage = 0;
    for hit in &hits {
        let hit: CombatHandleAttackerNotificationEvent = read(hit);
        assert_eq!(hit.defender_name, "Drudge Skulker");
        assert_eq!(hit.type_, DamageType::BLUDGEONING);
        assert!((1..=5).contains(&hit.damage), "{}", hit.damage);
        assert_eq!(hit.damage_percent, f64::from(hit.damage) / 1000.0);
        damage += hit.damage;
    }
    let miss: CombatHandleEvasionAttackerNotificationEvent = read(&misses[0]);
    assert_eq!(miss.defender_name, "Drudge Skulker");
    let left = health(&mut ari, monster.id).await;
    // It got 1 back every 75 seconds at most.
    let back = (left * 1000.0).round() as u32 + damage - 1000;
    assert!(back <= 3, "{back}");

    // Both hear and see each hit. Misses have neither.
    for received in [&received, &seen] {
        let sounds: Vec<EffectsSoundEvent> = received
            .iter()
            .filter(|(opcode, _)| *opcode == SOUND)
            .map(|(_, payload)| read(payload))
            .collect();
        assert_eq!(sounds.len(), hits.len());
        for sound in sounds {
            assert_eq!(sound.object_id.0, monster.id);
            assert_eq!((sound.sound_type, sound.volume), (Sound::HitFlesh1, 0.5));
        }
        let blood = received.iter().filter(|(opcode, _)| *opcode == SCRIPT);
        let blood: Vec<EffectsPlayScriptType> = blood.map(|(_, payload)| read(payload)).collect();
        assert_eq!(blood.len(), hits.len());
        // SplatterUpLeftBack in ACE: the player is right behind the drudge.
        assert_eq!(blood[0].script_type, 0x63);
        let hit: CombatHandleAttackerNotificationEvent = read(&hits[0]);
        assert_blood(blood[0].speed, hit.damage, 1000 - hit.damage, 1000);
    }

    let cancel = GameAction::CombatCancelAttack as u32;
    ari.send(game_action(cancel, &[])).await;
    pass(&server, &mut ari, 3); // The last swing goes on.
    assert!(swings(&pass(&server, &mut ari, 10), id).is_empty());
}

/// Retail sent the health of what a client selected about every 5 seconds.
#[tokio::test]
async fn players_see_the_health_of_what_they_selected_go_down() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut cy, _) = enter(&server, "cy").await;
    let (mut ari, _) = enter(&server, "ari").await;
    assert_eq!(
        healths(&select(&mut bo, monster.id).await),
        [(monster.id, 1.0)]
    );
    // Nothing changes yet, so there's nothing to tell.
    assert!(healths(&pass(&server, &mut bo, 20)).is_empty());

    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(attack(monster.id, AttackHeight::High, 0.0)).await;
    bo.pushed();
    cy.pushed();
    let told = healths(&pass(&server, &mut bo, 50));
    assert!((5..=10).contains(&told.len()), "{told:?}");
    assert!(told.iter().all(|(id, _)| *id == monster.id));
    assert!(told.is_sorted_by(|a, b| a.1 > b.1), "{told:?}");
    // Those who didn't select it aren't told.
    assert!(healths(&cy.pushed()).is_empty());

    assert!(select(&mut bo, 0).await.is_empty());
    assert!(healths(&pass(&server, &mut bo, 20)).is_empty());
}

#[tokio::test]
async fn a_player_walks_up_to_what_is_out_of_reach() {
    let monster = MonsterRecord {
        y: SPAWN[1] + 9.0,
        ..dummy()
    };
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let stance = free_motions(&received, id)[0].object_movement_sequence;
    let seen = free_motions(&bo.pushed(), id)[0].object_movement_sequence;
    let received = ari
        .send(attack(monster.id, AttackHeight::Medium, 0.0))
        .await;
    let [MovementData::Type6(walk)] = &motions(&received, id)[..] else {
        panic!("{received:?}");
    };
    assert_eq!(walk.target.0, monster.id);
    assert_eq!(walk.stance, StanceMode::HandCombat);
    assert_eq!(walk.origin.landcell.0, monster.cell);
    assert_eq!(walk.origin.location.y, monster.y);
    let how = &walk.move_to_params;
    assert_eq!(how.bitmember, 0x0041_EFF0);
    let distances = [
        how.distance_to_object,
        how.min_distance,
        how.fail_distance,
        how.walk_run_threshold,
    ];
    assert_eq!(distances, [0.5, 0.1, 15.0, 15.0]);
    assert_eq!((how.animation_speed, how.desired_heading), (1.5, 0.0));
    // As fast as 15 points in Run make them, though they haven't moved yet.
    assert!((walk.my_run_rate - 1.1919).abs() < 1e-4);
    assert_eq!(walk.object_movement_sequence, stance + 1);

    // Everyone near sees that. They have their own numbers for it.
    let received = bo.pushed();
    let [MovementData::Type6(seen_walk)] = &motions(&received, id)[..] else {
        panic!("{received:?}");
    };
    assert_eq!(seen_walk.object_movement_sequence, seen + 1);
    assert_eq!(seen_walk.target.0, monster.id);
    assert_eq!(seen_walk.my_run_rate, walk.my_run_rate);
    assert!(swings(&pass(&server, &mut ari, 1), id).is_empty());

    let there = [SPAWN[0], SPAWN[1] + 7.0, SPAWN[2]];
    let mut received = ari.send(stand_at(2, there)).await;
    received.extend(pass(&server, &mut ari, 1));
    let swung = swings(&received, id);
    assert_eq!(swung.len(), 1);
    assert_eq!(swung[0].0, Command::AttackMed1);
    assert_eq!(swings(&bo.pushed(), id), swung);
}

/// A drudge this far north of where characters enter the world.
fn away(meters: f32) -> MonsterRecord {
    MonsterRecord {
        y: SPAWN[1] + meters,
        ..dummy()
    }
}

/// Say that the character is this far north of where it entered the world.
async fn walk_to(player: &mut Player, number: u32, meters: f32) -> Vec<Received> {
    let [x, y, z] = SPAWN;
    player.send(stand_at(number, [x, y + meters, z])).await
}

/// Change the option to charge (UseChargeAttack in ACE's CharacterOption).
fn charge(on: bool) -> Vec<u8> {
    game_action(SET_OPTION, &words(&[0x19, u32::from(on)]))
}

/// Which mistakes the client is told about, and which attacks end, in this order.
fn endings(received: &[Received]) -> Vec<(u32, u32)> {
    let kinds = [ERROR, DONE];
    let of = |it: &Received| {
        let kind = kinds
            .iter()
            .find(|kind| !events(std::slice::from_ref(it), **kind).is_empty())?;
        let event = events(std::slice::from_ref(it), *kind).remove(0);
        Some((*kind, word(&event, 0)))
    };
    received.iter().filter_map(of).collect()
}

/// There's a closed door in between, for example. In the captures, that ended 3,351 attacks, most
/// of them within 1 to 3 seconds.
#[tokio::test]
async fn whoever_does_not_get_to_a_monster_stops_attacking_it() {
    let monster = away(9.0);
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let high = AttackHeight::High;
    for round in 0..2 {
        let received = ari.send(attack(monster.id, high.clone(), 0.0)).await;
        let walk = motions(&received, id);
        assert!(matches!(walk[..], [MovementData::Type6(_)]), "{walk:?}");
        assert_eq!(endings(&received), []);
        walk_to(&mut ari, 2 + round, 3.0).await;
        assert_eq!(endings(&pass(&server, &mut ari, 1)), []);
        bo.pushed();

        let received = pass(&server, &mut ari, 2);
        assert_eq!(WeenieError::CantGetThere as u32, 0x39);
        assert_eq!(endings(&received), [(DONE, 0x39)]);
        let stands = free_motions(&received, id);
        let [stands] = &stands[..] else {
            panic!("{stands:?}");
        };
        assert_eq!(stands.stance, StanceMode::HandCombat);
        assert_eq!(stands.state.forward_command, None);
        // Everyone near sees that.
        let seen = free_motions(&bo.pushed(), id);
        assert_eq!(seen.last().unwrap().state.forward_command, None);

        // It isn't repeated, but the player can do it again.
        let received = pass(&server, &mut ari, 10);
        assert!(motions(&received, id).is_empty());
        assert_eq!(endings(&received), []);
    }
}

/// In the captures, this ended 376 attacks, all of them with the option to charge.
#[tokio::test]
async fn nobody_charges_further_than_15_meters() {
    let monster = away(40.0);
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari.send(attack(monster.id, AttackHeight::High, 0.0)).await;
    let walk = motions(&received, id);
    assert!(matches!(walk[..], [MovementData::Type6(_)]), "{walk:?}");
    let mut received = pass(&server, &mut ari, 1);
    received.extend(walk_to(&mut ari, 2, 14.0).await);
    received.extend(pass(&server, &mut ari, 1));
    assert_eq!(endings(&received), []);
    bo.pushed();
    let mut received = walk_to(&mut ari, 3, 15.5).await;
    received.extend(pass(&server, &mut ari, 1));
    assert_eq!(WeenieError::YouChargedTooFar as u32, 0x3D);
    assert_eq!(endings(&received), [(ERROR, 0x3D), (DONE, 0x3D)]);
    // The client knows how far it goes, and stops by itself.
    assert!(motions(&received, id).is_empty());
    let seen = free_motions(&bo.pushed(), id);
    assert_eq!(seen.last().unwrap().state.forward_command, None);
    assert_eq!(endings(&pass(&server, &mut ari, 10)), []);
}

#[tokio::test]
async fn whoever_does_not_charge_runs_as_far_as_they_have_to() {
    let monster = away(40.0);
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(charge(false)).await;
    // The option is remembered.
    ari.log_off().await;
    ari.enter(id).await;
    ari.send(loaded()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari.send(attack(monster.id, AttackHeight::High, 0.0)).await;
    let [MovementData::Type6(walk)] = &motions(&received, id)[..] else {
        panic!("{received:?}");
    };
    let how = &walk.move_to_params;
    assert_eq!(how.bitmember, 0x0041_EFF0);
    assert_eq!([how.fail_distance, how.animation_speed], [f32::MAX, 1.0]);
    assert_eq!([how.distance_to_object, how.min_distance], [0.5, 0.1]);
    let mut received = Vec::new();
    for (number, meters) in [(2, 12.0), (3, 25.0), (4, 38.0)] {
        assert_eq!(endings(&received), []);
        received.extend(walk_to(&mut ari, number, meters).await);
        received.extend(pass(&server, &mut ari, 1));
    }
    assert_eq!(swings(&received, id).len(), 1);

    let mut received = ari.send(charge(true)).await;
    ari.send(game_action(GameAction::CombatCancelAttack as u32, &[]))
        .await;
    pass(&server, &mut ari, 5);
    received.extend(walk_to(&mut ari, 5, 30.0).await);
    received.extend(ari.send(attack(monster.id, AttackHeight::High, 0.0)).await);
    let [MovementData::Type6(walk)] = &motions(&received, id)[..] else {
        panic!("{received:?}");
    };
    assert_eq!(walk.move_to_params.fail_distance, 15.0);
}

#[tokio::test]
async fn a_run_goes_on_as_it_began_if_the_option_to_charge_changes() {
    for charges in [true, false] {
        let monster = away(40.0);
        let server = server(std::slice::from_ref(&monster));
        let (mut ari, id) = enter(&server, "ari").await;
        ari.send(charge(charges)).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        let mut received = ari.send(attack(monster.id, AttackHeight::High, 0.0)).await;
        let walk = motions(&received, id);
        assert!(matches!(walk[..], [MovementData::Type6(_)]), "{walk:?}");
        received.extend(ari.send(charge(!charges)).await);
        for (number, meters) in [(2, 12.0), (3, 25.0), (4, 38.0)] {
            assert_eq!(endings(&received), [], "{charges}");
            received = walk_to(&mut ari, number, meters).await;
            received.extend(pass(&server, &mut ari, 1));
            if charges && meters > 15.0 {
                break;
            }
        }
        if charges {
            assert_eq!(endings(&received), [(ERROR, 0x3D), (DONE, 0x3D)]);
        } else {
            assert_eq!(swings(&received, id).len(), 1);
        }
    }
}

#[tokio::test]
async fn what_cannot_be_attacked_is_refused() {
    let far = MonsterRecord {
        id: dummy().id + 1,
        y: SPAWN[1] + 250.0,
        ..dummy()
    };
    let server = server(&[dummy(), far.clone()]);
    let (_bo, bo_id) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    let refused = [WeenieError::ActionCancelled as u32];
    assert_eq!(refused, [0x36]);
    // In peace mode
    let received = ari
        .send(attack(dummy().id, AttackHeight::Medium, 0.5))
        .await;
    assert_eq!(done(&received), refused);
    ari.send(change_mode(CombatMode::MELEE)).await;
    for target in [0, id, bo_id, far.id, far.id + 1, u32::MAX] {
        let received = ari.send(attack(target, AttackHeight::Medium, 0.5)).await;
        assert_eq!(done(&received), refused, "{target:x}");
        assert!(motions(&received, id).is_empty());
    }
    // Nonsense
    let attack = GameAction::CombatTargetedMeleeAttack as u32;
    for data in [vec![], words(&[dummy().id, 9, 0]), words(&[dummy().id, 1])] {
        let received = ari.send(game_action(attack, &data)).await;
        assert!(motions(&received, id).is_empty());
    }
    let power = f32::NAN.to_bits();
    let data = words(&[dummy().id, AttackHeight::Medium as u32, power]);
    let received = ari.send(game_action(attack, &data)).await;
    assert_eq!(swings(&received, id)[0].0, Command::AttackMed1);
}

#[tokio::test]
async fn without_auto_repeat_a_player_swings_once() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(only_once()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let high = AttackHeight::High;
    let received = ari.send(attack(monster.id, high.clone(), 0.2)).await;
    assert_eq!(swings(&received, id).len(), 1);
    let received = pass(&server, &mut ari, 20);
    assert_eq!(done(&received), [0]);
    assert!(swings(&received, id).is_empty());
    let received = ari.send(attack(monster.id, high.clone(), 0.2)).await;
    assert_eq!(swings(&received, id).len(), 1);

    // The option is remembered.
    ari.log_off().await;
    ari.enter(id).await;
    ari.send(loaded()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(attack(monster.id, high, 0.2)).await;
    let received = pass(&server, &mut ari, 20);
    assert_eq!(done(&received), [0]);
}

/// The client doesn't let any of its characters use items otherwise, until it restarts.
#[tokio::test]
async fn clients_hear_that_an_attack_is_over_before_they_choose_a_character() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(attack(monster.id, AttackHeight::High, 0.2)).await;
    let mut waited = 0;
    while events(&pass(&server, &mut ari, 1), BEGAN).is_empty() {
        waited += 1;
        assert!(waited < 20);
    }
    let mut received = ari.start_log_off().await;
    received.extend(pass(&server, &mut ari, 5));
    assert_eq!(done(&received), [0]);
    let swung = events(&received, HIT).len() + events(&received, MISS).len();
    assert!(swung <= 1);
    assert!(
        swings(&received, id)
            .iter()
            .all(|it| it.0 == Command::LogOut)
    );
    let place = |opcode| received.iter().position(|it| it.0 == opcode);
    let over = received
        .iter()
        .position(|it| !events(std::slice::from_ref(it), DONE).is_empty());
    assert!(place(LOG_OFF).is_some() && over < place(LOG_OFF));
}

/// Someone else plays the character now, so its attack is over for this client.
#[tokio::test]
async fn a_replaced_client_hears_that_its_attack_is_over() {
    for hears_of_it in [true, false] {
        let monster = dummy();
        let server = server(std::slice::from_ref(&monster));
        let (mut old, id) = enter(&server, "ari").await;
        old.send(change_mode(CombatMode::MELEE)).await;
        old.send(attack(monster.id, AttackHeight::High, 0.2)).await;
        let mut waited = 0;
        while events(&pass(&server, &mut old, 1), BEGAN).is_empty() {
            waited += 1;
            assert!(waited < 20);
        }
        let _new = server.enter("ari", id).await;
        let mut received = Vec::new();
        if hears_of_it {
            received.extend(old.pushed());
            assert_eq!(done(&received), [WeenieError::ActionCancelled as u32]);
        }
        received.extend(old.log_off().await);
        assert_eq!(done(&received), [WeenieError::ActionCancelled as u32]);
    }
}

/// Their new client was never told about the attack.
#[tokio::test]
async fn whoever_logs_in_again_hears_nothing_of_an_earlier_attack() {
    let monster = dummy();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(attack(monster.id, AttackHeight::High, 0.2)).await;
    let mut waited = 0;
    while events(&pass(&server, &mut ari, 1), BEGAN).is_empty() {
        waited += 1;
        assert!(waited < 20);
    }
    server.wait(60);
    ari.sealer = PacketSealer::default();
    ari.log_in().await;
    assert!(ari.log().contains("the player logs in again"));
    ari.start().await;
    assert!(entered(&ari.enter(id).await));
    ari.send(loaded()).await;
    assert_eq!(done(&ari.log_off().await), []);
}

/// Without this property, the client never attacks, and doesn't say why
/// (`PlayerInReadyPosition` in CombatSystem.c of the client from September 2013, in
/// Mag-nus/acclient-AI-RE at 6d74cf5).
#[tokio::test]
async fn clients_know_how_their_character_fights() {
    let server = server(&[]);
    // In all captures from the 20th to the 29th of January 2017. 12 and 13 are Olthoi.
    for (heritage, table) in [
        (1, 0x3000_0000),
        (11, 0x3000_0000),
        (12, 0x3000_0001),
        (13, 0x3000_0038),
    ] {
        let name = format!("Char {}", char::from(b'a' + heritage as u8));
        let choice = Choice { heritage, ..CHOICE };
        let id = looks::create(&server, &name, choice).await;
        let received = server.log_in(&name).await.enter(id).await;
        let described = &events(&received, DESCRIPTION)[0];
        let description: LoginPlayerDescription = read(described);
        let ids = description.base_qualities.data_properties.unwrap();
        assert_eq!(ids.table[&PropertyDataId::CombatTable].0, table);
    }
}

/// Brogord's Axe, which uses Light Weapons.
const AXE: u32 = 5027;

#[tokio::test]
async fn players_fight_with_the_weapon_that_they_hold() {
    for (with_shield, stance, lasts) in [
        (false, StanceMode::SwordCombat, 1.528),
        (true, StanceMode::SwordShieldCombat, 1.611),
    ] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let axe = test.give(AXE, 1).await;
        let shield = test.give(BUCKLER, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(wear(axe, HAND)).await;
        if with_shield {
            ari.send(wear(shield, SHIELD)).await;
        }
        let received = ari.send(change_mode(CombatMode::MELEE)).await;
        let motion = &free_motions(&received, test.ari)[0];
        assert_eq!(motion.stance, stance);
        assert_eq!(motion.state.current_style, Some(stance.clone()));
        assert!(modes(&received).is_empty(), "the client was right");

        // Without a pause for the power bar
        test.server.wait(5);
        let received = ari
            .send(attack(monster.id, AttackHeight::Medium, 0.9))
            .await;
        let swing = free_motions(&received, test.ari).pop().unwrap();
        assert_eq!(swing.stance, stance);
        let command = &swing.state.commands[0];
        assert_eq!(command.command_id, Command::SlashMed);
        // Quickness 10, and the axe's 60
        let speed = 1.0 / (1.0 - 10.0 / 300.0 + 60.0 / 150.0);
        assert!((command.speed - speed).abs() < 1e-5, "{}", command.speed);

        let mut received = Vec::new();
        let seconds = 60;
        for _ in 0..seconds {
            received.extend(pass(&test.server, &mut ari, 1));
        }
        let hits = events(&received, HIT);
        assert!(!hits.is_empty());
        for hit in &hits {
            let hit: CombatHandleAttackerNotificationEvent = read(hit);
            assert_eq!(hit.type_, DamageType::SLASHING);
            // 6.5 to 13, or 26 for a critical hit. The power bar makes it 1.4 times as
            // much, and any weapon 1.05 times. The drudge's armor of 5 or 7, times 0.9, and its
            // resistance of 0.86 take some.
            let expected = if hit.critical { 31..=31 } else { 8..=16 };
            assert!(expected.contains(&hit.damage), "{}", hit.damage);
        }
        // Each takes the animation, and the time that the power bar takes to fill.
        let swings = swings(&received, test.ari).len();
        let each = lasts / f64::from(speed) + 0.9;
        let expected = f64::from(seconds) / each;
        assert!(
            (swings as f64 - expected).abs() <= 2.0,
            "{swings} {expected}"
        );
    }
}

/// Where these are in `CharacterStats::attributes`.
const STRENGTH: usize = 0;
const COORDINATION: usize = 3;

/// Training weapons, see `starting` in the server.
const DIRK: u32 = 12739;
const CESTUS: u32 = 12742;
const TRIDENT: u32 = 12745;
/// It needs Finesse Weapons.
const KNIFE: u32 = 45537;

/// In the captures, weapons that thrust and slash did the first with less than a quarter of the
/// power bar, swung backhand with up to three quarters, and slashed with more. Those that only
/// thrust did nothing else. Weapons for the fists punched, weakly with less than half of the
/// power bar, and never kicked. All that is the same with a shield.
#[tokio::test]
async fn how_players_swing_depends_on_the_weapon_and_the_power_bar() {
    use Command::{AttackMed1, AttackMed2, BackhandMed, SlashMed, ThrustMed};
    let (pierce, slash, blunt) = (
        DamageType::PIERCING,
        DamageType::SLASHING,
        DamageType::BLUDGEONING,
    );
    let dirk = [
        (0.24, ThrustMed, pierce),
        (0.265, BackhandMed, slash),
        (0.688, BackhandMed, slash),
        (0.759, SlashMed, slash),
    ];
    let trident = [0.0, 0.3, 0.6, 1.0].map(|power| (power, ThrustMed, pierce));
    let cestus = [
        (0.0, AttackMed1, blunt),
        (0.481, AttackMed1, blunt),
        (0.5, AttackMed2, blunt),
        (1.0, AttackMed2, blunt),
    ];
    let one_handed = [StanceMode::SwordCombat, StanceMode::SwordShieldCombat];
    let fists = [StanceMode::HandCombat, StanceMode::HandCombat];
    for (class, stances, expected) in [
        (DIRK, &one_handed, dirk),
        (TRIDENT, &one_handed, trident),
        (CESTUS, &fists, cestus),
    ] {
        for (with_shield, stance) in [false, true].into_iter().zip(stances) {
            let monster = dummy();
            let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
            let test = Test::with_store(store).await;
            let [weapon, shield] = [test.give(class, 1).await, test.give(BUCKLER, 1).await];
            let mut ari = test.play().await;
            ari.send(loaded()).await;
            ari.send(wear(weapon, HAND)).await;
            if with_shield {
                ari.send(wear(shield, SHIELD)).await;
            }
            let received = ari.send(change_mode(CombatMode::MELEE)).await;
            assert!(modes(&received).is_empty(), "the client was right");
            assert_eq!(free_motions(&received, test.ari)[0].stance, *stance);
            ari.send(only_once()).await;
            for (power, command, kind) in expected.clone() {
                let mut hits = 0;
                for _ in 0..20 {
                    test.server.wait(5);
                    let attack = attack(monster.id, AttackHeight::Medium, power);
                    let mut received = ari.send(attack).await;
                    received.extend(pass(&test.server, &mut ari, 5));
                    let swings = swings(&received, test.ari);
                    assert_eq!(swings.len(), 1);
                    assert_eq!(swings[0].0, command, "{class} {power}");
                    for hit in events(&received, HIT) {
                        let hit: CombatHandleAttackerNotificationEvent = read(&hit);
                        assert_eq!(hit.type_, kind, "{class} {power}");
                        hits += 1;
                    }
                }
                assert!(hits > 0, "{class} {power}");
            }
        }
    }
}

/// ACE's rule (`GetAttributeMod` in `WorldObjects/Creature_Combat.cs`).
#[tokio::test]
async fn what_makes_a_hit_harder_depends_on_the_skill() {
    for (class, skill, attribute, more) in [
        (DIRK, SkillId::HeavyWeapons, STRENGTH, true),
        (DIRK, SkillId::HeavyWeapons, COORDINATION, false),
        (KNIFE, SkillId::FinesseWeapons, COORDINATION, true),
        (KNIFE, SkillId::FinesseWeapons, STRENGTH, false),
    ] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let mut stats = CharacterStats::new();
        stats.attributes[attribute].innate = 1000;
        let info = skills::info(skill as u32).unwrap();
        stats.train_skill(info, info.training_cost, 1).unwrap();
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let weapon = test.give(class, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(wear(weapon, HAND)).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        ari.send(attack(monster.id, AttackHeight::Medium, 0.5))
            .await;
        let received = pass(&test.server, &mut ari, 60);
        let hits = events(&received, HIT);
        assert!(!hits.is_empty(), "{class} {attribute}");
        for hit in &hits {
            let hit: CombatHandleAttackerNotificationEvent = read(hit);
            // The most without it, a critical hit, is twice as much as 10. The least with it is
            // more than 5 times as much as half of 9.
            let is_more = hit.damage > 20;
            assert_eq!(is_more, more, "{class} {attribute}: {}", hit.damage);
        }
    }
}

/// In the captures, both hands punched. New characters who fight with two weapons can have
/// two of these.
#[tokio::test]
async fn both_fists_can_have_a_weapon() {
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let [right, left] = [test.give(CESTUS, 1).await, test.give(CESTUS, 1).await];
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(right, HAND)).await;
    ari.send(wear(left, SHIELD)).await;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let stance = &free_motions(&received, test.ari)[0].stance;
    assert_eq!(*stance, StanceMode::DualWieldCombat);
    ari.send(only_once()).await;
    for (power, command) in [
        (0.299, Command::PunchFastMed),
        (0.271, Command::OffhandPunchFastMed),
        (0.5, Command::PunchSlowMed),
        (0.947, Command::OffhandPunchSlowMed),
    ] {
        test.server.wait(5);
        let attack = attack(monster.id, AttackHeight::Medium, power);
        assert_eq!(swings(&ari.send(attack).await, test.ari)[0].0, command);
        pass(&test.server, &mut ari, 5);
    }
}

/// As in the captures: they stay ready to fight with what's left, or with what they take. If
/// they stand in another way then, they do that first. The item follows once they've gone from
/// the old stance to the peaceful one, and from there to the new one.
#[tokio::test]
async fn fighters_can_change_what_they_hold() {
    let test = Test::new().await;
    let me = test.ari;
    let [axe, shield] = [test.give(AXE, 1).await, test.give(BUCKLER, 1).await];
    let mut ari = test.play().await;
    ari.send(wear(axe, HAND)).await;
    ari.send(wear(shield, SHIELD)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    // In milliseconds
    for (item, change, stance) in [
        (axe, put(axe, me, 0), Some((StanceMode::HandCombat, 1182))),
        // Bare hands are the same with and without a shield.
        (shield, put(shield, me, 0), None),
        (shield, wear(shield, SHIELD), None),
        (
            axe,
            wear(axe, HAND),
            Some((StanceMode::SwordShieldCombat, 1182)),
        ),
        (
            shield,
            put(shield, me, 0),
            Some((StanceMode::SwordCombat, 1121)),
        ),
    ] {
        let mut received = ari.send(change).await;
        received.extend(ari.pushed());
        let stances = free_motions(&received, me).into_iter().map(|it| it.stance);
        let expected = stance.iter().map(|(stance, _)| stance.clone());
        assert_eq!(stances.collect::<Vec<_>>(), Vec::from_iter(expected));
        let melee = stance.iter().map(|_| CombatMode::MELEE.bits() as i32);
        assert_eq!(modes(&received), Vec::from_iter(melee));
        if let Some((_, milliseconds)) = stance {
            assert_eq!(about_items(&received), []);
            test.server.wait_millis(milliseconds - 1);
            assert_eq!(about_items(&ari.woken().await), []);
            test.server.wait_millis(2); // The clock isn't exact.
            received = ari.woken().await;
            assert_eq!(modes(&received), []);
        }
        let told = about_items(&received).into_iter();
        assert!(told.clone().any(|it| changes(&it, item)), "{told:?}");
    }
}

/// What the client is told, apart from how anyone moves and is ready to fight.
fn about_items(received: &[Received]) -> Vec<Told> {
    let received = received.iter().filter(|it| ![MOTION, INT].contains(&it.0));
    told(&received.cloned().collect::<Vec<_>>())
}

/// Whether the client hears that this item is on or off now.
fn changes(told: &Told, item: u32) -> bool {
    matches!(told, Told::Wears(id, _) | Told::Contains(id, ..) if *id == item)
}

/// Others see it at the same time. The player can't change anything else until then, and an
/// attack waits for it, too.
#[tokio::test]
async fn nothing_else_happens_until_fighters_hold_it() {
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let [axe, shield] = [test.give(AXE, 1).await, test.give(BUCKLER, 1).await];
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let mut bo = test.server.enter("bob", bo).await;
    bo.send(loaded()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    test.server.wait(5);
    bo.pushed();

    ari.send(wear(axe, HAND)).await;
    let seen = bo.pushed();
    let stances = free_motions(&seen, test.ari)
        .into_iter()
        .map(|it| it.stance);
    assert_eq!(stances.collect::<Vec<_>>(), [StanceMode::SwordCombat]);
    let has_axe = |seen: &[Received]| opcodes(seen).contains(&CREATE);
    assert!(!has_axe(&seen));

    let refused = ari.send(wear(shield, SHIELD)).await;
    let busy = Told::Refused(shield, WeenieError::YoureTooBusy);
    assert_eq!(told(&refused), [busy]);
    let attack = attack(monster.id, AttackHeight::Medium, 0.0);
    let mut received = ari.send(attack).await;
    test.server.wait_millis(1100);
    test.server.world.expire(test.server.now());
    received.extend(ari.woken().await);
    received.extend(ari.pushed());
    assert!(swings(&received, test.ari).is_empty());
    assert!(!has_axe(&bo.pushed()));

    test.server.wait_millis(51);
    let mut received = ari.woken().await;
    assert!(about_items(&received).iter().any(|it| changes(it, axe)));
    assert!(has_axe(&bo.pushed()));
    test.server.world.expire(test.server.now());
    received.extend(ari.pushed());
    assert_eq!(swings(&received, test.ari).len(), 1);
}

#[tokio::test]
async fn fighters_who_leave_first_keep_what_they_hold() {
    let test = Test::new().await;
    let me = test.ari;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(axe, HAND)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let before = test.has().await;
    ari.send(put(axe, me, 0)).await;
    ari.log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(test.has().await, before);
}

/// Also a shield that leaves the stance as it was, as in ACE.
#[tokio::test]
async fn changing_what_is_held_ends_an_attack() {
    let ended = [WeenieError::ActionCancelled as u32];
    for (class, slot) in [(AXE, HAND), (BUCKLER, SHIELD)] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let item = test.give(class, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        for change in [wear(item, slot), put(item, test.ari, 0)] {
            test.server.wait(5);
            let received = ari
                .send(attack(monster.id, AttackHeight::Medium, 0.5))
                .await;
            assert_eq!(swings(&received, test.ari).len(), 1);
            let mut received = ari.send(change).await;
            received.extend(ari.pushed());
            assert_eq!(done(&received), ended, "{class}");
            let mut later = pass(&test.server, &mut ari, 10);
            later.extend(ari.woken().await);
            assert!(swings(&later, test.ari).is_empty(), "{class}");
            assert!(events(&later, HIT).is_empty(), "{class}");
        }
    }
}

/// Otherwise, they'd go on to a monster that they don't attack anymore.
#[tokio::test]
async fn taking_a_shield_ends_the_walk_to_a_monster() {
    let monster = MonsterRecord {
        y: SPAWN[1] + 9.0,
        ..dummy()
    };
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let shield = test.give(BUCKLER, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari
        .send(attack(monster.id, AttackHeight::Medium, 0.0))
        .await;
    let walk = motions(&received, test.ari).pop();
    assert!(matches!(walk, Some(MovementData::Type6(_))), "{walk:?}");
    let mut received = ari.send(wear(shield, SHIELD)).await;
    received.extend(ari.pushed());
    assert_eq!(done(&received), [WeenieError::ActionCancelled as u32]);
    let stands = free_motions(&received, test.ari);
    let [stands] = &stands[..] else {
        panic!("{stands:?}");
    };
    assert_eq!(stands.stance, StanceMode::HandCombat);
    assert_eq!(stands.state.forward_command, None);
    assert!(modes(&received).is_empty());

    // Nothing to stop
    let mut received = ari.send(put(shield, test.ari, 0)).await;
    received.extend(ari.pushed());
    assert!(motions(&received, test.ari).is_empty());
}

/// That stops those who walk to the portal, but they walk to something else.
#[tokio::test]
async fn a_portal_that_refuses_someone_does_not_end_the_walk_to_a_monster() {
    let monster = MonsterRecord {
        y: SPAWN[1] + 9.0,
        ..dummy()
    };
    let [cave, ..] = portals::temporary();
    let strict = PortalRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1],
        z: SPAWN[2],
        min_level: 6,
        ..cave
    };
    let store = MemoryStore::new()
        .with_monsters(vec![monster.clone()])
        .with_portals(vec![strict.clone()]);
    let test = Test::with_store(store).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    let received = ari
        .send(attack(monster.id, AttackHeight::Medium, 0.0))
        .await;
    let walk = motions(&received, test.ari).pop();
    assert!(matches!(walk, Some(MovementData::Type6(_))), "{walk:?}");
    let using = GameAction::InventoryUseEvent as u32;
    let received = ari.send(game_action(using, &words(&[strict.id]))).await;
    let errors = events(&received, ERROR).into_iter();
    let errors: Vec<_> = errors
        .map(|error| read::<CommunicationWeenieError>(&error).type_)
        .collect();
    assert_eq!(errors, [WeenieError::YouAreNotPowerfulEnoughToUsePortal]);
    assert!(motions(&received, test.ari).is_empty());
}

/// Clients only ask for these modes with a bow or a wand.
#[tokio::test]
async fn nobody_shoots_or_casts_with_an_axe() {
    let test = Test::new().await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(axe, HAND)).await;
    for mode in [CombatMode::MISSLE, CombatMode::MAGIC] {
        ari.send(change_mode(CombatMode::MELEE)).await;
        let received = ari.send(change_mode(mode)).await;
        let stance = &free_motions(&received, test.ari)[0].stance;
        assert_eq!(*stance, StanceMode::NonCombat);
        assert_eq!(modes(&received), [CombatMode::NON_COMBAT.bits() as i32]);
    }
}

/// The combat modes that the server set.
fn modes(received: &[Received]) -> Vec<i32> {
    let ints = all::<QualitiesPrivateUpdateInt>(received, INT).into_iter();
    let modes = ints.filter(|int| int.key == PropertyInt::CombatMode);
    modes.map(|int| int.value).collect()
}

/// The commands are those of the captures, where thrusts always pierced and slashes never
/// did. That it takes a shield for this weapon to thrust, whatever the power, is as in ACE.
#[tokio::test]
async fn a_dagger_strikes_twice_with_each_swing() {
    use Command::{DoubleSlashMed, DoubleThrustMed};
    for (with_shield, power, command, kind, most, critical) in [
        (false, 0.2, DoubleSlashMed, DamageType::SLASHING, 3, 5..=5),
        (false, 0.9, DoubleSlashMed, DamageType::SLASHING, 5, 10..=10),
        (true, 0.2, DoubleThrustMed, DamageType::PIERCING, 3, 4..=5),
        (true, 0.9, DoubleThrustMed, DamageType::PIERCING, 5, 8..=9),
    ] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let dagger = test.give(DAGGER, 1).await;
        let shield = test.give(BUCKLER, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(wear(dagger, HAND)).await;
        if with_shield {
            ari.send(wear(shield, SHIELD)).await;
        }
        let received = ari.send(change_mode(CombatMode::MELEE)).await;
        assert!(modes(&received).is_empty(), "the client was right");
        ari.send(only_once()).await;

        let (mut hits, mut both_hit) = (Vec::new(), false);
        // They may miss for a while.
        for _ in 0..40 {
            // Without a pause for the power bar
            test.server.wait(5);
            let mut received = ari
                .send(attack(monster.id, AttackHeight::Medium, power))
                .await;
            received.extend(pass(&test.server, &mut ari, 5));
            let swings = swings(&received, test.ari);
            assert_eq!(swings.len(), 1);
            assert_eq!(swings[0].0, command);
            // Quickness 10, and the dagger's 20
            let speed = 1.0 / (1.0 - 10.0 / 300.0 + 20.0 / 150.0);
            assert!((swings[0].2 - speed).abs() < 1e-5, "{swings:?}");
            let new = events(&received, HIT);
            assert_eq!(new.len() + events(&received, MISS).len(), 2);
            assert_eq!(done(&received).len(), 1);
            both_hit |= new.len() == 2;
            hits.extend(new.iter().map(|hit| hit.to_vec()));
            if both_hit && hits.len() > 10 {
                break;
            }
        }
        assert!(both_hit);
        for hit in &hits {
            // 1 to 4, or 8 for a critical hit, times 1.05, the power bar and what the drudge's armor
            // of 5 or 7, times 0.9 for slashing, and its resistance of 0.75 or 0.86 leave
            let hit: CombatHandleAttackerNotificationEvent = read(hit);
            assert_eq!(hit.type_, kind);
            let expected = if hit.critical {
                critical.clone()
            } else {
                1..=most
            };
            assert!(expected.contains(&hit.damage), "{}", hit.damage);
        }
    }
}

/// With a weapon in each hand, players in the captures took turns with them, the right one
/// first. That went on after another click, and also at another target. They thrust with a
/// third of the power bar, and slashed with half of it. Both hands were as fast as the weapon
/// in the right one, also if that has another time.
#[tokio::test]
async fn weapons_in_both_hands_take_turns() {
    use Command::{
        DoubleSlashMed, DoubleThrustMed, OffhandDoubleSlashMed, OffhandDoubleThrustMed,
        OffhandSlashMed,
    };
    let (thrust, slash) = (DamageType::PIERCING, DamageType::SLASHING);
    let thrusts = [(DoubleThrustMed, 2), (OffhandDoubleThrustMed, 2)];
    let slashes = [(DoubleSlashMed, 2), (OffhandDoubleSlashMed, 2)];
    let with_axe = [(DoubleSlashMed, 2), (OffhandSlashMed, 1)];
    for (left, power, expected, kind) in [
        (DAGGER, 0.4, thrusts, thrust),
        (DAGGER, 0.5, slashes, slash),
        (AXE, 0.5, with_axe, slash),
    ] {
        let monster = dummy();
        let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
        let test = Test::with_store(store).await;
        let [right, left_id] = [test.give(DAGGER, 1).await, test.give(left, 1).await];
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(wear(right, HAND)).await;
        ari.send(wear(left_id, SHIELD)).await;
        let received = ari.send(change_mode(CombatMode::MELEE)).await;
        assert!(modes(&received).is_empty(), "the client was right");
        let motion = &free_motions(&received, test.ari)[0];
        assert_eq!(motion.stance, StanceMode::DualWieldCombat);
        ari.send(only_once()).await;

        let mut most = [0; 2];
        for round in 0..60 {
            test.server.wait(5);
            let mut received = ari
                .send(attack(monster.id, AttackHeight::Medium, power))
                .await;
            received.extend(pass(&test.server, &mut ari, 5));
            let swings = swings(&received, test.ari);
            assert_eq!(swings.len(), 1);
            let (command, strikes) = &expected[round % 2];
            assert_eq!(swings[0].0, *command);
            // Quickness 10, and the dagger's 20
            let speed = 1.0 / (1.0 - 10.0 / 300.0 + 20.0 / 150.0);
            assert!((swings[0].2 - speed).abs() < 1e-5, "{swings:?}");
            let hits = events(&received, HIT);
            assert_eq!(hits.len() + events(&received, MISS).len(), *strikes);
            for hit in hits {
                let hit: CombatHandleAttackerNotificationEvent = read(&hit);
                assert_eq!(hit.type_, kind);
                if !hit.critical {
                    most[round % 2] = most[round % 2].max(hit.damage);
                }
            }
        }
        // The dagger does up to 4, and the axe up to 13.
        assert!((1..=4).contains(&most[0]), "{most:?}");
        let expected = if left == AXE { 5..=11 } else { 1..=4 };
        assert!(expected.contains(&most[1]), "{most:?}");
    }
}

/// The client can ask for the mode that it's in already. That changes neither the hand of a
/// swing that has begun nor whose turn is next.
#[tokio::test]
async fn asking_for_the_same_mode_does_not_change_hands() {
    use Command::{DoubleSlashMed, OffhandSlashMed};
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let [dagger, axe] = [test.give(DAGGER, 1).await, test.give(AXE, 1).await];
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(dagger, HAND)).await;
    ari.send(wear(axe, SHIELD)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(only_once()).await;
    let mut hits = 0;
    for round in 0..60 {
        test.server.wait(5);
        let mut received = ari
            .send(attack(monster.id, AttackHeight::Medium, 0.5))
            .await;
        received.extend(ari.send(change_mode(CombatMode::MELEE)).await);
        received.extend(pass(&test.server, &mut ari, 5));
        let command = [DoubleSlashMed, OffhandSlashMed][round % 2].clone();
        assert_eq!(swings(&received, test.ari)[0].0, command, "{round}");
        for hit in events(&received, HIT).iter().filter(|_| round % 2 == 0) {
            let hit: CombatHandleAttackerNotificationEvent = read(hit);
            // The dagger's 4 at most, or 8 for a critical hit. The axe does at least 5.
            let most = if hit.critical { 8 } else { 4 };
            assert!(hit.damage <= most, "{}", hit.damage);
            hits += 1;
        }
    }
    assert!(hits > 0);
}

/// In the captures, the power bar filled in 0.8 of the time: 0.81 s for all of it, and 0.43 s
/// for half.
#[tokio::test]
async fn the_power_bar_fills_faster_with_two_weapons() {
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let [right, left] = [test.give(AXE, 1).await, test.give(AXE, 1).await];
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(right, HAND)).await;
    ari.send(wear(left, SHIELD)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    test.server.wait(5);
    let mut received = ari
        .send(attack(monster.id, AttackHeight::Medium, 1.0))
        .await;
    let seconds = 100;
    for _ in 0..seconds {
        received.extend(pass(&test.server, &mut ari, 1));
    }
    let speed = 1.0 / (1.0 - 10.0 / 300.0 + 60.0 / 150.0);
    let expected = f64::from(seconds) / (1.2 / speed + 0.8);
    let swings = swings(&received, test.ari).len() as f64;
    assert!((swings - expected).abs() <= 2.0, "{swings} {expected}");
}

/// In the captures, clients weren't told another stance about 600 times when the weapon in
/// the right hand went first, and the other one stayed. That the free hand punches is from
/// ACE.
#[tokio::test]
async fn whoever_puts_one_of_two_weapons_away_goes_on_with_the_other() {
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let test = Test::with_store(store).await;
    let me = test.ari;
    let [right, left] = [test.give(AXE, 1).await, test.give(AXE, 1).await];
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(right, HAND)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    ari.send(only_once()).await;
    for (change, stance) in [
        (wear(left, SHIELD), Some(StanceMode::DualWieldCombat)),
        (put(right, me, 0), None),
        (wear(right, HAND), None),
        (put(left, me, 0), Some(StanceMode::SwordCombat)),
        (put(right, me, 0), Some(StanceMode::HandCombat)),
        (wear(left, SHIELD), Some(StanceMode::DualWieldCombat)),
    ] {
        let mut received = ari.send(change).await;
        received.extend(ari.pushed());
        let stances = free_motions(&received, me).into_iter().map(|it| it.stance);
        assert_eq!(stances.collect::<Vec<_>>(), Vec::from_iter(stance));
        ari.wake().await;
    }
    for command in [Command::PunchSlowMed, Command::OffhandSlashMed] {
        test.server.wait(5);
        let received = ari
            .send(attack(monster.id, AttackHeight::Medium, 0.5))
            .await;
        assert_eq!(swings(&received, me)[0].0, command);
        pass(&test.server, &mut ari, 5);
    }
}

/// In the captures, every swing with a weapon for two hands struck twice, and swings with
/// half of the power bar or more were slashes. Weapons that cleave hit up to one more target
/// with each strike. That it's the nearest one in front, up to 2 m away, is from ACE.
#[tokio::test]
async fn a_weapon_for_two_hands_cleaves() {
    let beside = |number: u32, name: &str, x: f32, y: f32| MonsterRecord {
        id: dummy().id + number,
        name: name.into(),
        x: SPAWN[0] + x,
        y: SPAWN[1] + y,
        ..dummy()
    };
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![
        monster.clone(),
        beside(1, "Behind", 0.0, -0.8),
        beside(2, "Nearest", 0.9, 0.9),
        beside(3, "Next", -1.2, 1.2),
        beside(4, "Far", 0.0, 6.0),
    ]);
    let test = Test::with_store(store).await;
    let spadone = test.give(SPADONE, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(spadone, BOTH_HANDS)).await;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    assert!(modes(&received).is_empty(), "the client was right");
    let motion = &free_motions(&received, test.ari)[0];
    assert_eq!(motion.stance, StanceMode::TwoHandedSwordCombat);
    ari.send(only_once()).await;

    let targets = [monster.name.as_str(), "Nearest"];
    let mut hits = Vec::new();
    for round in 0..40 {
        let (power, command) = match round % 2 {
            0 => (0.49, Command::BackhandMed),
            _ => (0.5, Command::SlashMed),
        };
        // Without a pause for the power bar
        test.server.wait(5);
        let mut received = ari
            .send(attack(monster.id, AttackHeight::Medium, power))
            .await;
        received.extend(pass(&test.server, &mut ari, 5));
        let swings = swings(&received, test.ari);
        assert_eq!(swings.len(), 1);
        assert_eq!(swings[0].0, command);
        // Quickness 10, and the weapon's 50
        let speed = 1.0 / (1.0 - 10.0 / 300.0 + 50.0 / 150.0);
        assert!((swings[0].2 - speed).abs() < 1e-5, "{swings:?}");
        let new = events(&received, HIT);
        // Two strikes at two targets
        assert_eq!(new.len() + events(&received, MISS).len(), 4);
        for miss in events(&received, MISS) {
            let miss: CombatHandleEvasionAttackerNotificationEvent = read(&miss);
            assert!(targets.contains(&&*miss.defender_name), "{miss:?}");
        }
        let new = new.iter().map(|hit| read(hit));
        hits.extend(new.collect::<Vec<CombatHandleAttackerNotificationEvent>>());
    }
    for name in targets {
        assert!(hits.iter().any(|hit| hit.defender_name == name), "{name}");
    }
    for hit in &hits {
        assert_eq!(hit.type_, DamageType::SLASHING);
        assert!(targets.contains(&&*hit.defender_name), "{hit:?}");
        // 3.2 to 8, or 16 for a critical hit, and 5% more. The power bar changes hardly anything, and the
        // drudge's armor of 5 or 7, times 0.9, and its resistance of 0.86 take some.
        let expected = if hit.critical { 14..=14 } else { 3..=7 };
        assert!(expected.contains(&hit.damage), "{}", hit.damage);
    }
}

/// In the captures, that was so 4,741 of 4,945 times. The client turns to the target during
/// the swing, but may not have said so yet.
#[tokio::test]
async fn the_second_strike_still_hits_others_if_the_first_defeats_the_target() {
    for _ in 0..40 {
        let monster = MonsterRecord {
            health: 1,
            y: SPAWN[1] - 2.0,
            ..dummy()
        };
        let other = MonsterRecord {
            id: monster.id + 1,
            name: "Other".into(),
            x: SPAWN[0] + 1.0,
            health: 1000,
            ..monster.clone()
        };
        let behind = MonsterRecord {
            id: monster.id + 2,
            name: "Behind".into(),
            y: SPAWN[1] + 1.0,
            ..other.clone()
        };
        let store = MemoryStore::new().with_monsters(vec![monster.clone(), other, behind]);
        let test = Test::with_store(store).await;
        let spadone = test.give(SPADONE, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(stand_at(1, SPAWN)).await; // Facing north
        ari.send(wear(spadone, BOTH_HANDS)).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        ari.send(only_once()).await;
        let mut received = ari
            .send(attack(monster.id, AttackHeight::Medium, 0.5))
            .await;
        received.extend(pass(&test.server, &mut ari, 5));
        assert_eq!(swings(&received, test.ari).len(), 1);
        let missed = events(&received, MISS).into_iter().map(|miss| {
            let miss: CombatHandleEvasionAttackerNotificationEvent = read(&miss);
            miss.defender_name
        });
        let hit = events(&received, HIT).into_iter().map(|hit| {
            let hit: CombatHandleAttackerNotificationEvent = read(&hit);
            hit.defender_name
        });
        let reached: Vec<String> = missed.chain(hit).collect();
        if reached.contains(&monster.name) {
            continue; // The first strike missed.
        }
        assert_eq!(events(&received, KILLED).len(), 1);
        assert_eq!(reached, ["Other", "Other"], "once with each strike");
        return;
    }
    panic!("the first strike never hit");
}

/// Their stance is the one for bare hands, as in the captures.
#[tokio::test]
async fn players_can_fight_with_only_a_shield() {
    let test = Test::new().await;
    let shield = test.give(BUCKLER, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(shield, SHIELD)).await;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let stance = &free_motions(&received, test.ari)[0].stance;
    assert_eq!(*stance, StanceMode::HandCombat);
    assert!(modes(&received).is_empty());
}

/// All messages of one kind.
fn all<T: asheron_rs::readers::ACDataType>(received: &[Received], opcode: u32) -> Vec<T> {
    let messages = received.iter().filter(|message| message.0 == opcode);
    messages.map(|(_, payload)| read(payload)).collect()
}

/// What the client is told about its own health.
fn own_health(received: &[Received]) -> Vec<u32> {
    let levels = all::<QualitiesPrivateUpdateAttribute2ndLevel>(received, OWN_LEVEL).into_iter();
    let health = levels.filter(|it| it.key == CurVitalId::CurrentHealth);
    health.map(|it| it.value).collect()
}

/// Get someone hurt, and return how much health they have left.
async fn get_hurt(server: &Server, player: &mut Player) -> u32 {
    let received = pass(server, player, 20);
    let left = own_health(&received).last().copied();
    let left = left.expect("the drudge should hit someone in 20 seconds");
    assert!(left < 50, "{left}");
    left
}

#[tokio::test]
async fn monsters_attack_players_who_come_close() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    // Far enough away to be left alone
    bo.send(stand_at(2, [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]]))
        .await;
    // So much health that the monster can't kill them
    let id = server.add("ari", "ari").await;
    let mut stats = CharacterStats::new();
    stats.vitals[0].innate = 995;
    stats.vitals[0].current = 500;
    assert_eq!(stats.max_vital(0), 1000);
    server.store.save_stats(id, &stats).await.unwrap();
    let mut ari = server.enter("ari", id).await;
    ari.send(loaded()).await;
    pass(&server, &mut bo, 1);
    let (mut received, mut seen) = (Vec::new(), Vec::new());
    for _ in 0..25 {
        received.extend(pass(&server, &mut ari, 1));
        seen.extend(bo.pushed());
    }

    let swing = free_motions(&received, monster.id).remove(0);
    assert_eq!(swing.stance, StanceMode::HandCombat);
    assert_eq!(swing.state.flags, 0xC1);
    assert_eq!(swing.state.turn_speed, Some(2.25));
    // Unlike in retail, or clients would move it to the player, and it can't walk.
    assert_eq!(swing.option_flags, MovementOption::None);
    assert_eq!(swing.sticky_object, None);
    // Instead, it turns to them: they're in the south.
    let turns: Vec<MovementPositionEvent> = all(&received, 0xF748);
    let turns = turns.iter().filter(|it| it.object_id.0 == monster.id);
    let turns: Vec<_> = turns.map(|it| &it.position).collect();
    let swung = swings(&received, monster.id);
    assert_eq!(turns.len(), swung.len());
    let place = &turns[0].origin.location;
    assert_eq!(
        [place.x, place.y, place.z],
        [monster.x, monster.y, monster.z]
    );
    let [w, z] = [turns[0].w_quat, turns[0].z_quat].map(Option::unwrap);
    assert!(w.abs() < 1e-6 && (z.abs() - 1.0).abs() < 1e-6, "{w} {z}");
    assert!(turns.is_sorted_by(|a, b| a.object_position_sequence < b.object_position_sequence));
    assert!((12..=35).contains(&swung.len()), "{}", swung.len());
    let ways = [
        Command::AttackHigh1,
        Command::AttackMed1,
        Command::AttackMed2,
        Command::AttackLow1,
    ];
    for (command, _, speed) in &swung {
        assert!(ways.contains(command), "{command:?}");
        // In the captures, with quickness 110
        assert!((speed - 1.5789).abs() < 1e-4);
    }
    assert!(swung.is_sorted_by(|a, b| a.1 < b.1));
    let others = swings(&seen, monster.id);
    assert!(others.len() + 1 >= swung.len());

    let hits = events(&received, HURT);
    let evaded = events(&received, EVADED);
    assert!(!hits.is_empty() && !evaded.is_empty());
    assert!(hits.len() + evaded.len() <= swung.len());
    let evaded: CombatHandleEvasionDefenderNotificationEvent = read(&evaded[0]);
    assert_eq!(evaded.attacker_name, "Drudge Skulker");
    let mut health = 500;
    let mut levels = own_health(&received).into_iter().peekable();
    let mut blood = all::<EffectsPlayScriptType>(&received, SCRIPT).into_iter();
    for hit in &hits {
        let hit: CombatHandleDefenderNotificationEvent = read(hit);
        assert_eq!(hit.attacker_name, "Drudge Skulker");
        assert_eq!(hit.type_, DamageType::BLUDGEONING);
        // 2 or 3 at most, or twice that, with strength 70
        assert!((1..=7).contains(&hit.damage), "{}", hit.damage);
        assert_eq!(hit.critical, hit.damage > 3);
        assert_eq!(hit.damage_percent, f64::from(hit.damage) / 1000.0);
        // The player may have got some back.
        health += u32::from(levels.next_if_eq(&(health + 1)).is_some());
        health -= hit.damage;
        assert_eq!(levels.next(), Some(health));

        let blood = blood.next().expect("blood for each hit");
        assert_eq!(blood.object_id.0, id);
        // The location goes with the height: low, or medium. In front of the player,
        // and right in the middle, which counts as left.
        let is_low = blood.script_type == 0x5C;
        assert!(is_low || blood.script_type == 0x60, "{blood:?}");
        let location = hit.location.clone() as u32;
        let parts = if is_low { 6..=8 } else { 1..=6 };
        assert!(parts.contains(&location), "{location}");
        assert_blood(blood.speed, hit.damage, health, 1000);
    }
    for received in [&received, &seen] {
        let sounds: Vec<EffectsSoundEvent> = all(received, SOUND);
        assert_eq!(sounds.len(), hits.len());
        for sound in sounds {
            assert_eq!(sound.object_id.0, id);
            assert_eq!((sound.sound_type, sound.volume), (Sound::HitFlesh1, 0.5));
        }
        let blood: Vec<EffectsPlayScriptType> = all(received, SCRIPT);
        assert_eq!(blood.len(), hits.len());
    }
    // Only the player who's in the fight hears about the rest.
    assert!(events(&seen, HURT).is_empty() && events(&seen, EVADED).is_empty());
    assert!(own_health(&seen).iter().all(|health| *health > 50));
}

/// Clients take a number that's much too high for an old one, and don't show the
/// swing then. So how often a monster swung before doesn't matter.
#[tokio::test]
async fn whoever_comes_later_counts_the_swings_of_a_monster_from_the_start() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, _) = enter(&server, "ari").await;
    let before = swings(&pass(&server, &mut ari, 10), monster.id).len();
    assert!(before > 0);
    let (mut bo, _) = enter(&server, "bo").await;
    let numbers = |received: &[Received]| -> Vec<u16> {
        let swings = swings(received, monster.id).into_iter();
        swings.map(|(_, number, _)| number).collect()
    };
    let seen = numbers(&pass(&server, &mut bo, 10));
    assert!(!seen.is_empty());
    assert_eq!(seen, Vec::from_iter(1..=seen.len() as u16));
    let own = numbers(&ari.pushed());
    let next = before as u16 + 1;
    assert_eq!(own.first(), Some(&next), "it goes on for others");
}

#[tokio::test]
async fn monsters_calm_down_once_nobody_is_close() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, _) = enter(&server, "ari").await;
    let received = pass(&server, &mut ari, 5);
    assert!(!swings(&received, monster.id).is_empty());
    let away = [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]];
    ari.send(stand_at(2, away)).await;
    let received = pass(&server, &mut ari, 5);
    let last = free_motions(&received, monster.id).pop().unwrap();
    assert_eq!(last.stance, StanceMode::NonCombat);
    assert!(last.state.commands.is_empty());
    assert_eq!(last.autonomous, 0);
    let received = pass(&server, &mut ari, 20);
    assert!(motions(&received, monster.id).is_empty());

    // Someone who comes later has to see its next motion, so they know the number of
    // the last one.
    let cy = server.add("cy", "cy").await;
    let received = server.log_in("cy").await.enter(cy).await;
    let created: Vec<ItemCreateObject> = all(&received, 0xF745);
    let created = created.iter().find(|it| it.object_id.0 == monster.id);
    let created = &created.unwrap().physics_description;
    let number = created.object_movement_sequence;
    assert_eq!(number, last.object_movement_sequence);
    assert!(created.object_position_sequence > 0);
    // It still looks to where the player was.
    let facing = created.position.as_ref().unwrap().frame.orientation.z;
    assert!((facing.abs() - 1.0).abs() < 1e-6, "{facing}");
}

#[tokio::test]
async fn wounds_stay_when_a_player_leaves() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    let left = get_hurt(&server, &mut ari).await;
    let away = [SPAWN[0], SPAWN[1] - 9.0, SPAWN[2]];
    ari.send(stand_at(2, away)).await;
    ari.log_off().await;
    let described = |received: &[Received]| -> u32 {
        let description: LoginPlayerDescription = read(&events(received, DESCRIPTION)[0]);
        let attributes = description.qualities.attributes.unwrap();
        attributes.health.unwrap().current
    };
    assert_eq!(described(&ari.enter(id).await), left);

    // Another connection takes over.
    let mut second = server.log_in("ari").await;
    assert_eq!(described(&second.enter(id).await), left);
}

/// Training doesn't heal, and nobody is told that it did.
#[tokio::test]
async fn training_does_not_change_how_much_health_is_left() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    bo.send(stand_at(2, [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]]))
        .await;
    let (mut ari, id) = enter(&server, "ari").await;
    let left = get_hurt(&server, &mut ari).await;
    let away = [SPAWN[0], SPAWN[1] - 6.0, SPAWN[2]];
    ari.send(stand_at(2, away)).await;
    let train = GameAction::TrainTrainAttribute2nd as u32;
    let received = ari.send(game_action(train, &words(&[1, 1000]))).await;
    let raised: Vec<QualitiesPrivateUpdateAttribute2nd> = all(&received, 0x02E7);
    let raised = &raised[0].value;
    assert!(raised.attribute.points_raised > 0);
    assert_eq!(raised.current, left);
    bo.pushed();
    let max = 55 + raised.attribute.points_raised;
    let seen = health(&mut bo, id).await;
    assert!((seen - left as f32 / max as f32).abs() < 1e-6, "{seen}");
}

/// As with monsters, about every 5 seconds.
#[tokio::test]
async fn players_see_the_health_of_someone_they_selected_go_down() {
    let monster = fighter();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    bo.send(stand_at(2, [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]]))
        .await;
    let (_ari, id) = enter(&server, "ari").await;
    pass(&server, &mut bo, 1);
    let before = health(&mut bo, id).await;
    let told = healths(&pass(&server, &mut bo, 20));
    assert!((1..=4).contains(&told.len()), "{told:?}");
    assert!(told.iter().all(|it| it.0 == id && it.1 < before));
}

/// Fight a monster until it's dead. Returns what the player was told.
async fn kill(server: &Server, player: &mut Player, id: u32) -> Vec<Received> {
    player.send(change_mode(CombatMode::MELEE)).await;
    let mut received = player.send(attack(id, AttackHeight::High, 0.0)).await;
    for _ in 0..200 {
        server.wait(1);
        server.world.expire(server.now());
        received.extend(player.pushed());
        received.extend(player.woken().await);
        if !events(&received, KILLED).is_empty() {
            return received;
        }
    }
    panic!("nobody died");
}

/// What the client is told about the experience that the character has in all.
fn experience(received: &[Received]) -> Vec<i64> {
    let told = all::<QualitiesPrivateUpdateInt64>(received, INT64).into_iter();
    let total = told.filter(|it| it.key == PropertyInt64::TotalExperience);
    total.map(|it| it.value).collect()
}

fn gone(received: &[Received], id: u32) -> usize {
    let gone = all::<ItemDeleteObject>(received, DELETE).into_iter();
    gone.filter(|it| it.object_id.0 == id).count()
}

fn appeared(received: &[Received], id: u32) -> usize {
    let new = all::<ItemCreateObject>(received, CREATE).into_iter();
    new.filter(|it| it.object_id.0 == id).count()
}

#[tokio::test]
async fn a_monster_dies_and_comes_back() {
    let monster = MonsterRecord {
        health: 5,
        ..dummy()
    };
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    select(&mut bo, monster.id).await;
    let before = server.store.get_stats(id).await.unwrap().unwrap();
    let received = kill(&server, &mut ari, monster.id).await;

    // That's instead of the message about a hit.
    let deaths = events(&received, KILLED);
    assert_eq!(deaths.len(), 1);
    let text = read::<CombatHandleVictimNotificationEventOther>(&deaths[0]).message;
    assert!(text.contains("Drudge Skulker"), "{text}");
    let hits = events(&received, HIT);
    let told = hits.iter().map(|hit| read(hit));
    let told = told.map(|hit: CombatHandleAttackerNotificationEvent| hit.damage);
    assert!(told.sum::<u32>() < 5);

    // A Drudge Skulker gave this much in the captures.
    let total = before.total_experience + 1000;
    assert_eq!(experience(&received), [total as i64]);
    let after = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(after.total_experience, total);
    assert_eq!(
        after.available_experience,
        before.available_experience + 1000
    );

    // Everyone sees it fall. It's gone once it lies there, after 1.3 seconds.
    let seen = bo.pushed();
    for received in [&received, &seen] {
        let motion = free_motions(received, monster.id).pop().unwrap();
        assert_eq!(motion.state.forward_command, Some(Command::Dead));
        // They hear where it falls, as it may have been on its way.
        let places: Vec<MovementPositionEvent> = all(received, 0xF748);
        let falls = places.iter().rfind(|it| it.object_id.0 == monster.id);
        let falls = falls.map(|it| it.position.object_position_sequence);
        assert_eq!(falls, Some(motion.object_movement_sequence));
        assert_eq!(gone(received, monster.id), 0);
    }
    let received = pass(&server, &mut ari, 2);
    let seen = bo.pushed();
    assert_eq!(gone(&received, monster.id), 1);
    assert_eq!(gone(&seen, monster.id), 1);
    // The player doesn't attack it any longer, and isn't told that something failed.
    assert_eq!(done(&received), [0]);
    let received = pass(&server, &mut ari, 297);
    assert!(swings(&received, id).is_empty());
    assert_eq!(appeared(&received, monster.id), 0);
    assert!(experience(&ari.woken().await).is_empty());

    // This one comes back 5 minutes after it fell, as good as new.
    let received = pass(&server, &mut ari, 3);
    assert_eq!(appeared(&received, monster.id), 1);
    assert_eq!(health(&mut ari, monster.id).await, 1.0);
    let received = kill(&server, &mut ari, monster.id).await;
    assert_eq!(experience(&received), [total as i64 + 1000]);
}

/// In the captures, whoever killed a monster in a fellowship of two got 75% of what they got
/// alone. How much the other one gets is as in ACE.
#[tokio::test]
async fn fellows_share_experience() {
    for (shares, expected) in [(true, [750, 750]), (false, [1000, 0])] {
        let monster = MonsterRecord {
            health: 5,
            ..dummy()
        };
        let server = server(std::slice::from_ref(&monster));
        let (mut bo, bo_id) = enter(&server, "bo").await;
        let (mut ari, id) = enter(&server, "ari").await;
        found_fellowship(&mut ari, &mut bo, bo_id, shares).await;
        let total = async |id| {
            let stats = server.store.get_stats(id).await.unwrap().unwrap();
            stats.total_experience as i64
        };
        let before = [total(id).await, total(bo_id).await];
        let received = kill(&server, &mut ari, monster.id).await;
        let mut others = bo.pushed();
        others.extend(bo.woken().await);

        let after = [before[0] + expected[0], before[1] + expected[1]];
        assert_eq!([total(id).await, total(bo_id).await], after);
        assert_eq!(experience(&received), [after[0]]);
        let told = if shares { vec![after[1]] } else { vec![] };
        assert_eq!(experience(&others), told);
    }
}

/// As in the captures: the others read it once, whoever it is hears it without a text, and
/// it doesn't matter whose panel is open.
#[tokio::test]
async fn fellows_are_told_about_a_new_level() {
    let monster = MonsterRecord {
        health: 5,
        experience: 100_000,
        ..dummy()
    };
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, bo_id) = enter(&server, "bo").await;
    let (mut ari, id) = enter(&server, "ari").await;
    found_fellowship(&mut ari, &mut bo, bo_id, false).await;
    ari.pushed();
    let mut own = kill(&server, &mut ari, monster.id).await;
    own.extend(ari.pushed());
    let level = server.store.get_stats(id).await.unwrap().unwrap().level;
    assert!(level > 2, "several at once");

    let seen = bo.pushed();
    let text = format!("ari is now level {level}!");
    assert!(!texts(&own).contains(&text));
    assert_eq!(texts(&seen), [text]);
    let kind = GameEvent::FellowshipUpdateFellow as u32;
    for received in [&own, &seen] {
        let updates = events(received, kind);
        assert_eq!(updates.len(), 1);
        let update: FellowshipUpdateFellow = read(&updates[0]);
        assert_eq!(update.object_id.0, id);
        assert_eq!(update.update_type, FellowUpdateType::UpdateStats);
        assert_eq!(update.fellow.level, level);
    }
    let is_update = |it: &Received| !events(std::slice::from_ref(it), kind).is_empty();
    let updated = seen.iter().position(is_update);
    let read = seen.iter().position(|it| it.0 == TEXT);
    assert!(read < updated, "the text is first");
}

/// The numbers are those of the formulas in `passing_up`, for characters without anything
/// but the ranks in Loyalty that everyone has. Bo trained Leadership too.
#[tokio::test]
async fn patrons_get_some_of_what_their_vassals_earn() {
    let monster = MonsterRecord {
        health: 5,
        experience: 1_000_000,
        ..dummy()
    };
    let store = Arc::new(MemoryStore::new().with_monsters(vec![monster.clone()]));
    let server = Server::with_store(store.clone());
    let (mut ari, id) = enter(&server, "ari").await;
    let bo_id = server.add("bo", "bo").await;
    let mut stats = CharacterStats::new();
    stats.gain_experience(1000);
    let leadership = skills::info(35).unwrap();
    let price = leadership.training_cost;
    let heritage = CharacterSetup::default().heritage_group;
    stats.train_skill(leadership, price, heritage).unwrap();
    stats.raise_skill(leadership, 1000).unwrap();
    assert_eq!(stats.skill_level(leadership), Some(7));
    store.save_stats(bo_id, &stats).await.unwrap();
    let mut bo = server.enter("bo", bo_id).await;
    let (mut cy, cy_id) = enter(&server, "cy").await;
    sworn(&mut ari, &mut bo, bo_id).await;
    sworn(&mut bo, &mut cy, cy_id).await;
    let total = async |id| {
        let stats = server.store.get_stats(id).await.unwrap().unwrap();
        stats.total_experience
    };
    let everyone = async || [total(id).await, total(bo_id).await, total(cy_id).await];
    assert_eq!(everyone().await, [1000; 3]);

    let received = kill(&server, &mut ari, monster.id).await;
    assert_eq!(experience(&received), [1_001_000]);
    for (patron, total) in [(&mut bo, 256_050), (&mut cy, 1121)] {
        patron.pushed();
        assert_eq!(experience(&patron.woken().await), [total]);
    }
    let after = [1_001_000, 256_050, 1121];
    assert_eq!(everyone().await, after);
    assert!(ari.woken().await.is_empty());

    // What a vassal generated shows in the panel, also after the world starts again.
    let passed_up = |profile: Profile| {
        let listed = profile.listed.into_iter();
        let listed = listed.map(|it| (it.id, it.passes_up, it.passed_up));
        listed.collect::<Vec<_>>()
    };
    let expected = [(cy_id, false, 0), (bo_id, true, 241), (id, true, 503_866)];
    assert_eq!(passed_up(bo.profile().await), expected);
    drop((ari, bo, cy));
    let server = Server::with_store(store);
    let mut bo = server.log_in("bo").await;
    let received = bo.enter(bo_id).await;
    assert_eq!(passed_up(update(&received)), expected);
}

/// Ari swore to Bo, who swore to Cy. Ari kills something while Bo isn't
/// in the world. Returns the players, the IDs and what waits.
async fn patron_away(server: &Server, monster: u32) -> ([Player; 3], [u32; 3], u32) {
    let (mut ari, id) = enter(server, "ari").await;
    let (mut bo, bo_id) = enter(server, "bo").await;
    let (mut cy, cy_id) = enter(server, "cy").await;
    sworn(&mut ari, &mut bo, bo_id).await;
    sworn(&mut bo, &mut cy, cy_id).await;
    bo.log_off().await;
    kill(server, &mut ari, monster).await;
    cy.pushed();
    // What Bo passes up doesn't wait for them.
    assert_eq!(experience(&cy.woken().await), [1119]);
    ([ari, bo, cy], [id, bo_id, cy_id], 251_933)
}

fn waits(profile: Profile) -> Vec<u32> {
    profile.listed.into_iter().map(|it| it.waits).collect()
}

fn worth_a_million() -> MonsterRecord {
    MonsterRecord {
        health: 5,
        experience: 1_000_000,
        ..dummy()
    }
}

/// The order is from the captures, where all of it came before the client had loaded.
#[tokio::test]
async fn patrons_get_what_they_missed_when_they_come_back() {
    let monster = worth_a_million();
    let store = Arc::new(MemoryStore::new().with_monsters(vec![monster.clone()]));
    let server = Server::with_store(store.clone());
    let ([ari, bo, mut cy], [_, bo_id, cy_id], waited) = patron_away(&server, monster.id).await;
    let stats = async || store.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats().await.total_experience, 1000);
    assert_eq!(waits(cy.profile().await), [0, waited]);

    // It also waits while the world starts again.
    drop((ari, bo, cy));
    let server = Server::with_store(store.clone());
    let mut cy = server.enter("cy", cy_id).await;
    assert_eq!(waits(cy.profile().await), [0, waited]);
    let mut bo = server.log_in("bo").await;
    let received = bo.enter(bo_id).await;
    let total = 1000 + u64::from(waited);
    assert_eq!(experience(&received), [1000, total as i64]);
    let text = "Your Vassals have produced experience points for you. Taking your skills as a leader into account, you gain 251,933 xp.";
    let told = |(opcode, payload): &Received| {
        *opcode == TEXT && string(payload) == text && word(payload, payload.len() - 4) == 0
    };
    let told = received.iter().position(told).expect("no text about it");
    let (before, after) = received.split_at(told);
    assert_eq!(experience(before).len(), 2);
    let level = level_for(total);
    assert!(
        texts(before)
            .iter()
            .any(|it| it.contains(&format!("level {level}")))
    );
    assert!(events(before, UPDATE).is_empty());
    let profile = update(after);
    assert_eq!(profile.listed[1].level, level);
    assert_eq!(waits(profile), [0; 3]);

    // Only once.
    let now = stats().await;
    assert_eq!((now.total_experience, now.level), (total, level));
    assert_eq!(waits(cy.profile().await), [0; 2]);
    bo.log_off().await;
    let received = bo.enter(bo_id).await;
    assert_eq!(experience(&received), [total as i64]);
    assert!(!texts(&received).iter().any(|it| it == text));
}

#[tokio::test]
async fn experience_from_vassals_waits_on_if_it_could_not_be_stored() {
    let monster = worth_a_million();
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let ([_ari, mut bo, mut cy], [_, bo_id, _], waited) = patron_away(&server, monster.id).await;
    store.failing_saves.store(true, Ordering::Relaxed);
    let received = bo.enter(bo_id).await;
    assert_eq!(experience(&received), [1000]);
    assert!(!texts(&received).iter().any(|it| it.contains("Vassals")));
    assert_eq!(waits(cy.profile().await), [0, waited]);
    store.failing_saves.store(false, Ordering::Relaxed);
    bo.log_off().await;
    let received = bo.enter(bo_id).await;
    assert_eq!(experience(&received), [1000, 1000 + i64::from(waited)]);
}

/// The panel only shows what the patron will get.
#[tokio::test]
async fn experience_that_could_not_be_stored_does_not_wait() {
    let monster = worth_a_million();
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    store.failing_pass_up.store(true, Ordering::Relaxed);
    let ([_ari, _bo, mut cy], [_, bo_id, _], _) = patron_away(&server, monster.id).await;
    assert_eq!(store.waiting_experience(bo_id).await.unwrap(), 0);
    assert_eq!(waits(cy.profile().await), [0; 2]);
}

/// In the captures, nobody who swore to someone of a lower level passed up anything. That
/// this ends when the patron reaches that level is from ACE.
#[tokio::test]
async fn nobody_passes_up_experience_to_a_patron_below_their_level() {
    let monster = MonsterRecord {
        health: 5,
        experience: 100_000,
        respawn: 60,
        ..dummy()
    };
    let server = server(std::slice::from_ref(&monster));
    let id = server.add("ari", "ari").await;
    let mut stats = CharacterStats::new();
    stats.gain_experience(5000);
    server.store.save_stats(id, &stats).await.unwrap();
    let mut ari = server.enter("ari", id).await;
    ari.send(loaded()).await;
    let (mut bo, bo_id) = enter(&server, "bo").await;
    sworn(&mut ari, &mut bo, bo_id).await;
    let total = async |id| {
        let stats = server.store.get_stats(id).await.unwrap().unwrap();
        stats.total_experience
    };
    kill(&server, &mut ari, monster.id).await;
    bo.woken().await;
    assert_eq!(total(id).await, 105_000);
    assert_eq!(total(bo_id).await, 1000);
    assert!(!bo.profile().await.listed[1].passes_up);

    // Bo gets there with a monster of their own.
    pass(&server, &mut ari, 65);
    kill(&server, &mut bo, monster.id).await;
    pass(&server, &mut bo, 65);
    ari.pushed();
    assert_eq!(total(bo_id).await, 101_000);
    assert_eq!(level_for(101_000), level_for(105_000));
    assert!(bo.profile().await.listed[1].passes_up);
    kill(&server, &mut ari, monster.id).await;
    bo.woken().await;
    assert_eq!(total(bo_id).await, 101_000 + 25_194);
}

/// Fellows share first. Then everyone's part goes up to their patron, as in ACE.
#[tokio::test]
async fn vassals_pass_up_their_share_of_a_fellowship() {
    let monster = MonsterRecord {
        health: 5,
        ..dummy()
    };
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, _) = enter(&server, "ari").await;
    let (mut bo, bo_id) = enter(&server, "bo").await;
    let (mut cy, cy_id) = enter(&server, "cy").await;
    sworn(&mut bo, &mut cy, cy_id).await;
    found_fellowship(&mut ari, &mut bo, bo_id, true).await;
    kill(&server, &mut ari, monster.id).await;
    bo.pushed();
    assert_eq!(experience(&bo.woken().await), [1750]);
    cy.pushed();
    // Bo generates 378 of the 750, and Cy receives half.
    assert_eq!(experience(&cy.woken().await), [1189]);
}

/// Someone who killed a monster, although the store fails since then.
async fn unpaid() -> (Arc<FlakyStore>, Server, Player, u32) {
    let monster = MonsterRecord {
        health: 1,
        ..dummy()
    };
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let (mut ari, id) = enter(&server, "ari").await;
    store.failing_saves.store(true, Ordering::Relaxed);
    let received = kill(&server, &mut ari, monster.id).await;
    assert!(experience(&received).is_empty());
    (store, server, ari, id)
}

#[tokio::test]
async fn experience_that_could_not_be_stored_counts_later() {
    let (store, server, mut ari, id) = unpaid().await;
    // The host doesn't have to try all the time.
    assert!(ari.conn.wakes_in().unwrap().as_secs() >= 3);
    store.failing_saves.store(false, Ordering::Relaxed);
    assert!(experience(&ari.woken().await).is_empty());
    server.wait(5);
    assert_eq!(experience(&ari.woken().await), [2000]);
    assert_eq!(ari.conn.wakes_in(), None);
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 2000);
}

#[tokio::test]
async fn experience_is_stored_when_the_player_leaves() {
    let (store, server, mut ari, id) = unpaid().await;
    store.failing_saves.store(false, Ordering::Relaxed);
    ari.conn.close().await;
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 2000);
}

#[tokio::test]
async fn experience_waits_for_the_next_visit_if_it_could_not_be_stored() {
    let (store, server, mut ari, id) = unpaid().await;
    ari.log_off().await;
    store.failing_saves.store(false, Ordering::Relaxed);
    ari.enter(id).await;
    assert_eq!(experience(&ari.woken().await), [2000]);
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 2000);
}

/// The store can take long, and the client can leave in the meantime.
#[tokio::test]
async fn a_player_can_disconnect_while_their_experience_is_stored() {
    let (store, server, mut ari, id) = unpaid().await;
    store.failing_saves.store(false, Ordering::Relaxed);
    store.hanging_stats.store(true, Ordering::Relaxed);
    ari.start_log_off().await;
    ari.pushed();
    store.hanging_stats.store(false, Ordering::Relaxed);
    let mut context = Context::from_waker(Waker::noop());
    let mut closed = pin!(ari.conn.close());
    let mut polls = 0..100;
    assert!(polls.any(|_| closed.as_mut().poll(&mut context).is_ready()));
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 2000);
}

/// Otherwise the new client wouldn't hear about it.
#[tokio::test]
async fn a_replaced_client_leaves_experience_to_the_new_one() {
    let (store, server, mut old, id) = unpaid().await;
    let mut new = server.enter("ari", id).await;
    store.failing_saves.store(false, Ordering::Relaxed);
    old.conn.close().await;
    assert_eq!(experience(&new.woken().await), [2000]);
}

/// An operator gave them a level, and an NPC experience that they don't know of yet.
#[tokio::test]
async fn a_kill_during_a_talk_is_no_reason_to_reach_a_level_again() {
    let mut npc = wanting(APPLE, 2000);
    npc.emotes[1].delay = 60.0;
    let monster = MonsterRecord {
        health: 1,
        experience: 2000,
        ..dummy()
    };
    let store = MemoryStore::new().with_npcs(vec![npc.clone()]);
    let test = Test::with_store(store.with_monsters(vec![monster.clone()])).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let mut stats = test.store.get_stats(test.ari).await.unwrap().unwrap();
    stats.level = 3;
    test.store.save_stats(test.ari, &stats).await.unwrap();
    ari.send(give(npc.id, apple, 1)).await;
    let received = kill(&test.server, &mut ari, monster.id).await;
    assert_eq!(experience(&received), [3000]);
    let ints = all::<QualitiesPrivateUpdateInt>(&received, INT);
    assert!(ints.iter().all(|it| it.key != PropertyInt::Level));

    // The NPC doesn't forget the kill if the store fails now.
    test.store.failing_reads.store(true, Ordering::Relaxed);
    test.server.wait(60);
    assert_eq!(experience(&ari.woken().await), [5000]);
}

/// The work of logging off stores it, and holds the character's lock for that. If this
/// connection waited for that lock too, it'd wait forever.
#[tokio::test]
async fn nobody_waits_for_their_experience_while_they_log_off() {
    let (store, server, mut ari, id) = unpaid().await;
    store.failing_saves.store(false, Ordering::Relaxed);
    store.hanging_stats.store(true, Ordering::Relaxed);
    server.wait(5);
    ari.start_log_off().await;
    // The work hasn't begun yet, so there's still something to store.
    assert_eq!(ari.conn.wakes_in(), None);
    let mut context = Context::from_waker(Waker::noop());
    assert!(pin!(ari.conn.wake()).poll(&mut context).is_ready());
    ari.pushed();
    store.hanging_stats.store(false, Ordering::Relaxed);
    ari.pushed();
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 2000);
}

/// The same if the new client comes while the old one is about to store it.
#[tokio::test]
async fn a_client_that_leaves_slowly_leaves_experience_to_the_next_one() {
    let (store, server, mut old, id) = unpaid().await;
    let mut new = server.log_in("ari").await;
    store.failing_saves.store(false, Ordering::Relaxed);
    store.hanging.store(true, Ordering::Relaxed);
    let mut context = Context::from_waker(Waker::noop());
    let mut closed = pin!(old.conn.close());
    assert!(closed.as_mut().poll(&mut context).is_pending());
    store.hanging.store(false, Ordering::Relaxed);
    new.enter(id).await;
    closed.await;
    assert_eq!(experience(&new.woken().await), [2000]);
}

/// A drudge that always hits, and kills whoever it hits.
fn killer() -> MonsterRecord {
    let mut drudge = MonsterRecord {
        melee_attack: 1000,
        ..fighter()
    };
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    drudge
}

/// Stay close to a monster until it kills the character. Returns what the player was
/// told.
fn get_killed(server: &Server, player: &mut Player) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..10 {
        received.extend(pass(server, player, 1));
        if !events(&received, SLAIN).is_empty() {
            return received;
        }
    }
    panic!("nobody died");
}

fn errors(received: &[Received]) -> Vec<WeenieError> {
    let errors = events(received, ERROR);
    let errors = errors.iter().map(|it| read(it));
    errors
        .map(|it: CommunicationWeenieError| it.type_)
        .collect()
}

fn texts(received: &[Received]) -> Vec<String> {
    let texts = all::<CommunicationTextboxString>(received, TEXT).into_iter();
    texts.map(|it| it.text).collect()
}

/// Where a client is told that a character is now.
fn place(received: &[Received], id: u32) -> Option<[f32; 3]> {
    let mut places = all::<MovementPositionEvent>(received, 0xF748).into_iter();
    let place = places.rfind(|it| it.object_id.0 == id)?;
    let place = place.position.origin.location;
    Some([place.x, place.y, place.z])
}

/// All three vitals, as the client is told about them: the latest of each.
fn own_vitals(received: &[Received]) -> [Option<u32>; 3] {
    let told = all::<QualitiesPrivateUpdateAttribute2ndLevel>(received, OWN_LEVEL);
    let keys = [
        CurVitalId::CurrentHealth,
        CurVitalId::CurrentStamina,
        CurVitalId::CurrentMana,
    ];
    keys.map(|key| Some(told.iter().rfind(|it| it.key == key)?.value))
}

const NEXT_TO_SPAWN: [f32; 3] = [SPAWN[0] - 1.0, SPAWN[1], SPAWN[2]];

#[tokio::test]
async fn a_player_dies_and_comes_back() {
    let monster = killer();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    bo.send(stand_at(2, [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]]))
        .await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(stand_at(2, NEXT_TO_SPAWN)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    bo.pushed();
    let received = get_killed(&server, &mut ari);
    let seen = bo.pushed();

    assert_eq!(own_health(&received).last(), Some(&0));
    let slain = events(&received, SLAIN);
    assert_eq!(slain.len(), 1);
    let text = read::<CombatHandleVictimNotificationEventSelf>(&slain[0]).message;
    assert!(text.contains("Drudge Skulker"), "{text}");
    assert!(events(&seen, SLAIN).is_empty());
    // That's instead of the message about a hit.
    assert!(events(&received, HURT).is_empty());
    for received in [&received, &seen] {
        let deaths: Vec<CombatHandlePlayerDeathEvent> = all(received, DEATH);
        assert_eq!(deaths.len(), 1);
        assert_eq!(deaths[0].killed_id.0, id);
        assert_eq!(deaths[0].killer_id.0, monster.id);
        let text = &deaths[0].message;
        assert!(text.contains("Drudge Skulker"), "{text}");
        // They fall in the stance that they were in.
        let motion = free_motions(received, id).pop().unwrap();
        assert_eq!(motion.state.forward_command, Some(Command::Dead));
        assert_eq!(motion.stance, StanceMode::HandCombat);
        assert!(all::<EffectsSoundEvent>(received, SOUND).len() == 1);
    }

    // They come back where they started, after 1.1 seconds.
    let received = pass(&server, &mut ari, 2);
    assert_eq!(
        opcodes(&received)
            .iter()
            .filter(|it| **it == TELEPORT)
            .count(),
        1
    );
    assert_eq!(place(&received, id), Some(SPAWN));
    // 75% of what the vitae leaves of 55, which is 53
    let vitals = own_vitals(&received);
    assert_eq!(vitals[0], Some(40));
    let motion = free_motions(&received, id).pop().unwrap();
    assert_eq!(motion.stance, StanceMode::NonCombat);
    assert_eq!(motion.state.forward_command, None);
    ari.send(loaded()).await;

    // The lifestone protects them, although this monster goes on attacking.
    let received = pass(&server, &mut ari, 20);
    assert!(!swings(&received, monster.id).is_empty());
    let protected = errors(&received);
    assert!(!protected.is_empty());
    assert!(
        protected
            .iter()
            .all(|it| *it == WeenieError::LifestoneMagicProtectsYou)
    );
    let scripts: Vec<EffectsPlayScriptType> = all(&received, SCRIPT);
    assert_eq!(scripts.len(), protected.len());
    for script in scripts {
        // As in the captures
        assert_eq!((script.object_id.0, script.script_type), (id, 0x33));
        assert_eq!(script.speed, 1.0);
    }
    assert!(own_health(&received).iter().all(|health| *health >= 40));

    // That ends after a minute.
    let received = pass(&server, &mut ari, 45);
    let end = "You're no longer protected by the Lifestone's magic!";
    assert_eq!(texts(&received), [end]);
    assert_eq!(events(&received, SLAIN).len(), 1);
}

#[tokio::test]
async fn attacking_ends_the_protection_of_the_lifestone() {
    let monster = killer();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, _) = enter(&server, "ari").await;
    get_killed(&server, &mut ari);
    pass(&server, &mut ari, 2);
    ari.send(loaded()).await;
    let mut received = ari.send(change_mode(CombatMode::MELEE)).await;
    assert_eq!(texts(&received), Vec::<String>::new());
    received.extend(ari.send(attack(monster.id, AttackHeight::High, 0.0)).await);
    received.extend(get_killed(&server, &mut ari));
    let end = "Your actions have dispelled the Lifestone's magic!";
    assert_eq!(texts(&received), [end]);
}

/// Whoever closes their client doesn't get away.
#[tokio::test]
async fn a_player_who_leaves_while_they_fall_comes_back_like_others() {
    let monster = killer();
    let server = server(std::slice::from_ref(&monster));
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(stand_at(2, NEXT_TO_SPAWN)).await;
    get_killed(&server, &mut ari);
    ari.log_off().await;
    let received = ari.enter(id).await;
    let description: LoginPlayerDescription = read(&events(&received, DESCRIPTION)[0]);
    let health = description.qualities.attributes.unwrap().health.unwrap();
    assert_eq!(health.current, 40);
    let mut new = all::<ItemCreateObject>(&received, CREATE).into_iter();
    let own = new.rfind(|it| it.object_id.0 == id).unwrap();
    let place = own.physics_description.position.unwrap().frame.origin;
    assert_eq!([place.x, place.y, place.z], SPAWN);
}

#[tokio::test]
async fn the_dead_do_nothing() {
    let monster = killer();
    let server = server(std::slice::from_ref(&monster));
    let (mut bo, _) = enter(&server, "bo").await;
    bo.send(stand_at(2, [SPAWN[0], SPAWN[1] - 5.0, SPAWN[2]]))
        .await;
    let (mut ari, id) = enter(&server, "ari").await;
    get_killed(&server, &mut ari);
    bo.pushed();
    let busy = [WeenieError::YoureTooBusy];
    let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
    let received = ari.send(recall).await;
    assert_eq!(errors(&received), busy);
    assert!(!opcodes(&received).contains(&TELEPORT));
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    assert_eq!(errors(&received), busy);
    ari.send(stand_at(3, NEXT_TO_SPAWN)).await;
    let received = ari.send(attack(monster.id, AttackHeight::High, 0.0)).await;
    assert!(swings(&received, id).is_empty());
    let seen = bo.pushed();
    assert!(motions(&seen, id).is_empty() && place(&seen, id).is_none());
}

/// Not even with what they carry, or their client would show them standing again.
#[tokio::test]
async fn the_dead_hold_on_to_their_weapon() {
    let monster = killer();
    let store = MemoryStore::new().with_monsters(vec![monster]);
    let test = Test::with_store(store).await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(wear(axe, HAND)).await;
    ari.send(change_mode(CombatMode::MELEE)).await;
    get_killed(&test.server, &mut ari);
    let mut received = ari.send(put(axe, test.ari, 0)).await;
    received.extend(ari.pushed());
    let failed = events(
        &received,
        GameEvent::CharacterServerSaysAttemptFailed as u32,
    );
    assert_eq!(words(&[axe, WeenieError::YoureTooBusy as u32]), failed[0]);
    assert!(free_motions(&received, test.ari).is_empty());
    // They can once they're back.
    pass(&test.server, &mut ari, 2);
    ari.send(loaded()).await;
    let received = ari.send(put(axe, test.ari, 0)).await;
    assert!(
        events(
            &received,
            GameEvent::CharacterServerSaysAttemptFailed as u32
        )
        .is_empty()
    );
}

/// The Scroll of Harm Other, and the Potion of Healing.
const SCROLL: u32 = 1554;
const POTION: u32 = 377;

/// Whatever takes some time ends when the player dies, and nothing is used up.
#[tokio::test]
async fn the_dead_do_not_finish_what_they_began() {
    // Whether the client hears about the death before the time is up
    for (class, hears) in [
        (SCROLL, true),
        (SCROLL, false),
        (POTION, true),
        (POTION, false),
    ] {
        let monster = killer();
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let test = Test::with_store(store).await;
        let item = test.give(class, 1).await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        ari.send(change_mode(CombatMode::MELEE)).await;
        let using = game_action(GameAction::InventoryUseEvent as u32, &words(&[item]));
        ari.send(using).await;
        let mut received = Vec::new();
        for _ in 0..10 {
            test.server.wait(1);
            test.server.world.expire(test.server.now());
            if hears {
                received.extend(ari.pushed());
            }
        }
        received.extend(ari.woken().await);
        ari.send(loaded()).await;
        for _ in 0..5 {
            received.extend(pass(&test.server, &mut ari, 1));
            received.extend(ari.woken().await);
        }
        assert_eq!(events(&received, SLAIN).len(), 1);
        let ended = events(&received, GameEvent::ItemUseDone as u32);
        let ended = ended.iter().map(|it| read::<ItemUseDone>(it).failure_type);
        let ended: Vec<WeenieError> = ended.collect();
        assert_eq!(ended, [WeenieError::ActionCancelled], "{class} {hears}");
        let motion = free_motions(&received, test.ari).pop().unwrap();
        assert_eq!(motion.stance, StanceMode::NonCombat);
        assert_eq!(motion.state.forward_command, None);
        assert_eq!(test.has().await, [(item, 1, 0)], "{class} {hears}");
    }
}

/// They come back in their town then, as they weren't attuned yet.
#[tokio::test]
async fn whoever_dies_at_the_lifestone_is_not_attuned() {
    for hears in [true, false] {
        let store = MemoryStore::new().with_monsters(vec![killer()]);
        let store = store.with_fixtures(gromnie_server_core::fixtures::temporary());
        let server = Server::with_store(Arc::new(store));
        let (mut ari, id) = enter(&server, "ari").await;
        let next_to_both = [83.5, 10.5, SPAWN[2]];
        ari.send(stand_at(2, next_to_both)).await;
        let lifestone = words(&[0x7A9B_404F]);
        let using = game_action(GameAction::InventoryUseEvent as u32, &lifestone);
        let mut received = ari.send(using).await;
        for _ in 0..10 {
            server.wait(1);
            server.world.expire(server.now());
            if hears {
                received.extend(ari.pushed());
            }
        }
        received.extend(ari.woken().await);
        assert_eq!(events(&received, SLAIN).len(), 1);
        let ended = events(&received, GameEvent::ItemUseDone as u32);
        let ended = ended.iter().map(|it| read::<ItemUseDone>(it).failure_type);
        let ended: Vec<WeenieError> = ended.collect();
        assert_eq!(ended, [WeenieError::ActionCancelled], "{hears}");
        assert_eq!(place(&received, id), Some(SPAWN));
        ari.send(loaded()).await;
        let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
        ari.send(recall).await;
        assert_eq!(place(&ari.wake().await, id), Some(SPAWN));
    }
}

/// They come back once, and that's all.
#[tokio::test]
async fn dying_ends_a_recall() {
    for hears in [true, false] {
        let server = server(&[killer()]);
        let (mut ari, _) = enter(&server, "ari").await;
        ari.send(stand_at(2, NEXT_TO_SPAWN)).await;
        let recall = game_action(GameAction::CharacterTeleToLifestone as u32, &[]);
        let mut received = ari.send(recall).await;
        for _ in 0..20 {
            server.wait(1);
            server.world.expire(server.now());
            if hears {
                received.extend(ari.pushed());
            }
        }
        for _ in 0..3 {
            received.extend(ari.woken().await);
        }
        assert_eq!(events(&received, SLAIN).len(), 1);
        let opcodes = opcodes(&received);
        let teleports = opcodes.iter().filter(|it| **it == TELEPORT);
        assert_eq!(teleports.count(), 1, "{hears}");
        assert_eq!(errors(&received), [], "{hears}");
    }
}

#[tokio::test]
async fn nobody_deals_with_the_dead() {
    let server = server(&[killer()]);
    let (mut bo, _) = enter(&server, "bo").await;
    // Next to each other, but only one of them within 4 m of the drudge
    let place = |away: f32| [SPAWN[0], SPAWN[1] + 2.0 - away, SPAWN[2]];
    bo.send(stand_at(2, place(4.2))).await;
    let (mut ari, id) = enter(&server, "ari").await;
    ari.send(stand_at(2, place(3.8))).await;
    bo.pushed();
    let begins = GameEvent::TradeRegisterTrade as u32;
    let mut received = bo.send(trading::open(id)).await;
    received.extend(bo.pushed());
    assert_eq!(events(&received, begins).len(), 1);

    get_killed(&server, &mut ari);
    let ends = GameEvent::TradeCloseTrade as u32;
    assert_eq!(events(&bo.pushed(), ends).len(), 1);
    let mut received = bo.send(trading::open(id)).await;
    received.extend(bo.pushed());
    assert!(events(&received, begins).is_empty());
    for deal in [vendors::buy(&[(1, 1)]), vendors::sell(&[(1, 1)])] {
        let received = ari.send(deal).await;
        let refused = events(&received, GameEvent::CommunicationTransientString as u32);
        let refused: CommunicationTransientString = read(&refused[0]);
        assert_eq!(refused.message, "You're too busy. Try again in a moment.");
    }
}

#[tokio::test]
async fn the_dead_use_nothing() {
    let store = MemoryStore::new().with_monsters(vec![killer()]);
    let test = Test::with_store(store).await;
    let item = test.give(HIDEOUT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    get_killed(&test.server, &mut ari);
    let using = || game_action(GameAction::InventoryUseEvent as u32, &words(&[item]));
    let used = |received: &[Received]| -> Vec<WeenieError> {
        let done = events(received, GameEvent::ItemUseDone as u32);
        let done = done.iter().map(|it| read::<ItemUseDone>(it).failure_type);
        done.collect()
    };
    let received = ari.send(using()).await;
    assert_eq!(used(&received), [WeenieError::YoureTooBusy]);
    assert_eq!(test.has().await, [(item, 1, 0)]);

    pass(&test.server, &mut ari, 2);
    ari.send(loaded()).await;
    // This stores the death, which has to come first.
    ari.woken().await;
    let received = ari.send(using()).await;
    assert_eq!(used(&received), [WeenieError::None]);
    assert_eq!(test.has().await, []);
}
