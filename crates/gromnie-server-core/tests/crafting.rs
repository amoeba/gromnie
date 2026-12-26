//! Integration tests for crafting: using one carried item on another.
//!
//! The order of the messages, their texts and errors are those of retail captures
//! from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{Command, GameAction, GameEvent, S2CMessage, WeenieError};
use asheron_rs::gameevents::{CommunicationTransientString, CommunicationWeenieError, ItemUseDone};
use asheron_rs::messages::s2c::MovementSetObjectMovement;
use asheron_rs::types::MovementData;
use common::items::*;
use common::*;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::recipes::{self, RecipeRecord};
use gromnie_server_core::store::{MemoryStore, Store};

/// What the client is told after using an item on another.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// This character claps, for the nth time.
    Claps(u32, u16),
    /// The red text over the world.
    Because(String),
    Failed(WeenieError),
    Done(WeenieError),
    Item(Told),
}
use Answer::*;

fn read_answers(received: &[Received]) -> Vec<Answer> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        if *opcode == S2CMessage::MovementSetObjectMovement as u32 {
            let event: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            let [clap] = &data.state.commands[..] else {
                panic!("not one gesture: {data:?}");
            };
            assert_eq!((&clap.command_id, clap.speed), (&Command::ClapHands, 1.0));
            return Claps(event.object_id.0, clap.packed_sequence & 0x7FFF);
        }
        if *opcode == GAME_EVENT {
            let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            let payload = &payload[12..];
            if event == GameEvent::ItemUseDone as u32 {
                return Done(read::<ItemUseDone>(payload).failure_type);
            }
            if event == GameEvent::CommunicationTransientString as u32 {
                return Because(read::<CommunicationTransientString>(payload).message);
            }
            if event == GameEvent::CommunicationWeenieError as u32 {
                return Failed(read::<CommunicationWeenieError>(payload).type_);
            }
        }
        Item(told(std::slice::from_ref(message)).remove(0))
    };
    received.iter().map(one).collect()
}

fn use_on(source: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[source, target])
}

async fn craft(player: &mut Player, source: u32, target: u32) -> Vec<Answer> {
    read_answers(&player.send(use_on(source, target)).await)
}

/// What the client is told if there's no recipe.
fn cannot(me: u32, claps: u16, source: &str, target: &str) -> Vec<Answer> {
    vec![
        Claps(me, claps),
        Because(format!("You cannot use {source} on {target}.")),
        Failed(WeenieError::CraftGeneralErrorNoUiMsg),
        Done(WeenieError::CraftGeneralErrorNoUiMsg),
    ]
}

#[tokio::test]
async fn flour_on_water_makes_dough() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 3).await;
    let water = test.give(WATER, 2).await;
    let me = test.ari;
    let mut ari = test.play().await;

    let dough = water + 1;
    assert_eq!(
        craft(&mut ari, flour, water).await,
        [
            Claps(me, 1),
            Item(Told::Burden(4 * 50)),
            Item(Told::Size(flour, 2, 6)),
            Item(Told::Size(water, 1, 2)),
            Item(Told::Text("You make dough.".into())),
            Done(WeenieError::None),
            Item(Told::New(dough, me, 1)),
        ]
    );
    assert_eq!(
        test.has().await,
        [(flour, 2, 0), (water, 1, 0), (dough, 1, 0)]
    );

    // Now the water is used up. The new dough doesn't join the other.
    assert_eq!(
        craft(&mut ari, flour, water).await,
        [
            Claps(me, 2),
            Item(Told::Burden(3 * 50)),
            Item(Told::Size(flour, 1, 3)),
            Item(Told::Text("You make dough.".into())),
            Item(Told::Gone(water)),
            Done(WeenieError::None),
            Item(Told::New(dough + 1, me, 1)),
        ]
    );
    assert_eq!(
        test.has().await,
        [(flour, 1, 0), (dough, 1, 0), (dough + 1, 1, 0)]
    );
}

#[tokio::test]
async fn baking_dough_makes_bread_and_keeps_the_pan() {
    let test = Test::new().await;
    let pan = test.give(BAKING_PAN, 1).await;
    let dough = test.give(DOUGH, 1).await;
    let mut ari = test.play().await;
    assert_eq!(
        craft(&mut ari, pan, dough).await,
        [
            Claps(test.ari, 1),
            Item(Told::Burden(150 + 35)),
            Item(Told::Text("You make Bread.".into())),
            Item(Told::Gone(dough)),
            Done(WeenieError::None),
            Item(Told::New(dough + 1, test.ari, 1)),
        ]
    );
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let mut classes: Vec<u32> = items.iter().map(|item| item.class).collect();
    classes.sort();
    assert_eq!(classes, [BREAD, BAKING_PAN]);
}

#[tokio::test]
async fn dough_on_an_apple_makes_a_pie() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let dough = test.give(DOUGH, 1).await;
    let apples = test.give(APPLE, 4).await;
    let mut ari = test.play().await;
    // They can be in other packs. What's made goes to the main one.
    tell(&mut ari, put(apples, sack, 0)).await;
    let pie = apples + 1;
    assert_eq!(
        craft(&mut ari, dough, apples).await,
        [
            Claps(test.ari, 1),
            Item(Told::Burden(15 + 3 * 50 + 75)),
            Item(Told::Size(apples, 3, 21)),
            Item(Told::Text("You make an apple pie.".into())),
            Item(Told::Gone(dough)),
            Done(WeenieError::None),
            Item(Told::New(pie, test.ari, 1)),
        ]
    );
    assert_eq!(
        test.has().await,
        [(sack, 1, 0), (apples, 3, sack), (pie, 1, 0)]
    );
}

/// Retail did the same with a baking pan and cake batter.
#[tokio::test]
async fn recipes_only_work_one_way_around() {
    let test = Test::new().await;
    let pan = test.give(BAKING_PAN, 1).await;
    let dough = test.give(DOUGH, 2).await;
    let flour = test.give(FLOUR, 2).await;
    let before = test.has().await;
    let me = test.ari;
    let mut ari = test.play().await;
    let refusal = cannot(me, 1, "Batches of Dough", "Baking Pan");
    assert_eq!(craft(&mut ari, dough, pan).await, refusal);
    let refusal = cannot(me, 2, "Bags of Flour", "Batches of Dough");
    assert_eq!(craft(&mut ari, flour, dough).await, refusal);
    let refusal = cannot(me, 3, "Batches of Dough", "Batches of Dough");
    assert_eq!(craft(&mut ari, dough, dough).await, refusal);
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn only_what_the_player_carries_can_be_used() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let flour = test.give(FLOUR, 3).await;
    let water = test.give(WATER, 3).await;
    let theirs = test.give_to("Bo", WATER, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(drop_item(theirs)).await;
    ari.pushed();
    let nothing = [Done(WeenieError::None)];
    for (source, target) in [
        (flour, theirs),
        (theirs, water),
        (flour, bo),
        (flour, test.ari),
        (flour, water + 99),
        (0, water),
        (u32::MAX, u32::MAX),
    ] {
        assert_eq!(craft(&mut ari, source, target).await, nothing);
    }
    // One ID is missing.
    let short = action(GameAction::InventoryUseWithTargetEvent, &[flour]);
    assert_eq!(read_answers(&ari.send(short).await), nothing);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

/// Someone else counts on getting them.
#[tokio::test]
async fn items_offered_in_a_trade_cannot_be_used() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let flour = test.give(FLOUR, 3).await;
    let water = test.give(WATER, 3).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.send(action(GameAction::TradeOpenTradeNegotiations, &[test.ari]))
        .await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[water, 0]))
        .await;
    let refusal = [Done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(craft(&mut ari, flour, water).await, refusal);
    assert_eq!(craft(&mut ari, water, flour).await, refusal);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
    ari.send(action(GameAction::TradeCloseTradeNegotiations, &[]))
        .await;
    assert_eq!(craft(&mut ari, flour, water).await.len(), 7);
}

/// Retail only said this much.
fn failed(me: u32, claps: u16) -> Vec<Answer> {
    vec![
        Claps(me, claps),
        Failed(WeenieError::CraftGeneralErrorUiMsg),
        Done(WeenieError::CraftGeneralErrorUiMsg),
    ]
}

#[tokio::test]
async fn the_result_needs_room_and_what_is_used_up_makes_some() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 2).await;
    for _ in 0..100 {
        test.give(BREAD, 1).await;
    }
    let mut ari = test.play().await;
    assert_eq!(craft(&mut ari, flour, water).await, failed(test.ari, 1));
    assert_eq!(test.has().await[..2], [(flour, 2, 0), (water, 2, 0)]);
    // One loaf less, and there's room.
    let bread = test.has().await[2].0;
    ari.send(drop_item(bread)).await;
    let done = Done(WeenieError::None);
    assert!(craft(&mut ari, flour, water).await.contains(&done));
    // It's full again, but the last flour and water make room.
    assert!(craft(&mut ari, flour, water).await.contains(&done));
}

/// Ari can carry 4,500 here.
#[tokio::test]
async fn nobody_makes_more_than_they_can_carry() {
    let [dough, ..] = recipes::temporary();
    let heavier = RecipeRecord { amount: 3, ..dough };
    let test = Test::with_store(MemoryStore::new().with_recipes(vec![heavier])).await;
    let flour = test.give(FLOUR, 45).await;
    let water = test.give(WATER, 44).await;
    let bread = test.give(BREAD, 1).await;
    let mut ari = test.play().await;
    assert_eq!(
        craft(&mut ari, flour, water).await,
        [
            Claps(test.ari, 1),
            Failed(WeenieError::YouAreTooEncumbered),
            Failed(WeenieError::CraftGeneralErrorUiMsg),
            Done(WeenieError::CraftGeneralErrorUiMsg),
        ]
    );
    assert_eq!(test.has().await.len(), 3);
    // Exactly as much is fine.
    ari.send(drop_item(bread)).await;
    let answer = craft(&mut ari, flour, water).await;
    assert_eq!(answer[1], Item(Told::Burden(4500)));
    let new = Item(Told::New(bread + 1, test.ari, 3));
    assert_eq!(answer.last(), Some(&new));
}

#[tokio::test]
async fn nothing_is_used_up_if_the_result_cannot_be_stored() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let failing = &test.store.failing_moves;
    failing.store(true, Ordering::Relaxed);
    assert_eq!(craft(&mut ari, flour, water).await, failed(test.ari, 1));
    failing.store(false, Ordering::Relaxed);
    let failing = &test.store.failing_items;
    failing.store(true, Ordering::Relaxed);
    let done = [Done(WeenieError::ActionCancelled)];
    assert_eq!(craft(&mut ari, flour, water).await, done);
    failing.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, [(flour, 1, 0), (water, 1, 0)]);
    assert_eq!(craft(&mut ari, flour, water).await.len(), 7);
}

/// The recipes are read when they're first needed.
#[tokio::test]
async fn recipes_that_cannot_be_read_are_read_later() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let failing = &test.store.failing_recipes;
    failing.store(true, Ordering::Relaxed);
    let done = [Done(WeenieError::ActionCancelled)];
    assert_eq!(craft(&mut ari, flour, water).await, done);
    failing.store(false, Ordering::Relaxed);
    assert_eq!(craft(&mut ari, flour, water).await.len(), 7);
}

#[tokio::test]
async fn recipes_that_make_no_sense_are_left_out() {
    let [dough, bread, pie] = recipes::temporary();
    let bad = RecipeRecord {
        result: 1, // Unknown
        ..dough
    };
    let store = MemoryStore::new().with_recipes(vec![bad, bread, pie]);
    let test = Test::with_store(store).await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let refusal = cannot(test.ari, 1, "Flour", "Water");
    assert_eq!(craft(&mut ari, flour, water).await, refusal);
    let line = format!("UNUSABLE_RECIPE {FLOUR} on {WATER}");
    assert!(ari.log().contains(&line));
}

/// The maintainer wants no limit on how fast players craft.
#[tokio::test]
async fn players_can_craft_as_fast_as_they_like() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 90).await;
    let water = test.give(WATER, 90).await;
    let mut ari = test.play().await;
    for clap in 1..=90 {
        let answer = craft(&mut ari, flour, water).await;
        assert_eq!(answer[0], Claps(test.ari, clap));
        assert!(answer.contains(&Done(WeenieError::None)), "{answer:?}");
    }
    // It doesn't count towards the limits for other things either.
    let [orla, _] = temporary();
    let used = ari.send(action(GameAction::InventoryUseEvent, &[orla.id]));
    assert_eq!(read_answers(&used.await), [Done(WeenieError::None)]);
    let dough = test.has().await[0].0;
    assert!(!matches!(
        tell(&mut ari, put(dough, test.ari, 0)).await[..],
        [Told::Refused(..)]
    ));
}

#[tokio::test]
async fn others_see_the_clap() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    test.server.wait(5);
    bob.pushed();
    ari.pushed();
    craft(&mut ari, flour, water).await;
    assert_eq!(read_answers(&bob.pushed()), [Claps(test.ari, 1)]);
    // The client that crafts isn't told twice.
    assert_eq!(read_answers(&ari.pushed()), []);
}

/// Logging off is another motion of the player's own character, so its number has
/// to be higher.
#[tokio::test]
async fn the_logout_animation_comes_after_the_claps() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 2).await;
    let mut ari = test.play().await;
    let motion = |received: &[Received]| -> MovementSetObjectMovement {
        read(only(received, S2CMessage::MovementSetObjectMovement as u32))
    };
    let clap = motion(&ari.send(use_on(flour, flour)).await);
    let log_out = motion(&ari.start_log_off().await);
    let numbers = [clap, log_out].map(|event| match event.movement_data {
        MovementData::Type0(data) => (
            data.object_movement_sequence,
            data.state.commands[0].packed_sequence,
            data.autonomous,
        ),
        other => panic!("{other:?}"),
    });
    assert_eq!(numbers, [(1, 1, 0), (2, 2, 0)]);
    assert_eq!(craft(&mut ari, flour, flour).await, []);
}
