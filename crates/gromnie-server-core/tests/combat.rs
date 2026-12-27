//! Integration tests for fighting monsters with bare hands. The messages are those
//! that retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, DamageType, GameAction, GameEvent, MovementOption,
    PropertyDataId, PropertyInt, Sound, StanceMode, WeenieError,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleEvasionAttackerNotificationEvent, CombatQueryHealthResponse,
    LoginPlayerDescription,
};
use asheron_rs::messages::s2c::{
    EffectsPlayScriptType, EffectsSoundEvent, MovementSetObjectMovement, QualitiesPrivateUpdateInt,
};
use asheron_rs::types::{MovementData, MovementDataType0};
use common::allegiance::{SET_OPTION, events, words};
use common::items::{DAGGER, HAND, SPAWN, SPAWN_CELL, Test, put, read, stand_at, wear};
use common::looks::{self, CHOICE, Choice};
use common::*;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::MemoryStore;

const MOTION: u32 = 0xF74C;
const SOUND: u32 = 0xF750;
const SCRIPT: u32 = 0xF755;
const INT: u32 = 0x02CD;
const HIT: u32 = GameEvent::CombatHandleAttackerNotificationEvent as u32;
const MISS: u32 = GameEvent::CombatHandleEvasionAttackerNotificationEvent as u32;
const DESCRIPTION: u32 = GameEvent::LoginPlayerDescription as u32;
const DONE: u32 = GameEvent::CombatHandleAttackDoneEvent as u32;
const BEGAN: u32 = GameEvent::CombatHandleCommenceAttackEvent as u32;

/// A drudge that stands 2 m north of where characters enter the world, and faces
/// north. Somebody without any training hits it about every other time.
fn dummy() -> MonsterRecord {
    let [drudge, _] = temporary();
    MonsterRecord {
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        qw: 1.0,
        qz: 0.0,
        health: 1000,
        melee_defense: 0,
        ..drudge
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
    assert!((left - (1000 - damage) as f32 / 1000.0).abs() < 1e-6);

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
        assert_eq!((blood[0].script_type, blood[0].speed), (0x63, 1.0));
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

#[tokio::test]
async fn what_cannot_be_attacked_is_refused() {
    let far = MonsterRecord {
        id: dummy().id + 1,
        y: SPAWN[1] + 40.0,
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
    // AutoRepeatAttacks in ACE's CharacterOption
    ari.send(game_action(SET_OPTION, &words(&[0, 0]))).await;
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

/// Nobody can fight with a weapon yet.
#[tokio::test]
async fn hands_have_to_be_empty() {
    let test = Test::new().await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(dagger, HAND)).await;
    let told_mode = |received: &[Received]| {
        let ints = received.iter().filter(|(opcode, _)| *opcode == INT);
        let ints = ints.map(|(_, payload)| read::<QualitiesPrivateUpdateInt>(payload));
        let modes: Vec<i32> = ints
            .filter(|int| int.key == PropertyInt::CombatMode)
            .map(|int| int.value)
            .collect();
        modes
    };
    let peace = CombatMode::NON_COMBAT.bits() as i32;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let stance = &free_motions(&received, test.ari)[0].stance;
    assert_eq!(*stance, StanceMode::NonCombat);
    assert_eq!(told_mode(&received), [peace]);

    ari.send(put(dagger, test.ari, 0)).await;
    let received = ari.send(change_mode(CombatMode::MELEE)).await;
    let stance = &free_motions(&received, test.ari)[0].stance;
    assert_eq!(*stance, StanceMode::HandCombat);
    assert!(told_mode(&received).is_empty());

    // Holding something ends it.
    let mut received = ari.send(wear(dagger, HAND)).await;
    received.extend(ari.pushed());
    let stance = &free_motions(&received, test.ari)[0].stance;
    assert_eq!(*stance, StanceMode::NonCombat);
    assert_eq!(told_mode(&received), [peace]);
}
