//! Integration tests for clients that ask about an item which they were told about before.
//! The real client does so when an item that it knew appears somewhere else. Retail servers
//! described the item again as it was then: with the same message, if nothing had changed.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{C2SMessage, EquipMask, GameAction};
use common::items::*;
use common::*;

const ASK: u32 = C2SMessage::ObjectSendForceObjdesc as u32;

/// Say that the client has loaded the world.
fn loaded() -> Vec<u8> {
    let kind = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(kind, &[])
}

fn ask(id: u32) -> Vec<u8> {
    message(ASK, &id.to_le_bytes())
}

/// What the client was told about this item when it appeared.
fn created(received: Vec<Received>, id: u32) -> Vec<Received> {
    let is_it = |(opcode, payload): &Received| {
        *opcode == CREATE_OBJECT && payload.starts_with(&id.to_le_bytes())
    };
    received.into_iter().filter(is_it).collect()
}

/// Alice, and Bo who sees her.
async fn two(test: &Test) -> (Player, u32, Player) {
    let mut alice = test.play().await;
    alice.send(loaded()).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(loaded()).await;
    alice.pushed();
    bob.pushed();
    (alice, bo, bob)
}

#[tokio::test]
async fn an_item_on_the_ground_is_described_again() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let (mut alice, _, mut bob) = two(&test).await;
    assert_eq!(bob.send(ask(apples)).await, [], "it's in her pack");
    tell(&mut alice, drop_item(apples)).await;
    bob.pushed();
    tell(&mut alice, put(apples, test.ari, 0)).await;
    bob.pushed();
    assert_eq!(bob.send(ask(apples)).await, [], "it's there again");
    tell(&mut alice, drop_item(apples)).await;
    let lies = created(bob.pushed(), apples);
    assert_eq!(lies.len(), 1);
    assert_eq!(bob.send(ask(apples)).await, lies);
    assert_eq!(bob.send(ask(apples)).await, lies, "and nothing changed");
}

#[tokio::test]
async fn an_item_in_the_hand_of_someone_else_is_described_again() {
    let test = Test::new().await;
    let dagger = test.give(DAGGER, 1).await;
    let (mut alice, _, mut bob) = two(&test).await;
    tell(&mut alice, wear(dagger, EquipMask::MELEE_WEAPON)).await;
    let held = created(bob.pushed(), dagger);
    assert_eq!(held.len(), 1);
    assert_eq!(bob.send(ask(dagger)).await, held);
    tell(&mut alice, put(dagger, test.ari, 0)).await;
    bob.pushed();
    assert_eq!(bob.send(ask(dagger)).await, []);
}

#[tokio::test]
async fn the_own_items_of_a_player_are_described_again() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.server.log_in("alice").await;
    let has = created(alice.enter(test.ari).await, apples);
    assert_eq!(has.len(), 1);
    assert_eq!(alice.send(ask(apples)).await, has);
}

#[tokio::test]
async fn nobody_learns_about_what_they_do_not_see() {
    let test = Test::new().await;
    let (mut alice, bo, _bob) = two(&test).await;
    // Another player, the character itself, an item that doesn't exist, and nothing
    for id in [bo, test.ari, 0x8000_7777, 0, u32::MAX] {
        assert_eq!(alice.send(ask(id)).await, [], "{id:08X}");
    }
    assert_eq!(alice.send(message(ASK, &[1, 2])).await, []);
    assert!(alice.log().contains("UNPARSEABLE_QUESTION"));
}

/// Each question about an item of their own reads all of them.
#[tokio::test]
async fn nobody_can_ask_about_their_own_items_all_the_time() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let mut answers = 0;
    for _ in 0..1000 {
        answers += alice.send(ask(apples)).await.len();
    }
    assert!((1..1000).contains(&answers), "{answers}");
}
