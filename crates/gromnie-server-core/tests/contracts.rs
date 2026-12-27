//! Integration tests for contracts: getting, following and abandoning them. The
//! messages are those of retail servers.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{CharacterErrorType, EmoteCategory, EmoteType};
use common::contracts::*;
use common::items::*;
use common::scripts::*;
use common::{Player, entered, error};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::Store;

/// Use the NPC, and wait until it's done. Returns what the client hears about contracts.
async fn talk(player: &mut Player, npc: &NpcRecord) -> Vec<Told> {
    let mut heard = tell(player, use_npc(npc)).await;
    while player.conn.wakes_in().is_some() {
        heard.extend(next(player).await.1);
    }
    heard.retain(|told| matches!(told, Told::Contract(..) | Told::ContractChanges(..)));
    heard
}

#[tokio::test]
async fn players_keep_their_contracts_until_they_abandon_them() {
    let [alcott, buckminster] = [near("Alcott"), near("Buckminster")];
    let test = Test::with_npcs(vec![alcott.clone(), buckminster.clone()]).await;
    let mut ari = test.server.log_in("alice").await;
    assert_eq!(contracts(&ari.enter(test.ari).await), None);
    ari.pushed();
    talk(&mut ari, &alcott).await;
    talk(&mut ari, &buckminster).await;
    ari.log_off().await;

    let mut ari = test.server.log_in("alice").await;
    let both = vec![(BARKEEPER, FINISHED), (PATHWARDEN, IN_PROGRESS)];
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(both));
    ari.pushed();
    let gone = [ends(BARKEEPER, FINISHED)];
    assert_eq!(tell(&mut ari, abandon(BARKEEPER)).await, gone);
    // The client would show it again if it was told twice.
    assert_eq!(tell(&mut ari, abandon(BARKEEPER)).await, []);
    ari.log_off().await;

    let mut ari = test.server.log_in("alice").await;
    let left = vec![(PATHWARDEN, IN_PROGRESS)];
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(left));
}

#[tokio::test]
async fn nobody_hears_about_contracts_that_they_do_not_have() {
    let [alcott, buckminster] = [near("Alcott"), near("Buckminster")];
    let test = Test::with_npcs(vec![alcott.clone(), buckminster.clone()]).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    // One that exists, one that the server doesn't have, and two that nobody has.
    for contract in [BARKEEPER, 1, 0, u32::MAX] {
        assert_eq!(tell(&mut ari, abandon(contract)).await, []);
    }
    let begun = [starts(BARKEEPER), Told::Contract(BARKEEPER, IN_PROGRESS)];
    assert_eq!(talk(&mut ari, &alcott).await, begun);
    assert_eq!(talk(&mut ari, &alcott).await, []);
    let gone = [ends(BARKEEPER, IN_PROGRESS)];
    assert_eq!(tell(&mut ari, abandon(BARKEEPER)).await, gone);
    // He would finish it. The client would start to show it again.
    let next = [starts(PATHWARDEN), Told::Contract(PATHWARDEN, IN_PROGRESS)];
    assert_eq!(talk(&mut ari, &buckminster).await, next);
}

/// Most come with a stamp and experience, but that's up to the data.
#[tokio::test]
async fn an_npc_can_give_a_contract_and_nothing_else() {
    let gives = EmoteRecord {
        category: EmoteCategory::UseEmoteCategory as u32,
        action: EmoteType::AddContractEmoteType as u32,
        amount: PATHWARDEN,
        ..Default::default()
    };
    let npc = NpcRecord {
        emotes: vec![gives],
        ..near("Alcott")
    };
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    assert_eq!(talk(&mut ari, &npc).await, [starts(PATHWARDEN)]);
    assert_eq!(talk(&mut ari, &npc).await, []);
    ari.log_off().await;
    let mut ari = test.server.log_in("alice").await;
    let has = vec![(PATHWARDEN, NEW)];
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(has));
}

/// Otherwise the client would show one that's gone at the next login.
#[tokio::test]
async fn a_contract_that_is_abandoned_in_time_is_not_given_again() {
    let gives = EmoteRecord {
        category: EmoteCategory::UseEmoteCategory as u32,
        action: EmoteType::AddContractEmoteType as u32,
        amount: PATHWARDEN,
        delay: 1.0,
        ..Default::default()
    };
    let npc = NpcRecord {
        emotes: vec![gives],
        ..near("Alcott")
    };
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    assert_eq!(talk(&mut ari, &npc).await, [starts(PATHWARDEN)]);
    tell(&mut ari, use_npc(&npc)).await;
    let gone = [ends(PATHWARDEN, NEW)];
    assert_eq!(tell(&mut ari, abandon(PATHWARDEN)).await, gone);
    assert_eq!(next(&mut ari).await, (1.0, vec![]));
    let tracked = test.store.inner.tracked(test.ari).await.unwrap();
    assert_eq!(tracked.contracts, []);
    // The next one counts again.
    assert_eq!(talk(&mut ari, &npc).await, [starts(PATHWARDEN)]);
}

/// It's stored before the NPC says anything.
#[tokio::test]
async fn those_who_leave_while_an_npc_talks_have_their_contract() {
    let alcott = near("Alcott");
    let test = Test::with_npcs(vec![alcott.clone()]).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    tell(&mut ari, use_npc(&alcott)).await;
    // The client doesn't have it yet.
    assert_eq!(tell(&mut ari, abandon(BARKEEPER)).await, []);
    ari.log_off().await;
    let mut ari = test.server.log_in("alice").await;
    let has = vec![(BARKEEPER, IN_PROGRESS)];
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(has));
}

#[tokio::test]
async fn contracts_stay_if_the_store_fails_or_someone_else_plays_the_character() {
    let alcott = near("Alcott");
    let test = Test::with_npcs(vec![alcott.clone()]).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    talk(&mut ari, &alcott).await;
    test.store.failing.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, abandon(BARKEEPER)).await, []);
    test.store.failing.store(false, Ordering::Relaxed);

    let has = Some(vec![(BARKEEPER, IN_PROGRESS)]);
    let mut again = test.server.log_in("alice").await;
    assert_eq!(contracts(&again.enter(test.ari).await), has);
    ari.send(abandon(BARKEEPER)).await;
    let tracked = test.store.inner.tracked(test.ari).await.unwrap();
    assert_eq!(tracked.contracts, [BARKEEPER]);
    again.pushed();
    let gone = [ends(BARKEEPER, IN_PROGRESS)];
    assert_eq!(tell(&mut again, abandon(BARKEEPER)).await, gone);
}

/// Otherwise a client would think that there are none.
#[tokio::test]
async fn nobody_enters_the_world_without_their_contracts() {
    let test = Test::new().await;
    let mut ari = test.server.log_in("alice").await;
    test.store.failing_contracts.store(true, Ordering::Relaxed);
    let refused = CharacterErrorType::EnterGameGeneric as u32;
    assert_eq!(error(&ari.enter(test.ari).await), refused);
    test.store.failing_contracts.store(false, Ordering::Relaxed);
    assert!(entered(&ari.enter(test.ari).await));
}
