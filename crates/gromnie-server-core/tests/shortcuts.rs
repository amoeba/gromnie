//! Integration tests for the shortcut bar. Clients never get an answer about it,
//! only the list when they enter the world, as in retail.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use asheron_rs::enums::{GameAction, GameEvent};
use asheron_rs::gameactions::{CharacterAddShortCut, CharacterRemoveShortCut};
use asheron_rs::gameevents::LoginPlayerDescription;
use asheron_rs::types::{LayeredSpellId, ObjectId, ShortCutData, SpellId};
use common::items::*;
use common::*;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::Store;

const NO_SPELL: LayeredSpellId = spell(0);

const fn spell(id: u16) -> LayeredSpellId {
    LayeredSpellId {
        id: SpellId(id),
        layer: 0,
    }
}

fn add_with(index: u32, item: u32, spell_id: LayeredSpellId) -> Vec<u8> {
    let shortcut = ShortCutData {
        index,
        object_id: ObjectId(item),
        spell_id,
    };
    game_action(
        GameAction::CharacterAddShortCut as u32,
        &encode_message(&CharacterAddShortCut { shortcut }),
    )
}

fn add(index: u32, item: u32) -> Vec<u8> {
    add_with(index, item, NO_SPELL)
}

fn remove(index: u32) -> Vec<u8> {
    game_action(
        GameAction::CharacterRemoveShortCut as u32,
        &encode_message(&CharacterRemoveShortCut { index }),
    )
}

/// Send these, which the client gets no answer to.
async fn change(player: &mut Player, messages: impl IntoIterator<Item = Vec<u8>>) {
    for message in messages {
        assert_eq!(player.send(message).await, []);
    }
}

impl Test {
    /// Enter the world again after a minute. Returns the slots and items on the
    /// shortcut bar too, as long as the list is there.
    async fn enter_again(&self) -> (Player, Option<Vec<(u32, u32)>>) {
        self.server.wait(60);
        let mut player = self.server.log_in("alice").await;
        let received = player.enter(self.ari).await;
        let is_it = |payload: &[u8]| {
            payload[8..12] == (GameEvent::LoginPlayerDescription as u32).to_le_bytes()
        };
        let mut events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
        let (_, payload) = events.find(|(_, payload)| is_it(payload)).unwrap();
        let description: LoginPlayerDescription = read(&payload[12..]);
        let shortcuts = description.player_module.shortcuts.map(|list| {
            let entry = |data: ShortCutData| {
                assert_eq!(data.spell_id, NO_SPELL);
                (data.index, data.object_id.0)
            };
            list.list.into_iter().map(entry).collect()
        });
        player.pushed();
        (player, shortcuts)
    }
}

#[tokio::test]
async fn shortcuts_stay_after_logging_in_again() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 4).await;
    let (mut player, shortcuts) = test.enter_again().await;
    assert_eq!(shortcuts, None);
    // Players can also have one to themselves, to use something on.
    change(
        &mut player,
        [add(17, apples), add(0, bread), add(3, test.ari)],
    )
    .await;
    let (mut player, shortcuts) = test.enter_again().await;
    let all = vec![(0, bread), (3, test.ari), (17, apples)];
    assert_eq!(shortcuts, Some(all));

    // Another one takes its place, and an item only has one.
    change(&mut player, [add(0, apples), remove(3), remove(4)]).await;
    let (mut player, shortcuts) = test.enter_again().await;
    assert_eq!(shortcuts, Some(vec![(0, apples)]));
    change(&mut player, [remove(0)]).await;
    assert_eq!(test.enter_again().await.1, None);
}

/// The item isn't lost, so its shortcut comes back with it.
#[tokio::test]
async fn a_shortcut_waits_for_an_item_without_a_definition() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 4).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(0, apples), add(1, bread)]).await;
    drop(player);

    let missing = &test.store.missing_definitions;
    missing.lock().unwrap().push(APPLE);
    assert_eq!(test.enter_again().await.1, Some(vec![(1, bread)]));
    missing.lock().unwrap().clear();
    let all = vec![(0, apples), (1, bread)];
    assert_eq!(test.enter_again().await.1, Some(all));
}

#[tokio::test]
async fn impossible_shortcuts_change_nothing() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 4).await;
    let others = test.give_to("Bo", APPLE, 5).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(1, apples)]).await;
    for (index, item, id) in [
        (18, bread, 0),
        (u32::MAX, bread, 0),
        (1, others, 0),
        (1, bo, 0),
        (1, 0, 0),
        (1, others + 1, 0),
        // Spells go on bars of their own.
        (1, bread, 1),
        (1, 0, 1),
    ] {
        change(&mut player, [add_with(index, item, spell(id))]).await;
    }
    change(&mut player, [remove(18), remove(u32::MAX)]).await;
    for opcode in [
        GameAction::CharacterAddShortCut,
        GameAction::CharacterRemoveShortCut,
    ] {
        change(&mut player, [action(opcode, &[])]).await;
    }
    assert_eq!(test.enter_again().await.1, Some(vec![(1, apples)]));
}

/// The client removes the shortcut itself, unless it's gone before it can.
#[tokio::test]
async fn nobody_has_shortcuts_to_what_they_lost() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 4).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(0, apples), add(1, bread)]).await;
    tell(&mut player, drop_item(apples)).await;
    let (mut player, shortcuts) = test.enter_again().await;
    assert_eq!(shortcuts, Some(vec![(1, bread)]));
    // It doesn't come back with the item.
    tell(&mut player, put(apples, test.ari, 0)).await;
    assert_eq!(test.has().await.len(), 2);
    assert_eq!(test.enter_again().await.1, Some(vec![(1, bread)]));
}

/// The client sends these when a stack is merged with another, or an item from
/// the ground goes on the bar.
#[tokio::test]
async fn shortcuts_follow_moves() {
    let test = Test::new().await;
    let some = test.give(APPLE, 5).await;
    let more = test.give(APPLE, 3).await;
    let sack = test.give(SACK, 1).await;
    let bread = test.give(BREAD, 4).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(2, some), add(4, bread)]).await;
    tell(&mut player, merge(some, more, 5)).await;
    change(&mut player, [remove(2), add(2, more)]).await;
    // Also in packs
    tell(&mut player, put(more, sack, 0)).await;
    tell(&mut player, drop_item(bread)).await;
    change(&mut player, [remove(4), add(5, bread)]).await;
    tell(&mut player, put(bread, test.ari, 0)).await;
    change(&mut player, [add(6, bread)]).await;
    let shortcuts = test.enter_again().await.1;
    assert_eq!(shortcuts, Some(vec![(2, more), (6, bread)]));
}

/// One packet with these messages, the last one first. Retail clients often don't
/// put them in order either. Their numbers have it.
fn in_one_packet(messages: &[Vec<u8>]) -> Vec<u8> {
    const HEADER: usize = 20;
    let mut body = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        body.extend((index as u32 + 1).to_le_bytes());
        body.extend(&message[HEADER + 4..]);
    }
    packet(4, &body)
}

#[tokio::test]
async fn messages_in_a_packet_have_an_order() {
    let test = Test::new().await;
    let some = test.give(APPLE, 5).await;
    let more = test.give(APPLE, 3).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(4, some)]).await;
    let merging = [merge(some, more, 5), remove(4), add(4, more)];
    assert_eq!(player.send(in_one_packet(&merging)).await.len(), 2);
    assert_eq!(test.has().await, [(more, 8, 0)]);
    assert_eq!(test.enter_again().await.1, Some(vec![(4, more)]));
}

#[tokio::test]
async fn shortcuts_can_only_change_so_often() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let (mut player, _) = test.enter_again().await;
    // More than anyone needs to fill the bar and then sort it
    for turn in 0..60 {
        change(&mut player, [add(turn % 18, apples)]).await;
    }
    change(&mut player, [add(17, apples)]).await;
    test.server.wait(1);
    let last = 59 % 18;
    let stored = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(
        stored.shortcuts.iter().collect::<Vec<_>>(),
        [(last, apples)]
    );
    change(&mut player, [add(17, apples)]).await;
    assert_eq!(test.enter_again().await.1, Some(vec![(17, apples)]));
}

#[tokio::test]
async fn whoever_was_replaced_cannot_change_shortcuts() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut old = test.play().await;
    let mut new = test.play().await;
    change(&mut new, [add(1, apples)]).await;
    old.send(remove(1)).await;
    old.send(add(2, apples)).await;
    drop((old, new));
    assert_eq!(test.enter_again().await.1, Some(vec![(1, apples)]));
}

#[tokio::test]
async fn whoever_is_replaced_while_the_store_is_busy_changes_nothing() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    for (message, slot) in [(add(2, apples), 1), (remove(1), 3)] {
        let mut old = test.play().await;
        test.store.hanging_stats.store(true, Ordering::Relaxed);
        let mut late = pin!(old.send(message));
        let mut context = Context::from_waker(Waker::noop());
        assert!(late.as_mut().poll(&mut context).is_pending());
        test.store.hanging_stats.store(false, Ordering::Relaxed);
        let mut new = test.play().await;
        change(&mut new, [add(slot, apples)]).await;
        assert_eq!(late.await, []);
        drop(new);
        assert_eq!(test.enter_again().await.1, Some(vec![(slot, apples)]));
    }
}

#[tokio::test]
async fn a_failing_store_keeps_the_last_shortcuts() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let (mut player, _) = test.enter_again().await;
    change(&mut player, [add(1, apples)]).await;
    test.store.failing.store(true, Ordering::Relaxed);
    change(&mut player, [add(2, apples), remove(1)]).await;
    test.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(test.enter_again().await.1, Some(vec![(1, apples)]));
}
