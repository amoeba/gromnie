//! Items have to be handed in in the same way in every store: completely or not at
//! all, and never twice.

use std::path::PathBuf;

use asheron_rs::enums::ContractId;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::contracts::Tracked;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::hand_ins::{self, HandIn};
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::own::{Own, Values};
use gromnie_server_core::items::{NewItem, Stack};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::stamps::{Stamp, StampChange};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::types::Null;
use rusqlite::{Connection, OptionalExtension, params};

const AXE: u32 = 5027;
const APPLE: u32 = 258;
const PYREAL: u32 = 273;
const CONTRACT: u32 = ContractId::Contract185FindTheBarkeeper as u32;
const OTHER_CONTRACT: u32 = ContractId::Contract189FindThePathwarden as u32;
const QUEST: &str = "BartenderFound1111";
const OTHER_QUEST: &str = "PathwardenFound1111";
const NOON: f64 = 1_798_286_400.25;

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
    let items = [(AXE, 1), (APPLE, amount)].map(|(class, amount)| NewItem::new(class, amount));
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
    plan_reward(store, id, Some(class), &[], None).await
}

/// Get 200 experience, these items and this stamp, for an item of this class or for
/// nothing.
async fn plan_reward(
    store: &dyn Store,
    id: u32,
    class: Option<u32>,
    gifts: &[(u32, u16)],
    stamp: Option<StampChange>,
) -> HandIn {
    let records = store.list_items(id).await.unwrap();
    let definitions = store.item_definitions(&[AXE, APPLE, PYREAL]).await.unwrap();
    let definitions = by_class(definitions);
    let gifts = gifts.iter().map(|(class, amount)| {
        let definition = definitions[class].as_ref().clone();
        Stack::new(definition, u32::from(*amount)).unwrap()
    });
    let gifts: Vec<_> = gifts.collect();
    let (mut inventory, _) = Inventory::new(records, &definitions);
    if let Some(stamp) = stamp {
        inventory.stamp_with(stamp);
    }
    let mut items = inventory.contents(0);
    let item = class.map(|class| items.find(|item| item.stack.class() == class).unwrap().id);
    let old_stats = store.get_stats(id).await.unwrap().unwrap();
    let mut stats = old_stats.clone();
    stats.gain_experience(200);
    HandIn {
        deal: inventory.hand_in(item, &gifts).unwrap().deal,
        old_stats,
        stats,
        contract: None,
        second_stamp: None,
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

/// Such as a full bag of salvage from a Pathwarden
#[tokio::test]
async fn a_gift_keeps_values_of_its_own() {
    let granite = 33620;
    let values = Values {
        material: Some(67),
        workmanship: Some(50),
        items: Some(10),
        ..Values::default()
    };
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 1).await;
        let definitions = store.item_definitions(&[granite]).await.unwrap();
        let definition = &by_class(definitions)[&granite];
        let bag = Stack::with_own(definition, 1, None, Own::new(values.clone())).unwrap();
        let mut hand_in = plan(store, ari, APPLE).await;
        let records = store.list_items(ari).await.unwrap();
        let apple = records.iter().find(|item| item.class == APPLE).unwrap().id;
        let definitions = store.item_definitions(&[AXE, APPLE]).await.unwrap();
        let (inventory, _) = Inventory::new(records, &by_class(definitions));
        hand_in.deal = inventory.hand_in(Some(apple), &[bag]).unwrap().deal;
        let moved = store.hand_in(ari, &hand_in).await.unwrap().unwrap();
        let items = store.list_items(ari).await.unwrap();
        let given = items.iter().find(|item| item.id == moved.new_ids[0]);
        let given = given.map(|item| (item.class, item.uses, item.own.as_deref()));
        let own = "material=67;workmanship=50;items=10";
        assert_eq!(given, Some((granite, None, Some(own))));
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

/// NPCs can also give something for nothing, or for a stamp. All of it comes together.
#[tokio::test]
async fn gifts_and_stamps_come_with_the_reward() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari", 2).await, add(store, "Bo", 1).await);
        let once = StampChange::new(QUEST, None, NOON);
        let gifts = [(PYREAL, 500), (APPLE, 1)];
        let first = plan_reward(store, ari, None, &gifts, Some(once.clone())).await;
        let moved = store.hand_in(ari, &first).await.unwrap().unwrap();
        assert_eq!(moved.new_ids.len(), 2);
        // Sorted by class
        let has = vec![(APPLE, 1), (APPLE, 2), (PYREAL, 500), (AXE, 1)];
        let rewarded = (has, 200);
        assert_eq!(state(store, ari).await, rewarded);
        assert_eq!(store.stamp(ari, QUEST).await.unwrap(), once.after);
        for id in [ari, bo] {
            assert_eq!(store.hand_in(id, &first).await.unwrap(), None);
        }
        assert_eq!(state(store, ari).await, rewarded);
        assert_eq!(store.stamp(bo, QUEST).await.unwrap(), None);

        // Nothing happens if there's another stamp than expected.
        let earlier = Stamp {
            stamped_at: NOON - 1.0,
            ..once.given().unwrap()
        };
        let more = Stamp {
            times: 2,
            ..once.given().unwrap()
        };
        for before in [None, Some(earlier), Some(more)] {
            let stamp = StampChange::new(QUEST, before, NOON + 9.0);
            let wrong = plan_reward(store, ari, None, &gifts, Some(stamp)).await;
            assert_eq!(store.hand_in(ari, &wrong).await.unwrap(), None);
            assert_eq!(state(store, ari).await, rewarded);
            assert_eq!(store.stamp(ari, QUEST).await.unwrap(), once.after);
        }

        // A stamp and experience alone are fine too.
        let twice = StampChange::new(QUEST, once.after, NOON + 9.0);
        let second = plan_reward(store, ari, None, &[], Some(twice.clone())).await;
        let moved = store.hand_in(ari, &second).await.unwrap().unwrap();
        assert!(moved.new_ids.is_empty());
        assert_eq!(state(store, ari).await, (rewarded.0, 400));
        assert_eq!(store.stamp(ari, QUEST).await.unwrap(), twice.after);

        // An item for another
        let swap = plan_reward(store, bo, Some(AXE), &[(PYREAL, 5)], None).await;
        assert!(store.hand_in(bo, &swap).await.unwrap().is_some());
        let swapped = vec![(APPLE, 1), (PYREAL, 5)];
        assert_eq!(state(store, bo).await, (swapped, 200));
    }
}

/// Some rewards count for two quests at once: both or neither.
#[tokio::test]
async fn a_second_stamp_comes_with_the_reward() {
    for store in stores() {
        let store = store.as_ref();
        let ari = add(store, "Ari", 2).await;
        let stamp = |quest, before, now| StampChange::new(quest, before, now);
        let (first, second) = (
            stamp(QUEST, None, NOON),
            stamp(OTHER_QUEST, None, NOON + 1.0),
        );
        let mut both = plan_reward(store, ari, None, &[], Some(first.clone())).await;
        both.second_stamp = Some(second.clone());
        assert!(store.hand_in(ari, &both).await.unwrap().is_some());
        let has = async |quest| store.stamp(ari, quest).await.unwrap();
        assert_eq!(has(QUEST).await, first.after);
        assert_eq!(has(OTHER_QUEST).await, second.after);

        // Either can be another one than expected.
        for (one, other) in [
            (stamp(QUEST, None, NOON), second.after),
            (stamp(QUEST, first.after, NOON + 2.0), None),
        ] {
            let mut wrong = plan_reward(store, ari, None, &[(PYREAL, 5)], Some(one)).await;
            wrong.second_stamp = Some(stamp(OTHER_QUEST, other, NOON + 2.0));
            assert_eq!(store.hand_in(ari, &wrong).await.unwrap(), None);
            assert_eq!(has(QUEST).await, first.after);
            assert_eq!(has(OTHER_QUEST).await, second.after);
            assert_eq!(state(store, ari).await.1, 200);
        }
    }
}

/// A quest that counts kills ends like that: one stamp is new, and the counter is gone.
#[tokio::test]
async fn a_reward_can_erase_a_stamp() {
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari", 2).await, add(store, "Bo", 1).await);
        let done = StampChange::new(OTHER_QUEST, None, NOON + 1.0);
        // The new stamp can come first or last.
        for (id, erases_first) in [(ari, false), (bo, true)] {
            let has = async || {
                let [first, second] = [QUEST, OTHER_QUEST].map(|it| store.stamp(id, it));
                [first.await.unwrap(), second.await.unwrap()]
            };
            let begun = StampChange::set(QUEST, None, 0, NOON);
            let begin = plan_reward(store, id, None, &[], Some(begun.clone())).await;
            assert!(store.hand_in(id, &begin).await.unwrap().is_some());
            let counted = store.count_kill(id, QUEST, 9, false, NOON).await;
            assert_eq!(counted.unwrap(), Some(1));
            let [counter, _] = has().await;
            // Nothing happens if there was another kill than expected.
            for (before, expected) in [
                (begun.after, None),
                (None, None),
                (counter, Some([None, done.after])),
            ] {
                let mut stamps = [done.clone(), StampChange::erase(QUEST, before)];
                if erases_first {
                    stamps.reverse();
                }
                let [first, second] = stamps;
                let mut hand_in = plan_reward(store, id, None, &[], Some(first)).await;
                hand_in.second_stamp = Some(second);
                let handed_in = store.hand_in(id, &hand_in).await.unwrap();
                assert_eq!(handed_in.is_some(), expected.is_some());
                assert_eq!(has().await, expected.unwrap_or([counter, None]));
            }
            assert_eq!(
                store.count_kill(id, QUEST, 9, false, NOON).await.unwrap(),
                None
            );
            let left = store.tracked(id).await.unwrap().quests;
            let left: Vec<_> = left
                .iter()
                .map(|(it, stamp)| (&**it, stamp.times))
                .collect();
            assert_eq!(left, [(OTHER_QUEST, 1)]);
        }
    }
}

/// The same for contracts, which can come alone too.
#[tokio::test]
async fn contracts_come_with_the_reward_until_they_are_abandoned() {
    let stamp = Stamp {
        times: 1,
        stamped_at: NOON,
    };
    let has = |contracts: &[u32], quests: &[&str]| Tracked {
        contracts: contracts.into(),
        quests: quests.iter().map(|it| (it.to_string(), stamp)).collect(),
    };
    for store in stores() {
        let store = store.as_ref();
        let (ari, bo) = (add(store, "Ari", 2).await, add(store, "Bo", 1).await);
        assert_eq!(store.tracked(ari).await.unwrap(), has(&[], &[]));
        let once = StampChange::new(QUEST, None, NOON);
        let mut first = plan_reward(store, ari, None, &[], Some(once)).await;
        first.contract = Some(OTHER_CONTRACT);
        assert!(store.hand_in(ari, &first).await.unwrap().is_some());
        // The second time, she has it already.
        for contract in [CONTRACT, CONTRACT] {
            let mut next = plan_reward(store, ari, None, &[], None).await;
            next.contract = Some(contract);
            assert!(store.hand_in(ari, &next).await.unwrap().is_some());
        }
        let both = has(&[CONTRACT, OTHER_CONTRACT], &[QUEST]);
        assert_eq!(store.tracked(ari).await.unwrap(), both);
        // This one is planned with what she had before.
        first.contract = Some(1);
        assert_eq!(store.hand_in(ari, &first).await.unwrap(), None);
        assert_eq!(store.tracked(ari).await.unwrap(), both);

        store.abandon_contract(bo, CONTRACT).await.unwrap();
        assert_eq!(store.tracked(bo).await.unwrap(), has(&[], &[]));
        assert_eq!(store.tracked(ari).await.unwrap(), both);
        for _ in 0..2 {
            store.abandon_contract(ari, CONTRACT).await.unwrap();
            let left = has(&[OTHER_CONTRACT], &[QUEST]);
            assert_eq!(store.tracked(ari).await.unwrap(), left);
        }

        // They go with their character.
        let mut other = plan_reward(store, bo, None, &[], None).await;
        other.contract = Some(CONTRACT);
        assert!(store.hand_in(bo, &other).await.unwrap().is_some());
        assert!(store.delete_character("Ari", ari, 10.0).await.unwrap());
        assert_eq!(store.remove_deleted(10.0).await.unwrap(), [ari]);
        assert_eq!(store.tracked(ari).await.unwrap(), has(&[], &[]));
        assert_eq!(store.tracked(bo).await.unwrap(), has(&[CONTRACT], &[]));
    }
}

#[tokio::test]
async fn stores_have_the_same_contracts() {
    let [memory, sqlite] = stores();
    let contracts = memory.contracts().await.unwrap();
    assert_eq!(contracts.len(), 6);
    assert_eq!(sqlite.contracts().await.unwrap(), contracts);
}

/// On D1, something can change after the stats are read and before the statements
/// run. So those have to notice everything themselves.
#[tokio::test]
async fn the_statements_notice_every_change_themselves() {
    let dir = TempDir::new("statements");
    let store = dir.open();
    let ari = add(&store, "Ari", 2).await;
    let once = StampChange::new(QUEST, None, NOON);
    let mut axe = plan_reward(&store, ari, Some(AXE), &[], Some(once.clone())).await;
    axe.contract = Some(CONTRACT);
    let apple = plan(&store, ari, APPLE).await;
    let shard = dir.database("shard.db");
    // How many rows each statement returned or changed, apart from the clean-up.
    let run = |hand_in: &HandIn, before: Option<&str>| {
        let old = serde_json::to_string(&hand_in.old_stats).unwrap();
        let new = serde_json::to_string(&hand_in.stats).unwrap();
        let marked = hand_ins::marked(&new);
        let [mark, record, erase, give, change, clean_up, unmark] = hand_ins::hand_in(None);
        let [owners, had, changed] = hand_ins::item_parameters(ari, hand_in);
        let before = before.unwrap_or(&had);
        let [stamp, second] = hand_in.stamps();
        assert_eq!(second, None);
        let quest = stamp.map(|stamp| &stamp.quest);
        let numbers =
            |stamp: Option<Stamp>| (stamp.map(|it| it.times), stamp.map(|it| it.stamped_at));
        let (times, time) = numbers(stamp.and_then(|stamp| stamp.before));
        let none = Null;
        let params = params![
            ari, old, marked, owners, before, quest, times, time, none, none, none
        ];
        let is_marked = shard.query_row(&mark, params, |_| Ok(())).optional();
        let is_marked = usize::from(is_marked.unwrap().is_some());
        let (times, time) = numbers(stamp.and_then(|stamp| stamp.after));
        let params = params![ari, marked, quest, times, time];
        let stamps = shard.execute(&record, params).unwrap();
        let [erased, _] = hand_in.erased();
        let params = params![ari, marked, erased, none];
        assert_eq!(shard.execute(&erase, params).unwrap(), 0);
        let params = params![ari, marked, hand_in.contract];
        let contracts = shard.execute(&give, params).unwrap();
        let mut change = shard.prepare(&change).unwrap();
        let params = params![ari, marked, owners, before, changed];
        let items = change.query_map(params, |_| Ok(())).unwrap().count();
        shard.execute(&clean_up, []).unwrap();
        let stats = shard.execute(&unmark, params![ari, marked, new]).unwrap();
        [is_marked, stamps, contracts, items, stats]
    };
    let untouched = state(&store, ari).await;
    assert_eq!(run(&axe, Some("[]")), [0; 5]);
    let late = StampChange::new(QUEST, once.after, NOON);
    let late = plan_reward(&store, ari, Some(AXE), &[], Some(late)).await;
    assert_eq!(run(&late, None), [0; 5]);
    assert_eq!(state(&store, ari).await, untouched);
    assert_eq!(store.stamp(ari, QUEST).await.unwrap(), None);
    assert_eq!(run(&axe, None), [1; 5]);
    let after = (vec![(APPLE, 2)], 200);
    assert_eq!(state(&store, ari).await, after);
    // The same request again, and another one that ends with the same stats.
    for hand_in in [&axe, &apple] {
        assert_eq!(run(hand_in, None), [0; 5]);
        assert_eq!(state(&store, ari).await, after);
    }
    // One with the right items and stats, but without the stamp that came since
    let again = plan_reward(&store, ari, Some(APPLE), &[], Some(once.clone())).await;
    assert_eq!(run(&again, None), [0; 5]);
    assert_eq!(store.stamp(ari, QUEST).await.unwrap(), once.after);
    let without = plan(&store, ari, APPLE).await;
    assert_eq!(run(&without, None), [1, 0, 0, 1, 1]);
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
             INSERT INTO npc_emotes (npc, category, item, quest, step, action, delay, text, gift, stat, amount, min, max, percent)
                 VALUES (1000001, 6, 166, '', 2, 62, 0.5, '', 0, 0, 5, 0, 0, 0.0), (1000001, 6, 166, '', 1, 10, 0.0, 'Yes', 0, 0, 0, 0, 0, 0.0);",
        )
        .unwrap();
    let [greeter, flinrala, ..] = temporary();
    let npcs = dir.open().npcs().await.unwrap();
    let emotes = |id| &npcs.iter().find(|npc| npc.id == id).unwrap().emotes;
    let mut expected = flinrala.emotes;
    expected[1].text = "It's mine.".into();
    assert_eq!(*emotes(flinrala.id), expected);
    let theirs = emotes(greeter.id).iter();
    let theirs = theirs.map(|emote| (emote.step, emote.action, emote.delay, emote.amount));
    assert_eq!(
        theirs.collect::<Vec<_>>(),
        [(1, 10, 0.0, 0), (2, 62, 0.5, 5)]
    );
}

/// Databases from before NPCs turned have no rows for that. What the operator kept there, with the
/// steps that it had then, still comes at the same place, and nothing comes twice.
#[tokio::test]
async fn npcs_that_turn_now_still_do_what_the_operator_decided() {
    let dir = TempDir::new("turns");
    drop(dir.open());
    let world = dir.database("world.db");
    let run = |sql: &str| world.execute(sql, []).unwrap();
    assert!(run("DELETE FROM npc_emotes WHERE action = 12") > 10);
    let kept = "UPDATE npc_emotes SET temporary = 0,";
    // Flinrala's reward, and what Buckminster asks first
    let reward = "npc = 5033 AND item = 5027 AND step = 4 AND action = 62";
    assert_eq!(run(&format!("{kept} amount = 7 WHERE {reward}")), 1);
    let asks = "npc = 44891 AND category = 7 AND step = 1 AND action = 21";
    assert_eq!(run(&format!("{kept} delay = 0.0 WHERE {asks}")), 1);
    let mut expected = temporary();
    expected.sort_by_key(|npc| npc.id);
    let mut emotes = expected.iter_mut().flat_map(|npc| &mut npc.emotes);
    let reward = emotes.find(|emote| (emote.item, emote.action) == (AXE, 62));
    reward.unwrap().amount = 7;
    assert_eq!(dir.open().npcs().await.unwrap(), expected);
}

/// Whether someone can do a quest is up to the operator, and so is what NPCs give.
#[tokio::test]
async fn the_operator_decides_about_quests_and_gifts() {
    let dir = TempDir::new("quests");
    drop(dir.open());
    let world = dir.database("world.db");
    world
        .execute_batch(
            "UPDATE quest_definitions SET min_delta = 60, max_solves = 3, temporary = 0 WHERE name = 'BartenderFound1111';
             UPDATE npc_emotes SET gift = 258, amount = 2, temporary = 0 WHERE gift = 273;",
        )
        .unwrap();
    // What comes after an `@` isn't part of the name.
    let is_about = |emote: &EmoteRecord| emote.text.split('@').next() == Some(QUEST);
    let mut expected = temporary();
    expected.sort_by_key(|npc| npc.id);
    let mut changed = (0, 0);
    for emote in expected.iter_mut().flat_map(|npc| &mut npc.emotes) {
        if is_about(emote) {
            (emote.min_delta, emote.max_solves) = (Some(60), Some(3));
            changed.0 += 1;
        }
        if emote.gift == PYREAL {
            (emote.gift, emote.amount) = (APPLE, 2);
            changed.1 += 1;
        }
    }
    assert!(changed.0 > 1 && changed.1 == 1, "{changed:?}");
    assert_eq!(dir.open().npcs().await.unwrap(), expected);
}

#[test]
fn the_database_refuses_emotes_that_cannot_be() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.database("world.db");
    for change in [
        "delay = -1.0",
        "percent = -0.1",
        "min = -1",
        "delay = 60.5",
        "delay = 'soon'",
        "stat = -1",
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

/// An NPC can take more than one stack has, and give something for it.
#[tokio::test]
async fn stores_agree_about_taking_several_stacks() {
    for store in stores() {
        let store = store.as_ref();
        store.create_account("ari", "pw", 0.0).await.unwrap();
        let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
        let items = [(AXE, 1), (APPLE, 5), (APPLE, 3)];
        let items = items.map(|(class, amount)| NewItem::new(class, amount));
        let added = store.create_character("ari", "Ari", setup, 0.0, Some(&stats), &items);
        let AddCharacter::Added(ari) = added.await.unwrap() else {
            panic!("couldn't add Ari");
        };
        let definitions = store.item_definitions(&[AXE, APPLE, PYREAL]).await;
        let definitions = by_class(definitions.unwrap());
        let records = store.list_items(ari).await.unwrap();
        let (inventory, _) = Inventory::new(records, &definitions);
        let coins = Stack::new(definitions[&PYREAL].as_ref().clone(), 10).unwrap();
        assert!(inventory.hand_over(None, &[(APPLE, 9)], &[]).is_err());
        let exchange = inventory.hand_over(None, &[(APPLE, 7)], &[coins]).unwrap();
        let hand_in = HandIn {
            deal: exchange.deal,
            ..plan(store, ari, APPLE).await
        };
        assert!(store.hand_in(ari, &hand_in).await.unwrap().is_some());
        let left = (vec![(APPLE, 1), (PYREAL, 10), (AXE, 1)], 200);
        assert_eq!(state(store, ari).await, left);
        assert_eq!(store.hand_in(ari, &hand_in).await.unwrap(), None);
        assert_eq!(state(store, ari).await, left);
    }
}
