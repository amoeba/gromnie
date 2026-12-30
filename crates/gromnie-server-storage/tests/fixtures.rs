//! Fixtures and houses have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::monsters;
use gromnie_server_core::store::{MemoryStore, Store, world_schema};
use gromnie_server_core::treasure::TreasureRecord;
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-fixtures-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open_file(&self.0).unwrap()
    }

    /// The world database, as the operator can open it.
    fn world(&self) -> Connection {
        Connection::open(self.0.join("world.db")).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn fixtures(store: &dyn Store) -> Vec<FixtureRecord> {
    store.fixtures().await.unwrap()
}

#[tokio::test]
async fn every_store_has_the_temporary_fixtures() {
    let expected = temporary(); // By ID
    let reversed = expected.iter().rev().cloned().collect();
    let memory = MemoryStore::new().with_fixtures(reversed);
    assert_eq!(fixtures(&memory).await, expected);
    let sqlite = SqliteStore::in_memory().unwrap();
    assert_eq!(fixtures(&sqlite).await, expected);
}

#[tokio::test]
async fn the_operator_can_change_what_houses_cost() {
    let dir = TempDir::new("costs");
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(
            "UPDATE house_costs SET amount = 5, temporary = 0 WHERE rent = 0 AND item = 273;
             DELETE FROM house_terms WHERE class <> 11711;
             UPDATE house_terms SET min_level = 1, temporary = 0;
             DELETE FROM houses WHERE number = 127;
             INSERT INTO houses (crystal, number) VALUES (0x7B2B30A2, 900);",
        )
        .unwrap();
    // Opening it runs the schema again, which must leave these alone.
    drop(world);
    let found = fixtures(&dir.open()).await;
    let mut expected = temporary();
    for house in expected.iter_mut().filter_map(|it| it.house.as_mut()) {
        house.min_level = 1;
        house.costs[0].amount = 5;
        if house.number == 127 {
            house.number = 900;
        }
    }
    assert_eq!(found, expected);
}

#[tokio::test]
async fn the_operator_can_change_how_a_chest_fills_up() {
    let dir = TempDir::new("refills");
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch("UPDATE chest_refills SET treasure = 465, every = 60, temporary = 0;")
        .unwrap();
    drop(world);
    let monsters = monsters::temporary();
    let golem = monsters.iter().find(|it| it.treasure == 465).unwrap();
    let mut expected = temporary();
    let mut refills = expected.iter_mut().filter_map(|it| it.refill.as_mut());
    let refill = refills.next().unwrap();
    assert_eq!(refills.next(), None);
    assert_ne!(refill.mundane, golem.mundane);
    (refill.treasure, refill.every) = (465, 60);
    refill.mundane = golem.mundane.clone();
    refill.plain = golem.plain.clone();
    refill.magic = golem.magic.clone();
    assert_eq!(fixtures(&dir.open()).await, expected);

    // The server leaves out a chest whose treasure it doesn't know.
    let world = dir.world();
    let unknown = "UPDATE chest_refills SET treasure = 9";
    assert_eq!(world.execute(unknown, []).unwrap(), 1);
    let found = fixtures(&dir.open()).await;
    let refill = found.iter().find_map(|it| it.refill.as_ref()).unwrap();
    assert_eq!(refill.mundane, TreasureRecord::default());
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE fixture_placements SET id = 0x50000001 WHERE id = (SELECT MIN(id) FROM fixture_placements)",
        "UPDATE fixture_definitions SET kind = 13",
        "UPDATE fixture_definitions SET text = NULL",
        "UPDATE house_terms SET kind = 0",
        "UPDATE house_costs SET amount = 0",
        "UPDATE house_costs SET rent = 2",
        "UPDATE houses SET number = 'one'",
        "UPDATE chests SET lock = ''",
        "UPDATE chest_contents SET amount = 0",
        "UPDATE chest_refills SET treasure = 0",
        "UPDATE chest_refills SET every = 0",
    ] {
        assert!(world.execute(change, []).is_err(), "{change}");
    }
}

#[test]
fn the_schema_only_writes_what_is_missing_or_outdated() {
    let world = Connection::open_in_memory().unwrap();
    let changed = || {
        let before = world.total_changes();
        world.execute_batch(&world_schema(None)).unwrap();
        world.total_changes() - before
    };
    assert!(changed() > 0);
    assert_eq!(changed(), 0);
    for outdate in [
        "UPDATE fixture_definitions SET name = 'Old' WHERE class = 12601",
        "UPDATE house_costs SET amount = 1 WHERE rent = 1",
        "UPDATE chest_contents SET amount = 5 WHERE item = 4616",
        "UPDATE chest_refills SET every = 60",
    ] {
        assert_eq!(world.execute(outdate, []).unwrap(), 1);
        assert_eq!(changed(), 1);
    }
}
