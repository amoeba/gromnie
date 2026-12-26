//! Integration tests for NPCs: characters that the server runs.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, CreatureType, GameAction, GameEvent, ItemType, ObjectDescriptionFlag,
    PropertyInt, PropertyString, RadarBehavior, RadarColor, Usable, WeenieError,
};
use asheron_rs::gameevents::{CommunicationHearDirectSpeech, ItemSetAppraiseInfo, ItemUseDone};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::ObjectId;
use common::allegiance::{TEXT, events, words};
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::MemoryStore;

const USE: u32 = GameAction::InventoryUseEvent as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const TOLD: u32 = GameEvent::CommunicationHearDirectSpeech as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const AUTONOMOUS_POSITION: u32 = 0xF753;

const SPAWN: [f32; 3] = [108.0, 108.0, 0.005];

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64, "bytes are left");
    value
}

/// An NPC this far north of the spawn point, in the same landblock.
fn npc(meters: f32) -> NpcRecord {
    let [greeter, _] = temporary();
    NpcRecord {
        x: SPAWN[0],
        y: SPAWN[1] + meters,
        shop: None,
        ..greeter
    }
}

fn server(npcs: &[NpcRecord]) -> Server {
    let store = MemoryStore::new().with_npcs(npcs.to_vec());
    Server::with_store(Arc::new(store))
}

/// A player and what they were told when they entered.
async fn enter(server: &Server, name: &str) -> (Player, Vec<Received>) {
    let id = server.add(name, name).await;
    let mut player = server.log_in(name).await;
    let received = player.enter(id).await;
    (player, received)
}

/// The NPCs that appeared.
fn appeared(received: &[Received]) -> Vec<ItemCreateObject> {
    let objects = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let npcs = objects.filter(|(_, payload)| payload[3] == 0x7E);
    npcs.map(|(_, payload)| read(payload)).collect()
}

fn ids(objects: &[ItemCreateObject]) -> Vec<u32> {
    objects.iter().map(|object| object.object_id.0).collect()
}

/// The objects that are gone.
fn gone(received: &[Received]) -> Vec<u32> {
    let deleted = received
        .iter()
        .filter(|(opcode, _)| *opcode == DELETE_OBJECT);
    deleted
        .map(|(_, payload)| read::<ItemDeleteObject>(payload).object_id.0)
        .collect()
}

/// Run east or west, from one distance east of the spawn point to another.
async fn run(player: &mut Player, server: &Server, from: f32, to: f32) -> Vec<Received> {
    let steps = ((to - from).abs() / 10.0).ceil();
    let mut received = Vec::new();
    for step in 1..=steps as u32 {
        server.wait(1);
        let x = SPAWN[0] + from + (to - from) * step as f32 / steps;
        let block = (x / 192.0).floor();
        let x = x - block * 192.0;
        let cell = ((0xED + block as u32) << 24) | 0xEE_0000 | ((x / 24.0) as u32 * 8 + 5);
        let place = [x, SPAWN[1], SPAWN[2], 1.0, 0.0, 0.0, 0.0];
        // The server's clock only goes up, so it can number the actions.
        let mut data = words(&[server.now() as u32, AUTONOMOUS_POSITION, cell]);
        data.extend(place.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1u16, 0, 0, 0, 1, 0]; // The last two are the contact.
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        received.extend(player.send(message(0xF7B1, &data)).await);
    }
    received
}

async fn use_object(player: &mut Player, id: u32) -> Vec<Received> {
    player.send(game_action(USE, &words(&[id]))).await
}

/// Why the client was told that the only use ended.
fn done(received: &[Received]) -> WeenieError {
    let events = events(received, USED);
    assert_eq!(events.len(), 1, "one answer for each use");
    read::<ItemUseDone>(&events[0]).failure_type
}

fn told(received: &[Received]) -> Vec<CommunicationHearDirectSpeech> {
    let events = events(received, TOLD);
    events.iter().map(|event| read(event)).collect()
}

#[tokio::test]
async fn players_see_npcs_as_retail_showed_them() {
    let [greeter, wanderer] = temporary();
    let server = server(&[greeter.clone(), wanderer.clone()]);
    let (_player, received) = enter(&server, "Ari").await;
    let objects = appeared(&received);
    assert_eq!(ids(&objects), [greeter.id, wanderer.id]);

    // What isn't from the definition is the same for most of the 79 retail vendors
    // in the captures from WintersEbb.
    let weenie = &objects[0].weenie_description;
    assert_eq!(weenie.name, greeter.name);
    assert_eq!(weenie.weenie_class_id.0, greeter.class);
    assert_eq!(weenie.type_, ItemType::CREATURE);
    assert_eq!(
        weenie.behavior,
        ObjectDescriptionFlag::STUCK | ObjectDescriptionFlag::VENDOR
    );
    assert_eq!(weenie.header, 0x80_0036);
    assert_eq!(weenie.useability, Some(Usable::SOURCE_REMOTE));
    assert_eq!(weenie.use_radius, Some(3.0));
    assert_eq!(weenie.radar_enum, Some(RadarBehavior::ShowAlways));
    assert_eq!(weenie.items_capacity, Some(255));
    assert_eq!(weenie.container_capacity, Some(255));

    let physics = &objects[0].physics_description;
    assert_eq!(physics.state.bits(), 0x20_0418);
    assert_eq!(physics.setup_id.map(|id| id.0), Some(0x0200_004E));
    assert_eq!(physics.motion_id.map(|id| id.0), Some(0x0900_0001));
    assert_eq!(physics.sound_id.map(|id| id.0), Some(0x2000_0002));
    let position = physics.position.as_ref().unwrap();
    assert_eq!(position.landcell.0, greeter.cell);
    let origin = &position.frame.origin;
    assert_eq!(
        [origin.x, origin.y, origin.z],
        [greeter.x, greeter.y, greeter.z]
    );
    let facing = &position.frame.orientation;
    assert!((facing.w - greeter.qw).abs() < 1e-4 && (facing.z - greeter.qz).abs() < 1e-4);

    // Those who sell nothing were different, or players couldn't give them anything:
    // the client uses a vendor instead.
    let weenie = &objects[1].weenie_description;
    assert_eq!(weenie.behavior, ObjectDescriptionFlag::STUCK);
    assert_eq!(weenie.header, 0x90_0036);
    assert_eq!(weenie.blip_color, Some(RadarColor::Yellow));
    assert_eq!(weenie.radar_enum, Some(RadarBehavior::ShowAlways));
    assert_eq!(objects[1].physics_description.state.bits(), 0x60_0418);
}

#[tokio::test]
async fn npcs_come_into_sight_and_go_out_of_it() {
    let npc = npc(0.0);
    let server = server(std::slice::from_ref(&npc));
    let (mut player, received) = enter(&server, "Ari").await;
    assert_eq!(ids(&appeared(&received)), [npc.id]);
    let received = run(&mut player, &server, 0.0, 200.0).await;
    assert_eq!(gone(&received), [0; 0], "not that far yet");
    let received = run(&mut player, &server, 200.0, 230.0).await;
    assert_eq!(gone(&received), [npc.id]);
    let received = run(&mut player, &server, 230.0, 200.0).await;
    assert_eq!(appeared(&received).len(), 0, "still too far");
    let received = run(&mut player, &server, 200.0, 150.0).await;
    assert_eq!(ids(&appeared(&received)), [npc.id]);
    let received = run(&mut player, &server, 150.0, 140.0).await;
    assert_eq!(appeared(&received).len(), 0, "the client knows it");
}

#[tokio::test]
async fn an_npc_speaks_to_the_player_who_uses_it() {
    let npc = npc(3.0);
    let server = server(std::slice::from_ref(&npc));
    let (mut ari, _) = enter(&server, "Ari").await;
    let (mut bo, _) = enter(&server, "Bo").await;
    ari.pushed();
    let received = use_object(&mut ari, npc.id).await;
    assert_eq!(done(&received), WeenieError::None);
    let me = server.store.list_characters("Ari").await.unwrap()[0].id;
    let expected = CommunicationHearDirectSpeech {
        message: npc.greeting.clone(),
        sender_name: npc.name.clone(),
        sender_id: ObjectId(npc.id),
        target_id: ObjectId(me),
        type_: ChatFragmentType::Tell,
        secret_flags: 0,
    };
    assert_eq!(told(&received), [expected]);
    // The client first hears that it can go on, as in most retail captures.
    let kinds: Vec<[u8; 4]> = received
        .iter()
        .map(|(_, payload)| payload[8..12].try_into().unwrap())
        .collect();
    assert_eq!(kinds, [USED, TOLD].map(u32::to_le_bytes));
    assert_eq!(bo.pushed(), [], "nobody else is told");
}

#[tokio::test]
async fn an_npc_without_a_line_says_nothing() {
    let npc = NpcRecord {
        greeting: " ".into(),
        ..npc(3.0)
    };
    let server = server(std::slice::from_ref(&npc));
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = use_object(&mut ari, npc.id).await;
    assert_eq!(done(&received), WeenieError::None);
    assert_eq!(received.len(), 1);
}

#[tokio::test]
async fn an_npc_that_is_too_far_away_does_not_speak() {
    let npc = npc(5.5);
    let server = server(std::slice::from_ref(&npc));
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = use_object(&mut ari, npc.id).await;
    assert_eq!(done(&received), WeenieError::None);
    assert_eq!(told(&received), []);
    let text = only(&received, TEXT);
    assert!(text.windows(7).any(|part| part == b"too far"));
}

#[tokio::test]
async fn using_anything_else_gets_an_answer_and_does_nothing() {
    let near = npc(3.0);
    let far = NpcRecord {
        id: near.id + 1,
        cell: 0x0101_0001,
        x: 1.0,
        y: 1.0,
        ..near.clone()
    };
    let server = server(&[near.clone(), far.clone()]);
    let (mut ari, _) = enter(&server, "Ari").await;
    let (mut bo, _) = enter(&server, "Bo").await;
    let bo_id = server.store.list_characters("Bo").await.unwrap()[0].id;
    ari.pushed();
    // Someone out of sight looks the same as nobody.
    for id in [0, far.id, near.id + 2, bo_id, 0x8000_0000, u32::MAX] {
        server.wait(10);
        let received = use_object(&mut ari, id).await;
        assert_eq!(done(&received), WeenieError::None, "0x{id:X}");
        assert_eq!(received.len(), 1, "0x{id:X}");
    }
    assert_eq!(bo.pushed(), []);
    let short = ari.send(game_action(USE, &[1, 2, 3])).await;
    assert_eq!(done(&short), WeenieError::None);
}

#[tokio::test]
async fn nobody_can_make_an_npc_talk_all_the_time() {
    let npc = npc(3.0);
    let server = server(std::slice::from_ref(&npc));
    let (mut ari, _) = enter(&server, "Ari").await;
    let mut answers = Vec::new();
    for _ in 0..20 {
        let received = use_object(&mut ari, npc.id).await;
        answers.push((done(&received), told(&received).len()));
    }
    let spoke = answers.iter().filter(|(_, told)| *told == 1).count();
    assert_eq!(spoke, 5);
    assert_eq!(answers[4], (WeenieError::None, 1));
    assert!(
        answers[5..]
            .iter()
            .all(|a| *a == (WeenieError::YoureTooBusy, 0))
    );
    server.wait(1);
    assert_eq!(told(&use_object(&mut ari, npc.id).await).len(), 1);
}

#[tokio::test]
async fn examining_an_npc_shows_what_it_is() {
    let near = npc(80.0);
    let far = NpcRecord {
        id: near.id + 1,
        cell: 0x0101_0001,
        x: 1.0,
        y: 1.0,
        ..near.clone()
    };
    let server = server(&[near.clone(), far.clone()]);
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = ari.send(game_action(EXAMINE, &words(&[near.id]))).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    assert_eq!(info.object_id, ObjectId(near.id));
    // What most players of retail saw about 69 NPCs, apart from their clothes.
    assert!(!info.success);
    assert_eq!(info.flags, 0x1 | 0x8 | 0x100);
    let ints = info.int_properties.unwrap().table;
    let expected = [
        (PropertyInt::CreatureType, CreatureType::Human as i32),
        (PropertyInt::Level, 10),
        (PropertyInt::Gender, 2),
        (PropertyInt::HeritageGroup, 1),
        (PropertyInt::PlayerKillerStatus, 0x10),
    ];
    assert_eq!(ints, expected.into_iter().collect());
    let strings = info.string_properties.unwrap().table;
    assert_eq!(strings[&PropertyString::Template], near.template);
    let creature = info.creature_profile.unwrap();
    let health = [creature.flags, creature.health, creature.health_max];
    assert_eq!(health, [0, near.health, near.health]);

    let received = ari.send(game_action(EXAMINE, &words(&[far.id]))).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    assert_eq!((info.success, info.flags), (false, 0), "out of sight");
}

/// Everything that names a player has to treat an NPC like nobody at all.
#[tokio::test]
async fn npcs_are_not_players() {
    const ANYONE: u32 = 0x7EDE_EFFF; // No NPC has this ID.
    let by_id = |id: u32| {
        let text = string_bytes("Hi");
        vec![
            (
                GameAction::CommunicationTalkDirect,
                [text, words(&[id])].concat(),
            ),
            (GameAction::FellowshipRecruit, words(&[id])),
            (GameAction::FellowshipDismiss, words(&[id])),
            (GameAction::FellowshipAssignNewLeader, words(&[id])),
            (GameAction::AllegianceSwearAllegiance, words(&[id])),
            (GameAction::AllegianceBreakAllegiance, words(&[id])),
            (GameAction::SocialRemoveFriend, words(&[id])),
            (
                GameAction::CommunicationModifyCharacterSquelch,
                [words(&[1, id]), string_bytes(""), words(&[1])].concat(),
            ),
        ]
    };
    let by_name = |name: &str| {
        let text = string_bytes("Hi");
        let name = string_bytes(name);
        vec![
            (
                GameAction::CommunicationTalkDirectByName,
                [text, name.clone()].concat(),
            ),
            (GameAction::SocialAddFriend, name.clone()),
            (GameAction::AllegianceAllegianceInfoRequest, name.clone()),
            (
                GameAction::CommunicationModifyCharacterSquelch,
                [words(&[1, 0]), name.clone(), words(&[1])].concat(),
            ),
            (
                GameAction::CommunicationModifyAccountSquelch,
                [words(&[1]), name].concat(),
            ),
        ]
    };
    // The same server and player for each, so that the answers can be compared.
    async fn answer(npc: &NpcRecord, action: u32, data: &[u8]) -> Vec<Received> {
        let server = server(std::slice::from_ref(npc));
        let (mut player, received) = enter(&server, "Ari").await;
        assert_eq!(ids(&appeared(&received)), [npc.id]);
        let create = [string_bytes("Fellows"), words(&[1])].concat();
        player.send(game_action(0xA2, &create)).await;
        player.pushed();
        let mut received = player.send(game_action(action, data)).await;
        received.extend(player.pushed());
        received
    }
    let npc = npc(3.0);
    // As long as the NPC's, so that messages with it only differ there.
    let nobody = "Nobody at all...";
    assert_eq!(nobody.len(), npc.name.len());
    let actions = by_id(npc.id).into_iter().zip(by_id(ANYONE));
    let named = by_name(&npc.name).into_iter().zip(by_name(nobody));
    for ((action, to_npc), (_, to_nobody)) in actions.chain(named) {
        let name = format!("{action:?}");
        let opcode = action as u32;
        let with_npc = answer(&npc, opcode, &to_npc).await;
        let mut with_nobody = answer(&npc, opcode, &to_nobody).await;
        for (_, payload) in &mut with_nobody {
            let text = String::from_utf8_lossy(payload).contains(nobody);
            if text {
                let at = payload
                    .windows(nobody.len())
                    .position(|w| w == nobody.as_bytes());
                payload[at.unwrap()..][..nobody.len()].copy_from_slice(npc.name.as_bytes());
            }
        }
        assert_eq!(with_npc, with_nobody, "{name}");
        assert_eq!(told(&with_npc), [], "{name}");
    }
}

#[tokio::test]
async fn npcs_that_make_no_sense_are_left_out() {
    let good = npc(3.0);
    let bad = NpcRecord {
        id: good.id + 1,
        cell: 0,
        ..good.clone()
    };
    let server = server(&[bad.clone(), good.clone()]);
    let (player, received) = enter(&server, "Ari").await;
    assert_eq!(ids(&appeared(&received)), [good.id]);
    let line = format!("UNUSABLE_NPC 0x{:08X}", bad.id);
    assert_eq!(player.log().matches(&line).count(), 1);
    let (second, _) = enter(&server, "Bo").await;
    assert!(
        !second.log().contains("UNUSABLE_NPC"),
        "they're loaded once"
    );
}

#[tokio::test]
async fn players_can_enter_while_the_npcs_cannot_be_loaded() {
    let npc = npc(3.0);
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(vec![npc.clone()]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    store.failing_npcs.store(true, Ordering::Relaxed);
    let (mut ari, received) = enter(&server, "Ari").await;
    assert!(entered(&received));
    assert_eq!(appeared(&received).len(), 0);
    assert!(ari.log().contains("STORE_ERROR npcs"));

    // The next one to enter tries again, and then everyone sees them.
    store.failing_npcs.store(false, Ordering::Relaxed);
    let (_bo, received) = enter(&server, "Bo").await;
    assert_eq!(ids(&appeared(&received)), [npc.id]);
    assert_eq!(ids(&appeared(&ari.pushed())), [npc.id]);
}

/// Someone far from where others enter doesn't hear of that, and stands still.
#[tokio::test]
async fn npcs_that_load_late_appear_to_everyone() {
    let npc = NpcRecord {
        cell: 0xF1EE_000D, // Four landblocks east
        x: 40.0,
        ..npc(0.0)
    };
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(vec![npc.clone()]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    store.failing_npcs.store(true, Ordering::Relaxed);
    let (mut ari, _) = enter(&server, "Ari").await;
    let received = run(&mut ari, &server, 0.0, 700.0).await;
    assert_eq!(appeared(&received).len(), 0);
    ari.pushed();

    store.failing_npcs.store(false, Ordering::Relaxed);
    enter(&server, "Bo").await;
    assert_eq!(ids(&appeared(&ari.pushed())), [npc.id]);
    enter(&server, "Cy").await;
    assert_eq!(ari.pushed(), [], "only once");
}

/// Characters stay in the world for 5 seconds while they log off.
#[tokio::test]
async fn npcs_do_nothing_for_someone_who_is_logging_off() {
    let npc = npc(3.0);
    let server = server(std::slice::from_ref(&npc));
    let (mut ari, _) = enter(&server, "Ari").await;
    let me = server.store.list_characters("Ari").await.unwrap()[0].id;
    ari.start_log_off().await;
    ari.pushed();
    assert_eq!(use_object(&mut ari, npc.id).await, []);
    let examine = game_action(EXAMINE, &words(&[npc.id]));
    assert_eq!(ari.send(examine).await, []);

    server.wait(5);
    server.world.expire(server.now() as f64);
    ari.pushed();
    assert_eq!(use_object(&mut ari, npc.id).await, [], "nobody is there");
    // That didn't use up anything, and the NPC is new to the client again.
    let received = ari.enter(me).await;
    assert_eq!(ids(&appeared(&received)), [npc.id]);
    let received = use_object(&mut ari, npc.id).await;
    assert_eq!(told(&received).len(), 1);
}
