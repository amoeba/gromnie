//! Integration tests for places with so many fixtures that a client gets them bit by bit.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::items::Position;
use gromnie_server_core::store::{MemoryStore, Played};

/// How many come at once, and how long until there are more.
const AT_ONCE: usize = 45;
const PAUSE: f64 = 0.1;
const FIRST_SIGN: u32 = 0x7B2B_3000;

/// A place in the landblock of Evensong Settlement, `x` meters from its western edge.
fn place(x: f32) -> Position {
    let cell = 0xB2B3_0001 + (x / 24.0) as u32 * 8;
    Position::from_text(&format!("{cell} {x} 10 116 1 0")).unwrap()
}

/// A server with this many signs in a row to the east, 1 m apart. Those with a lower ID
/// are further away.
fn with_signs(count: u32) -> Server {
    let fixtures = temporary();
    let sign = fixtures.iter().find(|it| it.class == 12601).unwrap();
    let signs = (0..count).map(|i| {
        let x = 10.0 + (count - i) as f32;
        FixtureRecord {
            id: FIRST_SIGN + i,
            cell: 0xB2B3_0001 + (x / 24.0) as u32 * 8,
            x,
            y: 10.0,
            ..sign.clone()
        }
    });
    let store = MemoryStore::new().with_fixtures(signs.collect());
    Server::with_store(Arc::new(store))
}

async fn enter(server: &Server, name: &str, x: f32) -> (Player, u32, Vec<Received>) {
    let id = server.add(name, name).await;
    let progress = Played {
        place: Some(place(x)),
        ..Played::default()
    };
    server.store.save_played(id, progress).await.unwrap();
    let mut player = server.log_in(name).await;
    let received = player.enter(id).await;
    (player, id, received)
}

/// The IDs of the objects that the client is told about.
fn created(received: &[Received]) -> Vec<u32> {
    let created = received.iter().filter(|(kind, _)| *kind == CREATE_OBJECT);
    created
        .map(|(_, data)| u32::from_le_bytes(data[..4].try_into().unwrap()))
        .collect()
}

fn signs(received: &[Received]) -> Vec<u32> {
    let mut signs = created(received);
    signs.retain(|id| (FIRST_SIGN..FIRST_SIGN + 1000).contains(id));
    signs
}

#[tokio::test]
async fn the_nearest_fixtures_come_first_and_the_others_a_bit_later() {
    let server = with_signs(100);
    let (mut ari, _, received) = enter(&server, "Ari", 10.0).await;
    let nearest: Vec<u32> = (0..100).rev().map(|i| FIRST_SIGN + i).collect();
    assert_eq!(signs(&received), nearest[..AT_ONCE]);
    let pause = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((pause - PAUSE).abs() < 1e-3, "{pause}");
    // Not even if something else happens in the meantime.
    assert!(signs(&ari.woken().await).is_empty());
    assert_eq!(signs(&ari.wake().await), nearest[AT_ONCE..2 * AT_ONCE]);
    assert_eq!(signs(&ari.wake().await), nearest[2 * AT_ONCE..]);
    assert_eq!(ari.conn.wakes_in(), None);
    assert!(signs(&ari.woken().await).is_empty());
}

#[tokio::test]
async fn players_do_not_wait_for_fixtures() {
    let server = with_signs(200);
    let (mut ari, ari_id, _) = enter(&server, "Ari", 10.0).await;
    let (mut bo, bo_id, received) = enter(&server, "Bo", 12.0).await;
    assert_eq!(signs(&received).len(), AT_ONCE);
    assert!(created(&received).contains(&ari_id));
    // It's still the same moment, so there are no more signs.
    let received = ari.pushed();
    assert!(created(&received).contains(&bo_id));
    assert!(signs(&received).is_empty());
    // Each has their own.
    assert_eq!(signs(&bo.wake().await).len(), AT_ONCE);
    assert_eq!(signs(&ari.woken().await).len(), AT_ONCE);
}

#[tokio::test]
async fn nobody_waits_longer_if_the_clock_is_set_back() {
    let server = with_signs(60);
    let (mut ari, _, _) = enter(&server, "Ari", 10.0).await;
    server.set_back(3600);
    assert_eq!(ari.conn.wakes_in(), Some(Duration::ZERO));
    assert_eq!(signs(&ari.woken().await).len(), 60 - AT_ONCE);
    assert_eq!(ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn a_connection_that_lost_its_character_waits_for_nothing() {
    let server = with_signs(100);
    let (mut old, id, _) = enter(&server, "Ari", 10.0).await;
    let mut new = server.log_in("Ari").await;
    assert_eq!(signs(&new.enter(id).await).len(), AT_ONCE);
    assert!(signs(&old.wake().await).is_empty());
    assert_eq!(old.conn.wakes_in(), None);
    assert_eq!(signs(&new.woken().await).len(), AT_ONCE);
}
