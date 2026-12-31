//! Integration tests for vendors that don't take pyreals, with Ianto as the example.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, ItemType};
use asheron_rs::gameevents::VendorVendorInfo;
use asheron_rs::types::ItemProfile;
use common::allegiance::events;
use common::items::*;
use common::vendors::*;
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::Store;

const KIT: u32 = 41956;
/// Trade Notes of 250,000 and of 200,000 pyreals
const NOTE: u32 = 20630;
const OTHER_NOTE: u32 = 20629;

const KITS: u32 = 0x7F00_0000;
const TOO_FEW: &str = "You don't have enough money";
const GREETING: &str = "Welcome. We master tailors have arrived to cure all your fashion ills.";

/// Ianto, where players arrive, and looking at them, so that he speaks at once.
fn ianto() -> NpcRecord {
    let there = vendor();
    let ianto = temporary().into_iter().find(|it| it.class == 42428);
    NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        qw: there.qw,
        qz: there.qz,
        ..ianto.unwrap()
    }
}

/// Ianto, and Ari with some pyreals and these amounts of notes.
async fn with_notes(notes: &[u32]) -> (Test, Vec<u32>) {
    let test = customer(vec![ianto()]).await;
    let mut ids = Vec::new();
    for amount in notes {
        ids.push(test.give(NOTE, *amount).await);
    }
    (test, ids)
}

/// The same, in the world.
async fn at_ianto(notes: &[u32]) -> (Test, Player, Vec<u32>) {
    let (test, ids) = with_notes(notes).await;
    let ari = test.play().await;
    (test, ari, ids)
}

fn window(received: &[Received]) -> VendorVendorInfo {
    let windows = events(received, SHOP);
    assert_eq!(windows.len(), 1, "one window");
    read(&windows[0])
}

/// How many notes the window says that the player has.
fn shown(received: &[Received]) -> u32 {
    window(received).profile.currency_amount
}

async fn open(player: &mut Player) -> Vec<Received> {
    let ianto = ianto().id;
    player
        .send(action(GameAction::InventoryUseEvent, &[ianto]))
        .await
}

fn buy_kits(amount: u32) -> Vec<u8> {
    buy_from(ianto().id, &[(KITS, amount)])
}

async fn amount_of(test: &Test, class: u32) -> u32 {
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    let has = has.iter().filter(|item| item.class == class);
    has.map(|item| item.amount).sum()
}

/// As in the captures, where he had six more wares, for other kinds of tailoring.
#[tokio::test]
async fn ianto_sells_kits_for_trade_notes_and_buys_nothing() {
    let (_test, mut ari, _) = at_ianto(&[3, 2]).await;
    let received = open(&mut ari).await;
    let window = window(&received);
    let profile = &window.profile;
    assert_eq!(profile.categories, ItemType::empty());
    assert_eq!((profile.min_value, profile.max_value), (0, 100_000));
    assert!(profile.deals_magic);
    assert_eq!((profile.buy_price, profile.sell_price), (1.0, 1.0));
    assert_eq!((profile.currency_id, profile.currency_amount), (NOTE, 5));
    assert_eq!(profile.currency_name, "Trade Notes (250,000)");
    let [ItemProfile::TypeNeg1(kit)] = &window.items.list[..] else {
        panic!("{:?}", window.items);
    };
    let weenie = &kit.weenie_description;
    assert_eq!((kit.packed_amount, kit.object_id.0), (-1, KITS));
    assert_eq!(weenie.weenie_class_id.0, KIT);
    assert_eq!(weenie.name, "Armor Tailoring Kit");
    assert_eq!((weenie.value, weenie.burden), (Some(1), Some(10)));
    let greeting = GameEvent::CommunicationHearDirectSpeech as u32;
    let said = events(&received, greeting);
    assert_eq!(said.len(), 1);
    let text = GREETING.as_bytes();
    assert!(said[0].windows(text.len()).any(|part| part == text));
}

/// The client takes the price of its last purchase off the number in the window. In the captures, that
/// was the number from before the purchase, 13 of 13 times.
#[tokio::test]
async fn kits_cost_a_note_each_from_any_pack() {
    let (test, ids) = with_notes(&[2, 3]).await;
    let sack = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    ari.send(put(ids[1], sack, 0)).await;
    let coins = amount_of(&test, PYREAL).await;

    let received = ari.send(buy_kits(4)).await;
    assert_eq!(shown(&received), 5);
    let is_news = |it: &&Received| ![USED, SHOP, SOUND].contains(&event(it));
    let news: Vec<_> = received.iter().filter(is_news).cloned().collect();
    let news = told(&news);
    assert!(news.contains(&Told::Gone(ids[0])), "{news:?}");
    assert!(news.contains(&Told::Size(ids[1], 1, 250_000)), "{news:?}");
    // Nothing happened to the coins.
    let is_coins = |it: &Told| matches!(it, Told::Coins(_));
    assert!(!news.iter().any(is_coins), "{news:?}");
    assert_eq!(amount_of(&test, NOTE).await, 1);
    assert_eq!(amount_of(&test, KIT).await, 4);
    assert_eq!(amount_of(&test, PYREAL).await, coins);

    assert_eq!(shown(&open(&mut ari).await), 1);
    assert_eq!(shown(&ari.send(buy_kits(1)).await), 1);
    assert_eq!(shown(&open(&mut ari).await), 0);
    assert_eq!(amount_of(&test, KIT).await, 5);
}

/// The text is the client's own. It doesn't ask the server then, unless it's wrong about the number.
#[tokio::test]
async fn nothing_else_pays_for_a_kit() {
    let (test, _) = with_notes(&[1]).await;
    test.give(OTHER_NOTE, 10).await;
    test.give(PYREAL, 25_000).await;
    let mut ari = test.play().await;
    for amount in [2, 1_000] {
        let reason = refused(&test, &mut ari, buy_kits(amount)).await;
        assert_eq!(reason, TOO_FEW);
    }
    traded(&mut ari, buy_kits(1)).await;
    assert_eq!(refused(&test, &mut ari, buy_kits(1)).await, TOO_FEW);
}

/// Someone else counts on getting those, so the window doesn't count them either.
#[tokio::test]
async fn notes_in_a_trade_do_not_pay() {
    let (test, ids) = with_notes(&[2, 3]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.send(action(GameAction::TradeOpenTradeNegotiations, &[test.ari]))
        .await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[ids[0], 0]))
        .await;
    assert_eq!(shown(&open(&mut ari).await), 3);
    assert_eq!(refused(&test, &mut ari, buy_kits(4)).await, TOO_FEW);
    traded(&mut ari, buy_kits(3)).await;
    assert_eq!(amount_of(&test, NOTE).await, 2);
    assert_eq!(shown(&open(&mut ari).await), 0);

    ari.send(action(GameAction::TradeCloseTradeNegotiations, &[]))
        .await;
    assert_eq!(shown(&open(&mut ari).await), 2);
}

#[tokio::test]
async fn a_full_pack_has_no_room_for_a_kit() {
    // One of the two notes stays.
    let (test, mut ari, _) = at_ianto(&[2]).await;
    let has = test.has().await.len();
    for _ in has..102 {
        test.give(BREAD, 1).await;
    }
    has_no_room(&test, &mut ari, buy_kits(1)).await;
    // Without any notes left, there's room for it.
    traded(&mut ari, buy_kits(2)).await;
    assert_eq!(amount_of(&test, KIT).await, 2);
}

#[tokio::test]
async fn ianto_buys_nothing() {
    let (test, mut ari, ids) = at_ianto(&[2]).await;
    let sale = sell_to(ianto().id, &[(ids[0], 1)]);
    let reason = refused(&test, &mut ari, sale).await;
    assert_eq!(reason, "The item is unsellable.");
}

/// Nobody loses notes, or gets kits for nothing.
#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let (test, mut ari, _) = at_ianto(&[2]).await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    refused(&test, &mut ari, buy_kits(1)).await;
    test.store.failing_moves.store(false, Ordering::Relaxed);
    test.store.failing_items.store(true, Ordering::Relaxed);
    assert_eq!(shown(&open(&mut ari).await), 0);
    test.store.failing_items.store(false, Ordering::Relaxed);
    assert_eq!(shown(&open(&mut ari).await), 2);
}

/// If someone sells the vendor what it's paid with, the window shows what's left: the client doesn't
/// take anything off then.
#[tokio::test]
async fn the_window_counts_what_is_left_after_a_sale() {
    let mut banker = ianto();
    banker.shop.as_mut().unwrap().kinds = ItemType::PROMISSORY_NOTE.bits();
    let test = customer(vec![banker]).await;
    let notes = test.give(NOTE, 5).await;
    let mut ari = test.play().await;
    let received = ari.send(sell_to(ianto().id, &[(notes, 2)])).await;
    assert_eq!(shown(&received), 3);
    assert_eq!(amount_of(&test, PYREAL).await, 100 + 500_000);
}

/// Ianto, but he takes this class, and Ari with this many of it, each as a stack of its own.
async fn taking(currency: u32, amounts: &[u32]) -> (Test, Vec<u32>) {
    let mut vendor = ianto();
    vendor.shop.as_mut().unwrap().currency = currency;
    let test = customer(vec![vendor]).await;
    let mut ids = Vec::new();
    for amount in amounts {
        ids.push(test.give(currency, *amount).await);
    }
    (test, ids)
}

/// Otherwise it would sell its things for pyreals, or the client couldn't say what they cost. Packs
/// could have something in them.
#[tokio::test]
async fn a_shop_with_an_unusable_currency_does_not_open() {
    for (currency, why) in [
        (999_999, "there's no item 999999 to pay with"),
        (SACK, "nobody can pay with a pack, such as 166"),
    ] {
        let (test, _) = taking(currency, &[]).await;
        let mut ari = test.play().await;
        let received = open(&mut ari).await;
        assert_eq!(events(&received, SHOP).len(), 0);
        let expected = format!("UNUSABLE_SHOP of 0x7A9B407D: {why}");
        assert!(ari.log().contains(&expected), "{}", ari.log());
    }
}

/// As the server calls several of anything else that has no plural of its own.
#[tokio::test]
async fn a_currency_without_a_plural_gets_one() {
    let (test, _) = taking(KIT, &[2]).await;
    let mut ari = test.play().await;
    let profile = window(&open(&mut ari).await).profile;
    assert_eq!(profile.currency_name, "Armor Tailoring Kits");
    assert_eq!(profile.currency_amount, 2);
}

#[tokio::test]
async fn pyreals_as_the_currency_are_as_without_one() {
    let (test, _) = taking(PYREAL, &[]).await;
    let mut ari = test.play().await;
    let profile = window(&open(&mut ari).await).profile;
    assert_eq!((profile.currency_id, profile.currency_amount), (0, 0));
    assert_eq!(profile.currency_name, "");
    let news = traded(&mut ari, buy_kits(3)).await;
    assert!(news.contains(&Told::Coins(97)), "{news:?}");
    let reason = refused(&test, &mut ari, buy_kits(98)).await;
    assert_eq!(reason, "You don't have enough pyreals.");
}

/// As in ACE. Nobody loses the shirt that they wear.
#[tokio::test]
async fn what_someone_wears_does_not_pay() {
    let (test, ids) = taking(SHIRT, &[1, 1]).await;
    let mut ari = test.play().await;
    ari.send(wear(ids[0], shirt())).await;
    assert_eq!(shown(&open(&mut ari).await), 1);
    assert_eq!(refused(&test, &mut ari, buy_kits(2)).await, TOO_FEW);
    let news = traded(&mut ari, buy_kits(1)).await;
    assert!(news.contains(&Told::Gone(ids[1])), "{news:?}");
    assert_eq!(amount_of(&test, SHIRT).await, 1);
    assert_eq!(shown(&open(&mut ari).await), 0);
}

/// Three apples cost 21, and come from the same vendor who takes them.
#[tokio::test]
async fn a_vendor_can_sell_what_it_takes() {
    let mut vendor = ianto();
    let shop = vendor.shop.as_mut().unwrap();
    (shop.currency, shop.goods) = (APPLE, vec![APPLE]);
    let test = customer(vec![vendor]).await;
    test.give(APPLE, 25).await;
    let mut ari = test.play().await;
    // With the five that Ari has anyway
    assert_eq!(shown(&ari.send(buy_kits(3)).await), 30);
    assert_eq!(amount_of(&test, APPLE).await, 30 - 21 + 3);
    assert_eq!(shown(&open(&mut ari).await), 12);
}
