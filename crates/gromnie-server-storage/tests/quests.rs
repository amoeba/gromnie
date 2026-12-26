//! Quests have to be completed in the same way in every store: completely or not
//! at all, and never twice.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::{NewItem, Stack};
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::quests::{self, Completion, Progress};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::{Connection, OptionalExtension, params};

const APPLE: u32 = 258;
const PYREAL: u32 = 273;
const QUEST: u32 = 1;
const NOON: f64 = 1_798_286_400.25;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-quests-{tag}-{}", std::process::id());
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

/// A new character with this many apples.
async fn add(store: &dyn Store, name: &str, amount: u16) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let class = APPLE;
    let apples = [NewItem { class, amount }];
    let added = store.create_character(name, name, setup, 0.0, Some(&stats), &apples);
    match added.await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

/// Everything about a character that a quest changes: the classes and amounts of
/// its items, its experience, and what it did about the quest.
type State = (Vec<(u32, u32)>, u64, Option<Progress>);

async fn state(store: &dyn Store, id: u32) -> State {
    let items = store.list_items(id).await.unwrap().into_iter();
    let stats = store.get_stats(id).await.unwrap().unwrap();
    (
        items.map(|item| (item.class, item.amount)).collect(),
        stats.total_experience,
        store.quest_progress(id, QUEST).await.unwrap(),
    )
}

/// Hand in an apple for 25 pyreals and 200 experience at this time.
async fn plan(store: &dyn Store, id: u32, now: f64) -> Completion {
    let records = store.list_items(id).await.unwrap();
    let definitions = store.item_definitions(&[APPLE, PYREAL]).await.unwrap();
    let pyreal = definitions.iter().find(|item| item.class == PYREAL);
    let reward = Stack::new(pyreal.unwrap().clone(), 25).unwrap();
    let definitions = by_class(definitions);
    let (inventory, _) = Inventory::new(records, &definitions);
    let apples = inventory
        .contents(0)
        .find(|item| item.stack.class() == APPLE);
    let exchange = inventory.hand_in(apples.unwrap().id, Some(&reward));
    let old_stats = store.get_stats(id).await.unwrap().unwrap();
    let mut stats = old_stats.clone();
    stats.gain_experience(200);
    let before = store.quest_progress(id, QUEST).await.unwrap();
    Completion {
        quest: QUEST,
        before,
        after: Progress {
            times: before.map_or(1, |before| before.times + 1),
            completed_at: now,
        },
        deal: exchange.unwrap().deal,
        old_stats,
        stats,
    }
}

fn progress(times: u32, completed_at: f64) -> Option<Progress> {
    Some(Progress {
        times,
        completed_at,
    })
}

#[tokio::test]
async fn stores_agree_about_completing_quests() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let bo = add(store, "Bo", 1).await;
        let first = plan(store, ari, NOON).await;
        let moved = store.complete_quest(ari, &first).await.unwrap().unwrap();
        assert_eq!(moved.new_ids.len(), 1);
        let once = (vec![(APPLE, 1), (PYREAL, 25)], 200, progress(1, NOON));
        assert_eq!(state(store, ari).await, once);
        assert_eq!(state(store, bo).await, (vec![(APPLE, 1)], 0, None));

        // Neither again, nor by someone else.
        for id in [ari, bo, bo + 1] {
            let again = store.complete_quest(id, &first).await.unwrap();
            assert_eq!(again, None);
        }
        assert_eq!(state(store, ari).await, once);
        assert_eq!(state(store, bo).await, (vec![(APPLE, 1)], 0, None));

        let second = plan(store, ari, NOON + 0.5).await;
        assert!(store.complete_quest(ari, &second).await.unwrap().is_some());
        let twice = (
            vec![(PYREAL, 25), (PYREAL, 25)],
            400,
            progress(2, NOON + 0.5),
        );
        assert_eq!(state(store, ari).await, twice);
    }
}

#[tokio::test]
async fn a_quest_without_experience_leaves_the_stats_alone() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let mut completion = plan(store, ari, NOON).await;
        completion.stats = completion.old_stats.clone();
        let moved = store.complete_quest(ari, &completion).await.unwrap();
        assert_eq!(moved.unwrap().new_ids.len(), 1);
        let once = (vec![(APPLE, 1), (PYREAL, 25)], 0, progress(1, NOON));
        assert_eq!(state(store, ari).await, once);
        assert_eq!(store.complete_quest(ari, &completion).await.unwrap(), None);
        assert_eq!(state(store, ari).await, once);
    }
}

#[tokio::test]
async fn an_outdated_completion_changes_nothing() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 3).await;
        let good = plan(store, ari, NOON).await;
        let before = state(store, ari).await;

        let mut other_stats = good.clone();
        other_stats.old_stats.total_experience += 1;
        let mut other_progress = good.clone();
        other_progress.before = progress(1, NOON);
        for wrong in [other_stats, other_progress] {
            assert_eq!(store.complete_quest(ari, &wrong).await.unwrap(), None);
            assert_eq!(state(store, ari).await, before);
        }

        assert!(store.complete_quest(ari, &good).await.unwrap().is_some());
        let before = state(store, ari).await;
        let fresh = plan(store, ari, NOON + 1.0).await;
        let mut other_items = fresh.clone();
        other_items.deal = good.deal.clone();
        let mut never = fresh.clone();
        never.before = None;
        let mut other_time = fresh.clone();
        other_time.before = progress(1, NOON + 0.5);
        let mut other_count = fresh.clone();
        other_count.before = progress(2, NOON);
        for wrong in [other_items, never, other_time, other_count] {
            assert_eq!(store.complete_quest(ari, &wrong).await.unwrap(), None);
            assert_eq!(state(store, ari).await, before);
        }
        assert!(store.complete_quest(ari, &fresh).await.unwrap().is_some());
    }
}

/// On D1, something can change after the stats are read and before the statements
/// run. So those have to notice everything themselves.
#[tokio::test]
async fn the_statements_notice_every_change_themselves() {
    let dir = TempDir::new("statements");
    let store = dir.open();
    let ari = add(&store, "Ari", 3).await;
    let good = plan(&store, ari, NOON).await;
    let old = serde_json::to_string(&good.old_stats).unwrap();
    let new = serde_json::to_string(&good.stats).unwrap();
    let [record, change, clean_up, replace] = quests::complete(None);
    let shard = dir.database("shard.db");
    let run = |old: &str, before: &str| {
        let [owners, _, changed] = quests::item_parameters(ari, &good);
        let Progress {
            times,
            completed_at,
        } = good.after;
        let none: Option<u32> = None;
        let recorded: Option<u32> = shard
            .query_row(
                &record,
                params![
                    ari,
                    QUEST,
                    times,
                    completed_at,
                    none,
                    none,
                    old,
                    owners,
                    before
                ],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        let items = shard
            .prepare(&change)
            .unwrap()
            .query_map(
                params![ari, QUEST, times, completed_at, owners, before, changed],
                |_| Ok(()),
            )
            .unwrap()
            .count();
        shard.execute(&clean_up, []).unwrap();
        let params = params![ari, QUEST, times, completed_at, old, new];
        let stats = shard.execute(&replace, params).unwrap();
        (recorded.is_some(), items, stats)
    };
    let untouched = state(&store, ari).await;
    let [_, before, _] = quests::item_parameters(ari, &good);
    assert_eq!(run("{}", &before), (false, 0, 0));
    assert_eq!(run(&old, "[]"), (false, 0, 0));
    assert_eq!(state(&store, ari).await, untouched);
    assert_eq!(run(&old, &before), (true, 2, 1));
    let once = state(&store, ari).await;
    assert_eq!(once.2, good.after.into());
    // The same request again, at the same time.
    assert_eq!(run(&old, &before), (false, 0, 0));
    assert_eq!(state(&store, ari).await, once);
}

#[tokio::test]
async fn only_one_of_two_processes_completes_a_quest() {
    let dir = TempDir::new("processes");
    let (first, second) = (dir.open(), dir.open());
    let ari = add(&first, "Ari", 2).await;
    let plans = [
        plan(&first, ari, NOON).await,
        plan(&second, ari, NOON).await,
    ];
    assert!(
        first
            .complete_quest(ari, &plans[0])
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(second.complete_quest(ari, &plans[1]).await.unwrap(), None);
    // It's still there after a restart.
    drop((first, second));
    let expected = (vec![(APPLE, 1), (PYREAL, 25)], 200, progress(1, NOON));
    assert_eq!(state(&dir.open(), ari).await, expected);
}

#[tokio::test]
async fn quests_go_with_their_character() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari", 2).await, add(store, "Bo", 2).await);
        for id in [ari, bo] {
            let plan = plan(store, id, NOON).await;
            assert!(store.complete_quest(id, &plan).await.unwrap().is_some());
        }
        assert!(store.delete_character("Ari", ari, 10.0).await.unwrap());
        assert_eq!(store.remove_deleted(10.0).await.unwrap(), [ari]);
        assert_eq!(store.quest_progress(ari, QUEST).await.unwrap(), None);
        let kept = store.quest_progress(bo, QUEST).await.unwrap();
        assert_eq!(kept, progress(1, NOON));
    }
}

#[tokio::test]
async fn the_operator_decides_which_quests_there_are() {
    let dir = TempDir::new("operator");
    drop(dir.open());
    let world = dir.database("world.db");
    world
        .execute_batch(
            "UPDATE quests SET thanks = 'It''s mine.', temporary = 0 WHERE id = 1;
             UPDATE quests SET thanks = 'This one is not.' WHERE id = 2;
             INSERT INTO quests (id, npc, wants, gives, amount, experience, wait, thanks, again)
                 VALUES (9, 1000001, 166, 0, 0, 5, 0, 'Yes', 'No');",
        )
        .unwrap();
    let [_, tomas] = temporary();
    let npcs = dir.open().npcs().await.unwrap();
    let [first, second] = &npcs[1].quests[..] else {
        panic!("{npcs:?}")
    };
    let [last] = &npcs[0].quests[..] else {
        panic!("{npcs:?}")
    };
    assert_eq!(first.thanks, "It's mine.");
    assert_eq!(first.again, tomas.quests[0].again);
    assert_eq!((last.id, last.wants, last.experience), (9, 166, 5));
    assert_eq!(*second, tomas.quests[1]);
}

#[test]
fn the_database_refuses_quests_that_cannot_be() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.database("world.db");
    for change in [
        "wait = -1",
        "amount = 65536",
        "amount = -1",
        "experience = -1",
        "experience = 0.5",
        "thanks = ''",
        "again = x'00'",
        "npc = 4294967295",
    ] {
        let update = format!("UPDATE quests SET {change}");
        assert!(world.execute(&update, []).is_err(), "{change}");
    }
    world.execute("UPDATE quests SET wait = 1", []).unwrap();
}

/// Nobody has the item after that, so nobody can read what was written on it.
#[tokio::test]
async fn an_item_that_is_handed_in_loses_its_inscription() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let apples = store.list_items(ari).await.unwrap()[0].id;
        let inscription = Inscription {
            scribe_id: ari,
            scribe: "Ari".into(),
            text: "Ari's".into(),
        };
        assert!(store.inscribe(apples, &inscription).await.unwrap());
        // The stack that's left keeps it.
        for (now, left) in [(NOON, Some(inscription)), (NOON + 1.0, None)] {
            let plan = plan(store, ari, now).await;
            assert!(store.complete_quest(ari, &plan).await.unwrap().is_some());
            assert_eq!(store.inscription(apples).await.unwrap(), left);
        }
    }
}
