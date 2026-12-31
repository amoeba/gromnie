//! Integration tests for vendors that sell trade notes, and buy them.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::ItemType;
use common::items::*;
use common::vendors::*;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::Store;

/// Trade Notes of 100, 100,000 and 250,000 pyreals
const SMALL: u32 = 2621;
const LARGE: u32 = 2627;
const LARGEST: u32 = 20630;

const FIRST_GOOD: u32 = 0x7F00_0000;

/// A vendor with rates that aren't those for notes, who buys nothing else worth over 100,000. Many
/// had that limit in the captures, such as the scriveners.
fn banker() -> NpcRecord {
    let mut banker = vendor();
    let shop = banker.shop.as_mut().unwrap();
    shop.kinds |= ItemType::PROMISSORY_NOTE.bits();
    shop.max_value = 100_000;
    shop.buy_rate = 0.8;
    shop.sell_rate = 1.7;
    shop.goods = vec![SMALL, LARGE, LARGEST, APPLE];
    banker
}

/// How much of a class Ari has.
async fn amount_of(test: &Test, class: u32) -> u32 {
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    let has = has.iter().filter(|item| item.class == class);
    has.map(|item| item.amount).sum()
}

/// In the captures, that's how it was for 360 of 362 purchases, and in 87 sales of notes that were
/// worth more than what the vendor bought. The client works out the same prices.
#[tokio::test]
async fn notes_cost_the_same_at_every_vendor_and_are_worth_what_they_say() {
    let (test, mut ari) = shopping(vec![banker()]).await;
    // 12 full stacks, and what Ari has anyway
    for _ in 0..12 {
        test.give(PYREAL, 25_000).await;
    }
    let before = amount_of(&test, PYREAL).await;

    // Three small notes cost 345, and the apple 7 * 1.7, which is 11.9.
    traded(&mut ari, buy(&[(FIRST_GOOD, 3), (FIRST_GOOD + 3, 1)])).await;
    let after_small = amount_of(&test, PYREAL).await;
    assert_eq!(before - after_small, 345 + 12);
    assert_eq!(amount_of(&test, SMALL).await, 3);

    traded(&mut ari, buy(&[(FIRST_GOOD + 2, 1)])).await;
    let after_largest = amount_of(&test, PYREAL).await;
    assert_eq!(after_small - after_largest, 287_500);

    // Two of the three, and one that's worth more than anything else that the vendor buys.
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    let id = |class| has.iter().find(|item| item.class == class).unwrap().id;
    traded(&mut ari, sell(&[(id(SMALL), 2), (id(LARGEST), 1)])).await;
    assert_eq!(amount_of(&test, PYREAL).await, after_largest + 250_200);
    assert_eq!(amount_of(&test, SMALL).await, 1);
    assert_eq!(amount_of(&test, LARGEST).await, 0);
}
