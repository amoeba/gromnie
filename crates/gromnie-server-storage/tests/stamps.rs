//! Taking an item that the world has for a quest: every store has to move the item
//! and stamp the character together, or neither, and never twice.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::placements::{PlacementRecord, temporary};
use gromnie_server_core::items::{Move, NewItem, Position, Spot};
use gromnie_server_core::stamps::{Stamp, StampChange};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

const AXE: u32 = 5027;
const QUEST: &str = "AxeBrogordQuest";
const NOON: f64 = 1_798_286_400.25;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-stamps-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open_file(&self.0).unwrap()
    }

    fn database(&self, name: &str) -> Connection {
        Connection::open(self.0.join(name)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stores() -> [Box<dyn Store>; 2] {
    let memory = MemoryStore::new().with_placements(temporary().into());
    [
        Box::new(memory),
        Box::new(SqliteStore::in_memory().unwrap()),
    ]
}

async fn add(store: &dyn Store, name: &str) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::default();
    match store.add_character(name, name, setup, 0.0).await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

/// Have the world put an axe on the ground. Returns its ID.
async fn place(store: &dyn Store) -> u32 {
    let spot = Spot {
        position: Position::from_text("2847146009 108 108 0.005 1 0").unwrap(),
        since: NOON,
    };
    let moved = store.move_items(0, &Move::place(AXE, spot)).await;
    moved.unwrap().unwrap().new_ids[0]
}

/// Take that axe, with this stamp.
async fn take(store: &dyn Store, character: u32, axe: u32, stamp: StampChange) -> Move {
    let definitions = by_class(store.item_definitions(&[AXE]).await.unwrap());
    let records = store.list_items(character).await.unwrap();
    let (mut inventory, _) = Inventory::new(records, &definitions);
    let rows = store.ground_items().await.unwrap();
    let row = rows.iter().find(|row| row.id == axe).unwrap();
    let (item, spot) = row.item(&definitions).unwrap();
    inventory.reach_for(item, spot);
    inventory.stamp_with(stamp);
    inventory.put(axe, 0, 0).unwrap().0
}

/// How many axes a character has, how many lie on the ground, and the stamp.
async fn state(store: &dyn Store, character: u32) -> (usize, usize, Option<Stamp>) {
    (
        store.list_items(character).await.unwrap().len(),
        store.ground_items().await.unwrap().len(),
        store.stamp(character, QUEST).await.unwrap(),
    )
}

#[tokio::test]
async fn an_item_and_its_stamp_come_together() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        let [first, second] = [place(store).await, place(store).await];
        assert_ne!(first, second);
        let once = StampChange::new(QUEST, None, NOON);
        let taken = take(store, ari, first, once.clone()).await;
        assert!(store.move_items(ari, &taken).await.unwrap().is_some());
        let expected = (1, 1, once.after);
        assert_eq!(state(store, ari).await, expected);
        assert_eq!(store.stamp(ari, "Another").await.unwrap(), None);

        // Neither again, nor by someone else.
        for id in [ari, bo] {
            assert_eq!(store.move_items(id, &taken).await.unwrap(), None);
        }
        assert_eq!(state(store, ari).await, expected);
        assert_eq!(state(store, bo).await, (0, 1, None));

        // Nothing happens if there's another stamp than expected.
        let mut wrong_time = once.given().unwrap();
        wrong_time.stamped_at += 0.25;
        let mut wrong_count = once.given().unwrap();
        wrong_count.times = 2;
        for before in [None, Some(wrong_time), Some(wrong_count)] {
            let stamp = StampChange::new(QUEST, before, NOON + 9.0);
            let wrong = take(store, ari, second, stamp).await;
            assert_eq!(store.move_items(ari, &wrong).await.unwrap(), None);
            assert_eq!(state(store, ari).await, expected);
        }
        let twice = StampChange::new(QUEST, once.after, NOON + 9.0);
        let taken = take(store, ari, second, twice.clone()).await;
        assert!(store.move_items(ari, &taken).await.unwrap().is_some());
        assert_eq!(state(store, ari).await, (2, 0, twice.after));
        assert_eq!(twice.given().unwrap().times, 2);

        // Taking an item can't erase a stamp.
        let third = place(store).await;
        let erases = take(store, ari, third, StampChange::erase(QUEST, twice.after)).await;
        assert!(store.move_items(ari, &erases).await.is_err());
        assert_eq!(state(store, ari).await, (2, 1, twice.after));
    }
}

/// Whoever takes a quest item out of a corpse or a chest gets a stamp, too.
#[tokio::test]
async fn an_item_out_of_a_container_and_its_stamp_come_together() {
    const CHEST: u32 = 0x6000_0000;
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari").await;
        let fill = Move::fill(Vec::new(), &[NewItem::new(AXE, 1)]);
        let moved = store.move_items(CHEST, &fill).await.unwrap().unwrap();
        let axe = moved.new_ids[0];
        let definitions = by_class(store.item_definitions(&[AXE]).await.unwrap());
        let items = async |id| {
            let records = store.list_items(id).await.unwrap();
            Inventory::new(records, &definitions).0
        };
        let mut inventory = items(ari).await;
        inventory.reach_into(CHEST, &items(CHEST).await, None);
        let once = StampChange::new(QUEST, None, NOON);
        inventory.stamp_with(once.clone());
        let taken = inventory.put(axe, 0, 0).unwrap().0;
        assert!(store.move_items(ari, &taken).await.unwrap().is_some());
        assert_eq!(state(store, ari).await, (1, 0, once.after));
        assert_eq!(store.list_items(CHEST).await.unwrap(), []);
        assert_eq!(store.move_items(ari, &taken).await.unwrap(), None);
    }
}

/// Only for those who have the quest, and never more than it asks for.
#[tokio::test]
async fn kills_are_counted() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        assert_eq!(
            store.count_kill(ari, QUEST, 3, false, NOON).await.unwrap(),
            None
        );
        assert_eq!(store.stamp(ari, QUEST).await.unwrap(), None);
        let axe = place(store).await;
        let begun = StampChange::set(QUEST, None, 0, NOON);
        let taken = take(store, ari, axe, begun.clone()).await;
        assert!(store.move_items(ari, &taken).await.unwrap().is_some());
        assert_eq!(store.stamp(ari, QUEST).await.unwrap(), begun.after);
        for (seconds, kills) in [(1.0, 1), (2.0, 2), (3.0, 3), (4.0, 3)] {
            let now = NOON + seconds;
            let counted = store.count_kill(ari, QUEST, 3, false, now).await.unwrap();
            assert_eq!(counted, Some(kills));
            let stamp = Stamp {
                times: kills,
                stamped_at: now,
            };
            assert_eq!(store.stamp(ari, QUEST).await.unwrap(), Some(stamp));
        }
        for (id, quest) in [(ari, "Another"), (bo, QUEST)] {
            assert_eq!(
                store.count_kill(id, quest, 3, false, NOON).await.unwrap(),
                None
            );
        }
        // Another quest begins with the first kill.
        for kills in [1, 2, 3, 3] {
            let counted = store.count_kill(bo, QUEST, 3, true, NOON).await.unwrap();
            assert_eq!(counted, Some(kills));
        }
        let quests = store.tracked(bo).await.unwrap().quests;
        let last = Stamp {
            times: 3,
            stamped_at: NOON,
        };
        assert_eq!(quests, [(QUEST.to_string(), last)]);
    }
}

#[tokio::test]
async fn stamps_go_with_their_character() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        for id in [ari, bo] {
            let axe = place(store).await;
            let stamp = StampChange::new(QUEST, None, NOON);
            let taken = take(store, id, axe, stamp).await;
            assert!(store.move_items(id, &taken).await.unwrap().is_some());
        }
        assert!(store.delete_character("Ari", ari, 10.0).await.unwrap());
        assert_eq!(store.remove_deleted(10.0).await.unwrap(), [ari]);
        assert_eq!(state(store, ari).await, (0, 0, None));
        assert_eq!(state(store, bo).await.2.unwrap().times, 1);
    }
}

/// The operator can do it while a server uses the same databases.
#[tokio::test]
async fn the_operator_resets_stamps() {
    let dir = TempDir::new("reset");
    let (store, operator) = (dir.open(), dir.open());
    let (ari, bo) = (add(&store, "Ari").await, add(&store, "Bo").await);
    for quest in ["B", "A", "C"] {
        for id in [ari, bo] {
            store.count_kill(id, quest, 9, true, NOON).await.unwrap();
        }
    }
    let before = store.stamp(ari, "B").await.unwrap();
    let quests = async |id| {
        let quests = store.tracked(id).await.unwrap().quests;
        quests.into_iter().map(|it| it.0).collect::<Vec<_>>()
    };
    assert_eq!(operator.reset_stamps(ari, Some("b")).unwrap(), [""; 0]);
    assert_eq!(operator.reset_stamps(ari, Some("B")).unwrap(), ["B"]);
    assert_eq!(quests(ari).await, ["A", "C"]);

    // A server that read the old stamp just before can't bring it back.
    let axe = place(&store).await;
    let late = take(&store, ari, axe, StampChange::new("B", before, NOON)).await;
    assert_eq!(store.move_items(ari, &late).await.unwrap(), None);
    let kill = store.count_kill(ari, "B", 9, false, NOON).await.unwrap();
    assert_eq!(kill, None);

    assert_eq!(operator.reset_stamps(ari, None).unwrap(), ["A", "C"]);
    assert_eq!(operator.reset_stamps(ari, None).unwrap(), [""; 0]);
    assert_eq!(quests(ari).await, [""; 0]);
    assert_eq!(quests(bo).await, ["A", "B", "C"]);
}

#[tokio::test]
async fn stamps_survive_a_restart() {
    let dir = TempDir::new("restart");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let axe = place(&store).await;
    let stamp = StampChange::new(QUEST, None, NOON);
    let taken = take(&store, ari, axe, stamp.clone()).await;
    // Another process that knows the same can't take it too.
    let other = dir.open();
    assert!(store.move_items(ari, &taken).await.unwrap().is_some());
    assert_eq!(other.move_items(ari, &taken).await.unwrap(), None);
    drop((store, other));
    assert_eq!(state(&dir.open(), ari).await, (1, 0, stamp.after));
}

async fn placements(store: &dyn Store) -> Vec<PlacementRecord> {
    store.item_placements().await.unwrap()
}

#[tokio::test]
async fn every_store_has_the_temporary_items() {
    for store in stores() {
        assert_eq!(placements(&*store).await, temporary());
    }
}

#[tokio::test]
async fn the_operator_decides_which_items_there_are() {
    let dir = TempDir::new("operator");
    drop(dir.open());
    let world = dir.database("world.db");
    world
        .execute_batch(
            "UPDATE item_placements SET respawn = 60, temporary = 0 WHERE id = 1;
             UPDATE item_placements SET respawn = 70 WHERE id = 2;
             UPDATE quest_definitions SET min_delta = 5, temporary = 0 WHERE name = 'AxeBrogordQuest';
             UPDATE item_definitions SET quest = 'Unknown', temporary = 0 WHERE class = 30492;
             INSERT INTO item_placements (id, class, cell, x, y, z, qw, qz, respawn)
                 VALUES (7, 258, 2847146009, 100.5, 100.0, 0.0, 1.0, 0.0, 9);",
        )
        .unwrap();
    let [axe, letter] = temporary();
    let mine = PlacementRecord {
        respawn: 60,
        min_delta: Some(5),
        ..axe
    };
    let without_quest = PlacementRecord {
        min_delta: None,
        ..letter
    };
    let apple = PlacementRecord {
        id: 7,
        class: 258,
        cell: 0xA9B4_0019,
        x: 100.5,
        y: 100.0,
        z: 0.0,
        qw: 1.0,
        qz: 0.0,
        respawn: 9,
        min_delta: None,
    };
    let expected = [mine, without_quest, apple];
    assert_eq!(placements(&dir.open()).await, expected);
}

#[test]
fn the_databases_refuse_rows_that_cannot_be() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.database("world.db");
    for change in [
        "item_placements SET respawn = 0",
        "item_placements SET class = -1",
        "item_placements SET x = 'far'",
        "quest_definitions SET min_delta = -1",
        "quest_definitions SET name = ''",
        "item_definitions SET quest = ''",
        "item_definitions SET attuned = 256",
        "item_definitions SET description = ''",
    ] {
        let update = format!("UPDATE {change}");
        assert!(world.execute(&update, []).is_err(), "{change}");
    }
    let shard = dir.database("shard.db");
    for row in ["1, '', -1, 1.0", "1, 'a', 1, 'now'", "1, NULL, 1, 1.0"] {
        let insert = format!("INSERT INTO character_stamps VALUES ({row})");
        assert!(shard.execute(&insert, []).is_err(), "{row}");
    }
}
