//! Integration tests for selling to vendors.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, ItemType, WeenieError};
use common::allegiance::words;
use common::items::*;
use common::vendors::*;
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::Store;

/// Foci of Strife
const FOCUS: u32 = 15271;
const FAILED: &str = "You can't sell that.";
const UNWANTED: &str = "The item is unsellable.";
const NOT_FOR_SALE: &str = "This item cannot be sold.";
const NOT_EMPTY: &str = "You can't sell a pack that isn't empty.";
const NO_ROOM: &str = "You do not have enough free pack space to sell that!";

/// The order is that of retail captures. This vendor pays 0.9 times the value.
#[tokio::test]
async fn vendors_buy_what_players_have() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let sack = test.give(SACK, 1).await;
    let me = test.ari;
    let [apples, coins] = [0, 1].map(|index| sack - 2 + index);
    // The client is told about them in reverse.
    let told = traded(&mut ari, sell(&[(apples, 2), (sack, 1)])).await;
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

/// He buys what monsters leave, for 0.9 times its own value, but no jewelry, gems or mana stones.
#[tokio::test]
async fn renald_buys_loot() {
    let renald = temporary().into_iter().find(|it| it.id == 0x7A9B_4021);
    let there = vendor();
    let renald = NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        ..renald.unwrap()
    };
    let test = Test::with_npcs(vec![renald.clone()]).await;
    let worth = |class, value| {
        let value = Some(value);
        special(
            class,
            Values {
                value,
                ..Values::default()
            },
        )
    };
    let items = test
        .fill(&[
            worth(415, 2030),       // Chainmail Girth
            worth(31769, 583),      // War Axe
            NewItem::new(2596, 1),  // Doublet
            NewItem::new(513, 1),   // Plain Lockpick
            NewItem::new(9426, 1),  // Armor Diamond
            NewItem::new(27331, 1), // Minor Mana Stone
            NewItem::new(41513, 1), // Pathwarden Trinket
        ])
        .await;
    let doublet = test.store.inner.item_definitions(&[2596]).await.unwrap();
    let mut ari = test.play().await;
    for item in &items[..4] {
        ari.send(sell_to(renald.id, &[(*item, 1)])).await;
    }
    for item in &items[4..] {
        let refusal = sell_to(renald.id, &[(*item, 1)]);
        refused(&test, &mut ari, refusal).await;
    }
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    let kept = has.iter().filter(|it| it.class != PYREAL);
    assert_eq!(
        kept.map(|it| it.class).collect::<Vec<_>>(),
        [9426, 27331, 41513]
    );
    let coins = has.iter().filter(|it| it.class == PYREAL);
    let paid: u32 = coins.map(|it| it.amount).sum();
    // Rounded down for each
    let expected = 1827 + 524 + doublet[0].value * 9 / 10 + 180;
    assert_eq!(paid, expected);
}

#[tokio::test]
async fn refused_sales_say_why() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let sack = test.give(SACK, 1).await;
    let [apples, coins] = [0, 1].map(|index| sack - 2 + index);
    tell(&mut ari, put(apples, sack, 0)).await;
    for (wanted, reason) in [
        (vec![], FAILED),
        (vec![(apples, 0)], FAILED),
        (vec![(apples, 6)], FAILED),
        // What the vendor has isn't the player's to sell.
        (vec![(0x7F00_0000, 1)], FAILED),
        (vec![(coins, 100)], UNWANTED),
        (vec![(sack, 1)], NOT_EMPTY),
    ] {
        assert_eq!(refused(&test, &mut ari, sell(&wanted)).await, reason);
    }
    let short = words(&[vendor().id, 9, 1]);
    let short = game_action(GameAction::VendorSell as u32, &short);
    // It says that more follows than there is.
    let strange = sell(&[(apples, 0xFF00_0001)]);
    for unreadable in [short, strange] {
        // So nobody knows which vendor that was for.
        let reason = refused_about(test.ari, &test, &mut ari, unreadable).await;
        assert_eq!(reason, FAILED);
    }

    for _ in 0..101 {
        test.give(BREAD, 1).await;
    }
    assert_eq!(
        refused(&test, &mut ari, sell(&[(apples, 1)])).await,
        NO_ROOM
    );
}

/// In retail captures, the vendor bought everything else in all 17 such sales, and the
/// player read one text for each item that it didn't take, before anything else.
#[tokio::test]
async fn what_cant_be_sold_does_not_stop_the_rest() {
    let mut vendor = vendor();
    if let Some(shop) = &mut vendor.shop {
        shop.kinds |= ItemType::MISC.bits();
    }
    let (test, mut ari) = shopping(vec![vendor.clone()]).await;
    let focus = test.give(FOCUS, 1).await;
    let dagger = test.give(DAGGER, 1).await;
    let bread = test.give(BREAD, 2).await;
    let apples = focus - 2;
    let wanted = [
        (focus, 1),
        (apples, 5),
        (dagger, 1),
        // Neither of these is the player's. Retail's answer isn't known.
        (vendor.id, 1),
        (bread, 3),
        (bread, 2),
        // Not twice
        (apples, 5),
        (focus, 1),
    ];
    let received = ari.send(sell(&wanted)).await;
    assert_eq!(texts(&received), [NOT_FOR_SALE, UNWANTED]);
    let kinds: Vec<u32> = received.iter().map(event).collect();
    assert_eq!(kinds[..2], [REASON; 2]);
    assert_eq!(kinds.iter().filter(|kind| **kind == USED).count(), 1);
    let has: Vec<_> = test.has().await.iter().map(|item| item.0).collect();
    assert!(!has.contains(&apples) && !has.contains(&bread), "{has:?}");
    assert!(has.contains(&focus) && has.contains(&dagger), "{has:?}");

    // With nothing else to sell, there are as many texts, and then it's refused.
    let received = ari.send(sell(&[(focus, 1), (dagger, 1)])).await;
    assert_eq!(texts(&received), [NOT_FOR_SALE, UNWANTED]);
    let kinds: Vec<u32> = received.iter().map(event).collect();
    let failed = GameEvent::CharacterServerSaysAttemptFailed as u32;
    assert_eq!(kinds, [REASON, REASON, failed, USED]);
    let about = Told::Refused(vendor.id, WeenieError::None);
    assert_eq!(told(&received[2..3]), [about]);
}

/// Others' items, and vendors that are too far away or aren't any.
#[tokio::test]
async fn players_sell_only_their_own_and_only_to_vendors_nearby() {
    let [orla, ..] = temporary();
    let picky = NpcRecord {
        id: orla.id + 7,
        class: orla.class + 7,
        shop: orla.shop.clone().map(|mut shop| {
            shop.min_value = 8;
            shop
        }),
        ..orla.clone()
    };
    let (test, mut ari) = shopping(vec![orla.clone(), flinrala(), picky.clone()]).await;
    let apples = test.has().await[0].0;
    test.server.add("bob", "Bob").await;
    let theirs = test.give_to("Bob", APPLE, 3).await;
    let one = [(apples, 1)];
    assert_eq!(refused(&test, &mut ari, sell(&[(theirs, 1)])).await, FAILED);
    for id in [flinrala().id, orla.id + 100, test.ari, 0] {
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
