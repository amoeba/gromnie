//! Items have to be kept the same way in every store.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::items::{
    FIRST_ITEM_ID, GiveItem, ItemRecord, LAST_ITEM_ID, MAX_PACK_ITEMS, Stack,
};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store, StoreError};
use gromnie_server_storage::SqliteStore;

const APPLE: u32 = 258;
const PYREAL: u32 = 273;

/// A store that the operator can put items in.
trait Operated: Store {
    fn give(&self, name: &str, stack: Stack) -> Result<GiveItem, StoreError>;
}

impl Operated for MemoryStore {
    fn give(&self, name: &str, stack: Stack) -> Result<GiveItem, StoreError> {
        self.give_item(name, stack)
    }
}

impl Operated for SqliteStore {
    fn give(&self, name: &str, stack: Stack) -> Result<GiveItem, StoreError> {
        self.give_item(name, stack)
    }
}

fn stores() -> [Box<dyn Operated>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

fn stack(class: u32, amount: u32) -> Stack {
    Stack::new(class, amount).unwrap()
}

async fn add(store: &dyn Store, name: &str) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::default();
    match store.add_character(name, name, setup, 0.0).await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-items-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open_file(&self.0).unwrap()
    }

    /// Run `sql` as the operator could.
    fn execute(&self, sql: &str) -> rusqlite::Result<usize> {
        let shard = rusqlite::Connection::open(self.0.join("shard.db"))?;
        shard.execute(sql, [])
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn items_belong_to_who_was_given_them() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        let gifts = [("ARI", APPLE, 3), ("Bo", PYREAL, 25_000), ("Ari", APPLE, 3)];
        for (index, (name, class, amount)) in gifts.into_iter().enumerate() {
            let given = store.give(name, stack(class, amount)).unwrap();
            assert_eq!(given, GiveItem::Given(FIRST_ITEM_ID + index as u32));
        }
        let item = |index, class, amount| ItemRecord {
            id: FIRST_ITEM_ID + index,
            class,
            amount,
        };
        let has = store.list_items(ari).await.unwrap();
        assert_eq!(has, [item(0, APPLE, 3), item(2, APPLE, 3)]);
        assert_eq!(
            store.list_items(bo).await.unwrap(),
            [item(1, PYREAL, 25_000)]
        );
        assert_eq!(store.list_items(0).await.unwrap(), []);
    }
}

#[tokio::test]
async fn nothing_is_created_for_nobody_or_in_a_full_pack() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        add(&*store, "Bo").await;
        let give = |name| store.give(name, stack(APPLE, 1)).unwrap();
        assert_eq!(give("Cy"), GiveItem::NoCharacter);
        for index in 0..u32::from(MAX_PACK_ITEMS) {
            assert_eq!(give("Ari"), GiveItem::Given(FIRST_ITEM_ID + index));
        }
        assert_eq!(give("Ari"), GiveItem::PackFull);
        let has = store.list_items(ari).await.unwrap();
        assert_eq!(has.len(), usize::from(MAX_PACK_ITEMS));
        let next = FIRST_ITEM_ID + u32::from(MAX_PACK_ITEMS);
        assert_eq!(give("Bo"), GiveItem::Given(next));
    }
}

#[tokio::test]
async fn items_go_with_their_owner_and_their_ids_are_not_used_again() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        let give = |name| store.give(name, stack(APPLE, 1)).unwrap();
        give("Bo");
        give("Ari");
        assert!(store.delete_character("Ari", ari, 10.0).await.unwrap());
        store.remove_deleted(9.0).await.unwrap();
        assert_eq!(store.list_items(ari).await.unwrap().len(), 1);

        assert_eq!(store.remove_deleted(10.0).await.unwrap(), [ari]);
        assert_eq!(store.list_items(ari).await.unwrap(), []);
        assert_eq!(store.list_items(bo).await.unwrap().len(), 1);
        assert_eq!(give("Bo"), GiveItem::Given(FIRST_ITEM_ID + 2));
    }
}

#[tokio::test]
async fn a_restart_keeps_items_and_which_ids_were_used() {
    let dir = TempDir::new("restart");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    store.give_item("Ari", stack(APPLE, 1)).unwrap();
    store.give_item("Ari", stack(APPLE, 2)).unwrap();
    let before = store.list_items(ari).await.unwrap();
    drop(store);
    assert_eq!(dir.open().list_items(ari).await.unwrap(), before);

    dir.execute("DELETE FROM items").unwrap();
    let store = dir.open();
    let given = store.give_item("Ari", stack(APPLE, 1)).unwrap();
    assert_eq!(given, GiveItem::Given(FIRST_ITEM_ID + 2));
}

#[tokio::test]
async fn no_item_is_created_once_all_ids_are_used() {
    let dir = TempDir::new("last");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let sql = format!("INSERT INTO items VALUES ({LAST_ITEM_ID}, {APPLE}, 1, {ari})");
    dir.execute(&sql).unwrap();
    assert!(store.give_item("Ari", stack(APPLE, 1)).is_err());
    assert_eq!(store.list_items(ari).await.unwrap().len(), 1);
}

#[tokio::test]
async fn the_database_refuses_items_that_cannot_be() {
    let dir = TempDir::new("impossible");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    store.give_item("Ari", stack(APPLE, 1)).unwrap();
    let next = FIRST_ITEM_ID + 1;
    let too_large = u64::from(u32::MAX) + 1;
    for values in [
        format!("{FIRST_ITEM_ID}, {APPLE}, 1, {ari}"), // It's in use
        format!("{}, {APPLE}, 1, {ari}", FIRST_ITEM_ID - 1),
        format!("{}, {APPLE}, 1, {ari}", LAST_ITEM_ID + 1),
        format!("{ari}, {APPLE}, 1, {ari}"),
        format!("{next}, {APPLE}, 0, {ari}"),
        format!("{next}, {APPLE}, 1.5, {ari}"),
        format!("{next}, {APPLE}, {too_large}, {ari}"),
        format!("{next}, {APPLE}, 'many', {ari}"),
        format!("{next}, -1, 1, {ari}"),
        format!("{next}, 1.5, 1, {ari}"),
        format!("{next}, {too_large}, 1, {ari}"),
        format!("{next}, 'apple', 1, {ari}"),
    ] {
        let sql = format!("INSERT INTO items VALUES ({values})");
        assert!(dir.execute(&sql).is_err(), "{values}");
    }
    assert_eq!(store.list_items(ari).await.unwrap().len(), 1);
}

/// Older databases can have the same name more than once.
#[tokio::test]
async fn only_the_first_character_with_a_name_is_given_items() {
    let dir = TempDir::new("same-name");
    let store = dir.open();
    let first = add(&store, "Ari").await;
    let second = add(&store, "Bo").await;
    dir.execute("UPDATE characters SET name = 'ari' WHERE name = 'Bo'")
        .unwrap();
    for _ in 0..MAX_PACK_ITEMS {
        let given = store.give_item("Ari", stack(APPLE, 1)).unwrap();
        assert!(matches!(given, GiveItem::Given(_)), "{given:?}");
    }
    let full = store.give_item("Ari", stack(APPLE, 1)).unwrap();
    assert_eq!(full, GiveItem::PackFull);
    let has = store.list_items(first).await.unwrap();
    assert_eq!(has.len(), usize::from(MAX_PACK_ITEMS));
    assert_eq!(store.list_items(second).await.unwrap(), []);
}
