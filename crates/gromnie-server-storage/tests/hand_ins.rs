//! Items have to be handed in in the same way in every store: completely or not at
//! all, and never twice.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::hand_ins::{self, HandIn};
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::{Connection, OptionalExtension, params};

const AXE: u32 = 5027;
const APPLE: u32 = 258;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-hand-ins-{tag}-{}", std::process::id());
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
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

/// A new character with an axe and this many apples.
async fn add(store: &dyn Store, name: &str, amount: u16) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let items = [(AXE, 1), (APPLE, amount)].map(|(class, amount)| NewItem { class, amount });
    let added = store.create_character(name, name, setup, 0.0, Some(&stats), &items);
    match added.await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

/// Everything about a character that this changes: the classes and amounts of its
/// items, and its experience.
async fn state(store: &dyn Store, id: u32) -> (Vec<(u32, u32)>, u64) {
    let items = store.list_items(id).await.unwrap().into_iter();
    let mut items: Vec<_> = items.map(|item| (item.class, item.amount)).collect();
    items.sort();
    let stats = store.get_stats(id).await.unwrap().unwrap();
    (items, stats.total_experience)
}

/// Hand in one item of this class for 200 experience.
async fn plan(store: &dyn Store, id: u32, class: u32) -> HandIn {
    let records = store.list_items(id).await.unwrap();
    let definitions = store.item_definitions(&[AXE, APPLE]).await.unwrap();
    let (inventory, _) = Inventory::new(records, &by_class(definitions));
    let item = inventory
        .contents(0)
        .find(|item| item.stack.class() == class);
    let old_stats = store.get_stats(id).await.unwrap().unwrap();
    let mut stats = old_stats.clone();
    stats.gain_experience(200);
    HandIn {
        deal: inventory.hand_in(item.unwrap().id).unwrap().deal,
        old_stats,
        stats,
    }
}

#[tokio::test]
async fn stores_agree_about_handing_in_items() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let bo = add(store, "Bo", 1).await;
        let first = plan(store, ari, APPLE).await;
        let moved = store.hand_in(ari, &first).await.unwrap().unwrap();
        assert!(moved.new_ids.is_empty());
        let once = (vec![(APPLE, 1), (AXE, 1)], 200);
        assert_eq!(state(store, ari).await, once);

        // Neither again, nor by someone else.
        for id in [ari, bo, bo + 1] {
            assert_eq!(store.hand_in(id, &first).await.unwrap(), None);
        }
        assert_eq!(state(store, ari).await, once);
        let untouched = (vec![(APPLE, 1), (AXE, 1)], 0);
        assert_eq!(state(store, bo).await, untouched);

        for (class, left, experience) in [(APPLE, vec![(AXE, 1)], 400), (AXE, vec![], 600)] {
            let next = plan(store, ari, class).await;
            assert!(store.hand_in(ari, &next).await.unwrap().is_some());
            assert_eq!(state(store, ari).await, (left, experience));
        }
    }
}

#[tokio::test]
async fn an_item_can_be_worth_no_experience() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let mut hand_in = plan(store, ari, AXE).await;
        hand_in.stats = hand_in.old_stats.clone();
        assert!(store.hand_in(ari, &hand_in).await.unwrap().is_some());
        let once = (vec![(APPLE, 2)], 0);
        assert_eq!(state(store, ari).await, once);
        assert_eq!(store.hand_in(ari, &hand_in).await.unwrap(), None);
        assert_eq!(state(store, ari).await, once);
    }
}

/// Someone who hands in two items at once has the same stats after either. The
/// second one must not be taken for nothing.
#[tokio::test]
async fn an_outdated_plan_changes_nothing() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let (axe, apple) = (plan(store, ari, AXE).await, plan(store, ari, APPLE).await);
        assert_eq!(axe.stats, apple.stats);
        let mut richer = axe.clone();
        richer.old_stats.total_experience += 1;
        assert_eq!(store.hand_in(ari, &richer).await.unwrap(), None);
        let before = (vec![(APPLE, 2), (AXE, 1)], 0);
        assert_eq!(state(store, ari).await, before);

        assert!(store.hand_in(ari, &axe).await.unwrap().is_some());
        assert_eq!(store.hand_in(ari, &apple).await.unwrap(), None);
        assert_eq!(state(store, ari).await, (vec![(APPLE, 2)], 200));
    }
}

/// On D1, something can change after the stats are read and before the statements
/// run. So those have to notice everything themselves.
#[tokio::test]
async fn the_statements_notice_every_change_themselves() {
    let dir = TempDir::new("statements");
    let store = dir.open();
    let ari = add(&store, "Ari", 2).await;
    let (axe, apple) = (plan(&store, ari, AXE).await, plan(&store, ari, APPLE).await);
    let shard = dir.database("shard.db");
    // The rows of the first two statements, and what the last one changed.
    let run = |hand_in: &HandIn, before: Option<&str>| {
        let old = serde_json::to_string(&hand_in.old_stats).unwrap();
        let new = serde_json::to_string(&hand_in.stats).unwrap();
        let marked = hand_ins::marked(&new);
        let [mark, change, clean_up, unmark] = hand_ins::hand_in(None);
        let [owners, had, changed] = hand_ins::item_parameters(ari, hand_in);
        let before = before.unwrap_or(&had);
        let params = params![ari, old, marked, owners, before];
        let is_marked = shard.query_row(&mark, params, |_| Ok(())).optional();
        let is_marked = is_marked.unwrap().is_some();
        let mut change = shard.prepare(&change).unwrap();
        let params = params![ari, marked, owners, before, changed];
        let items = change.query_map(params, |_| Ok(())).unwrap().count();
        shard.execute(&clean_up, []).unwrap();
        let stats = shard.execute(&unmark, params![ari, marked, new]).unwrap();
        (is_marked, items, stats)
    };
    let untouched = state(&store, ari).await;
    assert_eq!(run(&axe, Some("[]")), (false, 0, 0));
    assert_eq!(state(&store, ari).await, untouched);
    assert_eq!(run(&axe, None), (true, 1, 1));
    let once = (vec![(APPLE, 2)], 200);
    assert_eq!(state(&store, ari).await, once);
    // The same request again, and another one that ends with the same stats.
    for hand_in in [&axe, &apple] {
        assert_eq!(run(hand_in, None), (false, 0, 0));
        assert_eq!(state(&store, ari).await, once);
    }
    // Nothing of the mark is left.
    let sql = "SELECT stats FROM character_stats";
    let stored: String = shard.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(stored, stored.trim());
}

#[tokio::test]
async fn only_one_of_two_processes_hands_in_an_item() {
    let dir = TempDir::new("processes");
    let (first, second) = (dir.open(), dir.open());
    let ari = add(&first, "Ari", 1).await;
    let plans = [plan(&first, ari, AXE).await, plan(&second, ari, AXE).await];
    assert!(first.hand_in(ari, &plans[0]).await.unwrap().is_some());
    assert_eq!(second.hand_in(ari, &plans[1]).await.unwrap(), None);
    // It's still so after a restart.
    drop((first, second));
    let expected = (vec![(APPLE, 1)], 200);
    assert_eq!(state(&dir.open(), ari).await, expected);
}

#[tokio::test]
async fn the_operator_decides_what_npcs_want() {
    let dir = TempDir::new("operator");
    drop(dir.open());
    let world = dir.database("world.db");
    world
        .execute_batch(
            "UPDATE npc_emotes SET text = 'It''s mine.', temporary = 0 WHERE item = 5027 AND step = 1;
             UPDATE npc_emotes SET text = 'This one is not.' WHERE item = 5027 AND step = 2;
             INSERT INTO npc_emotes (npc, category, item, step, action, delay, text, amount)
                 VALUES (1000001, 6, 166, 2, 62, 0.5, '', 5), (1000001, 6, 166, 1, 10, 0.0, 'Yes', 0);",
        )
        .unwrap();
    let [_, flinrala] = temporary();
    let npcs = dir.open().npcs().await.unwrap();
    let mut expected = flinrala.emotes;
    expected[0].text = "It's mine.".into();
    assert_eq!(npcs[1].emotes, expected);
    let theirs = npcs[0].emotes.iter();
    let theirs = theirs.map(|emote| (emote.step, emote.action, emote.delay, emote.amount));
    assert_eq!(
        theirs.collect::<Vec<_>>(),
        [(1, 10, 0.0, 0), (2, 62, 0.5, 5)]
    );
}

#[test]
fn the_database_refuses_emotes_that_cannot_be() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.database("world.db");
    for change in [
        "delay = -1.0",
        "delay = 60.5",
        "delay = 'soon'",
        "amount = -1",
        "amount = 0.5",
        "text = x'00'",
        "npc = 4294967295",
    ] {
        let update = format!("UPDATE npc_emotes SET {change}");
        assert!(world.execute(&update, []).is_err(), "{change}");
    }
    world
        .execute("UPDATE npc_emotes SET delay = 2", [])
        .unwrap();
}

/// Nobody has the item after that, so nobody can read what was written on it.
#[tokio::test]
async fn an_item_that_is_handed_in_loses_its_inscription() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let items = store.list_items(ari).await.unwrap();
        let apples = items.iter().find(|item| item.class == APPLE).unwrap().id;
        let inscription = Inscription {
            scribe_id: ari,
            scribe: "Ari".into(),
            text: "Ari's".into(),
        };
        assert!(store.inscribe(apples, &inscription).await.unwrap());
        // The stack that's left keeps it.
        for left in [Some(inscription), None] {
            let plan = plan(store, ari, APPLE).await;
            assert!(store.hand_in(ari, &plan).await.unwrap().is_some());
            assert_eq!(store.inscription(apples).await.unwrap(), left);
        }
    }
}
