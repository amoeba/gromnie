//! Items have to be kept the same way in every store.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::{
    Definition, FIRST_ITEM_ID, GiveItem, ItemRecord, LAST_ITEM_ID, MAX_PACK_ITEMS, NewItem, Stack,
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

async fn definition(store: &dyn Store, class: u32) -> Option<Definition> {
    let found = store.item_definitions(&[class]).await;
    found.unwrap().into_iter().next()
}

async fn stack(class: u32, amount: u32) -> Stack {
    let definition = definition(&MemoryStore::new(), class).await;
    Stack::new(definition.unwrap(), amount).unwrap()
}

async fn create(
    store: &dyn Store,
    account: &str,
    name: &str,
    items: &[NewItem],
) -> Result<AddCharacter, StoreError> {
    store.create_account(account, "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::default();
    let stats = CharacterStats::new();
    let created = store.create_character(account, name, setup, 0.0, Some(&stats), items);
    created.await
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
        self.execute_in("shard.db", sql)
    }

    fn execute_in(&self, database: &str, sql: &str) -> rusqlite::Result<usize> {
        rusqlite::Connection::open(self.0.join(database))?.execute(sql, [])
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
            let given = store.give(name, stack(class, amount).await).unwrap();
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
        let apple = stack(APPLE, 1).await;
        let give = |name| store.give(name, apple.clone()).unwrap();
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
        let apple = stack(APPLE, 1).await;
        let give = |name| store.give(name, apple.clone()).unwrap();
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
    store.give_item("Ari", stack(APPLE, 1).await).unwrap();
    store.give_item("Ari", stack(APPLE, 2).await).unwrap();
    let before = store.list_items(ari).await.unwrap();
    drop(store);
    assert_eq!(dir.open().list_items(ari).await.unwrap(), before);

    dir.execute("DELETE FROM items").unwrap();
    let store = dir.open();
    let given = store.give_item("Ari", stack(APPLE, 1).await).unwrap();
    assert_eq!(given, GiveItem::Given(FIRST_ITEM_ID + 2));
}

#[tokio::test]
async fn no_item_is_created_once_all_ids_are_used() {
    let dir = TempDir::new("last");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let sql = format!("INSERT INTO items VALUES ({LAST_ITEM_ID}, {APPLE}, 1, {ari})");
    dir.execute(&sql).unwrap();
    assert!(store.give_item("Ari", stack(APPLE, 1).await).is_err());
    assert_eq!(store.list_items(ari).await.unwrap().len(), 1);
}

#[tokio::test]
async fn the_database_refuses_items_that_cannot_be() {
    let dir = TempDir::new("impossible");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    store.give_item("Ari", stack(APPLE, 1).await).unwrap();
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
        let given = store.give_item("Ari", stack(APPLE, 1).await).unwrap();
        assert!(matches!(given, GiveItem::Given(_)), "{given:?}");
    }
    let full = store.give_item("Ari", stack(APPLE, 1).await).unwrap();
    assert_eq!(full, GiveItem::PackFull);
    let has = store.list_items(first).await.unwrap();
    assert_eq!(has.len(), usize::from(MAX_PACK_ITEMS));
    assert_eq!(store.list_items(second).await.unwrap(), []);
}

const STARTING: [NewItem; 2] = [
    NewItem {
        class: PYREAL,
        amount: 100,
    },
    NewItem {
        class: APPLE,
        amount: 5,
    },
];

#[tokio::test]
async fn a_character_starts_with_items_only_if_it_is_new() {
    for store in stores() {
        let created = create(&*store, "ari", "Ari", &STARTING).await.unwrap();
        let AddCharacter::Added(ari) = created else {
            panic!("{created:?}");
        };
        let has = store.list_items(ari).await.unwrap();
        let expected = [(0, PYREAL, 100), (1, APPLE, 5)].map(|(index, class, amount)| ItemRecord {
            id: FIRST_ITEM_ID + index,
            class,
            amount,
        });
        assert_eq!(has, expected);

        for account in ["ari", "bo"] {
            let again = create(&*store, account, "Ari", &STARTING).await.unwrap();
            assert!(matches!(again, AddCharacter::NameInUse), "{again:?}");
        }
        assert_eq!(store.list_items(ari).await.unwrap(), expected);
        let given = store.give("Ari", stack(APPLE, 1).await).unwrap();
        assert_eq!(given, GiveItem::Given(FIRST_ITEM_ID + 2));
    }
}

/// Without all of their items, there's no character either.
#[tokio::test]
async fn characters_and_their_items_are_created_together() {
    let dir = TempDir::new("together");
    let store = dir.open();
    let one_left = LAST_ITEM_ID - 1;
    let sql = format!("INSERT INTO items VALUES ({one_left}, {APPLE}, 1, 1)");
    dir.execute(&sql).unwrap();
    assert!(create(&store, "ari", "Ari", &STARTING).await.is_err());
    assert_eq!(store.list_characters("ari").await.unwrap().len(), 0);
    let created = create(&store, "ari", "Ari", &STARTING[..1]).await.unwrap();
    assert!(matches!(created, AddCharacter::Added(_)), "{created:?}");
}

#[tokio::test]
async fn all_stores_have_the_same_definitions() {
    for store in stores() {
        assert_eq!(definition(&*store, 1).await, None);
        for class in [APPLE, 259, PYREAL] {
            let expected = definition(&MemoryStore::new(), class).await;
            assert!(expected.is_some());
            assert_eq!(definition(&*store, class).await, expected);
        }
    }
    let store = SqliteStore::in_memory().unwrap();
    let apple = definition(&store, APPLE).await;
    assert_eq!(store.find_definition("aPPle").unwrap(), apple);
    assert_eq!(store.find_definition("App").unwrap(), None);
    assert_eq!(store.definition_names(2).unwrap(), ["Apple", "Bread"]);
}

/// Real data can replace the temporary definitions, and what players have stays
/// as it is.
#[tokio::test]
async fn definitions_can_be_replaced() {
    let dir = TempDir::new("definitions");
    let store = dir.open();
    create(&store, "ari", "Ari", &STARTING).await.unwrap();
    let ari = store.list_characters("ari").await.unwrap()[0].id;
    let before = store.list_items(ari).await.unwrap();
    drop(store);
    let execute = |sql: &str| assert_eq!(dir.execute_in("world.db", sql).unwrap(), 1, "{sql}");
    execute("UPDATE item_definitions SET name = 'Old' WHERE class = 258");
    execute("DELETE FROM item_definitions WHERE class = 273");
    execute(
        "UPDATE item_definitions SET temporary = 0, name = 'Rye Bread', scale = 1, use_radius = 0.5, icon_overlay = 7 WHERE class = 259",
    );

    let store = dir.open();
    let memory = MemoryStore::new();
    for class in [APPLE, PYREAL] {
        assert_eq!(
            definition(&store, class).await,
            definition(&memory, class).await,
            "temporary ones are up to date"
        );
    }
    let expected = Definition {
        name: "Rye Bread".into(),
        scale: Some(1.0),
        use_radius: Some(0.5),
        icon_overlay: Some(7),
        ..definition(&memory, 259).await.unwrap()
    };
    assert_eq!(definition(&store, 259).await, Some(expected));
    assert_eq!(store.list_items(ari).await.unwrap(), before);
}

#[tokio::test]
async fn the_database_refuses_definitions_that_cannot_be() {
    let dir = TempDir::new("bad-definitions");
    let store = dir.open();
    for change in [
        "class = -1",
        "class = 4294967296",
        "name = ''",
        "name = NULL",
        "name = x'00'",
        "plural = ''",
        "kind = 1.5",
        "icon = 'red'",
        "usable = -1",
        "scale = 'big'",
        "scale = -1",
        "scale = 9e999",
        "value = 4294967296",
        "max_stack = 0",
        "max_stack = 65536",
        "temporary = 2",
    ] {
        let sql = format!("UPDATE item_definitions SET {change} WHERE class = 258");
        assert!(dir.execute_in("world.db", &sql).is_err(), "{change}");
    }
    assert!(definition(&store, APPLE).await.is_some());
}
