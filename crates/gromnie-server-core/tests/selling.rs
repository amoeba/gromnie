//! Integration tests for selling to vendors.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::GameAction;
use common::allegiance::words;
use common::items::*;
use common::vendors::*;
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};

const FAILED: &str = "You can't sell that.";
const UNWANTED: &str = "This vendor doesn't buy that.";
const NOT_EMPTY: &str = "You can't sell a pack that isn't empty.";
const NO_ROOM: &str = "You do not have enough free pack space to sell that!";

fn sell_to(vendor: u32, wanted: &[(u32, u32)]) -> Vec<u8> {
    let mut data = vec![vendor, wanted.len() as u32];
    data.extend(wanted.iter().flat_map(|(item, amount)| [*amount, *item]));
    game_action(GameAction::VendorSell as u32, &words(&data))
}

fn sell(wanted: &[(u32, u32)]) -> Vec<u8> {
    sell_to(vendor().id, wanted)
}

/// The order is that of retail captures. This vendor pays 0.9 times the value.
#[tokio::test]
async fn vendors_buy_what_players_have() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let sack = test.give(SACK, 1).await;
    let me = test.ari;
    let [apples, coins] = [0, 1].map(|index| sack - 2 + index);
    let told = traded(&mut ari, sell(&[(sack, 1), (apples, 2)])).await;
    let new = sack + 1;
    assert_eq!(
        told,
        [
            Told::Burden(3 * 50),
            Told::ContainsPack(sack, vendor().id, 0),
            Told::Size(apples, 3, 21),
            Told::Coins(100 + 58 + 12),
            Told::Contains(new, me, 0),
            Told::New(new, me, 70),
        ]
    );
    let has = [(apples, 3, 0), (coins, 100, 0), (new, 70, 0)];
    assert_eq!(test.has().await, has);
    // It's gone, so it can't be sold again.
    let again = sell(&[(sack, 1)]);
    assert_eq!(refused(&test, &mut ari, again).await, FAILED);
}

#[tokio::test]
async fn each_reason_not_to_buy_is_told() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let sack = test.give(SACK, 1).await;
    let [apples, coins] = [0, 1].map(|index| sack - 2 + index);
    tell(&mut ari, put(apples, sack, 0)).await;
    for (wanted, reason) in [
        (vec![], FAILED),
        (vec![(apples, 0)], FAILED),
        (vec![(apples, 6)], FAILED),
        (vec![(apples, 0xFF00_0001)], FAILED),
        (vec![(apples, 1), (apples, 1)], FAILED),
        // What the vendor has isn't the player's to sell.
        (vec![(0x7F00_0000, 1)], FAILED),
        (vec![(apples, 1), (test.ari, 1)], FAILED),
        (vec![(coins, 100)], UNWANTED),
        (vec![(sack, 1)], NOT_EMPTY),
    ] {
        assert_eq!(refused(&test, &mut ari, sell(&wanted)).await, reason);
    }
    let short = words(&[vendor().id, 9, 1]);
    let short = game_action(GameAction::VendorSell as u32, &short);
    assert_eq!(refused(&test, &mut ari, short).await, FAILED);

    for _ in 0..101 {
        test.give(BREAD, 1).await;
    }
    assert_eq!(
        refused(&test, &mut ari, sell(&[(apples, 1)])).await,
        NO_ROOM
    );
}

/// Others' items, and vendors that are too far away or aren't any.
#[tokio::test]
async fn players_sell_only_their_own_and_only_to_vendors_nearby() {
    let [orla, tomas] = temporary();
    let picky = NpcRecord {
        id: orla.id + 7,
        class: orla.class + 7,
        shop: orla.shop.clone().map(|mut shop| {
            shop.min_value = 8;
            shop
        }),
        ..orla.clone()
    };
    let (test, mut ari) = shopping(vec![orla.clone(), tomas.clone(), picky.clone()]).await;
    let apples = test.has().await[0].0;
    test.server.add("bob", "Bob").await;
    let theirs = test.give_to("Bob", APPLE, 3).await;
    let one = [(apples, 1)];
    assert_eq!(refused(&test, &mut ari, sell(&[(theirs, 1)])).await, FAILED);
    for id in [tomas.id, orla.id + 100, test.ari, 0] {
        assert_eq!(refused(&test, &mut ari, sell_to(id, &one)).await, FAILED);
    }
    let received = refused(&test, &mut ari, sell_to(picky.id, &one)).await;
    assert_eq!(received, UNWANTED);

    ari.send(stand_at(1, [orla.x, orla.y - 6.0, orla.z])).await;
    assert_eq!(refused(&test, &mut ari, sell(&one)).await, FAR);
}

#[tokio::test]
async fn nothing_is_sold_if_it_cant_be_stored() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let apples = test.has().await[0].0;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let reason = refused(&test, &mut ari, sell(&[(apples, 1)])).await;
    assert_eq!(reason, FAILED);
}
