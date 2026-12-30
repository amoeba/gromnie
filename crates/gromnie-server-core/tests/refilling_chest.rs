//! Integration tests for the chest in the Cave of Alabree that fills up with random treasure
//! again. When it does, and what happens to things that are left in it, is from retail
//! captures of January 2017: see `world::chests`.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    Command, GameAction, MaterialType, PropertyBool, PropertyInt, WeenieError,
};
use common::examining::{appraise, examine};
use common::items::*;
use common::*;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::treasure::{
    ChanceRecord, DetailsRecord, MagicRecord, TreasureItemRecord, TreasureRecord,
};
use gromnie_server_core::world::World;

const CHEST: u32 = 0x7016_2014;
const DONE: Told = Told::Used(WeenieError::None);

/// Always this many stacks, each of so many of an item.
fn always(stacks: u32, item: u32, amount: u32) -> TreasureRecord {
    let only = |result| {
        vec![ChanceRecord {
            result,
            chance: 1.0,
        }]
    };
    TreasureRecord {
        amounts: only(stacks),
        kinds: only(1),
        items: vec![TreasureItemRecord {
            tier: 1,
            kind: 1,
            item,
            least: amount,
            most: amount,
            chance: 1.0,
        }],
    }
}

/// The chest, half a meter north of where characters enter the world. It always gets two stacks
/// of pyreals and an apple.
fn chest() -> FixtureRecord {
    let mut chest = temporary().into_iter().find(|it| it.id == CHEST).unwrap();
    let [x, y, z] = SPAWN;
    (chest.cell, chest.x, chest.y, chest.z) = (SPAWN_CELL, x, y + 0.5, z);
    let refill = chest.refill.as_mut().unwrap();
    refill.mundane = always(2, PYREAL, 7);
    refill.plain = always(1, APPLE, 1);
    refill.magic = always(0, APPLE, 1);
    chest
}

async fn world_with(chest: FixtureRecord) -> Test {
    let test = Test::with_store(MemoryStore::new().with_fixtures(vec![chest])).await;
    // The chest's clock is at the start of its ten minutes.
    test.server.wait(600 - test.server.now() as u64 % 600);
    test
}

fn use_it() -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[CHEST])
}

/// Open the chest. Returns the IDs of what's in it, in order.
async fn open(player: &mut Player) -> Vec<u32> {
    let told = tell(player, use_it()).await;
    match &told[..] {
        [Told::Holds(CHEST, items), .., DONE] => items.clone(),
        _ => panic!("{told:?}"),
    }
}

async fn close(player: &mut Player) {
    let closes = [Told::Closes(CHEST), Told::Moves(CHEST, Command::Off), DONE];
    assert_eq!(tell(player, use_it()).await, closes);
}

impl Test {
    /// What the store has in the chest, in order: each class, and how many.
    async fn inside(&self) -> Vec<(u32, u32)> {
        let mut items = self.store.inner.list_items(CHEST).await.unwrap();
        items.sort_by_key(|it| it.place);
        items.iter().map(|it| (it.class, it.amount)).collect()
    }

    async fn take(&self, player: &mut Player, item: u32) {
        let told = tell(player, put(item, self.ari, 0)).await;
        let taken = Told::Contains(item, self.ari, 0);
        assert!(told.contains(&taken), "{told:?}");
    }

    async fn bo(&self) -> Player {
        let bo = self.server.add("bob", "Bo").await;
        let mut bo = self.server.enter("bob", bo).await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        bo.send(action(loaded, &[])).await;
        bo.pushed();
        bo
    }
}

const FULL: [(u32, u32); 3] = [(PYREAL, 7), (PYREAL, 7), (APPLE, 1)];

#[tokio::test]
async fn anyone_can_open_it_without_a_key_one_at_a_time() {
    let test = world_with(chest()).await;
    let mut ari = test.play().await;
    let mut bo = test.bo().await;
    ari.pushed();
    let told = tell(&mut ari, use_it()).await;
    let [
        Told::Holds(CHEST, items),
        Told::Moves(CHEST, Command::On),
        new @ ..,
        DONE,
    ] = &told[..]
    else {
        panic!("{told:?}");
    };
    assert_eq!(new.len(), 3);
    assert_eq!(test.inside().await, FULL);
    let used = Told::Status("The Chest is already in use by someone else!".into());
    assert_eq!(tell(&mut bo, use_it()).await, [used, DONE]);
    let first = items.clone();
    close(&mut ari).await;
    bo.pushed();
    assert_eq!(open(&mut bo).await, first);
}

/// In the captures, one that nobody took anything from still had the same after a week.
#[tokio::test]
async fn what_nobody_touched_stays_the_same() {
    let test = world_with(chest()).await;
    let mut ari = test.play().await;
    let first = open(&mut ari).await;
    close(&mut ari).await;
    test.server.wait(100_000);
    assert_eq!(open(&mut ari).await, first);
}

#[tokio::test]
async fn once_something_was_taken_there_is_more_at_the_next_ten_minutes() {
    let test = world_with(chest()).await;
    let mut ari = test.play().await;
    let first = open(&mut ari).await;
    test.take(&mut ari, first[0]).await;
    test.server.wait(590);
    test.take(&mut ari, first[2]).await;
    close(&mut ari).await;
    assert_eq!(open(&mut ari).await, [first[1]]);
    // Whoever looks into it doesn't notice.
    test.server.wait(20);
    assert_eq!(test.inside().await, [(PYREAL, 7)]);
    close(&mut ari).await;

    // The new things come first, and what was left is still there.
    let then = open(&mut ari).await;
    assert_eq!(then.len(), 4);
    assert_eq!(then[3], first[1]);
    assert!(then[..3].iter().all(|it| !first.contains(it)));
    let expected = [(PYREAL, 7), (PYREAL, 7), (APPLE, 1), (PYREAL, 7)];
    assert_eq!(test.inside().await, expected);
    close(&mut ari).await;
    // That was all of it.
    test.server.wait(6000);
    assert_eq!(open(&mut ari).await, then);
}

/// The chest, but it only gets something with this chance: so many apples.
fn sometimes(apples: u32, chance: f32) -> FixtureRecord {
    const NOTHING: u32 = u32::MAX; // No item has this class.
    let mut chest = chest();
    let refill = chest.refill.as_mut().unwrap();
    refill.mundane = always(1, NOTHING, 1);
    refill.plain = always(apples, APPLE, 1);
    let amounts = [(0, 1.0 - chance), (apples, chance)];
    refill.plain.amounts = amounts
        .map(|(result, chance)| ChanceRecord { result, chance })
        .into();
    chest
}

/// If it got nothing, it doesn't count as filled, also with something left in it.
#[tokio::test]
async fn one_that_got_nothing_has_another_chance_at_each_ten_minutes() {
    let test = world_with(sometimes(2, 0.1)).await;
    let mut ari = test.play().await;
    let mut taken = false;
    for _ in 0..1000 {
        let items = open(&mut ari).await;
        if items.len() == 2 && !taken {
            test.take(&mut ari, items[0]).await;
            taken = true;
        } else if items.len() == 3 {
            return;
        }
        close(&mut ari).await;
        test.server.wait(600);
    }
    panic!("it never got more");
}

/// Retail's were never empty, but some of our treasure has no item yet.
#[tokio::test]
async fn an_empty_one_also_waits_for_the_next_ten_minutes() {
    let test = world_with(sometimes(1, 0.5)).await;
    let mut ari = test.play().await;
    for _ in 0..200 {
        let items = open(&mut ari).await;
        close(&mut ari).await;
        if !items.is_empty() {
            assert_eq!(test.inside().await, [(APPLE, 1)]);
            return;
        }
        assert!(open(&mut ari).await.is_empty(), "not yet");
        close(&mut ari).await;
        test.server.wait(600);
    }
    panic!("it's always empty");
}

/// What's in it is stored, but not when something was taken.
#[tokio::test]
async fn a_restart_neither_loses_nor_adds_anything() {
    let mut test = world_with(chest()).await;
    let mut ari = test.play().await;
    let first = open(&mut ari).await;
    test.take(&mut ari, first[0]).await;
    drop(ari);
    test.server.world = Arc::new(World::new());
    test.server.wait(700);
    let mut ari = test.play().await;
    assert_eq!(open(&mut ari).await, first[1..]);
    for item in &first[1..] {
        test.take(&mut ari, *item).await;
    }
    drop(ari);
    // An empty one is full again.
    test.server.world = Arc::new(World::new());
    let mut ari = test.play().await;
    assert_eq!(open(&mut ari).await.len(), 3);
    assert_eq!(test.has().await.len(), 3);
    assert_eq!(test.inside().await, FULL);
}

#[tokio::test]
async fn it_is_filled_later_if_the_store_fails() {
    let test = world_with(chest()).await;
    let mut ari = test.play().await;
    let failed = [Told::Used(WeenieError::ActionCancelled)];
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_it()).await, failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    let first = open(&mut ari).await;
    assert_eq!(test.inside().await, FULL);
    test.take(&mut ari, first[0]).await;
    close(&mut ari).await;

    test.server.wait(600);
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_it()).await, failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(open(&mut ari).await.len(), 5);
}

/// In the captures, there were one or two in every such chest.
#[tokio::test]
async fn it_gets_items_with_spells() {
    const WAR_AXE: u32 = 31769;
    const BLOOD_DRINKER: u32 = 35;
    let only = |result| {
        vec![ChanceRecord {
            result,
            chance: 1.0,
        }]
    };
    let axes = DetailsRecord {
        tier: 1,
        item: WAR_AXE,
        workmanships: only(1),
        materials: only(MaterialType::Pine as u32),
        colors: None,
        armors: None,
        worth: 360.0,
        lighter: 0,
        weapon: None,
        magic: Some(vec![MagicRecord {
            slot: 1,
            spell: BLOOD_DRINKER,
            level: 1,
            chance: 1.0,
            name: "Blood Drinker".into(),
        }]),
    };
    let mut chest = chest();
    chest.refill.as_mut().unwrap().magic = always(1, WAR_AXE, 1);
    let store = MemoryStore::new()
        .with_fixtures(vec![chest])
        .with_treasure_details(vec![axes]);
    let test = Test::with_store(store).await;
    let mut ari = test.play().await;
    let axe = *open(&mut ari).await.last().unwrap();
    let spells = appraise(&mut ari, axe).await.spell_book.unwrap().list;
    let spells: Vec<_> = spells.iter().map(|it| u32::from(it.id.0)).collect();
    assert_eq!(spells, [BLOOD_DRINKER]);
}

/// Things that nobody wants pile up, but only until it's full.
#[tokio::test]
async fn it_never_has_more_than_it_can_hold() {
    let mut chest = chest();
    let refill = chest.refill.as_mut().unwrap();
    refill.mundane = always(32, PYREAL, 7);
    refill.plain = always(32, APPLE, 1);
    let test = world_with(chest).await;
    let mut ari = test.play().await;
    for expected in [64, 120, 120] {
        let items = open(&mut ari).await;
        assert_eq!(items.len(), expected);
        // The last one is the oldest.
        test.take(&mut ari, items[expected - 1]).await;
        close(&mut ari).await;
        test.server.wait(600);
    }
}

/// Retail said this about chests of this class, without anything about a lock.
#[tokio::test]
async fn examining_it_shows_what_it_weighs_with_everything_in_it() {
    let test = world_with(chest()).await;
    let mut ari = test.play().await;
    open(&mut ari).await;
    close(&mut ari).await;
    let answer = appraise(&mut ari, CHEST).await;
    let bools = &answer.bool_properties.as_ref().unwrap().table;
    assert_eq!(bools.len(), 1);
    assert_eq!(bools.get(&PropertyBool::Open), Some(&false));
    let seen = examine(&mut ari, CHEST).await;
    let of = |key: PropertyInt| seen.ints.get(&(key as u32)).copied();
    assert_eq!(of(PropertyInt::Value), Some(2500));
    // The apple weighs 50. Pyreals weigh nothing.
    assert_eq!(of(PropertyInt::EncumbranceVal), Some(9050));
    assert_eq!(seen.ints.len(), 2);
}

/// As one that lies in the world: a quest item from a chest gives a stamp, and nobody can take
/// the next one until they waited. ACE does that too.
#[tokio::test]
async fn nobody_takes_a_quest_item_again_too_early() {
    const AXE: u32 = 5027;
    const WAIT: u64 = 20 * 60 * 60;
    let mut chest = chest();
    chest.refill.as_mut().unwrap().plain = always(1, AXE, 1);
    let test = world_with(chest).await;
    let mut ari = test.play().await;
    let first = open(&mut ari).await;
    test.take(&mut ari, first[2]).await;
    // The other things in it are for everyone.
    test.take(&mut ari, first[0]).await;
    close(&mut ari).await;
    test.server.wait(600);
    let next = open(&mut ari).await;
    let reason = WeenieError::YouHaveSolvedThisQuestTooRecently;
    let refused = [
        Told::Mistake(reason.clone()),
        Told::Text("You may complete this quest again in 19h 50m 0s.".into()),
        Told::Refused(next[2], reason),
    ];
    let again = tell(&mut ari, put(next[2], test.ari, 0)).await;
    assert_eq!(again, refused);
    assert!(test.inside().await.contains(&(AXE, 1)));

    test.server.wait(WAIT);
    test.take(&mut ari, next[2]).await;
    let stamp = test.store.inner.stamp(test.ari, "AxeBrogordQuest").await;
    assert_eq!(stamp.unwrap().unwrap().times, 2);
}

/// Otherwise, they could take as many as they like.
#[tokio::test]
async fn nobody_takes_an_item_whose_quest_is_unknown() {
    const AXE: u32 = 5027;
    let mut chest = chest();
    chest.refill.as_mut().unwrap().plain = always(1, AXE, 1);
    let test = world_with(chest).await;
    test.store.without_quests.store(true, Ordering::Relaxed);
    let mut ari = test.play().await;
    let items = open(&mut ari).await;
    let refused = tell(&mut ari, put(items[2], test.ari, 0)).await;
    let refusal = Told::Refused(items[2], WeenieError::ActionCancelled);
    assert_eq!(refused, [refusal]);
    assert!(test.inside().await.contains(&(AXE, 1)));
    let stamp = test.store.inner.stamp(test.ari, "AxeBrogordQuest").await;
    assert_eq!(stamp.unwrap(), None);
    // The other things in it have no quest.
    test.take(&mut ari, items[0]).await;
}
