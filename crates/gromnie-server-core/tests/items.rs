//! Integration tests for the items that characters carry.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{ContainerProperties, ItemType, PropertyInt};
use asheron_rs::gameevents::LoginPlayerDescription;
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{ObjectId, PackedDWORD};
use common::*;
use gromnie_server_core::items::{GiveItem, ItemRecord, MAX_PACK_ITEMS, Stack};
use gromnie_server_core::store::Store;

/// The first item ID, which is where ACE's range for them starts.
const FIRST_ITEM: u32 = 0x8000_0000;
const PLAYER_DESCRIPTION: u32 = 0x13;

// Class IDs
const APPLE: u32 = 258;
const BREAD: u32 = 259;
const PYREAL: u32 = 273;

/// A server with a store that tests can put items in.
fn server() -> (Server, Arc<FlakyStore>) {
    let store = Arc::new(FlakyStore::default());
    (Server::with_store(store.clone()), store)
}

async fn give(store: &FlakyStore, character: &str, class: u32, amount: u32) -> u32 {
    let mut found = store.inner.item_definitions(&[class]).await.unwrap();
    let item = Stack::new(found.remove(0), amount).unwrap();
    match store.inner.give_item(character, item).unwrap() {
        GiveItem::Given(id) => id,
        other => panic!("couldn't give it: {other:?}"),
    }
}

/// Log in and enter the world. Returns what the server sent for that.
async fn enter(server: &Server, account: &str, id: u32) -> Vec<Received> {
    let mut player = server.log_in(account).await;
    player.enter(id).await
}

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64);
    value
}

fn description(received: &[Received]) -> LoginPlayerDescription {
    let mut events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let is_description = |payload: &[u8]| payload[8..12] == PLAYER_DESCRIPTION.to_le_bytes();
    let (_, payload) = events.find(|(_, payload)| is_description(payload)).unwrap();
    read(&payload[12..])
}

fn number(description: &LoginPlayerDescription, property: PropertyInt) -> i32 {
    let numbers = description.base_qualities.int_properties.as_ref().unwrap();
    numbers.table[&property]
}

fn burden(description: &LoginPlayerDescription) -> i32 {
    number(description, PropertyInt::EncumbranceVal)
}

fn coins(description: &LoginPlayerDescription) -> i32 {
    number(description, PropertyInt::CoinValue)
}

/// The IDs in the player's own list of what they have.
fn listed(description: &LoginPlayerDescription) -> Vec<u32> {
    let items = description.content_profile.list.iter();
    items
        .inspect(|item| assert_eq!(item.container_type, ContainerProperties::None))
        .map(|item| item.object_id.0)
        .collect()
}

/// The objects that the client was told about, without the player.
fn objects(received: &[Received]) -> Vec<ItemCreateObject> {
    let objects = received.iter().filter(|(op, _)| *op == CREATE_OBJECT);
    let mut objects: Vec<ItemCreateObject> = objects.map(|(_, object)| read(object)).collect();
    let player = objects.remove(0); // The client needs the player first
    assert_eq!(player.weenie_description.type_, ItemType::CREATURE);
    let capacity = player.weenie_description.items_capacity;
    assert_eq!(capacity, Some(MAX_PACK_ITEMS));
    objects
}

#[tokio::test]
async fn a_player_sees_their_items_when_they_enter_the_world() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    let apples = give(&store, "Ari", APPLE, 3).await;
    let pyreals = give(&store, "ari", PYREAL, 25_000).await;
    let more = give(&store, "Ari", PYREAL, 5).await;
    let all = [apples, pyreals, more];
    assert_eq!(all, [FIRST_ITEM, FIRST_ITEM + 1, FIRST_ITEM + 2]);

    let received = enter(&server, "alice", ari).await;
    let description = description(&received);
    assert_eq!(listed(&description), all);
    assert_eq!(burden(&description), 150);
    assert_eq!(coins(&description), 25_005);

    let objects = objects(&received);
    let ids: Vec<u32> = objects.iter().map(|object| object.object_id.0).collect();
    assert_eq!(ids, all);
    for object in &objects {
        let owner = object.weenie_description.container_id;
        assert_eq!(owner, Some(ObjectId(ari)));
        assert_eq!(object.physics_description.position, None);
    }
    let apples = &objects[0].weenie_description;
    assert_eq!(apples.name, "Apple");
    assert_eq!(apples.weenie_class_id, PackedDWORD(APPLE));
    assert_eq!(apples.stack_size, Some(3));
    assert_eq!(apples.max_stack_size, Some(100));
    assert_eq!(apples.value, Some(21));
    assert_eq!(apples.burden, Some(150));
}

#[tokio::test]
async fn nobody_else_sees_what_a_player_carries() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    let bo = server.add("bob", "Bo").await;
    give(&store, "Ari", APPLE, 1).await;
    let mut alice = server.log_in("alice").await;
    alice.enter(ari).await;

    let received = enter(&server, "bob", bo).await;
    assert_eq!(listed(&description(&received)), []);
    assert_eq!(burden(&description(&received)), 0);
    assert_eq!(coins(&description(&received)), 0);
    let objects = objects(&received);
    let ids: Vec<u32> = objects.iter().map(|object| object.object_id.0).collect();
    assert_eq!(ids, [ari], "only Ari, not the apple");
}

#[tokio::test]
async fn a_full_pack_arrives_completely() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    let mut given = Vec::new();
    for _ in 0..MAX_PACK_ITEMS {
        given.push(give(&store, "Ari", BREAD, 1).await);
    }
    let received = enter(&server, "alice", ari).await;
    assert_eq!(listed(&description(&received)), given);
    assert_eq!(objects(&received).len(), given.len());
}

#[tokio::test]
async fn nobody_enters_without_their_items() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    give(&store, "Ari", APPLE, 1).await;
    let mut alice = server.log_in("alice").await;
    store.failing_items.store(true, Ordering::Relaxed);
    let received = alice.enter(ari).await;
    assert!(!entered(&received));
    assert!(opcodes(&received).contains(&CHARACTER_ERROR));

    store.failing_items.store(false, Ordering::Relaxed);
    assert_eq!(objects(&alice.enter(ari).await).len(), 1);
}

/// Players keep what the server can't describe, and see it again once it can.
#[tokio::test]
async fn an_item_without_a_definition_is_left_out_but_not_lost() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    let apple = give(&store, "Ari", APPLE, 1).await;
    let bread = give(&store, "Ari", BREAD, 1).await;
    store.missing_definitions.lock().unwrap().push(APPLE);

    let mut player = server.log_in("alice").await;
    let received = player.enter(ari).await;
    assert_eq!(listed(&description(&received)), [bread]);
    assert_eq!(burden(&description(&received)), 35);
    assert_eq!(objects(&received).len(), 1);
    assert_eq!(player.log().matches("UNKNOWN_ITEM").count(), 1);
    drop(player);

    store.missing_definitions.lock().unwrap().clear();
    server.wait(60);
    let received = enter(&server, "alice", ari).await;
    assert_eq!(listed(&description(&received)), [apple, bread]);
}

/// Definitions can change, and the operator can write to the database.
#[tokio::test]
async fn stacks_that_are_too_large_are_shown_if_the_client_can_be_told() {
    let (server, store) = server();
    let ari = server.add("alice", "Ari").await;
    let stray = |id, amount| ItemRecord {
        id: FIRST_ITEM + id,
        class: APPLE,
        amount,
        container: 0,
        place: 0,
        uses: None,
        own: None,
    };
    *store.stray_items.lock().unwrap() = vec![stray(0, 60_000), stray(1, 0x1_0000)];

    let mut player = server.log_in("alice").await;
    let received = player.enter(ari).await;
    assert_eq!(listed(&description(&received)), [FIRST_ITEM]);
    let apples = &objects(&received)[0].weenie_description;
    assert_eq!(apples.stack_size, Some(60_000));
    assert_eq!(apples.burden, Some(u16::MAX), "it has no room for more");
    assert_eq!(player.log().matches("UNKNOWN_ITEM").count(), 1);
}
