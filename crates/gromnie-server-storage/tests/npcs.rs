//! NPCs have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store, world_schema};
use gromnie_server_core::vendors::ShopRecord;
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
    let mut expected = temporary();
    expected.sort_by_key(|npc| npc.id);
    let reversed = expected.iter().rev().cloned().collect();
    let memory = MemoryStore::new().with_npcs(reversed);
    assert_eq!(npcs(&memory).await, expected);
    assert_eq!(npcs(&SqliteStore::in_memory().unwrap()).await, expected);
}

#[tokio::test]
async fn the_operator_can_replace_and_move_npcs() {
    let dir = TempDir::new("replace");
    let [first, second, others @ ..] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE npc_definitions SET greeting = 'It''s mine now.', temporary = 0 WHERE class = {};
             UPDATE npc_definitions SET greeting = 'This one is not.' WHERE class = {};
             UPDATE npc_placements SET x = 1, temporary = 0 WHERE id = {};
             INSERT INTO npc_placements (id, class, cell, x, y, z, qw, qz)
                 SELECT id + 90, class, cell, x, y, z, qw, qz FROM npc_placements WHERE id = {};",
            first.class, second.class, second.id, first.id
        ))
        .unwrap();
    drop(world);

    let mine = NpcRecord {
        greeting: "It's mine now.".into(),
        ..first
    };
    let copy = NpcRecord {
        id: mine.id + 90,
        ..mine.clone()
    };
    let moved = NpcRecord { x: 1.0, ..second };
    let mut expected = [vec![mine, moved, copy], others.to_vec()].concat();
    expected.sort_by_key(|npc| npc.id);
    assert_eq!(npcs(&dir.open()).await, expected);
}

/// An NPC is a vendor as long as its class has a row, also without any goods.
#[tokio::test]
async fn the_operator_decides_what_vendors_sell() {
    let dir = TempDir::new("vendors");
    let [first, second, ..] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE npc_vendors SET sell_rate = 1.5, temporary = 0 WHERE class = {};
             UPDATE vendor_goods SET place = 30, temporary = 0 WHERE item = 166;
             UPDATE vendor_goods SET place = 31, temporary = 0 WHERE item = 258;
             INSERT INTO vendor_goods (vendor, item, place) VALUES ({}, 273, 0);
             INSERT INTO npc_vendors (class, kinds, min_value, max_value, buy_rate, sell_rate, currency)
                 VALUES ({}, 32, 1, 2, 0, 1, 20630);",
            first.class, first.class, second.class
        ))
        .unwrap();
    drop(world);

    let shops = npcs(&dir.open())
        .await
        .into_iter()
        .filter(|npc| [first.id, second.id].contains(&npc.id))
        .filter_map(|npc| npc.shop);
    let changed = ShopRecord {
        sell_rate: 1.5,
        goods: vec![
            273, 259, 4761, 4746, 4754, 377, 378, 379, 628, 15268, 15269, 15270, 15271, 12741,
            31717, 20646, 513, 514, 166, 258,
        ],
        ..first.shop.unwrap()
    };
    let empty = ShopRecord {
        kinds: 32,
        min_value: 1,
        max_value: 2,
        buy_rate: 0.0,
        sell_rate: 1.0,
        currency: 20630,
        goods: vec![],
    };
    assert_eq!(shops.collect::<Vec<_>>(), [changed, empty]);
}

/// Such as in a world database from before another vendor got them.
#[tokio::test]
async fn vendors_lose_the_goods_that_they_do_not_have_anymore() {
    let dir = TempDir::new("old goods");
    let [first, ..] = temporary();
    let is_sold = |npcs: &[NpcRecord], item| {
        let npc = npcs.iter().find(|npc| npc.id == first.id).unwrap();
        npc.shop.as_ref().unwrap().goods.contains(&item)
    };
    drop(dir.open());
    let world = dir.world();
    let add = "INSERT INTO vendor_goods (vendor, item, place, temporary) VALUES (?1, ?2, 9, ?3)";
    // A Lead Scarab, and what the operator added
    for (item, temporary) in [(691, 1), (688, 0)] {
        world.execute(add, (first.class, item, temporary)).unwrap();
    }
    drop(world);
    let npcs = npcs(&dir.open()).await;
    assert!(!is_sold(&npcs, 691));
    assert!(is_sold(&npcs, 688));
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
        "UPDATE npc_vendors SET buy_rate = 1.01", // Free money
        "UPDATE npc_vendors SET buy_rate = -0.1",
        "UPDATE npc_vendors SET sell_rate = 0.99", // Also free money
        "UPDATE npc_vendors SET sell_rate = 9e999",
        "UPDATE npc_vendors SET kinds = -1",
        "INSERT INTO vendor_goods (vendor, item, place) SELECT vendor, item, 9 FROM vendor_goods",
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
