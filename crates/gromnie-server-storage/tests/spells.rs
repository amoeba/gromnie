//! Spells have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::spells::{SpellRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-spells-{tag}-{}", std::process::id());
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

async fn spells(store: &dyn Store) -> Vec<SpellRecord> {
    let mut spells = store.spells().await.unwrap();
    spells.sort_by_key(|spell| spell.id);
    spells
}

#[tokio::test]
async fn every_store_has_the_temporary_spells() {
    let memory = spells(&MemoryStore::new()).await;
    assert_eq!(memory.len(), 122);
    assert_eq!(spells(&SqliteStore::in_memory().unwrap()).await, memory);
}

#[tokio::test]
async fn the_operator_can_replace_and_add_spells() {
    let dir = TempDir::new("replace");
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(
            "UPDATE spells SET name = 'It''s mine', place = 0, temporary = 0 WHERE id = 27;
             UPDATE spells SET name = 'This one is not' WHERE id = 86;
             INSERT INTO spells
                 VALUES (4000, 'Mine too', 32, 3, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);",
        )
        .unwrap();
    drop(world);

    let mut expected = temporary().to_vec();
    expected[0].name = "It's mine".into(); // Flame Bolt
    expected[0].place = 0;
    expected.push(SpellRecord {
        id: 4000,
        name: "Mine too".into(),
        skill: 32,
        training: 3,
        place: 20,
        ..SpellRecord::default()
    });
    expected.sort_by_key(|spell| spell.id);
    assert_eq!(spells(&dir.open()).await, expected);
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE spells SET id = 0 WHERE id = 27",
        "UPDATE spells SET id = 65536 WHERE id = 27",
        "UPDATE spells SET name = ''",
        "UPDATE spells SET skill = -1",
        "UPDATE spells SET training = 1",
        "UPDATE spells SET training = 4",
        "UPDATE spells SET place = 'first'",
        "UPDATE spells SET effect = 25",
        "UPDATE spells SET vital = 7",
        "UPDATE spells SET from_vital = -1",
        "UPDATE spells SET mana = -1",
        "UPDATE spells SET loss = 1.5",
        "UPDATE spells SET scarab = -1",
        "UPDATE spells SET quick = 2",
        "UPDATE spells SET ends_good = 2",
        "UPDATE spells SET bolts = 6",
        "UPDATE spells SET spread = 181",
        "UPDATE spells SET lands = -1",
        "UPDATE spells SET recovers = 11",
        "UPDATE spells SET category = 65536",
        "UPDATE spells SET lasts = 86401",
        "UPDATE spells SET points = 'many'",
        "INSERT INTO spells SELECT * FROM spells",
    ] {
        assert!(world.execute(change, []).is_err(), "{change}");
    }
}
