//! Integration tests for which objects players are told about in dungeons, with
//! made-up rooms.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::GameAction;
use common::allegiance::words;
use common::items::APPLE;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::Position;
use gromnie_server_core::items::placements::{self, PlacementRecord};
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::{self, NpcRecord};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::rooms::{Rooms, notice};
use gromnie_server_core::store::{MemoryStore, Played, Store};

const AUTONOMOUS_POSITION: u32 = GameAction::MovementAutonomousPosition as u32;

const BLOCK: u16 = 0x0107;
/// The rooms are in a row, 10 m apart, and each only sees the next ones.
const HALL: u16 = 0x100;
const STAIRS: u16 = 0x101;
const VAULT: u16 = 0x102;
/// It sees the outside, and the stairs.
const PORCH: u16 = 0x103;
/// It's outdoors, 10 m from the porch.
const YARD: u16 = 0x1;
/// It's outdoors too, but in the next landblock.
const FIELD: u16 = 0x39;

fn rooms() -> Rooms {
    Rooms::new([
        (HALL, false, vec![STAIRS]),
        (STAIRS, false, vec![HALL, VAULT, PORCH]),
        (VAULT, false, vec![STAIRS]),
        (PORCH, true, vec![STAIRS]),
    ])
}

fn x(room: u16) -> f32 {
    match room {
        HALL => 5.0,
        STAIRS => 15.0,
        VAULT => 25.0,
        PORCH => 15.5,
        FIELD => 180.0,
        _ => 23.0,
    }
}

/// How far from the middle of the row the objects are, so that nobody walks into
/// the portal.
const ASIDE: f32 = 8.0;

fn cell(room: u16) -> u32 {
    let block = match room {
        FIELD => BLOCK - 0x0100,
        _ => BLOCK,
    };
    u32::from(block) << 16 | u32::from(room)
}

/// A store with an object of each kind in this room.
fn furnished(room: u16) -> FlakyStore {
    let (cell, x, y, z) = (cell(room), x(room), ASIDE, 0.0);
    let [npc, ..] = npcs::temporary();
    let [mut monster, ..] = monsters::temporary();
    monster.idles.clear();
    let [_, portal, ..] = portals::temporary();
    let [_, item, ..] = placements::temporary();
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new()
        .with_npcs(vec![NpcRecord {
            cell,
            x,
            y,
            z,
            ..npc
        }])
        .with_monsters(vec![MonsterRecord {
            cell,
            x,
            y,
            z,
            home_radius: 0.0,
            ..monster
        }])
        .with_portals(vec![PortalRecord {
            cell,
            x,
            y,
            z,
            ..portal
        }])
        .with_placements(vec![PlacementRecord {
            cell,
            x,
            y,
            z,
            class: APPLE,
            min_delta: None,
            ..item
        }]);
    store
}

const ALL: [&str; 4] = ["item", "monster", "npc", "portal"];

/// The kinds of the objects that these messages are about.
fn kinds(received: &[Received], about: u32) -> Vec<String> {
    let messages = received.iter().filter(|(opcode, _)| *opcode == about);
    let kind = |payload: &[u8]| {
        let id = u32::from_le_bytes(payload[..4].try_into().unwrap());
        let kind = match id {
            _ if id == npcs::temporary()[0].id => "npc",
            _ if id == monsters::temporary()[0].id => "monster",
            _ if id == portals::temporary()[1].id => "portal",
            0x8000_0000.. => "item",
            _ => "player",
        };
        kind.to_string()
    };
    let mut kinds: Vec<String> = messages.map(|(_, payload)| kind(payload)).collect();
    kinds.sort();
    kinds
}

fn created(received: &[Received]) -> Vec<String> {
    kinds(received, CREATE_OBJECT)
}

fn deleted(received: &[Received]) -> Vec<String> {
    kinds(received, DELETE_OBJECT)
}

struct Dungeon {
    store: Arc<FlakyStore>,
    server: Server,
}

struct Visitor<'a> {
    server: &'a Server,
    player: Player,
    sequence: u32,
}

impl Dungeon {
    fn new(store: FlakyStore) -> Self {
        let store = Arc::new(store);
        let server = Server::with_store(store.clone());
        Self { store, server }
    }

    /// With an object of each kind in `room`, and the lists.
    fn furnished(room: u16) -> Self {
        let store = furnished(room);
        store.inner.set_rooms([(BLOCK, rooms())].into()).unwrap();
        Self::new(store)
    }

    /// A character that was in this room the last time.
    async fn add(&self, name: &str, room: u16) -> u32 {
        let id = self.server.add(name, name).await;
        let stats = CharacterStats {
            total_experience: 1, // Not a new one, who gets a level
            ..CharacterStats::new()
        };
        self.store.inner.save_stats(id, &stats).await.unwrap();
        let place = format!("{} {} 0 0 1 0", cell(room), x(room));
        let played = Played {
            place: Position::from_text(&place),
            ..Played::for_seconds(0)
        };
        self.store.inner.save_played(id, played).await.unwrap();
        id
    }

    async fn enter(&self, name: &str, room: u16) -> (Visitor<'_>, Vec<Received>) {
        let id = self.add(name, room).await;
        let mut player = self.server.log_in(name).await;
        let mut received = player.enter(id).await;
        received.retain(|(opcode, payload)| {
            *opcode != CREATE_OBJECT || !payload.starts_with(&id.to_le_bytes())
        });
        // Nothing is on the ground before someone is there.
        let now = self.server.now();
        let store = &*self.server.store;
        self.server.world.clear_ground(store, now).await.unwrap();
        received.extend(player.pushed());
        let visitor = Visitor {
            server: &self.server,
            player,
            sequence: 0,
        };
        (visitor, received)
    }
}

impl Visitor<'_> {
    /// Go to a room, `seconds` after the last time.
    async fn go(&mut self, seconds: u64, room: u16) -> Vec<Received> {
        self.server.wait(seconds);
        self.sequence += 1;
        let mut data = words(&[self.sequence, AUTONOMOUS_POSITION, cell(room)]);
        let frame = [x(room), 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        data.extend(frame.into_iter().flat_map(f32::to_le_bytes));
        data.extend([1, 0, 0, 0, 1, 0].into_iter().flat_map(u16::to_le_bytes));
        let mut received = self.player.send(message(0xF7B1, &data)).await;
        received.extend(self.player.pushed());
        received
    }
}

#[tokio::test]
async fn objects_are_sent_when_their_room_comes_into_view() {
    let dungeon = Dungeon::furnished(VAULT);
    let (mut ari, received) = dungeon.enter("Ari", HALL).await;
    assert_eq!(created(&received), [""; 0]);
    let received = ari.go(1, STAIRS).await;
    assert_eq!(created(&received), ALL);
    let received = ari.go(1, VAULT).await;
    assert_eq!(created(&received), [""; 0], "its client has them");
}

#[tokio::test]
async fn whoever_enters_the_world_sees_what_is_in_view() {
    let dungeon = Dungeon::furnished(VAULT);
    let (_ari, received) = dungeon.enter("Ari", STAIRS).await;
    assert_eq!(created(&received), ALL);
}

/// The client drops them on its own.
#[tokio::test]
async fn objects_are_sent_again_when_the_client_has_dropped_them() {
    let dungeon = Dungeon::furnished(VAULT);
    let (mut ari, _) = dungeon.enter("Ari", STAIRS).await;
    let mut received = ari.go(1, HALL).await;
    received.extend(ari.go(20, STAIRS).await);
    assert_eq!(created(&received), [""; 0], "it hasn't yet");
    ari.go(1, HALL).await;
    assert_eq!(created(&ari.go(21, STAIRS).await), ALL);

    let mut received = ari.go(1, HALL).await;
    // Being there for longer doesn't start it again.
    received.extend(ari.go(20, HALL).await);
    received.extend(ari.go(20, HALL).await);
    assert_eq!(created(&received), [""; 0]);
    assert_eq!(deleted(&received), [""; 0]);
    let received = ari.go(1, STAIRS).await;
    assert_eq!(created(&received), ALL);
    let received = ari.go(40, STAIRS).await;
    assert_eq!(created(&received), [""; 0], "once is enough");
}

#[tokio::test]
async fn players_see_each_other_by_their_rooms() {
    let dungeon = Dungeon::furnished(HALL);
    let (mut ari, _) = dungeon.enter("Ari", VAULT).await;
    let (mut bo, received) = dungeon.enter("Bo", STAIRS).await;
    assert_eq!(
        created(&received),
        ["item", "monster", "npc", "player", "portal"]
    );
    assert_eq!(created(&ari.player.pushed()), ["player"]);
    let moves = |received: &[Received]| kinds(received, 0xF748).len();

    // For a while, Ari's client still has Bo.
    bo.go(1, HALL).await;
    assert_eq!(moves(&ari.player.pushed()), 1);
    bo.go(40, HALL).await;
    let quiet = ari.player.pushed();
    assert_eq!((moves(&quiet), created(&quiet).len()), (0, 0));
    bo.go(1, STAIRS).await;
    assert_eq!(created(&ari.player.pushed()), ["player"]);
    drop(bo.player);
}

/// Everything in a landblock was sent before, as if there were no walls.
#[tokio::test]
async fn without_an_import_players_see_what_is_near() {
    let store = furnished(VAULT);
    assert!(notice(&store).await.unwrap().contains("import-rooms"));
    let dungeon = Dungeon::new(store);
    let (mut ari, received) = dungeon.enter("Ari", HALL).await;
    assert_eq!(created(&received), ALL);
    ari.go(40, HALL).await;
    let received = ari.go(1, STAIRS).await;
    assert_eq!(created(&received), [""; 0]);
    let imported = Dungeon::furnished(VAULT);
    assert_eq!(notice(&*imported.store).await, None);
}

#[tokio::test]
async fn outdoors_players_see_what_is_near_but_not_into_closed_rooms() {
    for (room, seen) in [(PORCH, &ALL[..]), (YARD, &ALL), (STAIRS, &[])] {
        let dungeon = Dungeon::furnished(room);
        // Someone else needed the lists.
        let (_bo, _) = dungeon.enter("Bo", VAULT).await;
        let (_ari, received) = dungeon.enter("Ari", YARD).await;
        let mut created = created(&received);
        created.retain(|kind| kind != "player");
        assert_eq!(created, seen, "{room:X}");
    }
}

/// Clients drop what's outside too, wherever that is.
#[tokio::test]
async fn whoever_comes_out_of_a_closed_room_sees_what_is_outside_again() {
    for outside in [YARD, FIELD] {
        let dungeon = Dungeon::furnished(outside);
        let (mut ari, received) = dungeon.enter("Ari", YARD).await;
        assert_eq!(created(&received), ALL, "{outside:X}");
        let mut received = ari.go(1, VAULT).await;
        received.extend(ari.go(30, VAULT).await);
        assert_eq!(created(&received), [""; 0], "{outside:X}");
        assert_eq!(deleted(&received), [""; 0], "{outside:X}");
        let received = ari.go(1, YARD).await;
        assert_eq!(created(&received), ALL, "{outside:X}");
    }
}

/// Until someone goes in, nobody has read which rooms are closed. The client was
/// told about what's in them, but has dropped it since.
#[tokio::test]
async fn whoever_goes_in_sees_what_was_near_before() {
    let dungeon = Dungeon::furnished(VAULT);
    let (mut ari, received) = dungeon.enter("Ari", YARD).await;
    assert_eq!(created(&received), ALL);
    let received = ari.go(40, STAIRS).await;
    assert_eq!(created(&received), ALL);
}

#[tokio::test]
async fn the_rooms_of_a_landblock_are_read_once() {
    let dungeon = Dungeon::furnished(VAULT);
    let reads = || dungeon.store.rooms_read.load(Ordering::Relaxed);
    let (mut ari, _) = dungeon.enter("Ari", YARD).await;
    assert_eq!(reads(), 0, "only those who are in there need them");
    ari.go(1, PORCH).await;
    assert_eq!(reads(), 1);
    ari.go(1, STAIRS).await;
    dungeon.enter("Bo", HALL).await;
    assert_eq!(reads(), 1);
}

#[tokio::test]
async fn two_players_at_the_same_time_cause_one_read() {
    let dungeon = Dungeon::furnished(VAULT);
    let reads = || dungeon.store.rooms_read.load(Ordering::Relaxed);
    let (mut ari, _) = dungeon.enter("Ari", YARD).await;
    let (mut bo, _) = dungeon.enter("Bo", YARD).await;
    let first = dungeon.store.start(ari.go(1, STAIRS));
    let (ari_sees, bo_sees) = tokio::join!(first, bo.go(0, STAIRS));
    assert_eq!(reads(), 1);
    for sees in [ari_sees, bo_sees] {
        let mut created = created(&sees);
        created.retain(|kind| kind != "player");
        assert_eq!(created, ALL);
    }
}

/// They see what's near until it works.
#[tokio::test]
async fn a_failed_read_does_not_hold_anyone_up() {
    let dungeon = Dungeon::furnished(VAULT);
    let store = &dungeon.store;
    let reads = || store.rooms_read.load(Ordering::Relaxed);
    store.failing_rooms.store(true, Ordering::Relaxed);
    let (mut ari, received) = dungeon.enter("Ari", HALL).await;
    assert_eq!(created(&received), ALL);
    assert!(ari.player.log().contains("STORE_ERROR rooms(0x0107)"));
    ari.go(1, HALL).await;
    ari.go(1, HALL).await;
    assert_eq!(reads(), 1, "it doesn't try all the time");

    store.failing_rooms.store(false, Ordering::Relaxed);
    let received = ari.go(60, HALL).await;
    assert_eq!(reads(), 2);
    assert_eq!(created(&received), [""; 0]);
    assert_eq!(deleted(&received), [""; 0]);
    let received = ari.go(1, STAIRS).await;
    assert_eq!(created(&received), ALL, "the client may have dropped them");
}
