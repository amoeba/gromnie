//! Integration tests for crafting: using one carried item on another.
//!
//! The order of the messages, their texts and errors are those of retail captures
//! from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use asheron_rs::enums::{
    CharacterOptions1, CombatMode, Command, ConfirmationType, GameAction, GameEvent, S2CMessage,
    Sound, WeenieError,
};
use asheron_rs::gameevents::{
    CharacterConfirmationDone, CharacterConfirmationRequest, CommunicationTransientString,
    CommunicationWeenieError, ItemUseDone,
};
use asheron_rs::messages::s2c::MovementSetObjectMovement;
use asheron_rs::types::MovementData;
use common::items::*;
use common::*;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::recipes::{self, RecipeRecord};
use gromnie_server_core::store::{MemoryStore, Store};

/// The number of the option to see the chance first, from ACE's `CharacterOption`
/// (`UseCraftingChanceOfSuccessDialog`).
const SHOW_CHANCE: u32 = 0x1A;

/// What the client is told after using an item on another.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// The dialog with the chance: its number and text.
    Asks(u32, String),
    /// The dialog with this number closes.
    AsksNoMore(u32),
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
            if event == GameEvent::CharacterConfirmationRequest as u32 {
                let request: CharacterConfirmationRequest = read(payload);
                assert_eq!(request.confirmation_type, ConfirmationType::Craft);
                return Asks(request.context_id, request.text);
            }
            if event == GameEvent::CharacterConfirmationDone as u32 {
                let done: CharacterConfirmationDone = read(payload);
                assert_eq!(done.confirmation_type, ConfirmationType::Craft);
                return AsksNoMore(done.context_id);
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
    without_practice(received).iter().map(one).collect()
}

fn use_on(source: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[source, target])
}

/// Craft, and wait until the clap is over.
async fn craft(player: &mut Player, source: u32, target: u32) -> Vec<Answer> {
    let mut received = player.send(use_on(source, target)).await;
    received.extend(player.wake().await);
    read_answers(&received)
}

/// Nobody else is there. As in `Test::new`.
fn quiet() -> MemoryStore {
    MemoryStore::new().with_npcs(Vec::new())
}

async fn kitchen(store: MemoryStore) -> Test {
    let test = Test::with_store(store).await;
    test.learn_cooking().await;
    test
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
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

/// The container that the store has for what's worn or held.
const WORN: u32 = 2;

/// Someone who holds a dagger that a recipe needs, and has an apple. Someone else
/// watches. The recipe uses up this many daggers.
async fn armed(daggers: u16) -> (Test, [Player; 2], [u32; 2]) {
    let recipe = RecipeRecord {
        source: DAGGER,
        target: APPLE,
        source_used: daggers,
        target_used: 1,
        result: APPLE_PIE,
        amount: 1,
        text: "You cut it.".into(),
        ..Default::default()
    };
    let store = MemoryStore::new().with_recipes(vec![recipe]);
    let test = Test::with_store(store).await;
    let bo = test.server.add("bob", "Bo").await;
    let dagger = test.give(DAGGER, 1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    tell(&mut ari, wear(dagger, HAND)).await;
    test.server.wait(5);
    ari.pushed();
    bob.pushed();
    (test, [ari, bob], [dagger, apple])
}

/// As in ACE (`RecipeManager.VerifyUse`), where "contained" includes these.
#[tokio::test]
async fn items_that_are_held_can_be_used_up() {
    let (test, [mut ari, mut bob], [dagger, apple]) = armed(1).await;
    let me = test.ari;
    let pie = apple + 1;
    let mut expected = vec![Claps(me, 1)];
    expected.extend(taken_off(dagger, me, true).into_iter().map(Item));
    expected.extend([
        Item(Told::Burden(75)),
        Item(Told::Text("You cut it.".into())),
        Item(Told::Gone(dagger)),
        Item(Told::Gone(apple)),
        Done(WeenieError::None),
        Item(Told::New(pie, me, 1)),
    ]);
    assert_eq!(craft(&mut ari, dagger, apple).await, expected);
    assert_eq!(test.has().await, [(pie, 1, 0)]);
    let mut seen = vec![Item(Told::Hears(me, Sound::UnwieldObject)), Claps(me, 1)];
    seen.extend(put_away(dagger).map(Item));
    assert_eq!(read_answers(&bob.pushed()), seen);
    // The hand is free now.
    let other = test.give(DAGGER, 1).await;
    assert_eq!(tell(&mut ari, wear(other, HAND)).await.len(), 6);
}

#[tokio::test]
async fn tools_stay_in_the_hand() {
    let (test, [mut ari, mut bob], [dagger, apple]) = armed(0).await;
    let me = test.ari;
    let pie = apple + 1;
    assert_eq!(
        craft(&mut ari, dagger, apple).await,
        [
            Claps(me, 1),
            Item(Told::Burden(135 + 75)),
            Item(Told::Text("You cut it.".into())),
            Item(Told::Gone(apple)),
            Done(WeenieError::None),
            Item(Told::New(pie, me, 1)),
        ]
    );
    assert_eq!(test.has().await, [(dagger, 1, WORN), (pie, 1, 0)]);
    assert_eq!(read_answers(&bob.pushed()), [Claps(me, 1)]);
}

/// Otherwise the partner would agree to something that's gone.
#[tokio::test]
async fn held_items_offered_in_a_trade_cannot_be_used() {
    let (test, [mut ari, mut bob], [dagger, apple]) = armed(1).await;
    let trade = action(GameAction::TradeOpenTradeNegotiations, &[test.ari]);
    bob.send(trade).await;
    ari.pushed();
    let offer = action(GameAction::TradeAddToTrade, &[dagger, 0]);
    ari.send(offer).await;
    let refusal = [Done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(craft(&mut ari, dagger, apple).await, refusal);
    assert_eq!(test.has().await, [(dagger, 1, WORN), (apple, 1, 0)]);
}

/// Of the 7,272 recipes in ACE's world data (v0.9.296), 1,475 use up an attuned
/// source and 1,986 an attuned target. Attuned items only stay with their owner.
#[tokio::test]
async fn attuned_items_can_be_used_up() {
    const LETTER: u32 = 30492;
    let recipe = |source, target| RecipeRecord {
        source,
        target,
        source_used: 1,
        target_used: 1,
        result: APPLE_PIE,
        amount: 1,
        text: "You wrap it.".into(),
        ..Default::default()
    };
    let recipes = vec![recipe(LETTER, APPLE), recipe(APPLE, LETTER)];
    let test = Test::with_store(MemoryStore::new().with_recipes(recipes)).await;
    let letters = [test.give(LETTER, 1).await, test.give(LETTER, 1).await];
    let apples = test.give(APPLE, 2).await;
    let mut ari = test.play().await;
    let refusal = [Told::Refused(letters[0], WeenieError::AttunedItem)];
    assert_eq!(tell(&mut ari, drop_item(letters[0])).await, refusal);

    let done = Done(WeenieError::None);
    assert!(craft(&mut ari, letters[0], apples).await.contains(&done));
    assert!(craft(&mut ari, apples, letters[1]).await.contains(&done));
    let pies = [(apples + 1, 1, 0), (apples + 2, 1, 0)];
    assert_eq!(test.has().await, pies);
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
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 2).await;
    for _ in 0..100 {
        test.give(BREAD, 1).await;
    }
    let mut ari = test.play().await;
    let full = [
        Claps(test.ari, 1),
        Item(Told::Text("Unable to create result!".into())),
        Done(WeenieError::None),
    ];
    assert_eq!(craft(&mut ari, flour, water).await, full);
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
    let test = kitchen(MemoryStore::new().with_recipes(vec![heavier])).await;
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
    let test = kitchen(quiet()).await;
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
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let failing = &test.store.failing_recipes;
    failing.store(true, Ordering::Relaxed);
    let done = [Claps(test.ari, 1), Done(WeenieError::ActionCancelled)];
    assert_eq!(craft(&mut ari, flour, water).await, done);
    failing.store(false, Ordering::Relaxed);
    assert_eq!(craft(&mut ari, flour, water).await.len(), 7);
}

#[tokio::test]
async fn recipes_that_make_no_sense_are_left_out() {
    let [dough, bread, pie, ..] = recipes::temporary();
    let bad = RecipeRecord {
        result: 1, // Unknown
        ..dough
    };
    let store = MemoryStore::new().with_recipes(vec![bad, bread, pie]);
    let test = kitchen(store).await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let refusal = cannot(test.ari, 1, "Flour", "Water");
    assert_eq!(craft(&mut ari, flour, water).await, refusal);
    let line = format!("UNUSABLE_RECIPE {FLOUR} on {WATER}");
    assert!(ari.log().contains(&line));
}

/// The maintainer wants no other limit than the clap.
#[tokio::test]
async fn players_can_craft_all_the_time() {
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 90).await;
    let water = test.give(WATER, 90).await;
    let mut ari = test.play().await;
    for clap in 1..=90 {
        let answer = craft(&mut ari, flour, water).await;
        assert_eq!(answer[0], Claps(test.ari, clap));
        assert!(answer.contains(&Done(WeenieError::None)), "{answer:?}");
    }
}

/// Each clap brings back one move and one use, so crafting mustn't take them.
#[tokio::test]
async fn crafting_does_not_count_towards_other_limits() {
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 9).await;
    let water = test.give(WATER, 9).await;
    let mut ari = test.play().await;
    let [orla, ..] = temporary();
    let use_orla = || action(GameAction::InventoryUseEvent, &[orla.id]);
    let busy = Done(WeenieError::YoureTooBusy);
    let can_move = async |ari: &mut Player| {
        let told = tell(ari, put(flour, test.ari, 0)).await;
        !matches!(told[..], [Told::Refused(..)])
    };
    let can_use = async |ari: &mut Player| {
        let received = ari.send(use_orla()).await;
        let last = received.last().cloned();
        !read_answers(last.as_slice()).contains(&busy)
    };
    let mut done = [0, 0];
    while can_move(&mut ari).await {
        done[0] += 1;
    }
    while can_use(&mut ari).await {
        done[1] += 1;
    }
    assert_eq!(done, [30, 5]);

    assert_eq!(craft(&mut ari, flour, water).await.len(), 7);
    assert!(can_move(&mut ari).await);
    assert!(can_use(&mut ari).await);
    assert!(!can_move(&mut ari).await, "only one");
    assert!(!can_use(&mut ari).await, "only one");
}

#[tokio::test]
async fn others_see_the_clap() {
    let test = kitchen(quiet()).await;
    let bo = test.server.add("bob", "Bo").await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    test.server.wait(5);
    bob.pushed();
    ari.pushed();
    ari.send(use_on(flour, water)).await;
    assert_eq!(read_answers(&bob.pushed()), [Claps(test.ari, 1)]);
    ari.wake().await;
    assert_eq!(read_answers(&bob.pushed()), []);
    // The client that crafts isn't told twice.
    assert_eq!(read_answers(&ari.pushed()), []);
}

fn motion(received: &[Received]) -> MovementSetObjectMovement {
    read(only(received, S2CMessage::MovementSetObjectMovement as u32))
}

/// Logging off is another motion of the player's own character, so its number has
/// to be higher.
#[tokio::test]
async fn the_logout_animation_comes_after_the_claps() {
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 2).await;
    let mut ari = test.play().await;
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

/// A player with 3 flour and 3 water, who claps.
async fn clapping() -> (Test, Player, [u32; 2]) {
    let test = kitchen(quiet()).await;
    let items = [test.give(FLOUR, 3).await, test.give(WATER, 3).await];
    let mut ari = test.play().await;
    let received = ari.send(use_on(items[0], items[1])).await;
    assert_eq!(read_answers(&received), [Claps(test.ari, 1)]);
    (test, ari, items)
}

/// As in the client's data, where the animation has 30 frames for a second.
#[tokio::test]
async fn the_result_comes_when_the_clap_is_over() {
    let (test, mut ari, [flour, water]) = clapping().await;
    let before = [(flour, 3, 0), (water, 3, 0)];
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(1)));
    // It's too early.
    assert!(ari.conn.wake().await.is_empty());
    assert!(ari.pushed().is_empty());
    assert_eq!(test.has().await, before);

    assert_eq!(read_answers(&ari.wake().await).len(), 6);
    assert_eq!(test.has().await.len(), 3);
    // Only once
    assert_eq!(ari.conn.wakes_in(), None);
    assert!(ari.wake().await.is_empty());
    assert_eq!(test.has().await.len(), 3);
}

/// Hosts can set their clock back.
#[tokio::test]
async fn nobody_claps_for_longer_if_the_clock_is_wrong() {
    let (test, mut ari, _) = clapping().await;
    test.server.set_back(100);
    assert_eq!(ari.conn.wakes_in(), Some(Duration::ZERO));
    assert_eq!(read_answers(&ari.wake().await).len(), 6);
}

/// Each comes when it's time for it, whichever is the first.
#[tokio::test]
async fn an_npc_can_talk_while_someone_claps() {
    let mut npc = wanting(APPLE, 200);
    npc.emotes[1].delay = 2.0;
    for is_talk_first in [false, true] {
        let test = kitchen(MemoryStore::new().with_npcs(vec![npc.clone()])).await;
        let apple = test.give(APPLE, 1).await;
        let items = [test.give(FLOUR, 3).await, test.give(WATER, 3).await];
        let mut ari = test.play().await;
        ari.send(give(npc.id, apple, 1)).await;
        assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(2)));
        if is_talk_first {
            test.server.wait(2);
        }
        ari.send(use_on(items[0], items[1])).await;
        let next = if is_talk_first { 0 } else { 1 };
        assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(next)));
        // What the reward and the craft say
        let expected = if is_talk_first { [3, 6] } else { [6, 3] };
        for count in expected {
            assert_eq!(read_answers(&ari.wake().await).len(), count);
        }
        assert_eq!(ari.conn.wakes_in(), None);
    }
}

/// The NPC keeps it, and only what's left is used.
#[tokio::test]
async fn an_npc_can_take_what_someone_crafts_with() {
    let npc = wanting(FLOUR, 200);
    for amount in [1, 2] {
        let test = Test::with_npcs(vec![npc.clone()]).await;
        test.learn_cooking().await;
        let flour = test.give(FLOUR, amount).await;
        let water = test.give(WATER, 3).await;
        let mut ari = test.play().await;
        ari.send(use_on(flour, water)).await;
        let received = told(&ari.send(give(npc.id, flour, 1)).await);
        assert!(received.contains(&Told::Says(npc.id, "Thanks!".into())));
        assert_eq!(received.contains(&Told::Gone(flour)), amount == 1);

        // The clap is over, and the reward comes right after that.
        let crafted = read_answers(&ari.wake().await);
        let has = if amount == 1 {
            assert_eq!(crafted, [Done(WeenieError::None)]);
            vec![(water, 3, 0)]
        } else {
            assert!(crafted.contains(&Item(Told::Gone(flour))), "{crafted:?}");
            vec![(water, 2, 0), (water + 1, 1, 0)]
        };
        assert_eq!(test.has().await, has);
        assert_eq!(told(&ari.wake().await).len(), 3);
        let stats = test.store.inner.get_stats(test.ari).await.unwrap();
        // One is for making dough.
        let crafts = u64::from(amount > 1);
        assert_eq!(stats.unwrap().total_experience, 1200 + crafts);
    }
}

/// That's what retail said to someone who was busy. It didn't do it later.
#[tokio::test]
async fn nobody_starts_another_craft_while_they_clap() {
    let (test, mut ari, [flour, water]) = clapping().await;
    for _ in 0..3 {
        let refused = ari.send(use_on(flour, water)).await;
        assert_eq!(read_answers(&refused), [Done(WeenieError::YoureTooBusy)]);
    }
    assert_eq!(read_answers(&ari.wake().await).len(), 6);
    assert!(ari.wake().await.is_empty());
    let dough = water + 1;
    let after = [(flour, 2, 0), (water, 2, 0), (dough, 1, 0)];
    assert_eq!(test.has().await, after);
}

#[tokio::test]
async fn nobody_crafts_while_they_become_a_killer() {
    let (test, mut ari, [flour, water]) = clapping().await;
    ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    let pk_lite = || action(GameAction::CharacterEnterPKLite, &[]);
    let busy = [Failed(WeenieError::YoureTooBusy)];
    assert_eq!(read_answers(&ari.send(pk_lite()).await), busy);
    assert_eq!(read_answers(&ari.wake().await).len(), 6);
    assert_eq!(ari.conn.wakes_in(), None, "only the craft was going on");

    let has = test.has().await;
    ari.send(pk_lite()).await;
    let left = ari.conn.wakes_in();
    assert_eq!(left, Some(Duration::from_secs(15)));
    let refused = ari.send(use_on(flour, water)).await;
    assert_eq!(read_answers(&refused), [Done(WeenieError::YoureTooBusy)]);
    assert_eq!(ari.conn.wakes_in(), left);
    assert_eq!(test.has().await, has);
}

#[tokio::test]
async fn items_that_are_gone_after_the_clap_are_not_used() {
    let (test, mut ari, [flour, water]) = clapping().await;
    ari.send(drop_item(water)).await;
    let received = ari.wake().await;
    assert_eq!(read_answers(&received), [Done(WeenieError::None)]);
    assert_eq!(test.has().await, [(flour, 3, 0)]);
}

#[tokio::test]
async fn items_that_are_offered_while_clapping_are_not_used() {
    let (test, mut ari, [flour, water]) = clapping().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(action(GameAction::TradeOpenTradeNegotiations, &[test.ari]))
        .await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[flour, 0]))
        .await;
    let refusal = [Done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(read_answers(&ari.wake().await), refusal);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

/// Neither ends the clap early, and nothing is lost.
#[tokio::test]
async fn whoever_leaves_while_clapping_makes_nothing() {
    let before = |[flour, water]: [u32; 2]| [(flour, 3, 0), (water, 3, 0)];
    let (test, mut ari, items) = clapping().await;
    ari.start_log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
    test.server.wait(1);
    assert!(ari.wake().await.is_empty());
    assert_eq!(test.has().await, before(items));

    // Also not after coming back.
    test.server.wait(4);
    test.server.world.expire(test.server.now());
    ari.pushed();
    assert!(entered(&ari.enter(test.ari).await));
    assert_eq!(ari.conn.wakes_in(), None);

    let (test, mut ari, items) = clapping().await;
    ari.conn.close().await;
    test.server.wait(1);
    assert!(ari.wake().await.is_empty());
    assert_eq!(test.has().await, before(items));

    // Another connection plays the character now.
    let (test, mut ari, [flour, water]) = clapping().await;
    let mut second = test.play().await;
    assert!(ari.wake().await.is_empty());
    assert_eq!(test.has().await, before([flour, water]));
    assert_eq!(craft(&mut second, flour, water).await.len(), 7);
}

#[tokio::test]
async fn items_that_cannot_be_read_after_the_clap_are_not_used() {
    let (test, mut ari, [flour, water]) = clapping().await;
    let failing = &test.store.failing_items;
    failing.store(true, Ordering::Relaxed);
    let done = [Done(WeenieError::ActionCancelled)];
    assert_eq!(read_answers(&ari.wake().await), done);
    failing.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

/// Say whether the character is ready to fight.
async fn fight(player: &mut Player, mode: CombatMode) -> Vec<Received> {
    let kind = GameAction::CombatChangeCombatMode;
    player.send(action(kind, &[mode.bits()])).await
}

/// As in ACE (`RecipeManager.UseObjectOnTarget`).
#[tokio::test]
async fn nobody_crafts_while_ready_to_fight() {
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 3).await;
    let water = test.give(WATER, 2).await;
    let mut ari = test.play().await;
    fight(&mut ari, CombatMode::MELEE).await;
    assert_eq!(
        craft(&mut ari, flour, water).await,
        [Done(WeenieError::YouMustBeInPeaceModeToTrade)]
    );
    fight(&mut ari, CombatMode::NON_COMBAT).await;
    let made = Item(Told::Text("You make dough.".into()));
    assert!(craft(&mut ari, flour, water).await.contains(&made));
}

/// The client ignores motions with old numbers.
#[tokio::test]
async fn claps_and_changes_of_stance_share_their_numbers() {
    let test = kitchen(quiet()).await;
    let flour = test.give(FLOUR, 3).await;
    let mut ari = test.play().await;
    let number = |received: &[Received]| match motion(received).movement_data {
        MovementData::Type0(data) => data.object_movement_sequence,
        other => panic!("{other:?}"),
    };
    let ready = number(&fight(&mut ari, CombatMode::MELEE).await);
    let calm = number(&fight(&mut ari, CombatMode::NON_COMBAT).await);
    let clap = number(&ari.send(use_on(flour, flour)).await);
    assert_eq!([ready, calm, clap], [1, 2, 3]);
}

/// The three recipes, but nobody is good enough for them.
fn too_hard() -> MemoryStore {
    let recipes = recipes::temporary().map(|recipe| RecipeRecord {
        difficulty: 1_000_000,
        ..recipe
    });
    quiet().with_recipes(recipes.into())
}

/// In the captures, this also came after the clap.
#[tokio::test]
async fn recipes_need_a_trained_skill() {
    let test = Test::new().await;
    let flour = test.give(FLOUR, 3).await;
    let water = test.give(WATER, 2).await;
    let mut ari = test.play().await;
    for option in [false, true] {
        show_chance(&mut ari, option).await;
        let answer = craft(&mut ari, flour, water).await;
        let refusal = [
            Failed(WeenieError::YouAreNotTrainedInThatTradeSkill),
            Done(WeenieError::YouAreNotTrainedInThatTradeSkill),
        ];
        assert_eq!(answer[1..], refusal);
    }
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 2, 0)]);
}

/// The order is that of the 24 times that players failed to make arrows and the like in
/// the captures.
#[tokio::test]
async fn failing_uses_up_what_the_recipe_says_and_makes_nothing() {
    let test = kitchen(too_hard()).await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 1).await;
    let pan = test.give(BAKING_PAN, 1).await;
    let dough = test.give(DOUGH, 1).await;
    let me = test.ari;
    let mut ari = test.play().await;
    assert_eq!(
        craft(&mut ari, flour, water).await,
        [
            Claps(me, 1),
            Item(Told::Burden(50 + 150 + 50)),
            Item(Told::Size(flour, 1, 3)),
            Item(Told::Text("You fail to make dough, inconceivable.".into())),
            Item(Told::Gone(water)),
            Done(WeenieError::None),
        ]
    );
    // The pan stays.
    assert_eq!(
        craft(&mut ari, pan, dough).await,
        [
            Claps(me, 2),
            Item(Told::Burden(50 + 150)),
            Item(Told::Text("You fail to make Bread.".into())),
            Item(Told::Gone(dough)),
            Done(WeenieError::None),
        ]
    );
    assert_eq!(test.has().await, [(flour, 1, 0), (pan, 1, 0)]);
}

#[tokio::test]
async fn failing_needs_no_room() {
    let test = kitchen(too_hard()).await;
    let flour = test.give(FLOUR, 2).await;
    let water = test.give(WATER, 2).await;
    for _ in 0..100 {
        test.give(BREAD, 1).await;
    }
    let mut ari = test.play().await;
    let told = craft(&mut ari, flour, water).await;
    assert_eq!(told.last(), Some(&Done(WeenieError::None)), "{told:?}");
    assert_eq!(test.has().await[..2], [(flour, 1, 0), (water, 1, 0)]);
}

/// Otherwise, only one of the two outcomes would be possible.
#[tokio::test]
async fn nobody_tries_with_less_than_either_outcome_uses_up() {
    let [dough, ..] = recipes::temporary();
    let recipe = |difficulty, used: [u16; 4]| RecipeRecord {
        difficulty,
        source_used: used[0],
        target_used: used[1],
        failed_source_used: used[2],
        failed_target_used: used[3],
        ..dough.clone()
    };
    // Always fails, or always works
    for (difficulty, used) in [
        (1_000_000, [4, 1, 1, 1]),
        (1_000_000, [1, 4, 1, 1]),
        (1, [1, 1, 4, 1]),
        (1, [1, 1, 1, 4]),
    ] {
        let store = quiet().with_recipes(vec![recipe(difficulty, used)]);
        let test = kitchen(store).await;
        let flour = test.give(FLOUR, 3).await;
        let water = test.give(WATER, 3).await;
        let mut ari = test.play().await;
        for (claps, option) in [(1, false), (2, true)] {
            show_chance(&mut ari, option).await;
            let told = craft(&mut ari, flour, water).await;
            assert_eq!(told, failed(test.ari, claps), "{used:?}");
        }
        assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
    }
}

/// Nothing is used up without knowing how good the character is.
#[tokio::test]
async fn a_skill_that_cannot_be_read_does_not_count_as_a_failure() {
    let (test, mut ari, [flour, water]) = clapping().await;
    test.store.failing_reads.store(true, Ordering::Relaxed);
    let done = [Done(WeenieError::ActionCancelled)];
    assert_eq!(read_answers(&ari.wake().await), done);
    test.store.failing_reads.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

async fn show_chance(player: &mut Player, on: bool) {
    let option = action(
        GameAction::CharacterPlayerOptionChangedEvent,
        &[SHOW_CHANCE, on.into()],
    );
    assert!(player.send(option).await.is_empty());
}

/// Say yes or no in the dialog with this number.
async fn answer(player: &mut Player, number: u32, yes: bool) -> Vec<Answer> {
    let answer = [ConfirmationType::Craft as u32, number, yes.into()];
    let answer = action(GameAction::CharacterConfirmationResponse, &answer);
    read_answers(&player.send(answer).await)
}

/// A player with 3 flour and 3 water, who's asked whether to use one on the other.
/// Also returns the dialog's number.
async fn asked(store: MemoryStore) -> (Test, Player, [u32; 2], u32) {
    let test = kitchen(store).await;
    let items = [test.give(FLOUR, 3).await, test.give(WATER, 3).await];
    let mut ari = test.play().await;
    show_chance(&mut ari, true).await;
    let number = ask(&mut ari, items, 100).await;
    (test, ari, items, number)
}

/// Craft, up to the dialog with this chance. Returns its number.
async fn ask(player: &mut Player, [source, target]: [u32; 2], percent: u8) -> u32 {
    let told = craft(player, source, target).await;
    let [Claps(..), Asks(number, text)] = &told[..] else {
        panic!("{told:?}");
    };
    let expected = format!("You determine that you have a {percent} percent chance to succeed.");
    assert_eq!(*text, expected);
    *number
}

/// In the 609 dialogs in the captures, "use done" only came after the answer.
#[tokio::test]
async fn players_can_see_the_chance_first() {
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(30)));
    let dough = water + 1;
    assert_eq!(
        answer(&mut ari, number, true).await,
        [
            Item(Told::Burden(5 * 50)),
            Item(Told::Size(flour, 2, 6)),
            Item(Told::Size(water, 2, 4)),
            Item(Told::Text("You make dough.".into())),
            Done(WeenieError::None),
            Item(Told::New(dough, test.ari, 1)),
        ]
    );
    // It only counts once.
    assert_eq!(answer(&mut ari, number, true).await, []);
    let after = [(flour, 2, 0), (water, 2, 0), (dough, 1, 0)];
    assert_eq!(test.has().await, after);
}

#[tokio::test]
async fn players_can_say_no() {
    let (test, mut ari, items, number) = asked(quiet()).await;
    let refusal = [
        Failed(WeenieError::YouChickenOut),
        Done(WeenieError::YouChickenOut),
    ];
    assert_eq!(answer(&mut ari, number, false).await, refusal);
    assert_eq!(answer(&mut ari, number, true).await, []);
    assert_eq!(test.has().await, [(items[0], 3, 0), (items[1], 3, 0)]);
    // An answer to the first dialog doesn't count for the second.
    let second = ask(&mut ari, items, 100).await;
    assert_ne!(second, number);
    assert_eq!(answer(&mut ari, number, true).await, []);
    assert_eq!(answer(&mut ari, second, true).await.len(), 6);
}

#[tokio::test]
async fn crafts_can_fail_after_the_dialog() {
    let test = kitchen(too_hard()).await;
    let items = [test.give(FLOUR, 1).await, test.give(WATER, 1).await];
    let mut ari = test.play().await;
    show_chance(&mut ari, true).await;
    let number = ask(&mut ari, items, 0).await;
    let told = answer(&mut ari, number, true).await;
    let text = Item(Told::Text("You fail to make dough, inconceivable.".into()));
    assert!(told.contains(&text), "{told:?}");
    assert_eq!(test.has().await, []);
}

/// ACE only shows it for recipes with a difficulty.
#[tokio::test]
async fn nobody_is_asked_about_what_always_works() {
    let easy = recipes::temporary().map(|recipe| {
        [(0, 5), (COOKING, 0)].map(|(skill, difficulty)| RecipeRecord {
            skill,
            difficulty,
            ..recipe.clone()
        })
    });
    let [easy, ..] = easy;
    for recipe in easy {
        // This character has no Cooking.
        let test = Test::with_store(quiet().with_recipes(vec![recipe])).await;
        let items = [test.give(FLOUR, 1).await, test.give(WATER, 1).await];
        let mut ari = test.play().await;
        show_chance(&mut ari, true).await;
        let told = craft(&mut ari, items[0], items[1]).await;
        assert!(told.contains(&Item(Told::Text("You make dough.".into()))));
    }
}

/// Retail said this to all 16 uses while a dialog was open.
#[tokio::test]
async fn nobody_does_something_else_while_they_are_asked() {
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    let refused = ari.send(use_on(flour, water)).await;
    assert_eq!(read_answers(&refused), [Done(WeenieError::YoureTooBusy)]);
    let pk_lite = action(GameAction::CharacterEnterPKLite, &[]);
    let busy = [Failed(WeenieError::YoureTooBusy)];
    assert_eq!(read_answers(&ari.send(pk_lite).await), busy);
    assert!(ari.woken().await.is_empty());
    assert_eq!(answer(&mut ari, number, true).await.len(), 6);
    assert_eq!(test.has().await.len(), 3);
}

/// What the client is told when nobody answered for 30 seconds: that the dialog closes, and then
/// the same as after a no.
fn too_late(number: u32) -> [Answer; 4] {
    [
        Item(Told::Text(
            "You waited too long to answer the question!".into(),
        )),
        AsksNoMore(number),
        Failed(WeenieError::YouChickenOut),
        Done(WeenieError::YouChickenOut),
    ]
}

#[tokio::test]
async fn the_dialog_closes_after_a_while() {
    let (test, mut ari, items, number) = asked(quiet()).await;
    let before = [(items[0], 3, 0), (items[1], 3, 0)];
    test.server.wait_millis(29_900);
    assert_eq!(read_answers(&ari.woken().await), []);
    test.server.wait_millis(200);
    assert_eq!(read_answers(&ari.woken().await), too_late(number));
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(test.has().await, before);

    // The client says no by itself when the dialog closes. That's nothing to log.
    assert_eq!(answer(&mut ari, number, false).await, []);
    assert!(!ari.log().contains("UNEXPECTED_CRAFT_ANSWER"));
    // A yes that was on its way comes too late.
    assert_eq!(answer(&mut ari, number, true).await, []);
    assert!(ari.log().contains("UNEXPECTED_CRAFT_ANSWER"));
    assert_eq!(test.has().await, before);

    // They can try again.
    let second = ask(&mut ari, items, 100).await;
    assert_eq!(answer(&mut ari, second, true).await.len(), 6);
}

/// The host can be late, too.
#[tokio::test]
async fn an_answer_after_the_time_is_too_late() {
    for yes in [true, false] {
        let (test, mut ari, [flour, water], number) = asked(quiet()).await;
        test.server.wait(31);
        assert_eq!(answer(&mut ari, number, yes).await, too_late(number));
        assert!(ari.woken().await.is_empty());
        assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
    }
}

/// Nobody has to wait for longer than that, also if the host's clock was wrong.
#[tokio::test]
async fn the_dialog_closes_if_the_clock_was_set_back() {
    let (test, mut ari, _, number) = asked(quiet()).await;
    test.server.set_back(100);
    assert_eq!(read_answers(&ari.wake().await), too_late(number));
}

#[tokio::test]
async fn answers_that_make_no_sense_are_ignored() {
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    let craft = ConfirmationType::Craft as u32;
    for numbers in [
        &[][..],
        &[craft],
        &[craft, number],
        &[craft, number + 1, 1],
        &[craft, number.wrapping_sub(1), 0],
        &[ConfirmationType::YesNo as u32, number, 1],
        &[99, number, 1],
    ] {
        let answer = action(GameAction::CharacterConfirmationResponse, numbers);
        let told = ari.send(answer).await;
        assert!(told.is_empty(), "{numbers:?}: {told:?}");
    }
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
    assert_eq!(answer(&mut ari, number, true).await.len(), 6);
}

/// A lot can change while the dialog is open.
#[tokio::test]
async fn everything_is_checked_again_after_the_answer() {
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    ari.send(drop_item(water)).await;
    let nothing = [Done(WeenieError::None)];
    assert_eq!(answer(&mut ari, number, true).await, nothing);
    assert_eq!(test.has().await, [(flour, 3, 0)]);

    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(action(GameAction::TradeOpenTradeNegotiations, &[test.ari]))
        .await;
    ari.pushed();
    ari.send(action(GameAction::TradeAddToTrade, &[flour, 0]))
        .await;
    let refusal = [Done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(answer(&mut ari, number, true).await, refusal);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);

    // As in ACE, which checks it again
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    fight(&mut ari, CombatMode::MELEE).await;
    let refusal = [Done(WeenieError::YouMustBeInPeaceModeToTrade)];
    assert_eq!(answer(&mut ari, number, true).await, refusal);
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

#[tokio::test]
async fn an_answer_does_not_count_after_leaving() {
    let (test, mut ari, items, number) = asked(quiet()).await;
    let before = [(items[0], 3, 0), (items[1], 3, 0)];
    ari.log_off().await;
    assert_eq!(answer(&mut ari, number, true).await, []);
    ari.enter(test.ari).await;
    assert_eq!(answer(&mut ari, number, true).await, []);
    assert_eq!(test.has().await, before);
    // The option is remembered, and that dialog has another number.
    assert_ne!(ask(&mut ari, items, 100).await, number);

    // Another connection plays the character now.
    let (test, mut ari, [flour, water], number) = asked(quiet()).await;
    let _second = test.play().await;
    answer(&mut ari, number, true).await;
    assert_eq!(test.has().await, [(flour, 3, 0), (water, 3, 0)]);
}

/// The client shows it as on, so it has to count, even if it's forgotten later.
#[tokio::test]
async fn the_dialog_can_be_turned_on_while_the_database_fails() {
    let test = kitchen(quiet()).await;
    let items = [test.give(FLOUR, 1).await, test.give(WATER, 1).await];
    let mut ari = test.play().await;
    test.store.failing_saves.store(true, Ordering::Relaxed);
    show_chance(&mut ari, true).await;
    test.store.failing_saves.store(false, Ordering::Relaxed);
    ask(&mut ari, items, 100).await;
}

/// Clients also send all options at once.
#[tokio::test]
async fn the_dialog_can_be_turned_off_with_all_options() {
    let (_test, mut ari, items, number) = asked(quiet()).await;
    answer(&mut ari, number, false).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    let mut all = async |first: CharacterOptions1| {
        // Flags for the second set of options, the first set, no spells, and the
        // second set
        let options = [0x40, first.bits(), 0, 0];
        let options = action(GameAction::CharacterCharacterOptionsEvent, &options);
        ari.send(options).await;
        craft(&mut ari, items[0], items[1]).await.len()
    };
    assert_eq!(all(CharacterOptions1::empty()).await, 7);
    assert_eq!(all(CharacterOptions1::USE_CRAFT_SUCCESS_DIALOG).await, 2);
}

/// The client shows the option as it was. It sends all of them when it quits.
#[tokio::test]
async fn clients_know_whether_they_show_the_chance() {
    let test = Test::new().await;
    let flag = CharacterOptions1::USE_CRAFT_SUCCESS_DIALOG.bits();
    for (on, expected) in [(true, flag), (false, 0)] {
        let mut ari = test.play().await;
        show_chance(&mut ari, on).await;
        ari.log_off().await;
        let entered = ari.enter(test.ari).await;
        let kind = GameEvent::LoginPlayerDescription as u32;
        let is_description = |(opcode, payload): &&Received| {
            *opcode == GAME_EVENT && payload[8..12] == kind.to_le_bytes()
        };
        let (_, description) = entered.iter().find(is_description).unwrap();
        // The other options, empty lists and filters come after it.
        let start = description.len() - 12 - 4 - 9 * 4;
        let shown = u32::from_le_bytes(description[start..start + 4].try_into().unwrap());
        assert_eq!(shown & flag, expected);
        ari.log_off().await;
    }
}
