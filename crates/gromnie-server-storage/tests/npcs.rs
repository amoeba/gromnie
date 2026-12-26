//! NPCs have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store, world_schema};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-npcs-{tag}-{}", std::process::id());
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

async fn npcs(store: &dyn Store) -> Vec<NpcRecord> {
    store.npcs().await.unwrap()
}

#[tokio::test]
async fn every_store_has_the_temporary_npcs() {
    let expected = temporary();
    let reversed = expected.iter().rev().cloned().collect();
    let memory = MemoryStore::new().with_npcs(reversed);
    assert_eq!(npcs(&memory).await, expected);
    assert_eq!(npcs(&SqliteStore::in_memory().unwrap()).await, expected);
}

#[tokio::test]
async fn the_operator_can_replace_and_move_npcs() {
    let dir = TempDir::new("replace");
    let [first, second] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE npc_definitions SET greeting = 'It''s mine now.', temporary = 0 WHERE class = {};
             UPDATE npc_definitions SET greeting = 'This one is not.' WHERE class = {};
             UPDATE npc_placements SET x = 1, temporary = 0 WHERE id = {};
             INSERT INTO npc_placements (id, class, cell, x, y, z, qw, qz)
                 SELECT id + 7, class, cell, x, y, z, qw, qz FROM npc_placements WHERE id = {};",
            first.class, second.class, second.id, first.id
        ))
        .unwrap();
    drop(world);

    let mine = NpcRecord {
        greeting: "It's mine now.".into(),
        ..first
    };
    let copy = NpcRecord {
        id: mine.id + 7,
        ..mine.clone()
    };
    let moved = NpcRecord { x: 1.0, ..second };
    assert_eq!(npcs(&dir.open()).await, [mine, moved, copy]);
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE npc_placements SET id = 0x50000001 WHERE id = (SELECT MIN(id) FROM npc_placements)",
        "UPDATE npc_placements SET id = 0x7F000000 WHERE id = (SELECT MIN(id) FROM npc_placements)",
        "UPDATE npc_placements SET id = 0x80000000 WHERE id = (SELECT MIN(id) FROM npc_placements)",
        "UPDATE npc_placements SET cell = -1",
        "UPDATE npc_placements SET x = 'here'",
        "UPDATE npc_definitions SET name = ''",
        "UPDATE npc_definitions SET level = 4294967296",
        "UPDATE npc_definitions SET greeting = x'00'",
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
    let outdate = "UPDATE npc_definitions SET greeting = 'Old' WHERE class = 1000001";
    assert_eq!(world.execute(outdate, []).unwrap(), 1);
    assert_eq!(changed(), 1);
}
