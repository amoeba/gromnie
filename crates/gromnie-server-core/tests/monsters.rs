//! Integration tests for monsters: creatures that players can attack.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    CreatureType, GameAction, GameEvent, ItemType, ObjectDescriptionFlag, PhysicsState,
    PropertyInt, RadarBehavior, Usable, WeenieError,
};
use asheron_rs::gameevents::{CombatQueryHealthResponse, ItemSetAppraiseInfo, ItemUseDone};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::ObjectId;
use common::allegiance::{TEXT, events, words};
use common::running::run;
use common::*;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::npcs;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::MemoryStore;

const USE: u32 = GameAction::InventoryUseEvent as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const QUERY_HEALTH: u32 = GameAction::CombatQueryHealth as u32;
const HEALTH: u32 = GameEvent::CombatQueryHealthResponse as u32;

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64, "bytes are left");
    value
}

/// A drudge near the spawn point, and a rat. They stay where they are.
fn pair() -> [MonsterRecord; 2] {
    let mut x = 72.0;
    let [drudge, rat, ..] = temporary();
    [drudge, rat].map(|monster| {
        x += 12.0;
        MonsterRecord {
            idles: Vec::new(),
            cell: 0xA9B4_0019,
            x,
            y: 17.0,
            z: 94.005,
            home_radius: 0.0,
            ..monster
        }
    })
}

fn near() -> MonsterRecord {
    let [drudge, ..] = pair();
    drudge
}

/// One that nobody at the spawn point can see.
fn far() -> MonsterRecord {
    MonsterRecord {
        id: near().id + 7,
        cell: 0x0101_0001,
        x: 1.0,
        y: 1.0,
        ..near()
    }
}

fn server(monsters: &[MonsterRecord], npcs: &[NpcRecord]) -> Server {
    let store = MemoryStore::new()
        .with_npcs(npcs.to_vec())
        .with_monsters(monsters.to_vec());
    Server::with_store(Arc::new(store))
}

async fn enter(server: &Server, name: &str) -> (Player, Vec<Received>) {
    let id = server.add(name, name).await;
    let mut player = server.log_in(name).await;
    let received = player.enter(id).await;
    (player, received)
}

/// The monsters that appeared.
fn appeared(received: &[Received]) -> Vec<ItemCreateObject> {
    let objects = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let attackable = ObjectDescriptionFlag::ATTACKABLE;
    let is_monster = |object: &ItemCreateObject| {
        let behavior = object.weenie_description.behavior;
        behavior.contains(attackable) && !behavior.contains(ObjectDescriptionFlag::PLAYER)
    };
    objects.filter(is_monster).collect()
}

fn ids(objects: &[ItemCreateObject]) -> Vec<u32> {
    objects.iter().map(|object| object.object_id.0).collect()
}

async fn examine(player: &mut Player, id: u32) -> ItemSetAppraiseInfo {
    let received = player.send(game_action(EXAMINE, &words(&[id]))).await;
    read(&events(&received, EXAMINED)[0])
}

/// The only answer to asking for the health of something, if there is one.
async fn health(player: &mut Player, id: u32) -> Option<CombatQueryHealthResponse> {
    let received = player.send(game_action(QUERY_HEALTH, &words(&[id]))).await;
    let answers = events(&received, HEALTH);
    assert_eq!(answers.len(), received.len(), "nothing else");
    assert!(answers.len() <= 1);
    answers.first().map(|answer| read(answer))
}

/// What isn't from the definition was the same for nearly all monsters in the
/// captures from WintersEbb.
#[tokio::test]
async fn players_see_monsters_as_retail_showed_them() {
    let [drudge, rat] = pair();
    let server = server(&[drudge.clone(), rat.clone(), far()], &[]);
    let (_player, received) = enter(&server, "Ari").await;
    let objects = appeared(&received);
    assert_eq!(ids(&objects), [drudge.id, rat.id]);

    let weenie = &objects[0].weenie_description;
    assert_eq!(weenie.name, "Drudge Skulker");
    assert_eq!(weenie.weenie_class_id.0, 7);
    assert_eq!(weenie.icon.0, 0x1035);
    assert_eq!(weenie.type_, ItemType::CREATURE);
    assert_eq!(weenie.behavior.bits(), 0x14);
    assert_eq!(weenie.header, 0x80_0016);
    assert_eq!(weenie.useability, Some(Usable::SOURCE_UNUSABLE));
    assert_eq!(weenie.use_radius, None);
    assert_eq!(weenie.radar_enum, Some(RadarBehavior::ShowMovement));
    assert_eq!(weenie.items_capacity, Some(255));
    assert_eq!(weenie.container_capacity, Some(255));

    let physics = &objects[0].physics_description;
    let state = PhysicsState::REPORT_COLLISION | PhysicsState::GRAVITY;
    assert_eq!(physics.state, state);
    assert_eq!(physics.state.bits(), 0x408);
    assert_eq!(physics.setup_id.map(|id| id.0), Some(0x0200_07DD));
    assert_eq!(physics.motion_id.map(|id| id.0), Some(0x0900_0008));
    assert_eq!(physics.sound_id.map(|id| id.0), Some(0x2000_0007));
    assert_eq!(physics.physics_script_id.map(|id| id.0), Some(0x3400_001A));
    assert_eq!(physics.scale, Some(0.95));
    let position = physics.position.as_ref().unwrap();
    assert_eq!(position.landcell.0, drudge.cell);
    let origin = &position.frame.origin;
    let expected = [drudge.x, drudge.y, drudge.z];
    assert_eq!([origin.x, origin.y, origin.z], expected);

    let looks = &objects[0].object_description;
    assert_eq!(looks.palette.as_ref().map(|id| id.0), Some(0xF6C));
    let dye = &looks.subpalettes[0];
    let dye = (dye.palette.0, dye.offset, dye.num_colors);
    assert_eq!((looks.subpalettes.len(), dye), (1, (0xF71, 0, 0)));
}

#[tokio::test]
async fn a_monster_without_colors_of_its_own_has_those_of_its_setup() {
    let plain = MonsterRecord {
        base_palette: 0,
        palette: 0,
        scale: 1.0,
        ..near()
    };
    let server = server(&[plain], &[]);
    let (_player, received) = enter(&server, "Ari").await;
    let object = &appeared(&received)[0];
    assert_eq!(object.object_description.palette, None);
    assert_eq!(object.object_description.subpalettes.len(), 0);
    assert_eq!(object.physics_description.scale, None);
}

#[tokio::test]
async fn examining_a_monster_shows_its_level_and_health() {
    let server = server(&[near(), far()], &[]);
    let (mut ari, _) = enter(&server, "Ari").await;
    let info = examine(&mut ari, near().id).await;
    assert_eq!(info.object_id, ObjectId(near().id));
    // What retail sent to those who didn't know more from Assess Creature.
    assert!(!info.success);
    assert_eq!(info.flags, 0x1 | 0x100);
    let ints = info.int_properties.unwrap().table;
    let expected = [
        (PropertyInt::CreatureType, CreatureType::Drudge as i32),
        (PropertyInt::Level, 8),
    ];
    assert_eq!(ints, expected.into_iter().collect());
    let creature = info.creature_profile.unwrap();
    let health = [creature.flags, creature.health, creature.health_max];
    assert_eq!(health, [0, 42, 42]);

    let info = examine(&mut ari, far().id).await;
    assert_eq!((info.success, info.flags), (false, 0), "out of sight");
}

#[tokio::test]
async fn players_see_the_health_of_what_they_select() {
    let [npc, ..] = npcs::temporary();
    let server = server(&[near(), far()], std::slice::from_ref(&npc));
    let (_bo, _) = enter(&server, "Bo").await;
    let (mut ari, _) = enter(&server, "Ari").await;
    ari.pushed();
    let id = |name: &'static str| {
        let characters = server.store.list_characters(name);
        async { characters.await.unwrap()[0].id }
    };
    // New characters start with 50, and can have 55.
    let player = 50.0 / 55.0;
    for (id, health) in [
        (near().id, 1.0),
        (npc.id, 1.0),
        (id("Bo").await, player),
        (id("Ari").await, player),
    ] {
        let answer = self::health(&mut ari, id).await;
        let expected = CombatQueryHealthResponse {
            object_id: ObjectId(id),
            health,
        };
        assert_eq!(answer, Some(expected), "0x{id:X}");
    }
    // The client asks for 0 when nothing is selected. Someone out of sight looks
    // the same as nobody.
    for id in [0, far().id, near().id + 1, 0x8000_0000, u32::MAX] {
        assert_eq!(health(&mut ari, id).await, None, "0x{id:X}");
    }
    let short = ari.send(game_action(QUERY_HEALTH, &[1, 2, 3])).await;
    assert_eq!(short, []);
}

#[tokio::test]
async fn monsters_cannot_be_used() {
    let close = MonsterRecord {
        x: 84.0,
        y: 8.1,
        ..near()
    };
    let server = server(std::slice::from_ref(&close), &[]);
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = ari.send(game_action(USE, &words(&[close.id]))).await;
    let done: ItemUseDone = read(&events(&received, USED)[0]);
    assert_eq!(done.failure_type, WeenieError::None);
    assert!(received.iter().all(|(opcode, _)| *opcode != TEXT));
    assert_eq!(received.len(), 1);
}

#[tokio::test]
async fn monsters_go_out_of_sight() {
    let server = server(&[near()], &[]);
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = run(&mut ari, &server, 0.0, 250.0).await;
    let gone = received.iter().filter(|(o, _)| *o == DELETE_OBJECT);
    let gone: Vec<u32> = gone
        .map(|(_, payload)| read::<ItemDeleteObject>(payload).object_id.0)
        .collect();
    assert_eq!(gone, [near().id]);
    assert_eq!(health(&mut ari, near().id).await, None);
}

#[tokio::test]
async fn monsters_that_make_no_sense_are_left_out() {
    let [npc, ..] = npcs::temporary();
    let bad = MonsterRecord {
        health: 0,
        id: near().id + 1,
        ..near()
    };
    let taken = MonsterRecord {
        id: npc.id,
        ..near()
    };
    let monsters = [near(), bad.clone(), taken.clone()];
    let server = server(&monsters, std::slice::from_ref(&npc));
    let (player, received) = enter(&server, "Ari").await;
    assert_eq!(ids(&appeared(&received)), [near().id]);
    for id in [bad.id, taken.id] {
        let line = format!("UNUSABLE_MONSTER 0x{id:08X}");
        assert_eq!(player.log().matches(&line).count(), 1);
    }
    let (second, _) = enter(&server, "Bo").await;
    assert!(!second.log().contains("UNUSABLE_MONSTER"), "loaded once");
}

/// IDs of NPCs count for monsters, so those wait until both can be loaded.
#[tokio::test]
async fn players_can_enter_while_the_monsters_cannot_be_loaded() {
    for fail_npcs in [false, true] {
        let mut store = FlakyStore::default();
        store.inner = MemoryStore::new().with_monsters(vec![near()]);
        let store = Arc::new(store);
        let failing = match fail_npcs {
            true => &store.failing_npcs,
            false => &store.failing_monsters,
        };
        let server = Server::with_store(store.clone());
        failing.store(true, Ordering::Relaxed);
        let (mut ari, received) = enter(&server, "Ari").await;
        assert!(entered(&received));
        assert_eq!(appeared(&received).len(), 0);
        assert!(ari.log().contains("STORE_ERROR"));

        failing.store(false, Ordering::Relaxed);
        let (_bo, received) = enter(&server, "Bo").await;
        assert_eq!(ids(&appeared(&received)), [near().id]);
        assert_eq!(ids(&appeared(&ari.pushed())), [near().id]);
    }
}
