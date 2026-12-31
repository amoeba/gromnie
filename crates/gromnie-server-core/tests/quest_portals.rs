//! Integration tests for portals that only open after a quest. The error, when it comes, and
//! that the level counts first are what retail servers did in January 2017. Which stamps open
//! one is from ACE.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{GameAction, GameEvent, WeenieError};
use asheron_rs::gameevents::{CommunicationWeenieError, ItemUseDone};
use asheron_rs::messages::s2c::{EffectsPlayerTeleport, MovementPositionEvent};
use common::allegiance::{events, words};
use common::items::{action, read};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::portals::{PortalRecord, temporary};
use gromnie_server_core::store::MemoryStore;

const ERROR: u32 = GameEvent::CommunicationWeenieError as u32;
const TELEPORT: u32 = 0xF751;
const POSITION: u32 = 0xF748;
const CELL: u32 = 0xA9B4_0019;
/// Where new characters arrive.
const START: [f32; 3] = [84.0, 7.1, 94.005];
const WAIT: u32 = 60;

/// The way into the Asuger Temple, but 4 m east of where players start.
fn temple() -> PortalRecord {
    let mut all = temporary().into_iter();
    let temple = all.find(|it| it.class == 7198).unwrap();
    let [x, y, z] = START;
    PortalRecord {
        cell: CELL,
        x: x + 4.0,
        y,
        z,
        ..temple
    }
}

struct Visitor {
    server: Server,
    player: Player,
    id: u32,
    sequence: u32,
}

impl Visitor {
    async fn new(portal: PortalRecord, level: u32, times: u32) -> Self {
        let store = MemoryStore::new().with_portals(vec![portal.clone()]);
        let server = Server::with_store(Arc::new(store));
        let id = server.add("alice", "Ari").await;
        let stats = CharacterStats {
            level,
            total_experience: 1, // Not a new one, who gets a level
            ..CharacterStats::new()
        };
        server.store.save_stats(id, &stats).await.unwrap();
        for _ in 0..times {
            let store = &server.store;
            let stamp = store.count_kill(id, &portal.quest, 9, true, server.now());
            stamp.await.unwrap();
        }
        let player = server.enter("alice", id).await;
        Self {
            server,
            player,
            id,
            sequence: 0,
        }
    }

    /// Say that it's this far east of where it started, a second later.
    async fn go(&mut self, east: f32) -> Vec<Received> {
        self.server.wait(1);
        self.sequence += 1;
        let position = GameAction::MovementAutonomousPosition as u32;
        let mut data = words(&[self.sequence, position, CELL]);
        let [x, y, z] = START;
        let frame = [x + east, y, z, 1.0, 0.0, 0.0, 0.0];
        data.extend(frame.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1u16, 0, 0, 0, 1, 0];
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        self.player.send(message(0xF7B1, &data)).await
    }
}

fn errors(received: &[Received]) -> Vec<WeenieError> {
    let errors = events(received, ERROR);
    let errors = errors
        .iter()
        .map(|it| read::<CommunicationWeenieError>(it).type_);
    errors.collect()
}

fn teleports(received: &[Received]) -> bool {
    let mut teleports = received.iter().filter(|(opcode, _)| *opcode == TELEPORT);
    let teleport = teleports.next().map(|(_, it)| read(it));
    teleport.is_some_and(|_: EffectsPlayerTeleport| true)
}

#[tokio::test]
async fn touching_it_without_the_quest_says_so_once_and_moves_nobody() {
    let mut ari = Visitor::new(temple(), 20, 0).await;
    for _ in 0..2 {
        assert_eq!(errors(&ari.go(1.0).await), []);
        let received = ari.go(3.0).await;
        assert_eq!(
            errors(&received),
            [WeenieError::YouMustCompleteQuestToUsePortal]
        );
        assert!(!teleports(&received));
        assert_eq!(errors(&ari.go(3.5).await), [], "only for each new touch");
    }
}

/// The client walks there first, and the server stops it.
#[tokio::test]
async fn using_it_without_the_quest_says_so_once_and_ends_the_walk() {
    let far = PortalRecord {
        x: START[0] + 12.0,
        ..temple()
    };
    let mut ari = Visitor::new(far.clone(), 20, 0).await;
    let request = action(GameAction::InventoryUseEvent, &[far.id]);
    ari.player.send(request).await;
    ari.sequence += 1;
    let mut received = ari.go(6.0).await;
    received.extend(ari.go(10.5).await);
    received.extend(ari.go(11.9).await);
    assert_eq!(
        errors(&received),
        [
            WeenieError::YouMustCompleteQuestToUsePortal,
            WeenieError::ActionCancelled,
        ]
    );
    let done = events(&received, GameEvent::ItemUseDone as u32);
    let done: Vec<ItemUseDone> = done.iter().map(|it| read(it)).collect();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].failure_type, WeenieError::None);
    assert!(!teleports(&received));
}

#[tokio::test]
async fn the_level_counts_before_the_quest() {
    let mut ari = Visitor::new(temple(), 19, 0).await;
    let received = ari.go(3.0).await;
    let weak = WeenieError::YouAreNotPowerfulEnoughToUsePortal;
    assert_eq!(errors(&received), [weak]);
}

#[tokio::test]
async fn whoever_did_the_quest_passes() {
    let mut ari = Visitor::new(temple(), 20, 1).await;
    let received = ari.go(3.0).await;
    assert_eq!(errors(&received), []);
    assert!(teleports(&received));
}

/// The room and the place in it that the client is told.
fn place(received: &[Received]) -> (u32, [f32; 3]) {
    let last = received.iter().rfind(|(opcode, _)| *opcode == POSITION);
    let event: MovementPositionEvent = read(&last.expect("no position").1);
    let frame = event.position.origin;
    let at = frame.location;
    (frame.landcell.0, [at.x, at.y, at.z])
}

/// In the captures, players were at 0, 0 in this room up to a second after they arrived.
/// In another one, they see nothing.
#[tokio::test]
async fn the_temple_is_entered_and_left_in_the_room_that_clients_have_there() {
    let hall = (0x010B_0199, [0.0; 3]);
    let mut ari = Visitor::new(temple(), 20, 1).await;
    assert_eq!(place(&ari.go(3.0).await), hall);
    ari.player.log_off().await;
    let received = ari.player.enter(ari.id).await;
    assert_eq!(place(&received), hall, "after coming back");
}

/// As in ACE, it's for those who did the quest and can't do it again yet.
#[tokio::test]
async fn it_closes_when_the_quest_can_be_done_again() {
    let portal = PortalRecord {
        min_delta: Some(WAIT),
        max_solves: Some(0),
        ..temple()
    };
    let mut ari = Visitor::new(portal.clone(), 20, 1).await;
    assert!(teleports(&ari.go(3.0).await));

    let mut ari = Visitor::new(portal, 20, 1).await;
    ari.server.wait(WAIT.into());
    let closed = [WeenieError::YouMustCompleteQuestToUsePortal];
    assert_eq!(errors(&ari.go(3.0).await), closed);
    assert_eq!(
        ari.server
            .store
            .stamp(ari.id, &temple().quest)
            .await
            .unwrap()
            .map(|it| it.times),
        Some(1),
        "the stamp is still there"
    );
}

/// A quest that wants something twice isn't done after the first time.
#[tokio::test]
async fn it_opens_when_the_quest_was_done_often_enough() {
    let portal = PortalRecord {
        max_solves: Some(2),
        ..temple()
    };
    let mut ari = Visitor::new(portal.clone(), 20, 1).await;
    let closed = [WeenieError::YouMustCompleteQuestToUsePortal];
    assert_eq!(errors(&ari.go(3.0).await), closed);
    let mut ari = Visitor::new(portal, 20, 2).await;
    assert!(teleports(&ari.go(3.0).await));
}

/// Otherwise it would be open to everyone.
#[tokio::test]
async fn a_portal_for_an_unknown_quest_is_left_out() {
    let portal = PortalRecord {
        min_delta: None,
        max_solves: None,
        ..temple()
    };
    let mut ari = Visitor::new(portal, 20, 1).await;
    let received = ari.go(3.0).await;
    assert_eq!((errors(&received), teleports(&received)), (vec![], false));
}
