//! Integration tests for where new characters start.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{GameAction, S2CMessage};
use common::looks::*;
use common::*;
use gromnie_server_core::store::CharacterKey;

const POSITION: u32 = S2CMessage::MovementPositionEvent as u32;
const RECALL_TO_LIFESTONE: u32 = GameAction::CharacterTeleToLifestone as u32;

/// Where retail servers put new characters, from captures of January 2017: the
/// cell, the place in it, and the W and Z of the rotation.
const TOWNS: [(u32, [f32; 5]); 5] = [
    // Holtburg
    (0xA9B4_0019, [84.0, 7.1, 94.005, 0.9969173, -0.07845909]),
    // Shoushi
    (0xDA55_001D, [84.8, 99.0, 20.005, 1.0, 0.0]),
    // Yaraq
    (
        0x7D64_000D,
        [31.9, 104.6, 11.946667, 0.57714516, -0.81664157],
    ),
    // Sanamar
    (0x33D9_0008, [7.8, 185.733, 52.005, 0.0, -1.0]),
    // The lair of the Olthoi
    (
        0xE6D3_001E,
        [90.35706, 130.16484, 227.17853, -0.735414, -0.6776181],
    ),
];

fn assert_at((cell, place): (u32, [f32; 5]), town: usize) {
    let (expected_cell, expected) = TOWNS[town];
    assert_eq!(cell, expected_cell, "town {town}");
    for (is, should) in place.into_iter().zip(expected) {
        assert!((is - should).abs() < 1e-4, "town {town}: {place:?}");
    }
}

/// Read a cell, an origin and a rotation.
fn place(data: &[u8]) -> (u32, [f32; 5]) {
    let word = |i: usize| data[i * 4..][..4].try_into().unwrap();
    let number = |i| f32::from_le_bytes(word(i));
    (u32::from_le_bytes(word(0)), [1, 2, 3, 4, 7].map(number))
}

/// Where the client is told that its own character is, from the last position.
fn told(received: &[Received], id: u32) -> (u32, [f32; 5]) {
    let positions = received.iter().filter(|(opcode, _)| *opcode == POSITION);
    let mut own = positions.filter(|(_, payload)| payload[..4] == id.to_le_bytes());
    place(&own.next_back().expect("a position").1[8..])
}

async fn create(server: &Server, name: &str, town: u32) -> Vec<Received> {
    let mut player = server.log_in(name).await;
    let choice = Choice { town, ..CHOICE };
    player.send(choice.message(name, name)).await
}

async fn find(server: &Server, name: &str) -> u32 {
    let found = server.store.find_character(CharacterKey::Name(name)).await;
    found.unwrap().unwrap().id
}

#[tokio::test]
async fn new_characters_start_in_the_town_that_they_chose() {
    for (town, _) in TOWNS.iter().enumerate() {
        let server = Server::new();
        let created = create(&server, "Ari", town as u32).await;
        assert_eq!(opcodes(&created), [CHAR_GEN_RESPONSE, CHARACTER_LIST]);
        let id = find(&server, "Ari").await;
        let mut player = server.log_in("Ari").await;
        let received = player.enter(id).await;
        assert_at(told(&received, id), town);

        let position = object(&received, id).unwrap().physics_description.position;
        let position = position.unwrap();
        assert_eq!(position.landcell.0, TOWNS[town].0);

        // Recalls go there too.
        let received = player.send(game_action(RECALL_TO_LIFESTONE, &[])).await;
        assert_at(told(&received, id), town);

        // And it's still there after logging in again.
        drop(player);
        let received = server.log_in("Ari").await.enter(id).await;
        assert_at(told(&received, id), town);
    }
}

#[tokio::test]
async fn nobody_starts_in_a_town_that_does_not_exist() {
    let server = Server::new();
    for town in [5, 0x8000_0000, u32::MAX] {
        let refused = create(&server, "Ari", town).await;
        assert_eq!(only(&refused, CHAR_GEN_RESPONSE), CORRUPT.to_le_bytes());
        assert_eq!(opcodes(&refused), [CHAR_GEN_RESPONSE]);
    }
    // The name is still free.
    let created = create(&server, "Ari", 1).await;
    assert_eq!(opcodes(&created), [CHAR_GEN_RESPONSE, CHARACTER_LIST]);
}

#[tokio::test]
async fn players_who_start_in_different_towns_do_not_see_each_other() {
    let server = Server::new();
    let mut players = Vec::new();
    for (name, town) in [("Ari", 0), ("Bo", 1), ("Cy", 0)] {
        create(&server, name, town).await;
        let id = find(&server, name).await;
        let mut player = server.log_in(name).await;
        let received = player.enter(id).await;
        players.push((id, player, received));
    }
    let [(ari, _, _), (bo, _, _), (_, _, received)] = &players[..] else {
        unreachable!()
    };
    assert!(object(received, *ari).is_some());
    assert!(object(received, *bo).is_none());
}
