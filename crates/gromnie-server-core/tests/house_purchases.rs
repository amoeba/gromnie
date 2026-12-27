//! Integration tests for buying a house. What the messages are compared with is from
//! a purchase in the retail captures of January 2017: a cottage with the same price.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{GameAction, GameEvent};
use common::allegiance::{events, texts, words};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::temporary;
use gromnie_server_core::items::Position;
use gromnie_server_core::store::MemoryStore;

const BUY_HOUSE: u32 = GameAction::HouseBuyHouse as u32;
const HOUSE_DATA: u32 = GameEvent::HouseHouseData as u32;

/// The crystal of the cottage in the north of Evensong Settlement, and a place in
/// front of its door.
const CRYSTAL: u32 = 0x7B2B_30A5;
const FRONT: &str = "2998075423 86 150 116 1 0";

const PYREAL: u32 = 273;
const WRIT: u32 = 11710;
const IRON_HEART: u32 = 3672;

/// What a buyer pays with: a full price in stacks of 25,000 pyreals.
fn price() -> Vec<(u32, u32)> {
    let coins = std::iter::repeat_n((PYREAL, 25_000), 12);
    coins.chain([(WRIT, 1), (IRON_HEART, 1)]).collect()
}

/// Enter the world in front of the cottage, with these items. Returns their IDs too.
async fn enter(
    server: &Server,
    store: &FlakyStore,
    name: &str,
    items: &[(u32, u32)],
) -> (Player, Vec<u32>) {
    let id = server.add(name, name).await;
    let stats = CharacterStats {
        level: 20,
        total_experience: 1, // Not a new one, who gets a level
        ..CharacterStats::new()
    };
    server.store.save_stats(id, &stats).await.unwrap();
    let place = Position::from_text(FRONT).unwrap();
    server.store.save_played(id, 0, Some(place)).await.unwrap();
    let mut ids = Vec::new();
    for (class, amount) in items {
        ids.push(store.give(name, *class, *amount).await);
    }
    let mut player = server.log_in(name).await;
    player.enter(id).await;
    (player, ids)
}

#[tokio::test]
async fn a_player_buys_a_cottage() {
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_fixtures(temporary());
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let (mut ari, items) = enter(&server, &store, "Ari", &price()).await;
    let count = u32::try_from(items.len()).unwrap();
    let request = [&[1, BUY_HOUSE, CRYSTAL, count], &items[..]].concat();
    let received = ari.send(message(0xF7B1, &words(&request))).await;
    let said = texts(&received);
    let congratulations = "Congratulations!  You now own this dwelling.";
    assert!(said.iter().any(|it| it == congratulations), "{said:?}");
    assert_eq!(events(&received, HOUSE_DATA).len(), 1);
    let left = server.store.list_items(store.find("Ari").await).await;
    assert!(left.unwrap().is_empty(), "the price has to be paid");
}
