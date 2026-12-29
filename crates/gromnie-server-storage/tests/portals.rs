//! Portals have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::portals::{PortalRecord, temporary, unplaced};
use gromnie_server_core::store::{MemoryStore, Store, world_schema};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-portals-{tag}-{}", std::process::id());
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

async fn portals(store: &dyn Store) -> Vec<PortalRecord> {
    store.portals().await.unwrap()
}

#[tokio::test]
async fn every_store_has_the_temporary_portals() {
    let mut expected = [&temporary()[..], &unplaced()].concat();
    expected.sort_by_key(|it| it.id);
    let reversed = expected.iter().rev().cloned().collect();
    let memory = MemoryStore::new().with_portals(reversed);
    assert_eq!(portals(&memory).await, expected);
    let sqlite = SqliteStore::in_memory().unwrap();
    assert_eq!(portals(&sqlite).await, expected);
}

#[tokio::test]
async fn the_operator_can_replace_and_move_portals() {
    let dir = TempDir::new("replace");
    let [first, second, rest @ ..] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE portal_definitions SET name = 'Bob''s Hole', to_x = 2, temporary = 0 WHERE class = {};
             UPDATE portal_definitions SET name = 'Not for long' WHERE class = {};
             UPDATE portal_placements SET x = 1, temporary = 0 WHERE id = {};
             INSERT INTO portal_placements (id, class, cell, x, y, z, qw, qz)
                 SELECT id + 7, class, cell, x, y, z, qw, qz FROM portal_placements WHERE id = {};",
            first.class, second.class, second.id, first.id
        ))
        .unwrap();
    drop(world);

    let mine = PortalRecord {
        name: "Bob's Hole".into(),
        to_x: 2.0,
        ..first
    };
    let copy = PortalRecord {
        id: mine.id + 7,
        ..mine.clone()
    };
    let moved = PortalRecord { x: 1.0, ..second };
    let mut expected = [vec![moved, mine, copy], rest.to_vec(), unplaced().into()].concat();
    expected.sort_by_key(|it| it.id);
    assert_eq!(portals(&dir.open()).await, expected);
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE portal_placements SET id = 0x50000001 WHERE id = (SELECT MIN(id) FROM portal_placements)",
        "UPDATE portal_placements SET id = 0x80000000 WHERE id = (SELECT MIN(id) FROM portal_placements)",
        "UPDATE portal_placements SET x = 'here'",
        "UPDATE portal_definitions SET name = ''",
        "UPDATE portal_definitions SET description = NULL",
        "UPDATE portal_definitions SET min_level = -1",
        "UPDATE portal_definitions SET to_x = 9e999",
        "UPDATE portal_definitions SET to_cell = 4294967296",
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
    let outdate = "UPDATE portal_definitions SET name = 'Old' WHERE class = 4937";
    assert_eq!(world.execute(outdate, []).unwrap(), 1);
    assert_eq!(changed(), 1);
}
