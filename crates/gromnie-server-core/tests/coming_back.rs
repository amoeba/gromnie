//! Integration tests for coming back to where a character left the world.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::future::Future;
use std::io::Cursor;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use asheron_rs::enums::GameAction;
use asheron_rs::messages::s2c::{EffectsPlayerTeleport, MovementPositionEvent};
use asheron_rs::readers::ACDataType;
use common::allegiance::words;
use common::*;
use gromnie_server_core::portals::temporary;
use gromnie_server_core::store::MemoryStore;

const AUTONOMOUS_POSITION: u32 = GameAction::MovementAutonomousPosition as u32;
const JUMP: u32 = GameAction::MovementJump as u32;
/// This one takes no time.
const RECALL: u32 = GameAction::CharacterTeleToMarketplace as u32;
const USE: u32 = GameAction::InventoryUseEvent as u32;
const TELEPORT: u32 = 0xF751;
const POSITION: u32 = 0xF748;
const DISCONNECT: u32 = 0x8000;
const KEEP_ALIVE: u32 = 0x4000;

const HOLTBURG: u32 = 0xA9B4_0019;
/// Where new characters arrive.
const START: [f32; 3] = [84.0, 7.1, 94.005];

fn read<T: ACDataType>(payload: &[u8]) -> T {
    T::read(&mut Cursor::new(payload)).unwrap()
}

/// Where the client is told that its character is: the cell, the place in it, and
/// the W and Z of which way it faces.
fn place(received: &[Received]) -> (u32, [f32; 3], [f32; 2]) {
    let last = received.iter().rfind(|(opcode, _)| *opcode == POSITION);
    let event: MovementPositionEvent = read(&last.expect("no position").1);
    let frame = event.position.origin;
    let at = frame.location;
    let turn = [event.position.w_quat, event.position.z_quat];
    (
        frame.landcell.0,
        [at.x, at.y, at.z],
        turn.map(Option::unwrap_or_default),
    )
}

struct Traveler<'a> {
    server: &'a Server,
    player: Player,
    sequence: u32,
    teleport: u16,
}

impl<'a> Traveler<'a> {
    async fn enter(server: &'a Server, id: u32) -> (Self, Vec<Received>) {
        let mut player = server.log_in("one").await;
        let received = player.enter(id).await;
        let traveler = Self {
            server,
            player,
            sequence: 0,
            teleport: 0,
        };
        (traveler, received)
    }

    async fn act(&mut self, opcode: u32, data: &[u8]) -> Vec<Received> {
        self.sequence += 1;
        let head = words(&[self.sequence, opcode]);
        let received = self.player.send(message(0xF7B1, &[&head, data].concat()));
        let received = received.await;
        if let Some((_, payload)) = received.iter().find(|(opcode, _)| *opcode == TELEPORT) {
            self.teleport = read::<EffectsPlayerTeleport>(payload).object_teleport_sequence;
        }
        received
    }

    /// A place this far east of where players start, facing east.
    fn position(&self, east: f32, up: f32) -> Vec<u8> {
        let mut data = words(&[HOLTBURG]);
        let [x, y, z] = START;
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let frame = [x + east, y, z + up, half, 0.0, 0.0, -half];
        data.extend(frame.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1, 0, self.teleport, 0];
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        data
    }

    async fn go(&mut self, east: f32, up: f32, airborne: bool) {
        self.server.wait(1);
        let mut data = self.position(east, up);
        data.extend([u8::from(!airborne), 0, 0, 0]);
        self.act(AUTONOMOUS_POSITION, &data).await;
    }

    async fn jump(&mut self, east: f32) {
        let jump = [1.0f32, 0.0, 3.0, 5.0];
        let mut data: Vec<u8> = jump.into_iter().flat_map(f32::to_le_bytes).collect();
        data.extend(self.position(east, 0.0));
        self.act(JUMP, &data).await;
    }

    async fn disconnect(mut self) {
        self.player.send(packet(DISCONNECT, &[])).await;
        // Nobody can enter the world too often, and characters take a moment to
        // leave it.
        self.server.wait(10);
        self.server.world.expire(self.server.now());
    }
}

/// `east` of the start, facing east.
fn is_at(received: &[Received], east: f32) {
    let (cell, [x, y, z], [w, turn]) = place(received);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    assert_eq!(
        (cell, [x, y, z]),
        (HOLTBURG, [START[0] + east, START[1], START[2]])
    );
    assert!(
        (w - half).abs() < 1e-6 && (turn + half).abs() < 1e-6,
        "{w} {turn}"
    );
}

#[tokio::test]
async fn a_character_comes_back_where_it_logged_off() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let (mut ari, received) = Traveler::enter(&server, id).await;
    assert_eq!(place(&received).1, START, "a new one is in its town");
    ari.go(5.0, 0.0, false).await;
    ari.player.log_off().await;
    let received = ari.player.enter(id).await;
    is_at(&received, 5.0);

    // Its town is still where it's recalled to.
    ari.sequence = 0;
    let received = ari.act(RECALL, &[]).await;
    assert_eq!(place(&received).1, START);
}

#[tokio::test]
async fn losing_the_connection_in_the_air_brings_it_back_to_the_ground() {
    for jumps in [true, false] {
        let server = Server::new();
        let id = server.add("one", "Ari").await;
        let (mut ari, _) = Traveler::enter(&server, id).await;
        ari.go(5.0, 0.0, false).await;
        // Or it walked off a wall.
        if jumps {
            ari.jump(5.0).await;
        }
        ari.go(7.0, 2.0, true).await;
        ari.disconnect().await;
        let (_, received) = Traveler::enter(&server, id).await;
        is_at(&received, 5.0);
    }
}

#[tokio::test]
async fn a_crash_costs_five_minutes_at_most() {
    let store = Arc::new(MemoryStore::new());
    let server = Server::with_store(store.clone());
    let id = server.add("one", "Ari").await;
    let (mut ari, _) = Traveler::enter(&server, id).await;
    ari.go(5.0, 0.0, false).await;
    server.wait(300);
    ari.player.send(packet(KEEP_ALIVE, &[0; 4])).await;
    ari.go(6.0, 0.0, false).await;

    let restarted = Server::with_store(store);
    let (_, received) = Traveler::enter(&restarted, id).await;
    is_at(&received, 5.0);
}

#[tokio::test]
async fn logging_in_again_takes_over_the_character_where_it_is() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let (mut old, _) = Traveler::enter(&server, id).await;
    old.go(5.0, 0.0, false).await;
    let (_, received) = Traveler::enter(&server, id).await;
    is_at(&received, 5.0);
}

/// The old connection can go on until the new one is in the world.
#[tokio::test]
async fn moving_while_another_connection_logs_in_counts() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let id = server.add("one", "Ari").await;
    let (mut old, _) = Traveler::enter(&server, id).await;
    old.go(5.0, 0.0, false).await;
    let mut new = server.log_in("one").await;
    store.hanging.store(true, Ordering::Relaxed);
    let mut entering = pin!(new.enter(id));
    let mut context = Context::from_waker(Waker::noop());
    assert!(entering.as_mut().poll(&mut context).is_pending());
    old.go(6.0, 0.0, false).await;
    store.hanging.store(false, Ordering::Relaxed);
    is_at(&entering.await, 6.0);
}

#[tokio::test]
async fn a_character_comes_back_to_the_cave_that_a_portal_took_it_to() {
    let [cave, ..] = temporary();
    let near = gromnie_server_core::portals::PortalRecord {
        cell: HOLTBURG,
        x: START[0] + 4.0,
        y: START[1],
        z: START[2],
        ..cave.clone()
    };
    let store = MemoryStore::new().with_portals(vec![near]);
    let server = Server::with_store(Arc::new(store));
    let id = server.add("one", "Ari").await;
    let (mut ari, _) = Traveler::enter(&server, id).await;
    // Even if the client never said that it got there.
    ari.act(USE, &words(&[cave.id])).await;
    let received = ari.player.wake().await;
    let there = place(&received);
    assert_eq!(there.0, cave.to_cell);
    ari.disconnect().await;
    let (_, received) = Traveler::enter(&server, id).await;
    assert_eq!(place(&received), there);
}

#[tokio::test]
async fn a_place_that_could_not_be_stored_is_not_forgotten() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let id = server.add("one", "Ari").await;
    let (mut ari, _) = Traveler::enter(&server, id).await;
    ari.go(5.0, 0.0, false).await;
    store.failing.store(true, Ordering::Relaxed);
    ari.disconnect().await;
    store.failing.store(false, Ordering::Relaxed);
    let (_, received) = Traveler::enter(&server, id).await;
    is_at(&received, 5.0);
}
