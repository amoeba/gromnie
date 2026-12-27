//! Integration tests for items that give whoever uses them a contract. What the client
//! is told, and the order, are those of retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{EmoteCategory, EmoteType, GameAction, WeenieError};
use common::Player;
use common::contracts::*;
use common::items::*;
use common::scripts::*;
use gromnie_server_core::contracts::MAX_CONTRACTS;
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::Store;

async fn use_item(player: &mut Player, id: u32) -> Vec<Told> {
    tell(player, action(GameAction::InventoryUseEvent, &[id])).await
}

fn done(why: WeenieError) -> Told {
    Told::Used(why)
}

async fn contracts_of(test: &Test) -> Vec<u32> {
    test.store.inner.tracked(test.ari).await.unwrap().contracts
}

#[tokio::test]
async fn an_item_gives_its_contract_and_is_used_up() {
    let test = Test::new().await;
    let item = test.give(HIDEOUT_ITEM, 1).await;
    let before = test.has().await;
    let mut ari = test.play().await;
    ari.pushed();
    let told = [starts(HIDEOUT), done(WeenieError::None), Told::Gone(item)];
    assert_eq!(use_item(&mut ari, item).await, told);
    let mut left = before;
    left.retain(|(id, ..)| *id != item);
    assert_eq!(test.has().await, left);
    // It's gone.
    assert_eq!(use_item(&mut ari, item).await, [done(WeenieError::None)]);
    ari.log_off().await;

    let mut ari = test.server.log_in("alice").await;
    let has = vec![(HIDEOUT, NEW)];
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(has));
}

/// As in 23 of 23 such uses in the captures.
#[tokio::test]
async fn an_item_is_used_up_for_nothing_by_those_who_have_its_contract() {
    let test = Test::new().await;
    let first = test.give(HIDEOUT_ITEM, 1).await;
    let second = test.give(HIDEOUT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.pushed();
    use_item(&mut ari, first).await;
    let told = [done(WeenieError::None), Told::Gone(second)];
    assert_eq!(use_item(&mut ari, second).await, told);
    assert_eq!(contracts_of(&test).await, [HIDEOUT]);
    // Without it, the next one counts again.
    let gone = [ends(HIDEOUT, NEW)];
    assert_eq!(tell(&mut ari, abandon(HIDEOUT)).await, gone);
    ari.log_off().await;
    let third = test.give(HIDEOUT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.pushed();
    assert_eq!(use_item(&mut ari, third).await[0], starts(HIDEOUT));
}

#[tokio::test]
async fn nobody_gets_more_than_100_contracts_from_items() {
    assert_eq!(MAX_CONTRACTS, 100);
    let test = Test::new().await;
    let item = test.give(HIDEOUT_ITEM, 1).await;
    let before = test.has().await;
    let mut ari = test.play().await;
    ari.pushed();
    fill(&test, 100).await;
    let refused = [done(WeenieError::None)];
    assert_eq!(use_item(&mut ari, item).await, refused);
    assert_eq!(test.has().await, before);
    assert_eq!(contracts_of(&test).await.len(), 100);

    let abandoned = test.store.inner.abandon_contract(test.ari, 10_000);
    abandoned.await.unwrap();
    assert_eq!(use_item(&mut ari, item).await[0], starts(HIDEOUT));
    assert_eq!(contracts_of(&test).await.len(), 100);
    // One that they have already doesn't need room.
    ari.log_off().await;
    let again = test.give(HIDEOUT_ITEM, 1).await;
    let mut ari = test.play().await;
    ari.pushed();
    let told = [done(WeenieError::None), Told::Gone(again)];
    assert_eq!(use_item(&mut ari, again).await, told);
}

#[tokio::test]
async fn an_npc_does_everything_else_for_someone_with_100_contracts() {
    let step = |action: EmoteType, text: &str, amount| EmoteRecord {
        category: EmoteCategory::UseEmoteCategory as u32,
        action: action as u32,
        text: text.into(),
        amount,
        ..Default::default()
    };
    let npc = NpcRecord {
        emotes: vec![
            step(EmoteType::AddContractEmoteType, "", PATHWARDEN),
            EmoteRecord {
                step: 1,
                ..step(EmoteType::TellEmoteType, "Good luck.", 0)
            },
        ],
        ..near("Alcott")
    };
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let mut ari = test.play().await;
    ari.pushed();
    fill(&test, 100).await;
    let says = Told::Says(npc.id, "Good luck.".into());
    let told = [done(WeenieError::None), says.clone()];
    assert_eq!(tell(&mut ari, use_npc(&npc)).await, told);
    assert_eq!(contracts_of(&test).await.len(), 100);

    let abandoned = test.store.inner.abandon_contract(test.ari, 10_000);
    abandoned.await.unwrap();
    let told = [done(WeenieError::None), starts(PATHWARDEN), says];
    assert_eq!(tell(&mut ari, use_npc(&npc)).await, told);
}

#[tokio::test]
async fn an_item_stays_if_something_is_wrong() {
    let test = Test::new().await;
    let item = test.give(HIDEOUT_ITEM, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", HIDEOUT_ITEM, 1).await;
    let bos = test.store.inner.list_items(bo).await.unwrap();
    let before = test.has().await;
    let mut ari = test.play().await;
    ari.pushed();
    assert_eq!(use_item(&mut ari, theirs).await, [done(WeenieError::None)]);
    test.store.failing_hand_ins.store(true, Ordering::Relaxed);
    let failed = [done(WeenieError::ActionCancelled)];
    assert_eq!(use_item(&mut ari, item).await, failed);
    test.store.failing_hand_ins.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, before);
    assert_eq!(contracts_of(&test).await, []);
    assert_eq!(test.store.inner.list_items(bo).await.unwrap(), bos);

    // The client wasn't told either.
    let third = test.give(HIDEOUT_ITEM, 1).await;
    let told = [starts(HIDEOUT), done(WeenieError::None), Told::Gone(item)];
    assert_eq!(use_item(&mut ari, item).await, told);
    let gone = [ends(HIDEOUT, NEW)];
    assert_eq!(tell(&mut ari, abandon(HIDEOUT)).await, gone);

    // Someone else plays the character now.
    let mut again = test.server.enter("alice", test.ari).await;
    ari.send(action(GameAction::InventoryUseEvent, &[third]))
        .await;
    assert_eq!(contracts_of(&test).await, []);
    again.pushed();
    assert_eq!(use_item(&mut again, third).await[0], starts(HIDEOUT));
}

/// Otherwise both would have it.
#[tokio::test]
async fn an_item_that_is_offered_in_a_trade_cannot_be_used() {
    let test = Test::new().await;
    let item = test.give(HIDEOUT_ITEM, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    let trade = action(GameAction::TradeOpenTradeNegotiations, &[test.ari]);
    bob.send(trade).await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[item, 0]))
        .await;
    let refused = [done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(use_item(&mut ari, item).await, refused);
    assert_eq!(contracts_of(&test).await, []);
}
