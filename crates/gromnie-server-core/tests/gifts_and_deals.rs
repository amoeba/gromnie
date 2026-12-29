//! Integration tests for gifts that a player gets while they buy or sell.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::Sound;
use common::items::*;
use common::vendors::*;
use common::*;

/// Ari at the vendor, with 5 apples and 100 pyreals, and Bo, who stands next to them and has
/// this.
async fn with_bo(class: u32, amount: u32) -> (Test, Player, Player, u32) {
    let test = customer(vec![vendor()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let item = test.give_to("Bo", class, amount).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.pushed();
    (test, ari, bob, item)
}

/// The totals that the client is told, in order.
fn totals(told: &[Told]) -> Vec<&Told> {
    let is_total = |told: &&Told| matches!(told, Told::Burden(_) | Told::Coins(_));
    told.iter().filter(is_total).collect()
}

fn hears(player: &mut Player) -> Vec<Told> {
    told(&player.pushed())
}

#[tokio::test]
async fn totals_are_right_after_a_gift_and_a_purchase() {
    let (test, mut ari, mut bob, bread) = with_bo(BREAD, 4).await;
    tell(&mut bob, give(test.ari, bread, 4)).await;
    let told = traded(&mut ari, buy(&[(APPLES, 3)])).await;
    let new = told
        .iter()
        .position(|told| *told == Told::New(bread, test.ari, 4));
    let paid = told.iter().position(|told| *told == Told::Coins(79));
    assert!(new.is_some() && new < paid, "{told:?}");
    assert_eq!(
        totals(&told),
        [
            &Told::Burden(250 + 140),
            &Told::Coins(79),
            &Told::Burden(400 + 140),
        ]
    );
    assert_eq!(hears(&mut ari), []);
}

#[tokio::test]
async fn totals_are_right_after_a_gift_and_a_sale() {
    let (test, mut ari, mut bob, coins) = with_bo(PYREAL, 50).await;
    let apples = test.has().await[0].0;
    tell(&mut bob, give(test.ari, coins, 50)).await;
    let told = traded(&mut ari, sell(&[(apples, 2)])).await;
    assert_eq!(
        totals(&told),
        [&Told::Coins(150), &Told::Burden(150), &Told::Coins(162)]
    );
    assert_eq!(hears(&mut ari), []);
}

/// Ari sells the gift itself before they were told about it.
#[tokio::test]
async fn a_gift_can_be_sold_at_once() {
    let (test, mut ari, mut bob, bread) = with_bo(BREAD, 4).await;
    tell(&mut bob, give(test.ari, bread, 4)).await;
    let told = traded(&mut ari, sell(&[(bread, 4)])).await;
    let new = told
        .iter()
        .position(|told| *told == Told::New(bread, test.ari, 4));
    let sold = Told::Contains(bread, vendor().id, 0);
    let sold = told.iter().position(|told| *told == sold);
    assert!(new.is_some() && new < sold, "{told:?}");
    assert_eq!(
        totals(&told),
        [&Told::Burden(390), &Told::Burden(250), &Told::Coins(118)]
    );
    assert_eq!(hears(&mut ari), []);
}

/// Otherwise the client would delete what Ari just got.
#[tokio::test]
async fn an_item_leaves_the_ground_before_it_is_given_during_a_deal() {
    let (test, mut ari, mut bob, bread) = with_bo(BREAD, 4).await;
    let bo = test.store.find("Bo").await;
    tell(&mut bob, drop_item(bread)).await;
    let dropped = [
        Told::Hears(bo, Sound::DropItem),
        Told::Appears(bread, 4, SPAWN),
    ];
    assert_eq!(hears(&mut ari), dropped);
    tell(&mut bob, put(bread, bo, 0)).await;
    tell(&mut bob, give(test.ari, bread, 4)).await;
    let told = traded(&mut ari, buy(&[(APPLES, 1)])).await;
    assert_eq!(told[..2], [Told::Vanishes(bread), Told::Burden(390)]);
    assert_eq!(hears(&mut ari), [Told::Hears(bo, Sound::PickUpItem)]);
}

/// The next gift only adds itself to what Ari has after all of the deals.
#[tokio::test]
async fn totals_are_right_if_a_gift_follows_deals() {
    let (test, mut ari, mut bob, bread) = with_bo(BREAD, 4).await;
    let coins = test.has().await[1].0;
    let told = traded(&mut ari, buy(&[(APPLES, 3), (LOAVES, 2)])).await;
    assert_eq!(totals(&told), [&Told::Coins(69), &Told::Burden(400 + 70)]);
    let apples = test
        .has()
        .await
        .into_iter()
        .find(|item| item.0 > coins && item.1 == 3);
    let told = traded(&mut ari, sell(&[(apples.unwrap().0, 3)])).await;
    assert_eq!(totals(&told), [&Told::Burden(250 + 70), &Told::Coins(87)]);
    tell(&mut bob, give(test.ari, bread, 4)).await;
    assert_eq!(totals(&hears(&mut ari)), [&Told::Burden(320 + 140)]);
}

/// Bo gives Ari something after the deal is stored, but Ari hears about both at
/// once.
#[tokio::test]
async fn totals_are_right_if_a_gift_is_stored_after_a_deal() {
    let (test, mut ari, mut bob, bread) = with_bo(BREAD, 4).await;
    let before = test.has().await;
    let deal = async { traded(&mut ari, buy(&[(APPLES, 3)])).await };
    let deal = test.store.start_after(4, deal);
    assert_ne!(test.has().await, before);
    let gift = tell(&mut bob, give(test.ari, bread, 4));
    let (told, _, waited) = interrupt(deal, gift).await;
    assert!(waited);
    assert_eq!(totals(&told), [&Told::Coins(79), &Told::Burden(400)]);
    assert_eq!(totals(&hears(&mut ari)), [&Told::Burden(540)]);
}
