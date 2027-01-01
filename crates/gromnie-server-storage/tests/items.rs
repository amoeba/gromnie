//! Items have to be kept the same way in every store.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use asheron_rs::enums::EquipMask;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::books::{Page, PageChange};
use gromnie_server_core::items::deals::Terms;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::own::{Own, Values};
use gromnie_server_core::items::store as item_store;
use gromnie_server_core::items::{
    Definition, FIRST_ITEM_ID, GiveItem, GroundRow, ItemRecord, LAST_ITEM_ID, MAX_PACK_ITEMS, Move,
    NewItem, Position, Spot, Stack,
};
use gromnie_server_core::store::{
    AddCharacter, MemoryStore, Played, Store, StoreError, shard_schema,
};
use gromnie_server_storage::SqliteStore;

const APPLE: u32 = 258;
const PYREAL: u32 = 273;
const SACK: u32 = 166;
const FOCI_OF_STRIFE: u32 = 15271;
const GUIDE: u32 = 29328;
const LETTER: u32 = 30492;
const DAGGER: u32 = 314;
const ESSENCE: u32 = 48886;
const BUCKLER: u32 = 44;
const SHIRT: u32 = 130;
const KIT: u32 = 628;
const ALL: [u32; 7] = [APPLE, 259, PYREAL, SACK, DAGGER, SHIRT, KIT];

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
            container: 0,
            place: u32::MAX,
            uses: None,
            own: None,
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
    let sql = format!(
        "INSERT INTO items (id, class, amount, owner) VALUES ({LAST_ITEM_ID}, {APPLE}, 1, {ari})"
    );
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
        let sql = format!("INSERT INTO items (id, class, amount, owner) VALUES ({values})");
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

const STARTING: [NewItem; 2] = [NewItem::new(PYREAL, 100), NewItem::new(APPLE, 5)];

/// The clothes that players choose at creation are worn, and have their own color.
#[tokio::test]
async fn a_character_can_start_with_clothes_on() {
    let slots = EquipMask::CHEST_UNDERWEAR | EquipMask::ABDOMEN_UNDERWEAR;
    let color = Values {
        palette: Some(14),
        shade: Some(0.25),
        icon: Some(0x0FEA),
        ..Values::default()
    };
    let shirt = NewItem {
        own: Own::new(color),
        worn_in: Some(slots),
        ..NewItem::new(SHIRT, 1)
    };
    for store in stores() {
        let items = [shirt.clone(), NewItem::new(APPLE, 5)];
        let created = create(&*store, "ari", "Ari", &items).await.unwrap();
        let AddCharacter::Added(ari) = created else {
            panic!("{created:?}");
        };
        let mut has = store.list_items(ari).await.unwrap();
        has.sort_by_key(|item| item.id);
        let [shirt, apples] = &has[..] else {
            panic!("{has:?}");
        };
        assert_eq!((shirt.class, shirt.container), (SHIRT, 2));
        assert_eq!(shirt.place, slots.bits());
        let own = shirt.own.as_deref();
        assert_eq!(own, Some("palette=14;icon=4074;shade=0.25"));
        assert_eq!((apples.container, apples.place), (0, u32::MAX));
        assert_eq!(apples.own, None);
    }
}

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
            container: 0,
            place: u32::MAX,
            uses: None,
            own: None,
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

#[tokio::test]
async fn an_item_that_was_given_keeps_its_own_values() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let staff = Arc::new(definition(&*store, 2547).await.unwrap());
        let text: Arc<str> =
            "spell=28;max_mana=521;own_spells=1477 558;description=Staff of Frost".into();
        let own = Own::parse(&text);
        assert!(own.is_some());
        let staff = Stack::with_own(&staff, 1, None, own).unwrap();
        store.give("Ari", staff).unwrap();
        let items = store.list_items(ari).await.unwrap();
        assert_eq!(items[0].own, Some(text));
    }
}

/// Without all of their items, there's no character either.
#[tokio::test]
async fn characters_and_their_items_are_created_together() {
    let dir = TempDir::new("together");
    let store = dir.open();
    let one_left = LAST_ITEM_ID - 1;
    let sql =
        format!("INSERT INTO items (id, class, amount, owner) VALUES ({one_left}, {APPLE}, 1, 2)");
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
        for class in [
            SACK, APPLE, 259, PYREAL, GUIDE, 364, 365, 314, 44, 118, 130, 127, 132, 5027, 9064,
            27881, 2547, 312, 31769, 31779, 63, 80, 121, 414, 2596, 7897, LETTER, 12742, 12745,
            45557, 540, 24174, 27453, 14838, 2434, 27331, 4616,
        ] {
            let expected = definition(&MemoryStore::new(), class).await;
            assert!(expected.is_some());
            assert_eq!(definition(&*store, class).await, expected);
        }
    }
    let store = SqliteStore::in_memory().unwrap();
    let apple = definition(&store, APPLE).await;
    assert_eq!(store.find_definition("aPPle").unwrap(), apple);
    assert_eq!(store.find_definition("App").unwrap(), None);
    // Two have this name.
    for (which, class) in [("staff", 2547), ("2547", 2547), ("45550", 45550)] {
        let staff = definition(&store, class).await;
        assert!(staff.is_some());
        assert_eq!(store.find_definition(which).unwrap(), staff);
    }
    assert_eq!(
        store.definition_names(2).unwrap(),
        ["Buckler", "Studded Leather Girth"]
    );
}

/// How long players have to wait for the next one is in the table of quests.
#[tokio::test]
async fn the_wait_for_an_item_is_that_of_its_quest() {
    const AXE: u32 = 5027;
    let dir = TempDir::new("quests");
    drop(dir.open());
    let wait = async || definition(&dir.open(), AXE).await.unwrap().quest_wait;
    assert_eq!(wait().await, Some(20 * 60 * 60));
    let change =
        "UPDATE quest_definitions SET min_delta = 60, temporary = 0 WHERE name = 'AxeBrogordQuest'";
    assert_eq!(dir.execute_in("world.db", change).unwrap(), 1);
    assert_eq!(wait().await, Some(60));
    let change = "UPDATE item_definitions SET quest = 'Unknown', temporary = 0 WHERE class = 5027";
    assert_eq!(dir.execute_in("world.db", change).unwrap(), 1);
    assert_eq!(wait().await, None);
    assert_eq!(definition(&dir.open(), 258).await.unwrap().quest_wait, None);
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
        "items_capacity = 256",
        "max_pages = 256",
        "max_uses = 0",
        "max_uses = 65536",
        "hooks = 65536",
        "spells = ''",
        "spells = '1482,1328'",
        "mana_rate = -1.0",
        "efficiency = -0.1",
        "efficiency = 1001.0",
        "efficiency = 'quarter'",
        "break_chance = -0.1",
        "break_chance = 1.1",
        "break_chance = 'never'",
        "temporary = 2",
    ] {
        let sql = format!("UPDATE item_definitions SET {change} WHERE class = 258");
        assert!(dir.execute_in("world.db", &sql).is_err(), "{change}");
    }
    assert!(definition(&store, APPLE).await.is_some());
}

async fn inventory(store: &dyn Store, owner: u32) -> Inventory {
    let classes = [&ALL[..], &[365, 4709, BUCKLER, ESSENCE]].concat();
    let found = store.item_definitions(&classes).await.unwrap();
    let (inventory, wrong) =
        Inventory::new(store.list_items(owner).await.unwrap(), &by_class(found));
    assert_eq!(wrong, []);
    inventory
}

#[tokio::test]
async fn only_seven_packs_fit_besides_the_other_items() {
    for store in stores() {
        add(&*store, "Ari").await;
        let [sack, apple] = [stack(SACK, 1).await, stack(APPLE, 1).await];
        // It takes the place of a pack.
        let focus = stack(FOCI_OF_STRIFE, 1).await;
        let give = |stack: &Stack| store.give("Ari", stack.clone()).unwrap();
        for pack in [&sack, &focus].into_iter().cycle().take(7) {
            assert!(matches!(give(pack), GiveItem::Given(_)));
        }
        assert_eq!([give(&sack), give(&focus)], [GiveItem::PackFull; 2]);
        for _ in 0..MAX_PACK_ITEMS {
            assert!(matches!(give(&apple), GiveItem::Given(_)));
        }
        assert_eq!(give(&apple), GiveItem::PackFull);
    }
}

/// Every store has to do the same with the same moves, whatever they are.
#[tokio::test]
async fn stores_agree_about_moves() {
    let stores = stores();
    let mut owner = 0;
    for store in &stores {
        owner = add(&**store, "Ari").await;
        for (class, amount) in [
            (SACK, 1),
            (SACK, 1),
            (APPLE, 90),
            (APPLE, 50),
            (PYREAL, 9),
            (DAGGER, 1),
            (DAGGER, 1),
            (SHIRT, 1),
        ] {
            store.give("Ari", stack(class, amount).await).unwrap();
        }
    }
    let mut number: u64 = 3;
    let mut below = |limit: usize| {
        number = number.wrapping_mul(6_364_136_223_846_793_005) + 1;
        (number >> 33) as usize % limit
    };
    let mut done = [0; 4];
    for _ in 0..1_500 {
        let has = inventory(&*stores[0], owner).await;
        let ids: Vec<u32> = has.items().iter().map(|item| item.id).collect();
        let [id, other] = [ids[below(ids.len())], ids[below(ids.len())]];
        let container = [0, other][below(2)];
        let [position, amount] = [below(9) as u32, below(9) as u32];
        let kind = below(4);
        let planned = match kind {
            0 => has.put(id, container, position).map(|planned| planned.0),
            1 => has.merge(id, other, amount).map(|planned| planned.0),
            2 => {
                let slots = [EquipMask::MELEE_WEAPON, EquipMask::from_bits_retain(0x1E)];
                has.wear(id, slots[below(2)]).map(|planned| planned.0)
            }
            _ => {
                let planned = has.split(id, container, position, amount);
                planned.map(|planned| planned.0)
            }
        };
        let Ok(planned) = planned else { continue };
        let [memory, sqlite] = &stores;
        let moved = memory.move_items(owner, &planned).await.unwrap();
        assert!(moved.is_some());
        assert_eq!(sqlite.move_items(owner, &planned).await.unwrap(), moved);
        let records = memory.list_items(owner).await.unwrap();
        assert_eq!(sqlite.list_items(owner).await.unwrap(), records);
        done[kind] += 1;
    }
    assert!(done.iter().all(|done| *done > 10), "{done:?}");
}

/// Packs and other items have places of their own, which can be the same. Here,
/// nothing else is left that could be in front.
#[tokio::test]
async fn a_pack_and_something_else_can_cost_all_that_there_is() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        store.give("Ari", stack(PYREAL, 100).await).unwrap();
        let has = inventory(&*store, ari).await;
        let found = by_class(store.item_definitions(&ALL).await.unwrap());
        let wanted = [(found[&SACK].clone(), 1), (found[&APPLE].clone(), 5)];
        let deal = has.buy(1.0, &wanted).unwrap().deal;
        let moved = store.make_deal(ari, &deal).await.unwrap().unwrap();
        let items = store.list_items(ari).await.unwrap();
        let class = |id: &u32| items.iter().find(|item| item.id == *id).unwrap().class;
        let classes: Vec<u32> = moved.new_ids.iter().map(class).collect();
        assert_eq!(classes, [SACK, APPLE]);
        assert_eq!(items.len(), 2);
    }
}

/// Whatever someone buys, sells and moves in between, the stores agree, and nobody
/// ever has more value than before. That's also so if they sell single items.
#[tokio::test]
async fn deals_never_create_value() {
    let stores = stores();
    let definitions = by_class(MemoryStore::new().item_definitions(&ALL).await.unwrap());
    let mut owner = 0;
    for store in &stores {
        owner = add(&**store, "Ari").await;
        for (class, amount) in [(SACK, 1), (PYREAL, 25_000), (PYREAL, 25_000), (PYREAL, 9)] {
            store.give("Ari", stack(class, amount).await).unwrap();
        }
    }
    let worth = |records: &[ItemRecord]| -> u64 {
        let values = records
            .iter()
            .map(|record| u64::from(definitions[&record.class].value) * u64::from(record.amount));
        values.sum()
    };
    let mut number: u64 = 5;
    let mut below = |limit: usize| {
        number = number.wrapping_mul(6_364_136_223_846_793_005) + 1;
        (number >> 33) as usize % limit
    };
    let [memory, sqlite] = &stores;
    let mut before = worth(&memory.list_items(owner).await.unwrap());
    let [mut bought, mut sold, mut refused] = [0; 3];
    for _ in 0..3_000 {
        let has = inventory(&**memory, owner).await;
        let ids: Vec<u32> = has.items().iter().map(|item| item.id).collect();
        let [id, other] = [ids[below(ids.len())], ids[below(ids.len())]];
        let amount = below(150) as u32;
        let kind = below(3);
        let moved = if kind < 2 {
            let planned = if kind == 0 {
                let rate = [1.0, 1.1, 1.55][below(3)];
                let wanted = (0..below(4)).map(|_| {
                    let class = ALL[below(ALL.len())];
                    (definitions[&class].clone(), below(150) as u32)
                });
                has.buy(rate, &wanted.collect::<Vec<_>>())
            } else {
                let terms = Terms {
                    rate: [1.0, 0.95, 0.5, 0.01][below(4)],
                    kinds: u32::MAX,
                    min_value: 0,
                    max_value: u32::MAX,
                };
                let wanted = (0..below(3)).map(|_| {
                    let item = &has.items()[below(ids.len())];
                    let amount = [1, item.stack.amount().into()][below(2)];
                    (item.id, amount)
                });
                has.sell(&terms, &wanted.collect::<Vec<_>>(), &definitions[&PYREAL])
                    .exchange
            };
            let Ok(planned) = planned else {
                refused += 1;
                continue;
            };
            *[&mut bought, &mut sold][kind] += 1;
            let deal = &planned.deal;
            let moved = memory.make_deal(owner, deal).await.unwrap();
            assert_eq!(sqlite.make_deal(owner, deal).await.unwrap(), moved);
            // Not a second time
            assert_eq!(memory.make_deal(owner, deal).await.unwrap(), None);
            assert_eq!(sqlite.make_deal(owner, deal).await.unwrap(), None);
            let new_ids = &moved.as_ref().unwrap().new_ids;
            assert_eq!(new_ids.len(), planned.given.len());
            moved
        } else {
            let container = [0, other][below(2)];
            let planned = match below(3) {
                0 => has.put(id, container, amount).map(|planned| planned.0),
                1 => has.merge(id, other, amount).map(|planned| planned.0),
                _ => {
                    let planned = has.split(id, container, amount, amount);
                    planned.map(|planned| planned.0)
                }
            };
            let Ok(planned) = planned else { continue };
            let moved = memory.move_items(owner, &planned).await.unwrap();
            assert_eq!(sqlite.move_items(owner, &planned).await.unwrap(), moved);
            moved
        };
        assert!(moved.is_some());
        let records = memory.list_items(owner).await.unwrap();
        assert_eq!(sqlite.list_items(owner).await.unwrap(), records);
        let now = worth(&records);
        assert!(now <= before && (kind < 2 || now == before));
        before = now;
    }
    let done = [bought, sold, refused];
    assert!(done.iter().all(|done| *done > 10), "{done:?}");
}

/// Two players sell things to a vendor and buy them there. Every item stays the same one and has
/// one owner, whatever happens in between, and the stores agree.
#[tokio::test]
async fn vendors_sell_what_players_sold_to_them() {
    const VENDOR: u32 = 0x7000_0001;
    const PIE: u32 = 4709;
    let stores = stores();
    let definitions = stores[0].item_definitions(&[PYREAL, PIE, KIT]).await;
    let definitions = by_class(definitions.unwrap());
    let mut owners = Vec::new();
    for store in &stores {
        let both = [add(&**store, "Ari").await, add(&**store, "Bo").await];
        for name in ["Ari", "Bo"] {
            store.give(name, stack(PYREAL, 25_000).await).unwrap();
            for _ in 0..6 {
                store.give(name, stack(PIE, 20).await).unwrap();
                store.give(name, stack(KIT, 1).await).unwrap();
            }
        }
        owners.push(both);
    }
    assert_eq!(owners[0], owners[1]);
    let owners = owners[0];
    let [memory, sqlite] = &stores;
    let everyone = [owners[0], owners[1], VENDOR];
    let terms = Terms {
        rate: 1.0,
        kinds: u32::MAX,
        min_value: 0,
        max_value: u32::MAX,
    };
    let mut number: u64 = 5;
    let mut below = |limit: usize| {
        number = number.wrapping_mul(6_364_136_223_846_793_005) + 1;
        (number >> 33) as usize % limit
    };
    // Sold, bought, and refused as it's outdated
    let mut done = [0; 3];
    for _ in 0..600 {
        let owner = owners[below(2)];
        let mut has = inventory(&**memory, owner).await;
        let stock = inventory(&**memory, VENDOR).await;
        has.deal_with(VENDOR, Vec::new(), &stock, &[]);
        let sells = below(2) == 0;
        let from = if sells { &has } else { &stock };
        if from.items().is_empty() {
            continue;
        }
        let item = &from.items()[below(from.items().len())];
        let amount = 1 + below(item.stack.amount().into()) as u32;
        let amount = [amount, item.stack.amount().into()][below(2)];
        let wanted = [(item.id, amount)];
        let planned = if sells {
            has.sell(&terms, &wanted, &definitions[&PYREAL]).exchange
        } else {
            has.buy_with(PYREAL, 1.0, &[], &wanted)
        };
        let Ok(planned) = planned else { continue };
        let moved = memory.make_deal(owner, &planned.deal).await.unwrap();
        assert!(moved.is_some());
        assert_eq!(sqlite.make_deal(owner, &planned.deal).await.unwrap(), moved);
        done[usize::from(!sells)] += 1;
        for store in &stores {
            assert_eq!(store.make_deal(owner, &planned.deal).await.unwrap(), None);
        }
        // Nor does it work for someone who saw the same stock.
        let next = if owner == owners[0] {
            owners[1]
        } else {
            owners[0]
        };
        let mut other = inventory(&**memory, next).await;
        other.deal_with(VENDOR, Vec::new(), &stock, &[]);
        if !sells && let Ok(late) = other.buy_with(PYREAL, 1.0, &[], &wanted) {
            for store in &stores {
                assert_eq!(store.make_deal(next, &late.deal).await.unwrap(), None);
            }
            done[2] += 1;
        }

        let mut amounts = BTreeMap::new();
        for owner in everyone {
            let records = memory.list_items(owner).await.unwrap();
            assert_eq!(sqlite.list_items(owner).await.unwrap(), records);
            for record in records {
                *amounts.entry(record.class).or_insert(0) += record.amount;
            }
        }
        assert_eq!((amounts[&PIE], amounts[&KIT]), (240, 12));
    }
    assert!(done.iter().all(|done| *done > 20), "{done:?}");
}

/// Nobody gets anything for food that they don't have any more, nor loses it for
/// nothing.
#[tokio::test]
async fn food_is_used_up_for_what_it_restores() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        store.give("Ari", stack(APPLE, 2).await).unwrap();
        let has = async || {
            let progress = store.save_played(ari, Played::default()).await.unwrap();
            let items = store.list_items(ari).await.unwrap();
            let amounts: Vec<_> = items.iter().map(|it| it.amount).collect();
            (progress.seconds, progress.vitals, amounts)
        };
        let plan = async |vitals| {
            let has = inventory(&*store, ari).await;
            let eaten = has.hand_in(Some(has.items()[0].id), &[]).unwrap();
            eaten.deal.restoring(vitals)
        };

        // The character may not have played yet.
        let first = plan([50, 14, 50]).await;
        assert!(store.make_deal(ari, &first).await.unwrap().is_some());
        assert_eq!(has().await, (0, Some([50, 14, 50]), vec![1]));

        let played = Played {
            seconds: 7,
            ..Played::default()
        };
        store.save_played(ari, played).await.unwrap();
        let second = plan([50, 18, 50]).await;
        assert!(store.make_deal(ari, &second).await.unwrap().is_some());
        let after = (7, Some([50, 18, 50]), vec![]);
        assert_eq!(has().await, after);

        for outdated in [first, second] {
            let outdated = outdated.restoring([99, 99, 99]);
            assert_eq!(store.make_deal(ari, &outdated).await.unwrap(), None);
            assert_eq!(has().await, after);
        }
    }
}

/// A healing kit is used up bit by bit. How often it can still be used stays with it,
/// whoever has it.
#[tokio::test]
async fn an_item_keeps_its_uses_until_the_last_one() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        store.give("Ari", stack(KIT, 1).await).unwrap();
        let id = FIRST_ITEM_ID;
        let uses = async |owner| {
            let items = store.list_items(owner).await.unwrap();
            items.iter().map(|it| it.uses).collect::<Vec<_>>()
        };
        let use_once = async |owner| {
            let has = inventory(&*store, owner).await;
            has.use_once(id).unwrap()
        };
        assert_eq!(uses(ari).await, [None]);
        let unused = inventory(&*store, ari).await;
        for left in (17..20).rev() {
            let used = use_once(ari).await;
            assert_eq!(used.taken[0].stack.uses(), Some((left, 20)));
            let moved = store.make_deal(ari, &used.deal).await.unwrap();
            assert!(moved.is_some());
            // Not a second time
            assert_eq!(store.make_deal(ari, &used.deal).await.unwrap(), None);
            assert_eq!(uses(ari).await, [Some(left)]);
        }
        // Nobody can use a plan from when it was new.
        let outdated = unused.drop(id, spot(1.0)).unwrap().0;
        assert_eq!(store.move_items(ari, &outdated).await.unwrap(), None);

        // On the ground
        let has = inventory(&*store, ari).await;
        let planned = has.drop(id, spot(1.0)).unwrap().0;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let row = store.ground_items().await.unwrap().remove(0);
        assert_eq!(row.uses, Some(17));
        // To someone else, and back in a trade
        let reaches = reaching(&*store, bo, &row).await;
        let planned = reaches.put(id, 0, 0).unwrap().0;
        assert!(store.move_items(bo, &planned).await.unwrap().is_some());
        assert_eq!(uses(bo).await, [Some(17)]);
        let has = inventory(&*store, bo).await;
        let theirs = inventory(&*store, ari).await;
        let planned = has.trade(&[id], ari, &theirs, &[]).unwrap().0;
        assert!(store.move_items(bo, &planned).await.unwrap().is_some());
        assert_eq!(uses(ari).await, [Some(17)]);

        for _ in 0..17 {
            let used = use_once(ari).await;
            store.make_deal(ari, &used.deal).await.unwrap().unwrap();
        }
        assert_eq!(uses(ari).await, []);
        assert_eq!(uses(bo).await, []);
    }
}

/// An essence stays when it has no charges left, whoever has it.
#[tokio::test]
async fn an_essence_stays_without_charges() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        store.give("Ari", stack(ESSENCE, 1).await).unwrap();
        let id = FIRST_ITEM_ID;
        for left in (0..50).rev() {
            let has = inventory(&*store, ari).await;
            let used = has.use_charge(id).unwrap();
            store.make_deal(ari, &used.deal).await.unwrap().unwrap();
            let items = store.list_items(ari).await.unwrap();
            assert_eq!((items.len(), items[0].uses), (1, Some(left)));
        }
        let has = inventory(&*store, ari).await;
        assert!(has.use_charge(id).is_err());
        let planned = has.drop(id, spot(1.0)).unwrap().0;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let row = store.ground_items().await.unwrap().remove(0);
        assert_eq!(row.uses, Some(0));
    }
}

/// What makes an item different from others stays with it, whoever has it.
#[tokio::test]
async fn an_item_keeps_its_own_values() {
    let values = Values {
        value: Some(697),
        armor: Some(87),
        ..Values::default()
    };
    let shield = NewItem {
        own: Own::new(values),
        ..NewItem::new(BUCKLER, 1)
    };
    let text = Some("value=697;armor=87");
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        let fill = Move::fill(Vec::new(), &[shield.clone(), NewItem::new(BUCKLER, 1)]);
        let made = store.move_items(ari, &fill).await.unwrap().unwrap();
        let [id, other] = made.new_ids[..] else {
            panic!("{made:?}");
        };
        let own = async |owner| {
            let items = store.list_items(owner).await.unwrap();
            let items = items.into_iter().map(|it| (it.id, it.own));
            items.collect::<Vec<_>>()
        };
        let text = || text.map(Into::into);
        assert_eq!(own(ari).await, [(id, text()), (other, None)]);

        // On the ground, to someone else, and back in a trade
        let has = inventory(&*store, ari).await;
        let planned = has.drop(id, spot(1.0)).unwrap().0;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let row = store.ground_items().await.unwrap().remove(0);
        assert_eq!(row.own.as_deref(), Some("value=697;armor=87"));
        let reaches = reaching(&*store, bo, &row).await;
        let planned = reaches.put(id, 0, 0).unwrap().0;
        assert!(store.move_items(bo, &planned).await.unwrap().is_some());
        assert_eq!(own(bo).await, [(id, text())]);
        let has = inventory(&*store, bo).await;
        let theirs = inventory(&*store, ari).await;
        let planned = has.trade(&[id], ari, &theirs, &[]).unwrap().0;
        assert!(store.move_items(bo, &planned).await.unwrap().is_some());
        assert_eq!(own(ari).await, [(id, text()), (other, None)]);
        let found = store.list_items_of(&[ari]).await.unwrap();
        assert_eq!(found[0].1.own, text());
    }
}

/// The only new items with uses are bags of salvage.
#[tokio::test]
async fn a_bag_of_salvage_replaces_what_went_into_it() {
    let steel = 20993;
    let values = Values {
        value: Some(1681),
        workmanship: Some(6),
        items: Some(1),
        ..Values::default()
    };
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let new = [NewItem::new(BUCKLER, 1), NewItem::new(DAGGER, 1)];
        let fill = Move::fill(Vec::new(), &new);
        let made = store.move_items(ari, &fill).await.unwrap().unwrap();
        let has = inventory(&*store, ari).await;
        let definition = definition(&*store, steel).await.unwrap().into();
        let bag = Stack::with_own(&definition, 1, Some(5), Own::new(values.clone())).unwrap();
        let salvaged = has.salvage(&made.new_ids[..1], bag.clone()).unwrap();
        for ids in [&[][..], &[made.new_ids[0]; 2], &[LAST_ITEM_ID]] {
            assert!(has.salvage(ids, bag.clone()).is_err(), "{ids:?}");
        }
        let done = store.make_deal(ari, &salvaged.deal).await.unwrap().unwrap();
        // It's gone, so nobody gets a second bag for it.
        assert_eq!(store.make_deal(ari, &salvaged.deal).await.unwrap(), None);
        let items = store.list_items(ari).await.unwrap();
        let items = items.iter().map(|it| (it.id, it.uses, it.own.as_deref()));
        let text = "value=1681;workmanship=6;items=1";
        let expected = [
            (made.new_ids[1], None, None),
            (done.new_ids[0], Some(5), Some(text)),
        ];
        assert_eq!(items.collect::<Vec<_>>(), expected);
    }
}

/// Nobody can use a plan from before an item changed, whatever its text is. If that makes
/// no sense, the character can still move everything else.
#[tokio::test]
async fn items_only_move_while_all_have_the_same_values() {
    let dir = TempDir::new("own-values");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    store.give_item("Ari", stack(BUCKLER, 1).await).unwrap();
    let known = by_class(store.item_definitions(&[APPLE, BUCKLER]).await.unwrap());
    for text in ["armor=1", "armor=2", "", "a \"quoted\\ \n\u{1}thing\u{e9}"] {
        let GiveItem::Given(apple) = store.give_item("Ari", stack(APPLE, 1).await).unwrap() else {
            panic!("no apple");
        };
        let drop_apple = async || {
            let records = store.list_items(ari).await.unwrap();
            assert_eq!(records.len(), 2);
            let (inventory, _) = Inventory::new(records, &known);
            inventory.drop(apple, spot(1.0)).unwrap().0
        };
        let outdated = drop_apple().await;
        let sql = format!("UPDATE items SET own_values = '{text}' WHERE class = {BUCKLER}");
        dir.execute(&sql).unwrap();
        assert_eq!(store.move_items(ari, &outdated).await.unwrap(), None);
        let planned = drop_apple().await;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let left = store.list_items(ari).await.unwrap();
        assert_eq!(left[0].own.as_deref(), Some(text));
    }
    // Stacks can't have any.
    let sql =
        format!("UPDATE items SET own_values = 'armor=1', amount = 2 WHERE class = {BUCKLER}");
    assert!(dir.execute(&sql).is_err());
}

#[tokio::test]
async fn vendors_pay_less_for_a_used_kit() {
    let store = MemoryStore::new();
    let ari = add(&store, "Ari").await;
    store.give("Ari", stack(KIT, 1).await).unwrap();
    let coins = by_class(vec![definition(&store, PYREAL).await.unwrap()]);
    let terms = Terms {
        rate: 1.0,
        kinds: u32::MAX,
        min_value: 0,
        max_value: u32::MAX,
    };
    let mut prices = Vec::new();
    for _ in 0..20 {
        let has = inventory(&store, ari).await;
        let sold = has.sell(&terms, &[(FIRST_ITEM_ID, 1)], &coins[&PYREAL]);
        prices.push(sold.exchange.map(|sold| sold.given[0].stack.amount()).ok());
        let used = has.use_once(FIRST_ITEM_ID).unwrap();
        store.make_deal(ari, &used.deal).await.unwrap().unwrap();
    }
    // Half a point for each use, rounded down
    let expected = (1..=20)
        .rev()
        .map(|uses| Some(uses / 2).filter(|it| *it > 0));
    assert_eq!(prices, expected.collect::<Vec<_>>());
}

/// Two connections could plan a move at the same time, or one could repeat it.
#[tokio::test]
async fn only_the_first_of_two_moves_is_made() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        store.give("Bo", stack(APPLE, 7).await).unwrap();
        for amount in [5, 6, 7] {
            store.give("Ari", stack(APPLE, amount).await).unwrap();
        }
        let [a, b, c] = [1, 2, 3].map(|index| FIRST_ITEM_ID + index);
        let has = inventory(&*store, ari).await;
        let merge = has.merge(a, b, 5).unwrap().0;
        let others = [
            has.merge(a, c, 5).unwrap().0,
            has.split(a, 0, 0, 4).unwrap().0,
            has.put(c, 0, 0).unwrap().0,
            merge.clone(),
        ];
        // Nobody can make someone else's move.
        assert_eq!(store.move_items(bo, &merge).await.unwrap(), None);
        assert_eq!(inventory(&*store, ari).await.items(), has.items());

        assert!(store.move_items(ari, &merge).await.unwrap().is_some());
        let after = store.list_items(ari).await.unwrap();
        let amounts: Vec<u32> = after.iter().map(|item| item.amount).collect();
        assert_eq!(amounts, [11, 7]);
        for other in others {
            assert_eq!(store.move_items(ari, &other).await.unwrap(), None);
            assert_eq!(store.list_items(ari).await.unwrap(), after);
        }
        assert_eq!(store.list_items(bo).await.unwrap().len(), 1);
        assert_eq!(store.list_items(0).await.unwrap(), [], "it's really gone");
    }
}

/// Even if someone has as many items as the character who planned it.
#[tokio::test]
async fn nobody_can_make_the_move_of_someone_else() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        for name in ["Ari", "Bo"] {
            store.give(name, stack(APPLE, 5).await).unwrap();
        }
        let has = inventory(&*store, ari).await;
        for planned in [
            has.split(FIRST_ITEM_ID, 0, 0, 2).unwrap().0,
            has.clone().drop(FIRST_ITEM_ID, spot(1.0)).unwrap().0,
        ] {
            assert_eq!(store.move_items(bo, &planned).await.unwrap(), None);
            assert_eq!(inventory(&*store, ari).await.items(), has.items());
            assert_eq!(store.ground_items().await.unwrap(), []);
        }
    }
}

/// Only one of the items isn't what the move was planned with, but the other must
/// not change either.
#[tokio::test]
async fn a_move_with_one_outdated_item_changes_nothing() {
    let dir = TempDir::new("outdated");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    for amount in [5, 6] {
        store.give_item("Ari", stack(APPLE, amount).await).unwrap();
    }
    let [a, b] = [FIRST_ITEM_ID, FIRST_ITEM_ID + 1];
    for outdated in [a, b] {
        let has = inventory(&store, ari).await;
        let moves = [
            has.merge(a, b, 5).unwrap().0,
            has.merge(a, b, 1).unwrap().0,
            has.split(a, 0, 0, 1).unwrap().0,
        ];
        let sql = format!("UPDATE items SET amount = amount + 1 WHERE id = {outdated}");
        dir.execute(&sql).unwrap();
        let now = store.list_items(ari).await.unwrap();
        for planned in moves {
            assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
            assert_eq!(store.list_items(ari).await.unwrap(), now);
        }
    }
}

/// If there's no ID for the new stack, the old one has to stay as it is.
#[tokio::test]
async fn a_split_that_fails_takes_nothing() {
    let dir = TempDir::new("failed-split");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let sql = format!(
        "INSERT INTO items (id, class, amount, owner) VALUES ({LAST_ITEM_ID}, {APPLE}, 5, {ari})"
    );
    dir.execute(&sql).unwrap();
    let before = store.list_items(ari).await.unwrap();
    let has = inventory(&store, ari).await;
    let split = has.split(LAST_ITEM_ID, 0, 0, 2).unwrap().0;
    assert!(store.move_items(ari, &split).await.is_err());
    assert_eq!(store.list_items(ari).await.unwrap(), before);
}

fn spot(meters: f32) -> Spot {
    let position = Position::from_text(&format!("3991797797 {meters} 108 0.005 1 0"));
    Spot {
        position: position.unwrap(),
        // Not a whole number, as clocks aren't either
        since: 1_766_757_000.123 + f64::from(meters),
    }
}

/// What someone has, and that they can reach this item on the ground.
async fn reaching(store: &dyn Store, owner: u32, row: &GroundRow) -> Inventory {
    let mut has = inventory(store, owner).await;
    let found = store.item_definitions(&[row.class]).await.unwrap();
    let (item, spot) = row.item(&by_class(found)).unwrap();
    has.reach_for(item, spot);
    has
}

/// Two characters drop, take, split, merge and give each other whatever they want.
#[tokio::test]
async fn stores_agree_about_the_ground() {
    let stores = stores();
    let mut owners = [0; 2];
    for store in &stores {
        owners = [add(&**store, "Ari").await, add(&**store, "Bo").await];
        for name in ["Ari", "Bo"] {
            for (class, amount) in [(SACK, 1), (APPLE, 90), (APPLE, 50), (PYREAL, 9)] {
                store.give(name, stack(class, amount).await).unwrap();
            }
        }
    }
    let mut number: u64 = 3;
    let mut below = |limit: usize| {
        number = number.wrapping_mul(6_364_136_223_846_793_005) + 1;
        (number >> 33) as usize % limit
    };
    let mut done = [0; 7];
    for _ in 0..7_000 {
        let [memory, sqlite] = &stores;
        let which = below(2);
        let [owner, friend] = [owners[which], owners[1 - which]];
        let on_ground = memory.ground_items().await.unwrap();
        let has = inventory(&**memory, owner).await;
        let carried: Vec<u32> = has.items().iter().map(|item| item.id).collect();
        let other = *carried.get(below(carried.len().max(1))).unwrap_or(&0);
        let (has, id) = match on_ground.get(below(on_ground.len() * 2 + 1)) {
            Some(row) => (reaching(&**memory, owner, row).await, row.id),
            None => (has, *carried.get(below(carried.len().max(1))).unwrap_or(&0)),
        };
        let container = [0, other][below(2)];
        let [position, amount] = [below(9) as u32, below(20) as u32];
        let kind = below(7);
        let planned = match kind {
            0 => has.put(id, container, position).map(|planned| planned.0),
            1 => has.merge(id, other, amount).map(|planned| planned.0),
            2 => {
                let planned = has.split(id, container, position, amount);
                planned.map(|planned| planned.0)
            }
            3 => has.drop(id, spot(amount as f32)).map(|planned| planned.0),
            4 => {
                let planned = has.split_to_ground(id, amount, spot(amount as f32));
                planned.map(|planned| planned.0)
            }
            5 => {
                let theirs = inventory(&**memory, friend).await;
                let gets = theirs.items().iter().map(|item| item.id);
                let gets: Vec<u32> = gets.filter(|_| below(3) == 0).collect();
                let planned = has.trade(&[id], friend, &theirs, &gets);
                planned.map(|planned| planned.0)
            }
            _ => {
                let theirs = inventory(&**memory, friend).await;
                // Often all of it
                let all = has.items().iter().find(|item| item.id == id);
                let all = all.map_or(1, |item| item.stack.amount().into());
                let planned = has.give(id, [amount, all][below(2)], friend, &theirs);
                planned.map(|planned| planned.0)
            }
        };
        let Ok(planned) = planned else { continue };
        let moved = memory.move_items(owner, &planned).await.unwrap();
        assert!(moved.is_some());
        assert_eq!(sqlite.move_items(owner, &planned).await.unwrap(), moved);
        let mut totals = BTreeMap::new();
        for owner in owners {
            let records = memory.list_items(owner).await.unwrap();
            assert_eq!(sqlite.list_items(owner).await.unwrap(), records);
            for item in records {
                *totals.entry(item.class).or_default() += item.amount;
            }
        }
        let lying = memory.ground_items().await.unwrap();
        assert_eq!(sqlite.ground_items().await.unwrap(), lying);
        for item in lying {
            *totals.entry(item.class).or_default() += item.amount;
        }
        let expected = [(SACK, 2), (APPLE, 280), (PYREAL, 18)];
        assert_eq!(totals, BTreeMap::from(expected));
        done[kind] += 1;
    }
    assert!(done.iter().all(|done| *done > 40), "{done:?}");
}

/// Both plan it while it's still there.
#[tokio::test]
async fn only_one_can_take_an_item() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        store.give("Ari", stack(APPLE, 7).await).unwrap();
        let id = FIRST_ITEM_ID;
        let drop = async |owner, meters| {
            let has = inventory(&*store, owner).await;
            let planned = has.drop(id, spot(meters)).unwrap().0;
            let moved = store.move_items(owner, &planned).await.unwrap();
            assert!(moved.is_some());
            assert_eq!(store.move_items(owner, &planned).await.unwrap(), None);
            assert_eq!(store.list_items(owner).await.unwrap(), []);
        };
        drop(ari, 1.0).await;
        let on_ground = store.ground_items().await.unwrap();
        let row = GroundRow {
            id,
            class: APPLE,
            amount: 7,
            location: spot(1.0).position.to_text(),
            dropped_at: spot(1.0).since,
            uses: None,
            own: None,
        };
        assert_eq!(on_ground, std::slice::from_ref(&row));

        let aris = reaching(&*store, ari, &row).await;
        let bos = reaching(&*store, bo, &row).await;
        let all = |has: &Inventory| has.put(id, 0, 0).unwrap().0;
        let some = |has: &Inventory| has.split(id, 0, 0, 3).unwrap().0;
        assert!(store.move_items(bo, &all(&bos)).await.unwrap().is_some());
        for (owner, planned) in [
            (ari, all(&aris)),
            (ari, some(&aris)),
            (bo, all(&bos)),
            (bo, some(&bos)),
        ] {
            assert_eq!(store.move_items(owner, &planned).await.unwrap(), None);
        }
        assert_eq!(store.ground_items().await.unwrap(), []);
        assert_eq!(store.list_items(ari).await.unwrap(), []);
        // It isn't on the ground, so it can't disappear from there.
        store.remove_ground_items(&[id]).await.unwrap();
        assert_eq!(store.list_items(bo).await.unwrap().len(), 1);

        // It's on the ground again, but not where they saw it.
        drop(bo, 2.0).await;
        for planned in [all(&aris), some(&aris)] {
            assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
        }
        store.remove_ground_items(&[id, id + 1]).await.unwrap();
        assert_eq!(store.ground_items().await.unwrap(), []);
    }
}

/// Whoever of the two did something else in the meantime, nobody gives or gets
/// anything.
#[tokio::test]
async fn an_outdated_gift_changes_nothing() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        let cy = add(&*store, "Cy").await;
        store.give("Ari", stack(APPLE, 7).await).unwrap();
        store.give("Bo", stack(APPLE, 3).await).unwrap();
        let id = FIRST_ITEM_ID;
        let plan = async |amount, to| {
            let has = inventory(&*store, ari).await;
            let theirs = inventory(&*store, to).await;
            has.give(id, amount, to, &theirs).unwrap().0
        };
        let has = async || {
            let mut all = Vec::new();
            for owner in [ari, bo, cy] {
                all.push(store.list_items(owner).await.unwrap());
            }
            all
        };
        let outdated = [plan(7, bo).await, plan(2, bo).await];
        // Only Bo has something else now.
        let bos = inventory(&*store, bo).await;
        let split = bos.split(id + 1, 0, 0, 1).unwrap().0;
        assert!(store.move_items(bo, &split).await.unwrap().is_some());
        let before = has().await;
        for planned in &outdated {
            assert_eq!(store.move_items(ari, planned).await.unwrap(), None);
        }
        // Someone else can't make the move, not even the one who gets it.
        for other in [bo, cy] {
            let planned = plan(7, bo).await;
            assert_eq!(store.move_items(other, &planned).await.unwrap(), None);
        }
        assert_eq!(has().await, before);

        // Bo has one more item, and everything else as before.
        let planned = plan(7, bo).await;
        store.give("Bo", stack(PYREAL, 1).await).unwrap();
        let before = has().await;
        assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
        assert_eq!(has().await, before);

        // Only one of two gets it, and only once.
        let [to_bo, to_cy, some] = [plan(7, bo).await, plan(7, cy).await, plan(2, bo).await];
        assert!(store.move_items(ari, &to_cy).await.unwrap().is_some());
        let after = has().await;
        assert_eq!((after[0].len(), after[2][0].id), (0, id));
        for planned in [&to_bo, &to_cy, &some] {
            assert_eq!(store.move_items(ari, planned).await.unwrap(), None);
        }
        assert_eq!(has().await, after);
    }
}

/// Whoever of the two did something else in the meantime, both keep what they
/// have. The swap is made only once.
#[tokio::test]
async fn an_outdated_swap_changes_nothing() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        for (name, class, amount) in [("Ari", APPLE, 7), ("Bo", PYREAL, 3), ("Bo", APPLE, 2)] {
            store.give(name, stack(class, amount).await).unwrap();
        }
        let [apples, coins, others] = [0, 1, 2].map(|index| FIRST_ITEM_ID + index);
        let plan = async || {
            let theirs = inventory(&*store, bo).await;
            let has = inventory(&*store, ari).await;
            has.trade(&[apples], bo, &theirs, &[coins]).unwrap().0
        };
        let has = async || {
            let [aris, bos] = [ari, bo].map(|owner| store.list_items(owner));
            [aris.await.unwrap(), bos.await.unwrap()]
        };
        for (owner, id) in [(ari, apples), (bo, coins), (bo, others)] {
            let outdated = plan().await;
            let split = inventory(&*store, owner).await.split(id, 0, 9, 1);
            let split = split.unwrap().0;
            assert!(store.move_items(owner, &split).await.unwrap().is_some());
            let before = has().await;
            assert_eq!(store.move_items(ari, &outdated).await.unwrap(), None);
            assert_eq!(has().await, before);
        }
        let planned = plan().await;
        assert_eq!(store.move_items(bo, &planned).await.unwrap(), None);
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let after = has().await;
        let ids = |index: usize| after[index].iter().map(|item| item.id).collect::<Vec<_>>();
        assert!(ids(0).contains(&coins) && !ids(0).contains(&apples));
        assert!(ids(1).contains(&apples) && !ids(1).contains(&coins));
        assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
        assert_eq!(has().await, after);
    }
}

/// They have the same class, amount, pack and place, so only their IDs tell who
/// gets which. A swap creates nothing, so there's no new ID to mix up either.
#[tokio::test]
async fn equal_items_go_to_the_right_player() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let bo = add(&*store, "Bo").await;
        for name in ["Ari", "Bo", "Bo", "Ari"] {
            store.give(name, stack(APPLE, 5).await).unwrap();
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|index| FIRST_ITEM_ID + index);
        let ids = async |owner| {
            let items = store.list_items(owner).await.unwrap();
            assert!(
                items
                    .iter()
                    .all(|item| (item.class, item.amount) == (APPLE, 5))
            );
            items.iter().map(|item| item.id).collect::<Vec<_>>()
        };
        for (gives, gets, aris, bos) in [
            (vec![a], vec![b], [b, d], [a, c]),
            (vec![b, d], vec![a, c], [a, c], [b, d]),
        ] {
            let theirs = inventory(&*store, bo).await;
            let has = inventory(&*store, ari).await;
            let planned = has.trade(&gives, bo, &theirs, &gets).unwrap().0;
            let moved = store.move_items(ari, &planned).await.unwrap();
            assert!(moved.unwrap().new_ids.is_empty());
            assert_eq!([ids(ari).await, ids(bo).await], [aris, bos]);
        }
    }
}

/// D1 counts every row that a statement reads, so nothing may go through all items twice.
#[test]
fn a_move_reads_each_item_once() {
    let database = rusqlite::Connection::open_in_memory().unwrap();
    database.execute_batch(&shard_schema(None)).unwrap();
    let [change, _] = item_store::move_items(None);
    let sql = format!("EXPLAIN QUERY PLAN {change}");
    let mut stmt = database.prepare(&sql).unwrap();
    let steps = stmt.query_map(["[]", "[]", "[]"], |row| row.get("detail"));
    let mut steps: Vec<String> = steps.unwrap().map(Result::unwrap).collect();
    // Going through JSON counts, too: once for the owners, what was on the ground and what
    // changes, but never for what everyone had.
    let lists = steps.iter().filter(|step| step.contains("VIRTUAL TABLE"));
    assert_eq!(lists.count(), 3, "{steps:#?}");
    let reads = |step: &str| step.starts_with("SEARCH ") || step.starts_with("SCAN ");
    steps.retain(|step| reads(step) && !step.contains("VIRTUAL TABLE"));
    steps.sort();
    assert_eq!(
        steps,
        [
            "SEARCH i USING INTEGER PRIMARY KEY (rowid=?)",
            "SEARCH items USING INDEX items_by_owner (owner=?)",
        ]
    );
}

/// Whatever is different about any item of those who take part, nothing moves.
#[tokio::test]
async fn a_move_is_refused_if_anything_is_different() {
    let dir = TempDir::new("anything-different");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let bo = add(&store, "Bo").await;
    let cy = add(&store, "Cy").await;
    for (name, class) in [
        ("Ari", APPLE),
        ("Ari", DAGGER),
        ("Ari", APPLE),
        ("Bo", APPLE),
        ("Bo", PYREAL),
    ] {
        store.give_item(name, stack(class, 1).await).unwrap();
    }
    let [apple, dagger, dropped, bos, coin] = [0, 1, 2, 3, 4].map(|index| FIRST_ITEM_ID + index);
    let has = inventory(&store, ari).await;
    let drop = has.drop(dropped, spot(1.0)).unwrap().0;
    store.move_items(ari, &drop).await.unwrap().unwrap();
    let row = store.ground_items().await.unwrap().remove(0);

    let has = inventory(&store, ari).await;
    let theirs = inventory(&store, bo).await;
    let trade = has.trade(&[apple], bo, &theirs, &[coin]).unwrap().0;
    let reaches = reaching(&store, ari, &row).await;
    let take = reaches.put(dropped, 0, 0).unwrap().0;

    let (both, trades, takes) = ([&trade, &take], [&trade], [&take]);
    let mut changes: Vec<(String, &[&Move])> = Vec::new();
    let held = [
        (apple, both.as_slice()),
        (dagger, &both),
        (bos, &trades),
        (coin, &trades),
    ];
    for (id, moves) in held {
        for change in [
            "UPDATE items SET class = 259",
            "UPDATE items SET amount = 2",
            "UPDATE items SET container = 5",
            "UPDATE items SET place = 5",
            "UPDATE items SET uses = 5",
            "UPDATE items SET own_values = ''",
            "UPDATE items SET id = id + 100",
            &format!("UPDATE items SET owner = {cy}"),
            "DELETE FROM items",
        ] {
            changes.push((format!("{change} WHERE id = {id}"), moves));
        }
    }
    for change in [
        "UPDATE items SET class = 259",
        "UPDATE items SET amount = 2",
        "UPDATE items SET place = 5",
        "UPDATE items SET uses = 5",
        "UPDATE items SET own_values = ''",
        "UPDATE items SET location = location || '0'",
        "UPDATE items SET id = id + 100",
        &format!(
            "UPDATE items SET owner = {cy}, container = 0, location = NULL, dropped_at = NULL"
        ),
        "DELETE FROM items",
    ] {
        changes.push((format!("{change} WHERE id = {dropped}"), &takes));
    }
    // The same number of items, and all of them known
    changes.push((
        format!("UPDATE items SET owner = {ari} + {bo} - owner WHERE id IN ({apple}, {bos})"),
        &trades,
    ));
    for (owner, moves) in [(ari, both.as_slice()), (bo, &trades)] {
        let insert = format!("INSERT INTO items (class, amount, owner) VALUES (258, 1, {owner})");
        changes.push((insert, moves));
    }

    dir.execute("CREATE TABLE kept AS SELECT * FROM items")
        .unwrap();
    let restore = || {
        dir.execute("DELETE FROM items").unwrap();
        dir.execute("INSERT INTO items SELECT * FROM kept").unwrap();
    };
    let all = async || {
        let held = store.list_items_of(&[ari, bo, cy]).await.unwrap();
        (held, store.ground_items().await.unwrap())
    };
    for (change, moves) in changes {
        assert_ne!(dir.execute(&change).unwrap(), 0, "{change}");
        let before = all().await;
        for planned in moves {
            let moved = store.move_items(ari, planned).await.unwrap();
            assert_eq!(moved, None, "{change}");
        }
        assert_eq!(all().await, before, "{change}");
        restore();
    }
    for planned in [&trade, &take] {
        let moved = store.move_items(ari, planned).await.unwrap();
        assert!(moved.is_some(), "it's as it was planned");
        restore();
    }
}

/// Two players with as much as they can carry, all of it with the longest values, swap a
/// dagger. D1 takes statements of up to 100 KB and parameters of up to 2 MB.
#[tokio::test]
async fn players_with_full_packs_can_trade() {
    let dir = TempDir::new("full-packs");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    let bo = add(&store, "Bo").await;
    let max = Some(u32::MAX);
    let values = Values {
        value: max,
        burden: max,
        armor: max,
        damage: max,
        damage_variance: max,
        damage_factor: max,
        weapon_time: max,
        melee_defense: max,
        attack: max,
        material: max,
        workmanship: max,
        items: None,
        mana: max,
        since: max,
        tinkers: max,
        palette: max,
        icon: max,
        setup: max,
        clothing: max,
        base_palette: max,
        name: Some("Studded Leather Girth".into()),
        shade: Some(f32::MIN_POSITIVE),
        tinkered_variance: Some(f32::MIN_POSITIVE),
        mana_conversion: max,
        spell: Some(u16::MAX.into()),
        spellcraft: max,
        difficulty: max,
        magic_skill: max,
        magic_skill_level: max,
        max_mana: max,
        mana_time: max,
        max_level: Some(5),
        item_experience: Some(31_000_000_000),
        since_experience: Some(u64::MAX),
        // As many as armor can have as loot: Impenetrability and seven banes
        own_spells: Some(vec![u16::MAX; 8]),
        description: Some("Chainmail Girth of Bludgeoning Protection".into()),
        // Each of these takes more room in JSON
        tinkerer: Some("\"\\\u{1}".repeat(11).into()),
        imbue: Some(2),
        imbuer: Some("\"\\\u{1}".repeat(11).into()),
        // They're added below.
        spells: None,
    };
    let dagger = NewItem {
        own: Own::new(values),
        ..NewItem::new(DAGGER, 1)
    };
    assert!(dagger.own.is_some());
    let new: Vec<_> = std::iter::repeat_n(NewItem::new(SACK, 1), 7)
        .chain(std::iter::repeat_n(dagger, 102 + 7 * 24))
        .collect();
    let mut daggers = Vec::new();
    for owner in [ari, bo] {
        let fill = Move::fill(Vec::new(), &new);
        let ids = store.move_items(owner, &fill).await.unwrap().unwrap();
        let ids = ids.new_ids;
        for (pack, inside) in ids[..7].iter().zip(ids[109..].chunks(24)) {
            let sql = format!(
                "UPDATE items SET container = {pack}, place = id - {first} WHERE id BETWEEN {first} AND {last}",
                first = inside[0],
                last = inside[23]
            );
            assert_eq!(dir.execute(&sql), Ok(24));
        }
        daggers.push(ids[7]);
    }
    // More spells than anyone can cast on one item, which run out at different times
    let most = u32::MAX;
    let spells: Vec<_> = (0..4)
        .map(|n| {
            let until = most - n;
            format!("6552{n},65535,{most},{most},{most},{until},{most},{most},-0.11100001")
        })
        .collect();
    let spells = spells.join("+");
    let sql = format!(
        "UPDATE items SET own_values = own_values || ';spells={spells}' WHERE class = {DAGGER}"
    );
    assert_eq!(dir.execute(&sql), Ok(2 * (102 + 7 * 24)));
    let [aris, bos] = daggers[..] else {
        panic!("{daggers:?}");
    };
    let has = inventory(&store, ari).await;
    let theirs = inventory(&store, bo).await;
    assert_eq!([&has, &theirs].map(|it| it.items().len()), [277; 2]);
    let planned = has.trade(&[aris], bo, &theirs, &[bos]).unwrap().0;
    for param in item_store::move_parameters(ari, &planned) {
        assert!(param.len() < 1_000_000, "{}", param.len());
    }
    assert!(store.move_items(ari, &planned).await.unwrap().is_some());
    assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
    let ids = async |owner| {
        let items = store.list_items(owner).await.unwrap();
        items.iter().map(|item| item.id).collect::<Vec<_>>()
    };
    let [has, theirs] = [ids(ari).await, ids(bo).await];
    assert_eq!([has.len(), theirs.len()], [277; 2]);
    assert!(has.contains(&bos) && theirs.contains(&aris));
}

/// None of these can be taken for another, whatever is in the text.
#[tokio::test]
async fn uses_and_values_are_compared_exactly() {
    let dir = TempDir::new("exactly");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    for class in [BUCKLER, APPLE] {
        store.give_item("Ari", stack(class, 1).await).unwrap();
    }
    let apple = FIRST_ITEM_ID + 1;
    let known = by_class(store.item_definitions(&[APPLE, BUCKLER]).await.unwrap());
    let states = [
        (None, None),
        (Some(1), None),
        (Some(11), None),
        (None, Some("")),
        (Some(1), Some("")),
        (Some(1), Some("1")),
        (None, Some("1")),
        (None, Some("11")),
        (None, Some("=")),
        (None, Some("=1")),
        (None, Some("null")),
        (None, Some("NULL")),
        (None, Some(",")),
        (None, Some("1,")),
        (None, Some(",1")),
        (None, Some(";")),
        (None, Some("armor=1;mana=2")),
        (None, Some("armor=1,mana=2")),
        (None, Some("tinkerer=Ari Al'Dun")),
        (None, Some("tinkerer=Ari Al''Dun")),
        (None, Some("\"")),
        (None, Some("\\\"")),
        (None, Some("\",\"")),
        (None, Some("\"}],[")),
        (None, Some("\\")),
        (None, Some("\\n")),
        (None, Some("\n")),
        (None, Some("\r\n")),
        (None, Some("\u{1}")),
        (None, Some("\u{7f}")),
        (None, Some("\u{85}")),
        (None, Some("\\u0001")),
        (None, Some(" ")),
        (None, Some("a")),
        (None, Some("A")),
        (None, Some("a ")),
        (None, Some("\u{e9}")),
        (None, Some("e\u{301}")),
        (None, Some("\u{1f34e}")),
        (None, Some("?2 $[0] %s")),
    ];
    let set = |(uses, own): (Option<u16>, Option<&str>)| {
        let shard = rusqlite::Connection::open(dir.0.join("shard.db")).unwrap();
        let sql = "UPDATE items SET uses = ?1, own_values = ?2 WHERE id = ?3";
        let changed = shard.execute(sql, (uses, own, FIRST_ITEM_ID));
        assert_eq!(changed, Ok(1));
    };
    let mut plans = Vec::new();
    for state in states {
        set(state);
        let (has, _) = Inventory::new(store.list_items(ari).await.unwrap(), &known);
        plans.push((state, has.drop(apple, spot(1.0)).unwrap().0));
    }
    for state in states {
        set(state);
        for (other, planned) in plans.iter().filter(|(other, _)| *other != state) {
            let moved = store.move_items(ari, planned).await.unwrap();
            assert_eq!(moved, None, "{state:?} was taken for {other:?}");
        }
        let (_, planned) = plans.iter().find(|(other, _)| *other == state).unwrap();
        let moved = store.move_items(ari, planned).await.unwrap();
        assert!(moved.is_some(), "{state:?}");
        // Back to where it was
        let back = "UPDATE items SET owner = ?1, container = 0, place = 4294967295, location = NULL, dropped_at = NULL WHERE id = ?2";
        let shard = rusqlite::Connection::open(dir.0.join("shard.db")).unwrap();
        assert_eq!(shard.execute(back, [ari, apple]), Ok(1));
    }
}

/// An item is with someone or on the ground, and only there has it a location.
#[tokio::test]
async fn the_database_refuses_items_that_are_in_two_places() {
    let dir = TempDir::new("two-places");
    let store = dir.open();
    let ari = add(&store, "Ari").await;
    for amount in [1, 2] {
        store.give_item("Ari", stack(APPLE, amount).await).unwrap();
    }
    let has = inventory(&store, ari).await;
    let planned = has.drop(FIRST_ITEM_ID, spot(1.0)).unwrap().0;
    store.move_items(ari, &planned).await.unwrap().unwrap();
    for change in [
        format!("owner = {ari} WHERE owner = 1"),
        "location = NULL WHERE owner = 1".into(),
        "container = 0 WHERE owner = 1".into(),
        "dropped_at = NULL WHERE owner = 1".into(),
        "dropped_at = 'now' WHERE owner = 1".into(),
        format!("dropped_at = 1.5 WHERE owner = {ari}"),
        format!("owner = 1 WHERE owner = {ari}"),
        format!("location = '1 2 3' WHERE owner = {ari}"),
        format!("container = 4294967295 WHERE owner = {ari}"),
        "uses = -1".into(),
        "uses = 65536".into(),
        "uses = 'many'".into(),
        "uses = 1.5".into(),
        "own_values = X'00'".into(),
    ] {
        let result = dir.execute(&format!("UPDATE items SET {change}"));
        assert!(result.is_err(), "{change}");
    }
}

#[test]
fn a_database_from_before_packs_the_ground_uses_or_own_values_is_refused() {
    for columns in [
        "",
        ", container INTEGER NOT NULL DEFAULT 0, place INTEGER NOT NULL DEFAULT 0",
        ", container INTEGER NOT NULL DEFAULT 0, place INTEGER NOT NULL DEFAULT 0, location TEXT CHECK (1)",
        ", container INTEGER NOT NULL DEFAULT 0, place INTEGER NOT NULL DEFAULT 0, location TEXT CHECK (1), dropped_at REAL CHECK (1)",
        ", container INTEGER NOT NULL DEFAULT 0, place INTEGER NOT NULL DEFAULT 0, location TEXT CHECK (1), dropped_at REAL CHECK (1), uses INTEGER CHECK (1)",
    ] {
        let dir = TempDir::new("old");
        drop(dir.open());
        dir.execute("DROP TABLE items").unwrap();
        dir.execute(&format!("CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, class INTEGER NOT NULL, amount INTEGER NOT NULL, owner INTEGER NOT NULL{columns})"))
            .unwrap();
        let Err(error) = SqliteStore::open_file(&dir.0) else {
            panic!("opened it");
        };
        assert!(error.to_string().contains("older version"), "{error}");
    }
}

/// Nobody could leave a corpse with it.
#[test]
fn a_database_from_before_corpses_had_looters_is_refused() {
    let dir = TempDir::new("no-looter");
    drop(dir.open());
    dir.execute("ALTER TABLE player_corpses DROP COLUMN looter")
        .unwrap();
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("older version"), "{error}");
}

/// Nobody could start a quest that counts kills with it.
#[test]
fn a_database_from_before_stamps_could_be_at_zero_is_refused() {
    let dir = TempDir::new("no-zero");
    drop(dir.open());
    for change in [
        "DROP TABLE character_stamps",
        "CREATE TABLE character_stamps (character_id INTEGER NOT NULL, quest TEXT NOT NULL, times INTEGER NOT NULL CHECK (typeof(times) = 'integer' AND times BETWEEN 1 AND 4294967295), stamped_at REAL NOT NULL CHECK (typeof(stamped_at) = 'real'), PRIMARY KEY (character_id, quest))",
    ] {
        dir.execute(change).unwrap();
    }
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("older version"), "{error}");
}

/// Nobody could use the last charge of an essence with it.
#[test]
fn a_database_from_before_items_could_have_no_uses_left_is_refused() {
    let dir = TempDir::new("no-empty");
    drop(dir.open());
    let shard = rusqlite::Connection::open(dir.0.join("shard.db")).unwrap();
    let find = "SELECT sql FROM sqlite_master WHERE name = 'items'";
    let schema: String = shard.query_row(find, [], |row| row.get(0)).unwrap();
    let old = schema.replace("uses BETWEEN 0 AND", "uses BETWEEN 1 AND");
    assert_ne!(old, schema);
    shard.execute_batch("DROP TABLE items").unwrap();
    shard.execute_batch(&old).unwrap();
    drop(shard);
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("older version"), "{error}");
}

/// Nobody could enter the world with it.
#[test]
fn a_database_from_before_vitals_lifestones_or_ties_were_kept_is_refused() {
    for column in ["vitals", "lifestone", "ties"] {
        let dir = TempDir::new(&format!("no-{column}"));
        drop(dir.open());
        dir.execute(&format!(
            "ALTER TABLE character_played DROP COLUMN {column}"
        ))
        .unwrap();
        let Err(error) = SqliteStore::open_file(&dir.0) else {
            panic!("opened it without {column}");
        };
        assert!(error.to_string().contains("older version"), "{error}");
    }
}

/// The world database can't be filled then.
#[test]
fn a_database_from_before_portals_had_quests_or_chests_had_looks_is_refused() {
    for (table, column) in [
        ("portal_definitions", "quest"),
        ("fixture_definitions", "clothing_id"),
    ] {
        let dir = TempDir::new(&format!("no-{column}"));
        drop(dir.open());
        let world = rusqlite::Connection::open(dir.0.join("world.db")).unwrap();
        let find = format!("SELECT sql FROM sqlite_master WHERE name = '{table}'");
        let sql: String = world.query_row(&find, [], |row| row.get(0)).unwrap();
        let (start, rest) = sql.split_once(&format!(" {column} ")).unwrap();
        let (_, rest) = rest.split_once("), ").unwrap();
        // The rest of its check is gone with it.
        world
            .execute_batch(&format!("DROP TABLE {table}; {start} {rest}"))
            .unwrap();
        drop(world);
        let Err(error) = SqliteStore::open_file(&dir.0) else {
            panic!("opened it without {column}");
        };
        assert!(error.to_string().contains("another version"), "{error}");
    }
}

/// Those of earlier versions had no such columns.
#[test]
fn a_world_database_without_scripts_is_refused() {
    let columns = [
        ("npc_emotes", "gift"),
        ("npc_emotes", "percent"),
        ("npc_emotes", "stat"),
        ("npc_bodies", "translucency"),
        ("npc_vendors", "currency"),
        ("quest_definitions", "max_solves"),
        ("contract_definitions", "progress"),
        ("monster_quests", "silent"),
        ("monster_definitions", "height"),
        ("monster_definitions", "acid_armor"),
        ("monster_definitions", "war_magic"),
        ("spells", "loss"),
        ("spells", "scarab"),
        ("spells", "quick"),
        ("spells", "bolts"),
        ("spells", "spread"),
        ("spells", "ends_good"),
        ("portal_definitions", "restrictions"),
        ("portal_definitions", "quest"),
        ("monster_definitions", "falls_for"),
        ("monster_definitions", "idles_every"),
        ("monster_definitions", "coordination"),
        ("monster_definitions", "translucency"),
        ("monster_definitions", "treasure"),
        ("treasure_types", "magic_kinds"),
        ("treasure_details", "magic"),
        ("treasure_weapons", "mana_conversions"),
        ("recipes", "failed_text"),
        ("monster_drops", "own_values"),
        ("monster_drops", "chance"),
        ("fixture_definitions", "sounds"),
        ("fixture_definitions", "state"),
        ("fixture_definitions", "resistance"),
    ];
    for (table, column) in columns {
        let dir = TempDir::new(table);
        drop(dir.open());
        dir.execute_in(
            "world.db",
            &format!("ALTER TABLE {table} DROP COLUMN {column}"),
        )
        .unwrap();
        let Err(error) = SqliteStore::open_file(&dir.0) else {
            panic!("opened it without {column}");
        };
        assert!(error.to_string().contains("world database"), "{error}");
    }
}

/// The table refuses lifestones there.
#[test]
fn a_world_database_from_before_lifestones_is_refused() {
    let dir = TempDir::new("no-lifestones");
    drop(dir.open());
    for change in [
        "DROP TABLE fixture_definitions",
        "CREATE TABLE fixture_definitions (class INTEGER PRIMARY KEY, kind INTEGER NOT NULL CHECK (typeof(kind) = 'integer' AND kind BETWEEN 0 AND 3))",
    ] {
        dir.execute_in("world.db", change).unwrap();
    }
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("world database"), "{error}");
}

/// The table refuses the dispels, which are the newest kind.
#[test]
fn a_world_database_from_before_dispels_is_refused() {
    let dir = TempDir::new("no-dispels");
    drop(dir.open());
    let world = rusqlite::Connection::open(dir.0.join("world.db")).unwrap();
    let find = "SELECT sql FROM sqlite_master WHERE name = 'spells'";
    let schema: String = world.query_row(find, [], |row| row.get(0)).unwrap();
    let old = schema.replace("effect BETWEEN 0 AND 24", "effect BETWEEN 0 AND 22");
    assert_ne!(old, schema);
    world.execute_batch("DROP TABLE spells").unwrap();
    world.execute_batch(&old).unwrap();
    drop(world);
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("world database"), "{error}");
}

/// Its definitions have other columns, so this version couldn't use them.
#[tokio::test]
async fn a_world_database_with_other_columns_is_refused() {
    let dir = TempDir::new("other-columns");
    let store = dir.open();
    create(&store, "ari", "Ari", &STARTING).await.unwrap();
    drop(store);
    dir.execute_in(
        "world.db",
        "ALTER TABLE item_definitions DROP COLUMN items_capacity",
    )
    .unwrap();
    let Err(error) = SqliteStore::open_file(&dir.0) else {
        panic!("opened it");
    };
    assert!(error.to_string().contains("world database"), "{error}");

    // Without it, everything that players have is still there.
    std::fs::remove_file(dir.0.join("world.db")).unwrap();
    let store = dir.open();
    let ari = store.list_characters("ari").await.unwrap()[0].id;
    assert_eq!(inventory(&store, ari).await.items().len(), STARTING.len());
}

#[tokio::test]
async fn all_stores_have_the_same_books() {
    for store in stores() {
        for book in [GUIDE, LETTER] {
            let expected = MemoryStore::new().book_pages(book).await.unwrap();
            assert!(expected.iter().any(|page| page.text.contains('\n')));
            assert_eq!(store.book_pages(book).await.unwrap(), expected);
            let definition = definition(&*store, book).await.unwrap();
            assert!(expected.len() <= definition.max_pages.unwrap().into());
        }
        assert_eq!(store.book_pages(APPLE).await.unwrap(), []);
    }
}

#[tokio::test]
async fn temporary_pages_are_corrected_until_there_are_others() {
    let dir = TempDir::new("pages");
    drop(dir.open());
    let execute = |sql: &str| dir.execute_in("world.db", sql).unwrap();
    execute("UPDATE book_pages SET text = 'Old' WHERE page = 0");
    execute("DELETE FROM book_pages WHERE page = 1");
    for (class, page) in [(GUIDE, 9), (APPLE, 0)] {
        execute(&format!(
            "INSERT INTO book_pages (class, page, text, temporary) VALUES ({class}, {page}, 'Gone', 1)"
        ));
    }
    let expected = MemoryStore::new().book_pages(GUIDE).await.unwrap();
    let store = dir.open();
    assert_eq!(store.book_pages(GUIDE).await.unwrap(), expected);
    assert_eq!(store.book_pages(APPLE).await.unwrap(), []);
    drop(store);

    // The operator's book has fewer pages, and they aren't numbered in a row.
    execute("DELETE FROM book_pages WHERE page = 0");
    execute(&format!(
        "INSERT INTO book_pages (class, page, author, text) VALUES ({GUIDE}, 7, 'Me', 'Second'), ({GUIDE}, 0, '', 'First')"
    ));
    let page = |author: &str, text: &str| Page {
        author_id: None,
        author: author.into(),
        text: text.into(),
    };
    for _ in 0..2 {
        let pages = dir.open().book_pages(GUIDE).await.unwrap();
        assert_eq!(pages, [page("", "First"), page("Me", "Second")]);
        // Other books keep the pages that they came with.
        let letter = MemoryStore::new().book_pages(LETTER).await.unwrap();
        assert_eq!(dir.open().book_pages(LETTER).await.unwrap(), letter);
    }
}

#[tokio::test]
async fn the_database_refuses_pages_that_do_not_fit() {
    let dir = TempDir::new("bad-pages");
    drop(dir.open());
    let set = |change: &str| {
        let sql = format!("UPDATE book_pages SET {change} WHERE class = {GUIDE} AND page = 0");
        dir.execute_in("world.db", &sql)
    };
    for change in [
        "class = -1",
        "page = 256",
        "page = 1", // There is one
        "author = NULL",
        "author = x'00'",
        "text = NULL",
        "text = x'00'",
        "temporary = 2",
    ] {
        assert!(set(change).is_err(), "{change}");
    }
    let long = |length: usize| format!("text = '{}'", "é".repeat(length));
    assert!(set(&long(1001)).is_err());
    assert_eq!(set(&long(1000)), Ok(1));
}

/// Pages stay with a book that lies on the ground, and go wherever items do.
#[tokio::test]
async fn pages_go_when_their_item_disappears() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let [book, lost, apples, more] = [0, 1, 2, 3].map(|index| FIRST_ITEM_ID + index);
        for (class, amount) in [(365, 1), (365, 1), (APPLE, 1), (APPLE, 2)] {
            store.give("Ari", stack(class, amount).await).unwrap();
        }
        // Players can't write on apples, but the store doesn't know that.
        for item in [book, lost, apples, more] {
            let add = PageChange::Add { author: "Ari" };
            assert!(store.change_page(ari, item, 0, add).await.unwrap());
        }
        let has_pages = async || {
            let mut has = Vec::new();
            for item in [book, lost, apples, more] {
                has.push(store.item_pages(item).await.unwrap().len());
            }
            has
        };
        for item in [book, lost] {
            let has = inventory(&*store, ari).await;
            let planned = has.drop(item, spot(1.0)).unwrap().0;
            store.move_items(ari, &planned).await.unwrap().unwrap();
        }
        assert_eq!(has_pages().await, [1, 1, 1, 1]);
        let write = PageChange::Write { text: "x" };
        assert!(!store.change_page(ari, book, 0, write).await.unwrap());
        store.remove_ground_items(&[lost]).await.unwrap();
        assert_eq!(has_pages().await, [1, 0, 1, 1]);
        let has = inventory(&*store, ari).await;
        let planned = has.merge(apples, more, 1).unwrap().0;
        store.move_items(ari, &planned).await.unwrap().unwrap();
        assert_eq!(has_pages().await, [1, 0, 0, 1]);
    }
}

/// Such as a corpse. No character has this ID.
const CHEST: u32 = 0x6000_0000;

#[tokio::test]
async fn containers_are_filled_and_looted() {
    for store in stores() {
        let ari = add(&*store, "Ari").await;
        let had = store.list_items(ari).await.unwrap().len();
        let new = [(APPLE, 5), (APPLE, 5), (DAGGER, 1)];
        let new = new.map(|(class, amount)| NewItem::new(class, amount));
        let fill = Move::fill(Vec::new(), &new);
        let moved = store.move_items(CHEST, &fill).await.unwrap().unwrap();
        let [first, second, dagger] = moved.new_ids[..] else {
            panic!("{moved:?}");
        };
        // Not twice
        assert_eq!(store.move_items(CHEST, &fill).await.unwrap(), None);

        let reach = async |id: u32| {
            let contents = inventory(&*store, CHEST).await;
            let mut has = inventory(&*store, ari).await;
            assert!(contents.items().iter().any(|item| item.id == id));
            has.reach_into(CHEST, &contents, None);
            has
        };
        let planned = reach(dagger).await.put(dagger, 0, 0).unwrap().0;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        assert_eq!(store.move_items(ari, &planned).await.unwrap(), None);
        let planned = reach(first).await.split(first, 0, 0, 2).unwrap().0;
        assert!(store.move_items(ari, &planned).await.unwrap().is_some());
        let has = store.list_items(ari).await.unwrap();
        assert_eq!(has.len(), had + 2);
        assert!(has.iter().any(|item| item.id == dagger));
        let left = store.list_items(CHEST).await.unwrap();
        let amounts: Vec<_> = left.iter().map(|item| (item.id, item.amount)).collect();
        assert_eq!(amounts, [(first, 3), (second, 5)]);

        // More in front of that, as in chests that fill up again
        let more = Move::fill_up(left, &[NewItem::new(DAGGER, 1), NewItem::new(APPLE, 7)]);
        let moved = store.move_items(CHEST, &more).await.unwrap().unwrap();
        assert_eq!(store.move_items(CHEST, &more).await.unwrap(), None);
        let inside = inventory(&*store, CHEST).await;
        let ids: Vec<_> = inside.contents(0).map(|item| item.id).collect();
        assert_eq!(ids, [moved.new_ids[0], moved.new_ids[1], first, second]);

        let left = store.list_items(CHEST).await.unwrap();
        let clear = Move::fill(left, &[]);
        assert!(store.move_items(CHEST, &clear).await.unwrap().is_some());
        assert_eq!(store.list_items(CHEST).await.unwrap(), []);
        assert_eq!(store.list_items(ari).await.unwrap(), has);

        // Items with values of their own make room for the next ones, too.
        let values = Values {
            armor: Some(87),
            ..Values::default()
        };
        let shield = NewItem {
            own: Own::new(values),
            ..NewItem::new(BUCKLER, 1)
        };
        for new in [&[shield.clone()][..], &[shield], &[]] {
            let fill = Move::fill(store.list_items(CHEST).await.unwrap(), new);
            assert!(store.move_items(CHEST, &fill).await.unwrap().is_some());
            let left = store.list_items(CHEST).await.unwrap();
            assert_eq!(left.len(), new.len());
        }
    }
}
