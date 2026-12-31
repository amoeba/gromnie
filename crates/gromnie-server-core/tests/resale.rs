//! Integration tests for what vendors sell again after players sold it to them.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, PropertyInt, PropertyString};
use asheron_rs::gameevents::VendorVendorInfo;
use asheron_rs::types::ItemProfile;
use common::allegiance::{events, words};
use common::examining::appraise;
use common::items::*;
use common::vendors::*;
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::books::PageChange;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::Store;

/// Someone who buys nearly everything for 0.9 times its value, and sells it for all of it.
fn dealer() -> NpcRecord {
    let mut dealer = vendor();
    let shop = dealer.shop.as_mut().unwrap();
    shop.kinds = u32::MAX;
    shop.max_value = 1_000_000;
    dealer
}

/// The ID, amount and value of each thing in the window that players sold.
fn resold(received: &[Received]) -> Vec<(u32, i32, u32)> {
    let windows = events(received, SHOP);
    let window: VendorVendorInfo = read(windows.last().expect("a window"));
    let wares = window.items.list.iter().filter_map(|item| match item {
        ItemProfile::TypeNeg1(item) if item.packed_amount != -1 => Some((
            item.object_id.0,
            item.packed_amount & 0x00FF_FFFF,
            item.weenie_description.value.unwrap_or(0),
        )),
        ItemProfile::TypeNeg1(_) => None,
        other => panic!("not what retail sent: {other:?}"),
    });
    wares.collect()
}

/// A Chainmail Girth that's worth this much.
fn girth(value: u32) -> NewItem {
    let value = Some(value);
    special(
        415,
        Values {
            value,
            ..Values::default()
        },
    )
}

const COINS: u32 = 5_000;
const HANDY_KIT: u32 = 628;
const ADEPT_KIT: u32 = 629;
const PARCHMENT: u32 = 365;
const LETTER_FROM_HOME: u32 = 30988;
const SOLD_OUT: &str = "You can't buy that.";

/// Ari with these items, and Bo with that many pyreals, both at the dealer.
async fn both(items: &[NewItem]) -> (Test, Player, Player, Vec<u32>) {
    let test = Test::with_npcs(vec![dealer()]).await;
    test.server.add("bob", "Bo").await;
    test.give_to("Bo", PYREAL, COINS).await;
    let ids = test.fill(items).await;
    let (ari, bo) = enter(&test).await;
    (test, ari, bo, ids)
}

async fn enter(test: &Test) -> (Player, Player) {
    let bo = test.store.find("Bo").await;
    let ari = test.play().await;
    let mut bo = test.server.enter("bob", bo).await;
    bo.pushed();
    (ari, bo)
}

/// How much of a class someone has: the ID, amount and uses of each item.
async fn has(test: &Test, owner: u32, class: u32) -> Vec<(u32, u32, Option<u16>)> {
    let items = test.store.inner.list_items(owner).await.unwrap();
    let items = items.iter().filter(|item| item.class == class);
    items.map(|it| (it.id, it.amount, it.uses)).collect()
}

async fn coins(test: &Test, owner: u32) -> u32 {
    has(test, owner, PYREAL).await.iter().map(|it| it.1).sum()
}

/// How many items the vendor has in the store.
async fn stored(test: &Test) -> usize {
    let items = test.store.inner.list_items(dealer().id).await;
    items.unwrap().len()
}

fn all(items: &[u32]) -> Vec<(u32, u32)> {
    items.iter().map(|id| (*id, 1)).collect()
}

/// Use one of Ari's kits this often.
async fn use_kit(test: &Test, kit: u32, times: usize) {
    let store = &test.store.inner;
    let known = by_class(
        store
            .item_definitions(&[ADEPT_KIT, HANDY_KIT])
            .await
            .unwrap(),
    );
    for _ in 0..times {
        let items = store.list_items(test.ari).await.unwrap();
        let used = Inventory::new(items, &known).0.use_once(kit).unwrap();
        let stored = store.make_deal(test.ari, &used.deal).await.unwrap();
        assert!(stored.is_some());
    }
}

/// In several messages, as one can't have this many.
async fn sell_many(player: &mut Player, items: &[u32]) {
    for items in items.chunks(20) {
        let received = player.send(sell(&all(items))).await;
        assert_eq!(texts(&received), Vec::<String>::new());
    }
}

async fn look(player: &mut Player) -> Vec<(u32, i32, u32)> {
    let using = game_action(GameAction::InventoryUseEvent as u32, &words(&[dealer().id]));
    resold(&player.send(using).await)
}

/// In the captures, everything that wasn't meant to be destroyed was for sale then: 2,837 of 2,884
/// things, with the same ID and value.
#[tokio::test]
async fn someone_else_can_buy_what_a_player_sold() {
    let test = customer(vec![dealer()]).await;
    let bob = test.server.add("bob", "Bob").await;
    test.give_to("Bob", PYREAL, 5_000).await;
    let girth = test.fill(&[girth(2030)]).await[0];
    let mut ari = test.play().await;
    let mut bo = test.server.enter("bob", bob).await;

    let before = test.store.inner.list_items(test.ari).await.unwrap();
    let sold = before.iter().find(|item| item.id == girth).unwrap();
    assert_eq!(look(&mut bo).await, []);
    let received = ari.send(sell(&[(girth, 1)])).await;
    assert_eq!(resold(&received), [(girth, 1, 2030)]);

    assert_eq!(look(&mut bo).await, [(girth, 1, 2030)]);
    let received = bo.send(buy(&[(girth, 1)])).await;
    assert_eq!(resold(&received), []);
    assert_eq!(look(&mut ari).await, []);

    let has = test.store.inner.list_items(bob).await.unwrap();
    let bought = has.iter().find(|item| item.id == girth).unwrap();
    assert_eq!((bought.class, &bought.own), (sold.class, &sold.own));
    let coins = has.iter().find(|item| item.class == PYREAL).unwrap();
    assert_eq!(coins.amount, 5_000 - 2_030);
}

/// The mana that a stone holds is its own.
#[tokio::test]
async fn full_mana_stones_keep_their_mana_at_a_vendor() {
    const LESSER_MANA_STONE: u32 = 2434;
    let stone = |mana| {
        special(
            LESSER_MANA_STONE,
            Values {
                mana,
                ..Values::default()
            },
        )
    };
    let empty = NewItem::new(LESSER_MANA_STONE, 1);
    let (_test, mut ari, mut bo, ids) = both(&[stone(Some(70)), stone(Some(90)), empty]).await;
    ari.send(sell(&all(&ids))).await;
    let sold = [(ids[2], 1, 500), (ids[1], 1, 500), (ids[0], 1, 500)];
    assert_eq!(look(&mut bo).await, sold);
    bo.send(buy(&[(ids[0], 1)])).await;
    assert_eq!(look(&mut bo).await, sold[..2]);
    let seen = appraise(&mut bo, ids[0]).await.int_properties.unwrap();
    assert_eq!(seen.table[&PropertyInt::ItemCurMana], 70);
}

/// In the captures, that's so for all 343 sales of several things that weren't shown as one.
#[tokio::test]
async fn the_last_thing_sold_comes_first() {
    let (_test, mut ari, mut bo, ids) = both(&[girth(10), girth(20), girth(30)]).await;
    ari.send(sell(&all(&ids[1..]))).await;
    let sold = [(ids[2], 1, 30), (ids[1], 1, 20)];
    assert_eq!(look(&mut bo).await, sold);
    let received = ari.send(sell(&all(&ids[..1]))).await;
    assert_eq!(resold(&received), [sold[0], sold[1], (ids[0], 1, 10)]);
}

/// In the captures, these had the ID of the last one, and what came later was added to that.
#[tokio::test]
async fn things_as_good_as_new_are_shown_as_one() {
    let kit = NewItem::new(ADEPT_KIT, 1);
    let kits = [(); 5].map(|()| kit.clone());
    let (test, mut ari, mut bo, ids) = both(&kits).await;
    let bob = test.store.find("Bo").await;
    ari.send(sell(&all(&ids[..3]))).await;
    assert_eq!(look(&mut bo).await, [(ids[2], 3, 50)]);
    ari.send(sell(&all(&ids[3..]))).await;
    assert_eq!(look(&mut bo).await, [(ids[2], 5, 50)]);

    // The one that's shown is the last to go.
    let received = bo.send(buy(&[(ids[2], 3)])).await;
    assert_eq!(resold(&received), [(ids[2], 2, 50)]);
    assert_eq!(has(&test, bob, ADEPT_KIT).await.len(), 3);
    assert_eq!(coins(&test, bob).await, COINS - 150);
    // Not more than there are
    is_sold_out(&test, &mut ari, buy(&[(ids[2], 3)])).await;
    let received = bo.send(buy(&[(ids[2], 2)])).await;
    assert_eq!(resold(&received), []);
    let kits = has(&test, bob, ADEPT_KIT).await;
    let kits: Vec<u32> = kits.iter().map(|it| it.0).collect();
    assert_eq!(kits, ids);
    assert_eq!(coins(&test, bob).await, COINS - 250);
}

/// In the captures, that's so for a used essence. Used kits show what they're worth.
#[tokio::test]
async fn used_things_stay_apart_and_keep_their_uses() {
    let test = Test::with_npcs(vec![dealer()]).await;
    let bob = test.server.add("bob", "Bo").await;
    test.give_to("Bo", PYREAL, COINS).await;
    let kits = test
        .fill(&[(); 2].map(|()| NewItem::new(ADEPT_KIT, 1)))
        .await;
    // Out of 25 times
    use_kit(&test, kits[1], 5).await;
    let (mut ari, mut bo) = enter(&test).await;
    ari.send(sell(&all(&kits))).await;
    let wares = [(kits[1], 1, 40), (kits[0], 1, 50)];
    assert_eq!(look(&mut bo).await, wares);
    bo.send(buy(&[(kits[1], 1)])).await;
    assert_eq!(has(&test, bob, ADEPT_KIT).await, [(kits[1], 1, Some(20))]);
    assert_eq!(coins(&test, bob).await, COINS - 40);
}

/// In the captures, two stacks of 20 Mana Tonics were shown as 40, with the value of 20.
#[tokio::test]
async fn stacks_are_shown_as_one_and_can_be_bought_in_part() {
    let pies = [(); 2].map(|()| NewItem::new(APPLE_PIE, 20));
    let (test, mut ari, mut bo, ids) = both(&pies).await;
    let bob = test.store.find("Bo").await;
    let price = test.store.inner.item_definitions(&[APPLE_PIE]).await;
    let price = price.unwrap()[0].value;
    // The part of a stack is new.
    ari.send(sell(&[(ids[0], 5), (ids[1], 20)])).await;
    assert_eq!(look(&mut bo).await, [(ids[1], 25, 20 * price)]);
    assert_eq!(has(&test, test.ari, APPLE_PIE).await, [(ids[0], 15, None)]);

    let received = bo.send(buy(&[(ids[1], 22)])).await;
    assert_eq!(resold(&received), [(ids[1], 3, 3 * price)]);
    let bought = has(&test, bob, APPLE_PIE).await;
    assert_eq!((bought.len(), bought[0].1), (1, 22));
    assert_eq!(coins(&test, bob).await, COINS - 22 * price);
    // All that's left of one is still the same.
    bo.send(buy(&[(ids[1], 3)])).await;
    assert_eq!(has(&test, bob, APPLE_PIE).await[0], (ids[1], 3, None));
    assert_eq!(stored(&test).await, 0);
}

/// 488 of 490 things that ACE World marks were gone in the captures, all 6 attuned ones, and what the
/// vendor never runs out of.
#[tokio::test]
async fn some_things_are_destroyed() {
    const DRUDGE_CHARM: u32 = 3669;
    const TRADE_NOTE: u32 = 2621;
    const HEALING_TISSUE: u32 = 43701;
    let things = [DRUDGE_CHARM, TRADE_NOTE, HEALING_TISSUE, APPLE].map(|it| NewItem::new(it, 1));
    let (test, mut ari, _, ids) = both(&things).await;
    let received = ari.send(sell(&all(&ids))).await;
    assert_eq!(texts(&received), Vec::<String>::new());
    assert_eq!(resold(&received), []);
    assert_eq!(stored(&test).await, 0);
    let left = test.store.inner.list_items(test.ari).await.unwrap();
    assert!(left.iter().all(|item| item.class == PYREAL), "{left:?}");
}

/// In the captures, two used golem essences were for sale next to the new ones that the vendor never
/// runs out of.
#[tokio::test]
async fn used_things_are_sold_again_even_if_the_vendor_has_new_ones() {
    let mut dealer = dealer();
    dealer.shop.as_mut().unwrap().goods.push(HANDY_KIT);
    let id = dealer.id;
    let test = Test::with_npcs(vec![dealer]).await;
    let kits = [(); 2].map(|()| NewItem::new(HANDY_KIT, 1));
    let kits = test.fill(&kits).await;
    use_kit(&test, kits[1], 2).await;
    let mut ari = test.play().await;
    ari.send(sell(&all(&kits))).await;
    assert_eq!(has(&test, id, HANDY_KIT).await, [(kits[1], 1, Some(18))]);
    let wares = look(&mut ari).await;
    assert_eq!((wares.len(), wares[0].0), (1, kits[1]));
}

#[tokio::test]
async fn only_one_of_two_players_gets_it() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100)]).await;
    let bob = test.store.find("Bo").await;
    ari.send(sell(&all(&ids))).await;
    test.give(PYREAL, 1_000).await;
    let before = coins(&test, test.ari).await;
    let first = async { bo.send(buy(&all(&ids))).await };
    // Until it's stored
    let first = test.store.start_after(7, first);
    assert_eq!(has(&test, bob, 415).await.len(), 1);
    let second = async { ari.send(buy(&all(&ids))).await };
    let (first, second, waited) = interrupt(first, second).await;
    assert!(waited);
    assert_eq!(resold(&first), []);
    shows_again(&second, SOLD_OUT);
    assert_eq!(resold(&second), []);
    assert_eq!(coins(&test, test.ari).await, before);
    assert_eq!(coins(&test, bob).await, COINS - 100);
    assert_eq!(has(&test, test.ari, 415).await, []);
}

#[tokio::test]
async fn two_players_can_sell_at_the_same_time() {
    let test = Test::with_npcs(vec![dealer()]).await;
    test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", BUCKLER, 1).await;
    let ids = test.fill(&[girth(100)]).await;
    let (mut ari, mut bo) = enter(&test).await;
    let first = async { ari.send(sell(&all(&ids))).await };
    let first = test.store.start_after(3, first);
    let second = async { bo.send(sell(&[(theirs, 1)])).await };
    let (first, second, waited) = interrupt(first, second).await;
    assert!(waited);
    assert_eq!(resold(&first).len(), 1);
    let sold: Vec<u32> = resold(&second).iter().map(|it| it.0).collect();
    assert_eq!(sold, [ids[0], theirs]);
}

/// The client asks again, or the player clicks twice.
#[tokio::test]
async fn nobody_buys_or_sells_the_same_thing_twice() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100)]).await;
    let bob = test.store.find("Bo").await;
    ari.send(sell(&all(&ids))).await;
    let reason = refused(&test, &mut ari, sell(&all(&ids))).await;
    assert_eq!(reason, "You can't sell that.");
    // Nor twice at once
    let twice = [all(&ids), all(&ids)].concat();
    let received = bo.send(buy(&twice)).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    bo.send(buy(&all(&ids))).await;
    let received = bo.send(buy(&all(&ids))).await;
    shows_again(&received, SOLD_OUT);
    assert_eq!(coins(&test, bob).await, COINS - 100);
    assert_eq!(has(&test, bob, 415).await.len(), 1);
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100), girth(200)]).await;
    let bob = test.store.find("Bo").await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    refused(&test, &mut ari, sell(&all(&ids))).await;
    assert_eq!(look(&mut bo).await, []);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    ari.send(sell(&all(&ids[..1]))).await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let received = bo.send(buy(&all(&ids[..1]))).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(coins(&test, bob).await, COINS);
    assert_eq!(look(&mut bo).await, [(ids[0], 1, 100)]);

    // Without the store, nobody knows what the vendor has.
    test.store.failing_items.store(true, Ordering::Relaxed);
    assert_eq!(look(&mut bo).await, []);
    test.store.failing_items.store(false, Ordering::Relaxed);
    assert_eq!(look(&mut bo).await, [(ids[0], 1, 100)]);
}

/// The item has one owner, whatever the server heard about it.
#[tokio::test]
async fn nothing_is_lost_or_doubled_if_an_answer_is_lost() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100)]).await;
    let bob = test.store.find("Bo").await;
    test.store.lost_deals.store(true, Ordering::Relaxed);
    let received = ari.send(sell(&all(&ids))).await;
    assert_eq!(texts(&received), ["You can't sell that."]);
    assert_eq!(look(&mut bo).await, [(ids[0], 1, 100)]);
    let received = bo.send(buy(&all(&ids))).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    test.store.lost_deals.store(false, Ordering::Relaxed);
    let received = ari.send(sell(&all(&ids))).await;
    assert_eq!(texts(&received), ["You can't sell that."]);
    assert_eq!(look(&mut ari).await, []);
    shows_again(&bo.send(buy(&all(&ids))).await, SOLD_OUT);
    assert_eq!(coins(&test, test.ari).await, 90);
    assert_eq!(coins(&test, bob).await, COINS - 100);
    assert_eq!(has(&test, bob, 415).await.len(), 1);
}

/// Their connection ends right after the deal was stored.
#[tokio::test]
async fn someone_can_leave_in_the_middle() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100)]).await;
    let bob = test.store.find("Bo").await;
    ari.send(sell(&all(&ids))).await;
    let purchase = async { bo.send(buy(&all(&ids))).await };
    drop(test.store.start_after(7, purchase));
    assert_eq!(look(&mut ari).await, []);
    shows_again(&ari.send(buy(&all(&ids))).await, SOLD_OUT);
    assert_eq!(coins(&test, bob).await, COINS - 100);
    assert_eq!(has(&test, bob, 415).await.len(), 1);
}

#[tokio::test]
async fn after_a_restart_vendors_only_have_their_own_wares() {
    let (mut test, mut ari, _bo, ids) = both(&[girth(100), girth(200)]).await;
    ari.send(sell(&all(&ids))).await;
    assert_eq!(stored(&test).await, 2);
    test.server = Server::with_store(test.store.clone());
    let (mut ari, mut bo) = enter(&test).await;
    // If that fails, they aren't for sale either.
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(look(&mut bo).await, []);
    let received = bo.send(buy(&all(&ids))).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    assert_eq!(stored(&test).await, 2);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(look(&mut ari).await, []);
    assert_eq!(stored(&test).await, 0);
}

/// The dealer has 3 wares of its own.
#[tokio::test]
async fn a_large_stock_is_cleared_after_a_while() {
    let many: Vec<_> = (1..=98).map(girth).collect();
    let (test, mut ari, mut bo, ids) = both(&many).await;
    let bob = test.store.find("Bo").await;
    sell_many(&mut ari, &ids[1..]).await;
    // 100 wares stay.
    test.server.wait(300);
    assert_eq!(look(&mut bo).await.len(), 97);
    let received = ari.send(sell(&all(&ids[..1]))).await;
    assert_eq!(resold(&received).len(), 98);
    assert_eq!(look(&mut bo).await.len(), 98);

    // Bo's window is from before it was cleared, and it fails at first.
    test.server.wait(300);
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let received = bo.send(buy(&all(&ids[..1]))).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    assert_eq!(stored(&test).await, 98);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    let received = bo.send(buy(&all(&ids[..1]))).await;
    shows_again(&received, SOLD_OUT);
    assert_eq!(resold(&received), []);
    assert_eq!(coins(&test, bob).await, COINS);
    assert_eq!(stored(&test).await, 0);
}

/// Whoever comes first clears it, and the other one waits for that.
#[tokio::test]
async fn nobody_buys_something_while_it_is_cleared() {
    let many: Vec<_> = (1..=98).map(girth).collect();
    let (test, mut ari, mut bo, ids) = both(&many).await;
    let bob = test.store.find("Bo").await;
    sell_many(&mut ari, &ids).await;
    test.server.wait(300);
    let using = async { look(&mut ari).await };
    let using = test.store.start_after(4, using);
    assert_eq!(stored(&test).await, 0);
    let purchase = async { bo.send(buy(&all(&ids[..1]))).await };
    let (seen, received, waited) = interrupt(using, purchase).await;
    assert!(waited);
    assert_eq!(seen, []);
    shows_again(&received, SOLD_OUT);
    assert_eq!(coins(&test, bob).await, COINS);
}

#[tokio::test]
async fn a_full_pack_has_no_room_for_it() {
    let (test, mut ari, _, ids) = both(&[girth(100), girth(100)]).await;
    ari.send(sell(&all(&ids))).await;
    for _ in 0..101 {
        test.give(BREAD, 1).await;
    }
    has_no_room(&test, &mut ari, buy(&all(&ids[..1]))).await;
    assert_eq!(look(&mut ari).await.len(), 2);
}

/// Anyone at the vendor can examine it, and it's still as it was, also what's written on it.
#[tokio::test]
async fn players_examine_what_was_sold() {
    let (test, mut ari, mut bo, ids) = both(&[girth(100)]).await;
    ari.send(inscribe(ids[0], "For Bo")).await;
    ari.send(sell(&all(&ids))).await;
    let written = |info: &asheron_rs::gameevents::ItemSetAppraiseInfo| {
        let texts = info.string_properties.as_ref()?;
        texts.table.get(&PropertyString::Inscription).cloned()
    };
    let info = appraise(&mut bo, ids[0]).await;
    assert_eq!(written(&info).as_deref(), Some("For Bo"));
    bo.send(buy(&all(&ids))).await;
    let info = appraise(&mut bo, ids[0]).await;
    assert_eq!(written(&info).as_deref(), Some("For Bo"));
    // Ari doesn't see it anymore.
    let info = appraise(&mut ari, ids[0]).await;
    assert_eq!(written(&info), None);
    let kept = test.store.inner.inscription(ids[0]).await.unwrap();
    assert!(kept.is_some());
}

/// The client's list has a line for each thing that doesn't stack, and rounds each up. It has one line for
/// all of what stacks.
#[tokio::test]
async fn several_things_cost_what_the_window_says() {
    const UST: u32 = 20646;
    let mut dealer = dealer();
    let shop = dealer.shop.as_mut().unwrap();
    // A Ust is worth 10, as is a kit, and an apple is worth 7.
    (shop.sell_rate, shop.goods) = (1.35, vec![UST, APPLE]);
    let test = Test::with_npcs(vec![dealer]).await;
    let bob = test.server.add("bob", "Bo").await;
    test.give_to("Bo", PYREAL, COINS).await;
    let kits = test
        .fill(&[(); 2].map(|()| NewItem::new(HANDY_KIT, 1)))
        .await;
    let (mut ari, mut bo) = enter(&test).await;
    ari.send(sell(&all(&kits))).await;
    let [usts, apples] = [0x7F00_0000, 0x7F00_0001];
    let mut left = COINS;
    for (wanted, price) in [
        (vec![(usts, 1)], 14),
        // Not 40.5
        (vec![(usts, 3)], 42),
        // 28.35
        (vec![(apples, 3)], 29),
        (vec![(kits[1], 2), (usts, 2), (apples, 3)], 28 + 28 + 29),
    ] {
        let received = bo.send(buy(&wanted)).await;
        assert_eq!(texts(&received), Vec::<String>::new());
        left -= price;
        assert_eq!(coins(&test, bob).await, left, "{wanted:?}");
    }
}

/// Our own choice, as no capture shows it. Otherwise, the buyer of one of several would get
/// another one than they examined.
#[tokio::test]
async fn what_has_an_inscription_stays_apart() {
    let pants = [(); 3].map(|()| NewItem::new(PANTS, 1));
    let (test, mut ari, mut bo, ids) = both(&pants).await;
    let bob = test.store.find("Bo").await;
    ari.send(inscribe(ids[1], "For Bo")).await;
    ari.send(sell(&all(&ids))).await;
    let wares: Vec<_> = look(&mut bo).await.iter().map(|it| (it.0, it.1)).collect();
    assert_eq!(wares, [(ids[2], 2), (ids[1], 1)]);
    bo.send(buy(&[(ids[1], 1)])).await;
    let has = has(&test, bob, PANTS).await;
    assert_eq!(has.iter().map(|it| it.0).collect::<Vec<_>>(), [ids[1]]);
    let kept = test.store.inner.inscription(ids[1]).await.unwrap();
    assert_eq!(kept.unwrap().text, "For Bo");
}

/// Also our own choice.
#[tokio::test]
async fn an_inscription_is_not_destroyed_if_the_vendor_has_that_kind() {
    let mut dealer = dealer();
    dealer.shop.as_mut().unwrap().goods.push(PANTS);
    let id = dealer.id;
    let test = Test::with_npcs(vec![dealer]).await;
    let ids = test.fill(&[(); 3].map(|()| NewItem::new(PANTS, 1))).await;
    let mut ari = test.play().await;
    ari.send(inscribe(ids[0], "Mine")).await;
    // It's gone again.
    ari.send(inscribe(ids[1], "Mine too")).await;
    ari.send(inscribe(ids[1], "")).await;
    let received = ari.send(sell(&all(&ids))).await;
    let shown: Vec<u32> = resold(&received).iter().map(|it| it.0).collect();
    assert_eq!(shown, [ids[0]]);
    assert_eq!(has(&test, id, PANTS).await, [(ids[0], 1, None)]);
}

/// The same goes for the pages that players wrote. Those stay who they're from: only the author can
/// change them, as after a trade.
#[tokio::test]
async fn what_players_wrote_in_books_goes_with_them() {
    let mut dealer = dealer();
    dealer.shop.as_mut().unwrap().goods.push(PARCHMENT);
    let test = Test::with_npcs(vec![dealer]).await;
    let bob = test.server.add("bob", "Bo").await;
    test.give_to("Bo", PYREAL, COINS).await;
    let ids = test
        .fill(&[(); 3].map(|()| NewItem::new(PARCHMENT, 1)))
        .await;
    let store = &test.store.inner;
    let change = async |who, item, change| store.change_page(who, item, 0, change).await.unwrap();
    let write = |text| PageChange::Write { text };
    for id in &ids[..2] {
        assert!(change(test.ari, *id, PageChange::Add { author: "Ari" }).await);
    }
    assert!(change(test.ari, ids[0], write("For Bo")).await);
    let (mut ari, mut bo) = enter(&test).await;
    // Nobody but Ari could write on the page that's empty, so that isn't a new one either.
    let received = ari.send(sell(&all(&ids))).await;
    let shown: Vec<u32> = resold(&received).iter().map(|it| it.0).collect();
    assert_eq!(shown, [ids[1], ids[0]]);
    let pages = store.item_pages(ids[0]).await.unwrap();
    assert_eq!(pages[0].text, "For Bo");

    bo.send(buy(&[(ids[0], 1)])).await;
    assert_eq!(has(&test, bob, PARCHMENT).await, [(ids[0], 1, None)]);
    assert_eq!(store.item_pages(ids[0]).await.unwrap(), pages);
    assert!(!change(bob, ids[0], write("Mine")).await);
    // Ari buys it back.
    bo.send(sell(&all(&ids[..1]))).await;
    test.give(PYREAL, 100).await;
    ari.send(buy(&all(&ids[..1]))).await;
    assert!(change(test.ari, ids[0], write("Mine")).await);
    assert!(change(test.ari, ids[0], PageChange::Remove).await);
    // Without the page, it's like a new one.
    let received = ari.send(sell(&all(&ids[..1]))).await;
    let shown: Vec<u32> = resold(&received).iter().map(|it| it.0).collect();
    assert_eq!(shown, [ids[1]]);
}

/// All of these have the same text, from the world database.
#[tokio::test]
async fn text_that_comes_with_a_class_is_not_from_a_player() {
    let letters = [(); 2].map(|()| NewItem::new(LETTER_FROM_HOME, 1));
    let (test, mut ari, _, ids) = both(&letters).await;
    let text = test.store.inner.book_pages(LETTER_FROM_HOME).await.unwrap();
    assert!(!text[0].text.is_empty());
    let received = ari.send(sell(&all(&ids))).await;
    let wares: Vec<_> = resold(&received).iter().map(|it| (it.0, it.1)).collect();
    assert_eq!(wares, [(ids[1], 2)]);
}

/// What the store doesn't say could be written on.
#[tokio::test]
async fn nothing_counts_as_new_if_the_store_fails() {
    let pants = [(); 3].map(|()| NewItem::new(PANTS, 1));
    let (test, mut ari, mut bo, ids) = both(&pants).await;
    let bob = test.store.find("Bo").await;
    ari.send(inscribe(ids[0], "Ari's")).await;
    let fails = |fails| {
        test.store
            .failing_inscriptions
            .store(fails, Ordering::Relaxed);
    };
    fails(true);
    let reason = refused(&test, &mut ari, sell(&all(&ids))).await;
    assert_eq!(reason, "You can't sell that.");
    assert_eq!(stored(&test).await, 0);
    fails(false);
    ari.send(sell(&all(&ids))).await;
    fails(true);
    let received = bo.send(buy(&all(&ids[2..]))).await;
    assert_eq!(texts(&received), [SOLD_OUT]);
    assert_eq!(look(&mut bo).await, []);
    assert_eq!((coins(&test, bob).await, stored(&test).await), (COINS, 3));
    fails(false);
    assert_eq!(look(&mut bo).await.len(), 2);
}
