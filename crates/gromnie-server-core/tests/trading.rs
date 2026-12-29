//! Integration tests for trading with another player. The messages are those that
//! retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    CharacterOptions1, EndTradeReason, GameAction, GameEvent, ParentLocation, Sound, WeenieError,
    WeenieErrorWithString,
};
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::store::Store;

use common::examining::{Seen, examine};
use common::items::*;
use common::trading::*;
use common::vendors::{APPLES, buy, customer, refused, sell, texts, traded, vendor};
use common::*;

/// The number of the option to ignore trade requests, from ACE's `CharacterOption`.
const IGNORE_TRADES: u32 = 0x03;

/// Ari and Bo, who stand next to each other. Both have been told that.
async fn two() -> (Test, Player, u32, Player) {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let (alice, bob) = enter(&test, bo).await;
    (test, alice, bo, bob)
}

async fn enter(test: &Test, bo: u32) -> (Player, Player) {
    let mut alice = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    alice.pushed();
    bob.pushed();
    (alice, bob)
}

fn hears(player: &mut Player) -> Vec<Told> {
    told(&player.pushed())
}

/// The same, without what players see of each other.
fn hears_of_trades(player: &mut Player) -> Vec<Told> {
    let is_event = |(opcode, _): &Received| *opcode == GAME_EVENT;
    let events = player.pushed().into_iter().filter(is_event);
    told(&events.collect::<Vec<_>>())
}

fn status(text: &str) -> Told {
    Told::Status(text.into())
}

const ENDS: [Told; 1] = [Told::TradeEnds(EndTradeReason::TradeClosed)];

/// Ari asks Bo to trade. Returns the stamp.
async fn start(alice: &mut Player, bob: &mut Player, bo: u32) -> f64 {
    let told = tell(alice, open(bo)).await;
    let [Told::TradeStarts(ari, partner, stamp)] = told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(partner, bo);
    // The other one only hears who asked.
    assert_eq!(hears(bob), [Told::TradeStarts(ari, ari, stamp)]);
    stamp
}

#[tokio::test]
async fn either_player_can_end_a_trade() {
    let (test, mut alice, bo, mut bob) = two().await;
    let first = start(&mut alice, &mut bob, bo).await;
    assert_eq!(tell(&mut alice, close()).await, ENDS);
    assert_eq!(hears(&mut bob), ENDS);
    let second = start(&mut alice, &mut bob, bo).await;
    assert!(second > first, "each trade has its own stamp");
    assert_eq!(tell(&mut bob, close()).await, ENDS);
    assert_eq!(hears(&mut alice), ENDS);

    // The retail client also asks for this after the server ended the trade.
    assert_eq!(tell(&mut alice, close()).await, []);
    assert_eq!(hears(&mut bob), []);
    test.server.wait(10);
    let told = tell(&mut bob, open(test.ari)).await;
    assert!(matches!(told[..], [Told::TradeStarts(by, with, _)] if by == bo && with == test.ari));
}

#[tokio::test]
async fn a_trade_needs_another_player_who_is_near() {
    let (test, mut alice, bo, mut bob) = two().await;
    let away = test.server.add("cat", "Cy").await;
    let apple = test.give(APPLE, 1).await;
    for id in [0, 1, test.ari, away, apple, u32::MAX] {
        test.server.wait(10);
        assert_eq!(tell(&mut alice, open(id)).await, [], "{id:x}");
    }
    let [x, y, z] = SPAWN;
    bob.send(stand_at(1, [x + 6.0, y, z])).await;
    alice.pushed();
    test.server.wait(10);
    let too_far = [Told::Mistake(WeenieError::CantGetThere)];
    assert_eq!(tell_from_afar(&mut alice, open(bo)).await, too_far);
    bob.send(stand_at(2, [x + 2.0, y, z])).await;
    alice.pushed();
    test.server.wait(10);
    assert_eq!(hears(&mut bob), []);
    start(&mut alice, &mut bob, bo).await;
}

#[tokio::test]
async fn nobody_trades_with_two_at_once() {
    let (test, mut alice, bo, mut bob) = two().await;
    let cy = test.server.add("cat", "Cy").await;
    let mut cat = test.server.enter("cat", cy).await;
    cat.pushed();
    alice.pushed();
    bob.pushed();
    start(&mut alice, &mut bob, bo).await;
    for busy in [
        (test.ari, "Ari is already trading"),
        (bo, "Bo is already trading"),
    ] {
        assert_eq!(tell(&mut cat, open(busy.0)).await, [status(busy.1)]);
        test.server.wait(10);
    }
    for player in [&mut alice, &mut bob] {
        assert_eq!(
            tell(player, open(cy)).await,
            [status("You are already trading")]
        );
    }
    assert_eq!(hears(&mut cat), []);
    assert_eq!(hears(&mut alice), []);
    assert_eq!(hears(&mut bob), []);
}

/// Set whether to ignore trade requests.
fn ignore(on: u32) -> Vec<u8> {
    let change = GameAction::CharacterPlayerOptionChangedEvent;
    action(change, &[IGNORE_TRADES, on])
}

#[tokio::test]
async fn players_can_ignore_trade_requests() {
    let (test, mut alice, bo, mut bob) = two().await;
    let refused = [status("Bo is not accepting trade requests")];
    bob.send(ignore(1)).await;
    assert_eq!(tell(&mut alice, open(bo)).await, refused);
    assert_eq!(hears(&mut bob), []);
    // The choice is stored.
    drop((alice, bob));
    test.server.wait(60);
    let (mut alice, mut bob) = enter(&test, bo).await;
    assert_eq!(tell(&mut alice, open(bo)).await, refused);
    // Someone who ignores others can still ask them.
    let told = tell(&mut bob, open(test.ari)).await;
    assert!(matches!(told[..], [Told::TradeStarts(..)]), "{told:?}");
    tell(&mut bob, close()).await;
    alice.pushed();

    bob.send(ignore(0)).await;
    test.server.wait(10);
    start(&mut alice, &mut bob, bo).await;
}

#[tokio::test]
async fn squelched_players_cannot_ask() {
    let (test, mut alice, bo, mut bob) = two().await;
    let squelch = [
        &1u32.to_le_bytes()[..],
        &0u32.to_le_bytes(),
        &string_bytes("Ari"),
        &1u32.to_le_bytes(),
    ]
    .concat();
    let squelch = game_action(
        GameAction::CommunicationModifyCharacterSquelch as u32,
        &squelch,
    );
    assert!(!bob.send(squelch).await.is_empty());
    assert_eq!(
        tell(&mut alice, open(bo)).await,
        [status("Bo is not accepting trade requests")]
    );
    assert_eq!(hears(&mut bob), []);
    let told = tell(&mut bob, open(test.ari)).await;
    assert!(matches!(told[..], [Told::TradeStarts(..)]), "{told:?}");
}

/// Each request opens a window in front of the other player.
#[tokio::test]
async fn nobody_can_ask_all_the_time() {
    let (test, mut alice, bo, mut bob) = two().await;
    let mut asked = 0;
    let refused = loop {
        let told = tell(&mut alice, open(bo)).await;
        if !matches!(told[..], [Told::TradeStarts(..)]) {
            break told;
        }
        tell(&mut alice, close()).await;
        asked += 1;
        assert!(asked < 20);
    };
    assert_eq!(
        refused,
        [status("You must wait a while before trading again")]
    );
    assert_eq!(hears(&mut bob).len(), asked * 2);
    // Another character of theirs has to wait, too, but Bo doesn't.
    drop(alice);
    test.server.wait(1);
    let al = test.server.add("alice", "Al").await;
    let mut alice = test.server.enter("alice", al).await;
    alice.pushed();
    bob.pushed();
    assert_eq!(tell(&mut alice, open(bo)).await, refused);
    let told = tell(&mut bob, open(al)).await;
    assert!(matches!(told[..], [Told::TradeStarts(..)]), "{told:?}");
    tell(&mut bob, close()).await;
    alice.pushed();
    test.server.wait(60);
    start(&mut alice, &mut bob, bo).await;
}

#[tokio::test]
async fn a_trade_ends_when_someone_walks_away() {
    let (test, mut alice, bo, mut bob) = two().await;
    start(&mut alice, &mut bob, bo).await;
    let [x, y, z] = SPAWN;
    bob.send(stand_at(1, [x + 4.0, y, z])).await;
    test.server.world.expire(test.server.now());
    assert_eq!(hears_of_trades(&mut alice), []);
    bob.send(stand_at(2, [x + 6.0, y, z])).await;
    test.server.world.expire(test.server.now());
    assert_eq!(hears_of_trades(&mut alice), ENDS);
    assert_eq!(hears_of_trades(&mut bob), ENDS);
    assert_eq!(
        tell_from_afar(&mut alice, open(bo)).await,
        [Told::Mistake(WeenieError::CantGetThere)]
    );
}

/// The partner has to be able to trade again at once, however someone leaves.
#[tokio::test]
async fn a_trade_ends_when_someone_leaves() {
    let (test, mut alice, bo, mut bob) = two().await;
    // Logging off
    start(&mut alice, &mut bob, bo).await;
    alice.start_log_off().await;
    assert_eq!(hears_of_trades(&mut bob), ENDS);
    test.server.wait(60);
    test.server.world.expire(test.server.now());
    drop(alice);

    // Disconnecting
    let mut alice = test.play().await;
    alice.pushed();
    bob.pushed();
    start(&mut alice, &mut bob, bo).await;
    drop(alice);
    assert_eq!(hears_of_trades(&mut bob), ENDS);

    // Entering from somewhere else
    let mut alice = test.play().await;
    alice.pushed();
    bob.pushed();
    test.server.wait(60);
    start(&mut alice, &mut bob, bo).await;
    let mut other = test.play().await;
    assert_eq!(hears_of_trades(&mut bob), ENDS);
    other.pushed();
    let told = tell(&mut alice, close()).await;
    assert!(matches!(told[..], [Told::Text(_)]), "only why: {told:?}");
    test.server.wait(60);
    start(&mut other, &mut bob, bo).await;
}

fn cannot_offer(item: u32) -> [Told; 2] {
    let reason = WeenieError::AttunedItem as u32;
    [
        status("You cannot trade that!"),
        Told::CannotOffer(item, reason),
    ]
}

impl Test {
    /// What someone has: ID, amount and pack, in the order of the IDs.
    async fn has_items(&self, id: u32) -> Vec<(u32, u32, u32)> {
        let items = self.store.inner.list_items(id).await.unwrap();
        let items = items
            .iter()
            .map(|item| (item.id, item.amount, item.container));
        items.collect()
    }

    /// Ari offers one item, and Bo another. Then enough time goes by to agree.
    async fn offer(&self, alice: &mut Player, bob: &mut Player, items: [u32; 2]) {
        let told = tell(alice, offer(items[0])).await;
        assert_eq!(told.last(), Some(&Told::Offers(items[0])));
        let told = tell(bob, offer(items[1])).await;
        assert_eq!(told.last(), Some(&Told::Offers(items[1])));
        alice.pushed();
        self.server.wait(2);
    }
}

/// What someone has, to plan something with.
async fn inventory(test: &Test, id: u32) -> Inventory {
    let records = test.store.inner.list_items(id).await.unwrap();
    let classes: Vec<u32> = records.iter().map(|record| record.class).collect();
    let found = test.store.inner.item_definitions(&classes).await.unwrap();
    Inventory::new(records, &by_class(found)).0
}

#[tokio::test]
async fn both_see_what_is_offered() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let sack = test.give_to("Bo", SACK, 1).await;
    start(&mut alice, &mut bob, bo).await;
    assert_eq!(
        tell(&mut alice, offer(apples)).await,
        [Told::Offers(apples)]
    );
    // The client doesn't know the item yet.
    let shown = [Told::New(apples, test.ari, 5), Told::Shows(apples)];
    assert_eq!(hears(&mut bob), shown);
    assert_eq!(tell(&mut alice, offer(apples)).await, []);
    assert_eq!(hears(&mut bob), []);
    assert_eq!(tell(&mut bob, offer(sack)).await, [Told::Offers(sack)]);
    let shown = [Told::New(sack, bo, 1), Told::Shows(sack)];
    assert_eq!(hears(&mut alice), shown);

    // One player takes everything back for both.
    assert_eq!(tell(&mut bob, reset()).await, [Told::Resets(bo)]);
    assert_eq!(hears(&mut alice), [Told::Resets(bo)]);
    assert_eq!(
        tell(&mut alice, offer(apples)).await,
        [Told::Offers(apples)]
    );
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

/// Bo sees apples on the ground, and is offered them before the server told them
/// that Ari took those.
async fn taken_and_offered() -> (Test, Player, Player, u32) {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    start(&mut alice, &mut bob, bo).await;
    tell(&mut alice, drop_item(apples)).await;
    let drops = Told::Hears(test.ari, Sound::DropItem);
    assert_eq!(hears(&mut bob), [drops, Told::Appears(apples, 5, SPAWN)]);
    tell(&mut alice, put(apples, test.ari, 0)).await;
    let offered = [Told::Offers(apples)];
    assert_eq!(tell(&mut alice, offer(apples)).await, offered);
    (test, alice, bob, apples)
}

/// Otherwise the client would delete what Ari offers.
#[tokio::test]
async fn an_item_leaves_the_ground_before_it_is_offered() {
    let (test, _alice, mut bob, apples) = taken_and_offered().await;
    let shown = [
        Told::Hears(test.ari, Sound::PickUpItem),
        Told::Vanishes(apples),
        Told::New(apples, test.ari, 5),
        Told::Shows(apples),
    ];
    assert_eq!(hears(&mut bob), shown);
    assert_eq!(hears(&mut bob), []);
}

#[tokio::test]
async fn an_item_leaves_the_ground_before_it_is_offered_during_a_move() {
    let (test, _alice, mut bob, apples) = taken_and_offered().await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let told = tell(&mut bob, drop_item(bread)).await;
    let shown = [
        Told::Vanishes(apples),
        Told::New(apples, test.ari, 5),
        Told::Shows(apples),
    ];
    assert_eq!(told[..3], shown);
    assert_eq!(hears(&mut bob), [Told::Hears(test.ari, Sound::PickUpItem)]);
}

/// Otherwise the client would think that Ari still has it.
#[tokio::test]
async fn an_item_is_on_the_ground_after_it_was_offered() {
    let (test, mut alice, mut bob, apples) = taken_and_offered().await;
    tell(&mut alice, reset()).await;
    tell(&mut alice, drop_item(apples)).await;
    let told = [
        Told::Hears(test.ari, Sound::PickUpItem),
        Told::Hears(test.ari, Sound::DropItem),
        Told::Vanishes(apples),
        Told::New(apples, test.ari, 5),
        Told::Shows(apples),
        Told::Resets(test.ari),
        Told::Appears(apples, 5, SPAWN),
    ];
    assert_eq!(hears(&mut bob), told);
    assert_eq!(hears(&mut bob), []);
}

#[tokio::test]
async fn only_own_items_can_be_offered() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    let bread = test.give_to("Bo", BREAD, 1).await;
    // There's no trade yet.
    assert_eq!(tell(&mut alice, offer(apples)).await, cannot_offer(apples));
    assert_eq!(tell(&mut alice, reset()).await, []);
    start(&mut alice, &mut bob, bo).await;
    alice.send(put(apples, sack, 0)).await;
    for id in [bread, sack, bo, 0, u32::MAX] {
        assert_eq!(tell(&mut alice, offer(id)).await, cannot_offer(id));
    }
    test.store.failing_items.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut alice, offer(apples)).await, cannot_offer(apples));
    test.store.failing_items.store(false, Ordering::Relaxed);
    assert_eq!(hears(&mut bob), []);
    // It can come from a pack.
    assert_eq!(
        tell(&mut alice, offer(apples)).await,
        [Told::Offers(apples)]
    );
}

#[tokio::test]
async fn a_side_has_a_limit() {
    let (test, mut alice, bo, mut bob) = two().await;
    start(&mut alice, &mut bob, bo).await;
    for _ in 0..50 {
        let coin = test.give(PYREAL, 1).await;
        assert_eq!(tell(&mut alice, offer(coin)).await, [Told::Offers(coin)]);
        test.server.wait(2);
    }
    let coin = test.give(PYREAL, 1).await;
    let told = tell(&mut alice, offer(coin)).await;
    let text = status("You cannot trade more than 50 items at once");
    assert_eq!(told, [text, Told::CannotOffer(coin, 0)]);
    assert_eq!(hears(&mut bob).len(), 100);
    // The other side has its own.
    let apple = test.give_to("Bo", APPLE, 1).await;
    assert_eq!(tell(&mut bob, offer(apple)).await, [Told::Offers(apple)]);
}

#[tokio::test]
async fn offers_have_a_rate_limit() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apple = test.give(APPLE, 1).await;
    start(&mut alice, &mut bob, bo).await;
    let mut offers = 0;
    let refused = loop {
        let told = tell(&mut alice, offer(apple)).await;
        if told != [Told::Offers(apple)] {
            break told;
        }
        tell(&mut alice, reset()).await;
        offers += 1;
        assert!(offers < 100);
    };
    assert_eq!(refused, cannot_offer(apple));
    assert!(offers > 20, "{offers}");
    assert_eq!(hears(&mut bob).len(), 3 * offers);
    test.server.wait(10);
    assert_eq!(tell(&mut alice, offer(apple)).await, [Told::Offers(apple)]);
}

/// Otherwise someone could show something else than the other one gets.
#[tokio::test]
async fn offered_items_stay_as_they_are() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let more = test.give(APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    start(&mut alice, &mut bob, bo).await;
    for item in [apples, sack] {
        alice.send(offer(item)).await;
    }
    bob.pushed();
    let before = test.has().await;
    for (message, refused) in [
        (drop_item(apples), apples),
        (split_to_ground(apples, 1), apples),
        (put(apples, test.ari, 1), apples),
        (split(apples, test.ari, 0, 1), apples),
        (merge(apples, more, 1), apples),
        (merge(more, apples, 1), more),
        (put(more, sack, 0), more),
        (split(more, sack, 0, 1), more),
        (give(bo, apples, 5), apples),
        (give(bo, apples, 1), apples),
        (drop_item(sack), sack),
    ] {
        let reason = WeenieError::TradeItemBeingTraded;
        let told = tell(&mut alice, message).await;
        assert_eq!(told, [Told::Refused(refused, reason)]);
    }
    assert_eq!(test.has().await, before);
    assert_eq!(hears(&mut bob), []);
    // Others can still be moved, and those can too after the trade.
    let told = tell(&mut alice, split(more, test.ari, 0, 1)).await;
    assert_eq!(told[0], Told::Size(more, 4, 4 * told_value(&told)));
    alice.send(close()).await;
    let told = tell(&mut alice, put(more, sack, 0)).await;
    assert_eq!(told[0], Told::ContainerIs(more, sack));
}

#[tokio::test]
async fn offered_items_are_not_inscribed() {
    let (test, mut alice, bo, mut bob) = two().await;
    let sack = test.give(SACK, 1).await;
    let other = test.give(SACK, 1).await;
    let text = async |item| {
        let inscription = test.store.inner.inscription(item).await.unwrap();
        inscription.map(|inscription| inscription.text)
    };
    assert_eq!(tell(&mut alice, inscribe(sack, "before")).await, []);
    start(&mut alice, &mut bob, bo).await;
    alice.send(offer(sack)).await;
    bob.pushed();
    let refused = [status("You can't inscribe what you offer in a trade.")];
    for change in ["during", ""] {
        assert_eq!(tell(&mut alice, inscribe(sack, change)).await, refused);
        assert_eq!(text(sack).await.as_deref(), Some("before"));
    }
    // Others can be inscribed, and this one can too after the trade.
    assert_eq!(tell(&mut alice, inscribe(other, "other")).await, []);
    assert_eq!(text(other).await.as_deref(), Some("other"));
    alice.send(close()).await;
    assert_eq!(tell(&mut alice, inscribe(sack, "after")).await, []);
    assert_eq!(text(sack).await.as_deref(), Some("after"));
}

/// What one apple is worth.
fn told_value(told: &[Told]) -> u32 {
    match told[0] {
        Told::Size(_, amount, value) => value / amount,
        ref other => panic!("{other:?}"),
    }
}

/// What both hear when someone agrees: the one who does, and then the other one.
fn accepted(by: u32, name: &str) -> [[Told; 2]; 2] {
    [
        [Told::Accepts(by), status("You have accepted the offer")],
        [
            Told::Accepts(by),
            status(&format!("{name} has accepted the offer")),
        ],
    ]
}

#[tokio::test]
async fn two_players_swap_their_items() {
    let (test, mut alice, bo, mut bob) = two().await;
    let ari = test.ari;
    let apples = test.give(APPLE, 5).await;
    let coins = test.give(PYREAL, 7).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let sack = test.give_to("Bo", SACK, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    for item in [apples, coins] {
        alice.send(offer(item)).await;
    }
    for item in [bread, sack] {
        bob.send(offer(item)).await;
    }
    alice.pushed();
    bob.pushed();
    test.server.wait(2);

    let [own, others] = accepted(ari, "Ari");
    let agree = accept(stamp, &[apples, coins], &[sack, bread]);
    assert_eq!(tell(&mut alice, agree).await, own);
    assert_eq!(hears(&mut bob), others);
    assert_eq!(test.has().await.len(), 2);

    let agree = accept(stamp, &[bread, sack], &[apples, coins]);
    let told = tell(&mut bob, agree).await;
    let [own, others] = accepted(bo, "Bo");
    let sack_burden = test.store.inner.item_definitions(&[SACK]).await.unwrap()[0].burden as i32;
    let swapped = |own: [Told; 2], totals: [Told; 2], items: Vec<Told>| {
        let traded = [status("The items are being traded...")];
        let done = [Told::TradeIsDone, Told::Resets(0)];
        let all = own.into_iter().chain(traded).chain(totals);
        all.chain(items).chain(done).collect::<Vec<_>>()
    };
    let bobs = vec![
        Told::Contains(bread, ari, 0),
        Told::ContainsPack(sack, ari, 0),
        Told::ContainerIs(apples, bo),
        Told::ContainerIs(coins, bo),
    ];
    let totals = [Told::Burden(250), Told::Coins(7)];
    assert_eq!(told, swapped(own, totals, bobs));
    let alices = vec![
        Told::Contains(apples, bo, 0),
        Told::Contains(coins, bo, 0),
        Told::ContainerIs(bread, ari),
        Told::ContainerIs(sack, ari),
        Told::Holds(sack, vec![]),
    ];
    let totals = [Told::Burden(4 * 35 + sack_burden), Told::Coins(0)];
    assert_eq!(hears(&mut alice), swapped(others, totals, alices));
    assert_eq!(test.has().await, [(bread, 4, 0), (sack, 1, 0)]);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0), (coins, 7, 0)]);

    // They can go on, with the same stamp. Someone can also give without getting
    // anything.
    alice.send(offer(bread)).await;
    test.server.wait(2);
    bob.pushed();
    alice.send(accept(stamp, &[bread], &[])).await;
    bob.send(accept(stamp, &[], &[bread])).await;
    assert_eq!(test.has().await, [(sack, 1, 0)]);
    assert_eq!(test.has_items(bo).await.len(), 3);
    let told = hears(&mut alice);
    assert_eq!(last_burden(&told), Some(&Told::Burden(sack_burden)));
    // What they got is theirs to move.
    let told = tell(&mut bob, put(bread, bo, 0)).await;
    assert!(!matches!(told[0], Told::Refused(..)), "{told:?}");
}

/// The client has to know the new pack before something is in it.
#[tokio::test]
async fn an_item_can_arrive_in_a_new_pack() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    for _ in 0..102 {
        test.give_to("Bo", PYREAL, 1).await;
    }
    let stamp = start(&mut alice, &mut bob, bo).await;
    for item in [apples, sack] {
        alice.send(offer(item)).await;
    }
    test.server.wait(2);
    alice.send(accept(stamp, &[apples, sack], &[])).await;
    bob.pushed();
    let mut told = tell(&mut bob, accept(stamp, &[], &[apples, sack])).await;
    told.retain(|told| matches!(told, Told::ContainerIs(..) | Told::Holds(..)));
    let expected = [
        Told::ContainerIs(sack, bo),
        Told::Holds(sack, vec![]),
        Told::ContainerIs(apples, sack),
    ];
    assert_eq!(told, expected);
    assert!(test.has_items(bo).await.contains(&(apples, 5, sack)));
}

/// Also if nobody offers anything
#[tokio::test]
async fn a_reset_takes_back_consent_to_nothing() {
    let (test, mut alice, bo, mut bob) = two().await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.server.wait(2);
    alice.send(accept(stamp, &[], &[])).await;
    bob.pushed();
    assert_eq!(tell(&mut bob, reset()).await, [Told::Resets(bo)]);
    assert_eq!(hears(&mut alice), [Told::Resets(bo)]);
    test.server.wait(2);
    let told = tell(&mut bob, accept(stamp, &[], &[])).await;
    assert_eq!(told, accepted(bo, "Bo")[0], "only Bo agrees");
    // There's nothing to take back for the second one.
    alice.pushed();
    bob.send(reset()).await;
    alice.pushed();
    assert_eq!(tell(&mut bob, reset()).await, [Told::Resets(bo)]);
    assert_eq!(hears(&mut alice), []);
}

/// Nobody can change something right before the other one agrees, or after.
#[tokio::test]
async fn a_changed_offer_needs_new_consent() {
    let (test, mut alice, bo, mut bob) = two().await;
    let ari = test.ari;
    let [apple, bread] = [test.give(APPLE, 1).await, test.give(BREAD, 1).await];
    let coin = test.give_to("Bo", PYREAL, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apple, coin]).await;
    bob.pushed();
    let bobs = || accept(stamp, &[coin], &[apple]);
    assert_eq!(tell(&mut bob, bobs()).await, accepted(bo, "Bo")[0]);
    assert_eq!(tell(&mut bob, bobs()).await, [], "already did");
    alice.pushed();

    let changed = |who: &str| status(&format!("{who} changed the offer"));
    let told = tell(&mut alice, offer(bread)).await;
    assert_eq!(told, [Told::Offers(bread), changed("You have")]);
    let shown = [Told::New(bread, ari, 1), Told::Shows(bread)];
    assert_eq!(
        hears(&mut bob),
        [shown.to_vec(), vec![changed("Ari has")]].concat()
    );

    // Bo agreed to something else, and Ari alone isn't enough.
    test.server.wait(2);
    let alices = || accept(stamp, &[apple, bread], &[coin]);
    assert_eq!(tell(&mut alice, alices()).await, accepted(ari, "Ari")[0]);
    assert_eq!(test.has().await.len(), 2);
    // Bo's client doesn't know about the change yet.
    let failed = status("Trade confirmation failed...");
    bob.pushed();
    let outdated = [Told::Accepts(0), failed];
    assert_eq!(tell(&mut bob, bobs()).await, outdated);
    let other = accept(stamp + 1.0, &[coin], &[apple, bread]);
    assert_eq!(tell(&mut bob, other).await, outdated);
    // The client sends this if it lost track.
    assert_eq!(tell(&mut bob, accept(-1.0, &[], &[])).await, outdated);
    assert_eq!(hears(&mut alice), []);

    // Ari takes that back.
    let told = tell(&mut alice, decline()).await;
    let text = "You have withdrawn your acceptance of the offer";
    assert_eq!(told, [Told::Withdraws(ari), status(text)]);
    let text = "Ari has withdrawn acceptance of the offer";
    assert_eq!(hears(&mut bob), [Told::Withdraws(ari), status(text)]);
    assert_eq!(tell(&mut alice, decline()).await, []);
    let bobs = accept(stamp, &[coin], &[apple, bread]);
    assert_eq!(tell(&mut bob, bobs).await, accepted(bo, "Bo")[0]);
    assert_eq!(test.has().await.len(), 2);
    // Resetting it also needs both again.
    alice.send(reset()).await;
    test.server.wait(2);
    alice.pushed();
    let told = tell(&mut alice, accept(stamp, &[], &[])).await;
    assert_eq!(told, accepted(ari, "Ari")[0]);
    assert_eq!(test.has().await.len(), 2);
}

/// As in retail, or someone could swap an item for a worse one at the last moment.
#[tokio::test]
async fn nobody_can_agree_right_after_a_change() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apple = test.give(APPLE, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    alice.send(offer(apple)).await;
    bob.pushed();
    let agree = || accept(stamp, &[], &[apple]);
    let told = tell(&mut bob, agree()).await;
    let failed = status("Trade confirmation failed...");
    assert_eq!(told, [Told::Accepts(bo), Told::Withdraws(bo), failed]);
    assert_eq!(hears(&mut alice), []);
    test.server.wait(1);
    assert_eq!(tell(&mut bob, agree()).await, accepted(bo, "Bo")[0]);
}

/// Both hear that the swap wasn't possible, and have to start again.
fn nothing_swapped(player: &mut Player, received: Vec<Told>, text: &str) {
    let told = [received, hears(player)].concat();
    let expected = [status(text), Told::NobodyAccepts, Told::Resets(0)];
    assert_eq!(told[told.len() - 3..], expected);
}

#[tokio::test]
async fn nobody_trades_for_more_than_they_can_carry() {
    let (test, mut alice, bo, mut bob) = two().await;
    // 3 × 150 units for each point of strength. An apple has 50.
    let stats = test.store.inner.get_stats(bo).await.unwrap();
    let strength = stats.unwrap_or_else(CharacterStats::new).attributes[0].base();
    let mut fits = strength * 9;
    while fits > 0 {
        test.give_to("Bo", APPLE, fits.min(100)).await;
        fits = fits.saturating_sub(100);
    }
    let apples = test.give(APPLE, 2).await;
    let coin = test.give(PYREAL, 1).await;
    let bobs_coin = test.give_to("Bo", PYREAL, 1).await;
    let bobs_apples = test.give_to("Bo", APPLE, 2).await;
    let before = (test.has().await, test.has_items(bo).await);
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apples, bobs_coin]).await;
    // Whoever agrees last, each hears who the problem is.
    for alice_first in [true, false] {
        if !alice_first {
            test.offer(&mut alice, &mut bob, [apples, bobs_coin]).await;
        }
        let alices = accept(stamp, &[apples], &[bobs_coin]);
        let bobs = accept(stamp, &[bobs_coin], &[apples]);
        let (a, b) = if alice_first {
            let a = tell(&mut alice, alices).await;
            (a, tell(&mut bob, bobs).await)
        } else {
            let b = tell(&mut bob, bobs).await;
            (tell(&mut alice, alices).await, b)
        };
        let text = "Bo is too encumbered to complete the trade!";
        nothing_swapped(&mut alice, a, text);
        let text = "You are too encumbered to complete the trade!";
        nothing_swapped(&mut bob, b, text);
    }
    assert_eq!((test.has().await, test.has_items(bo).await), before);

    // The same weight is fine, even if it's too much.
    test.offer(&mut alice, &mut bob, [apples, bobs_apples])
        .await;
    alice.send(accept(stamp, &[apples], &[bobs_apples])).await;
    bob.send(accept(stamp, &[bobs_apples], &[apples])).await;
    assert_eq!(test.has().await, [(coin, 1, 0), (bobs_apples, 2, 0)]);
}

#[tokio::test]
async fn both_need_room_but_what_they_give_makes_some() {
    let (test, mut alice, bo, mut bob) = two().await;
    let mine = test.give(PYREAL, 1).await;
    let more = test.give(PYREAL, 1).await;
    let mut bobs = 0;
    for _ in 0..102 {
        bobs = test.give_to("Bo", PYREAL, 1).await;
    }
    let stamp = start(&mut alice, &mut bob, bo).await;
    alice.send(offer(more)).await;
    test.offer(&mut alice, &mut bob, [mine, bobs]).await;
    bob.pushed();
    let a = tell(&mut alice, accept(stamp, &[mine, more], &[bobs])).await;
    let b = tell(&mut bob, accept(stamp, &[bobs], &[mine, more])).await;
    let text = "Bo does not have enough free slots to complete the trade!";
    nothing_swapped(&mut alice, a, text);
    let text = "You do not have enough free slots to complete the trade!";
    nothing_swapped(&mut bob, b, text);
    assert_eq!(test.has().await, [(mine, 1, 0), (more, 1, 0)]);

    test.offer(&mut alice, &mut bob, [mine, bobs]).await;
    alice.send(accept(stamp, &[mine], &[bobs])).await;
    bob.send(accept(stamp, &[bobs], &[mine])).await;
    assert_eq!(test.has().await, [(more, 1, 0), (bobs, 1, 0)]);
    assert_eq!(test.has_items(bo).await.len(), 102);
}

#[tokio::test]
async fn a_failing_store_does_not_double_or_lose_anything() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    for failing in [&test.store.failing_items, &test.store.failing_moves] {
        test.offer(&mut alice, &mut bob, [apples, bread]).await;
        let a = tell(&mut alice, accept(stamp, &[apples], &[bread])).await;
        failing.store(true, Ordering::Relaxed);
        let b = tell(&mut bob, accept(stamp, &[bread], &[apples])).await;
        failing.store(false, Ordering::Relaxed);
        let text = "Trade confirmation failed...";
        nothing_swapped(&mut alice, a, text);
        nothing_swapped(&mut bob, b, text);
        assert_eq!(test.has().await, [(apples, 5, 0)]);
        assert_eq!(test.has_items(bo).await, [(bread, 4, 0)]);
    }
    // The store made the swap, but the server only heard that it failed.
    test.offer(&mut alice, &mut bob, [apples, bread]).await;
    alice.send(accept(stamp, &[apples], &[bread])).await;
    test.store.lost_moves.store(true, Ordering::Relaxed);
    let told = tell(&mut bob, accept(stamp, &[bread], &[apples])).await;
    let done = [Told::TradeIsDone, Told::Resets(0)];
    assert_eq!(told[told.len() - 2..], done);
    assert_eq!(hears(&mut alice)[6..], done);
    assert_eq!(test.has().await, [(bread, 4, 0)]);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0)]);
}

/// Something else that they have changed between reading and writing it.
#[tokio::test]
async fn an_outdated_swap_is_planned_again() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let coins = test.give_to("Bo", PYREAL, 4).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apples, bread]).await;
    alice.send(accept(stamp, &[apples], &[bread])).await;
    let earlier = inventory(&test, bo).await.split(coins, 0, 9, 1).unwrap().0;
    *test.store.earlier_move.lock().unwrap() = Some((bo, earlier));
    let told = tell(&mut bob, accept(stamp, &[bread], &[apples])).await;
    assert!(told.contains(&Told::TradeIsDone), "{told:?}");
    assert_eq!(test.has().await, [(bread, 4, 0)]);
    let has = [(apples, 5, 0), (coins, 3, 0), (coins + 1, 1, 0)];
    assert_eq!(test.has_items(bo).await, has);

    // But not if it was one of those that they trade.
    test.offer(&mut alice, &mut bob, [bread, apples]).await;
    let a = tell(&mut alice, accept(stamp, &[bread], &[apples])).await;
    let earlier = inventory(&test, bo).await.split(apples, 0, 9, 1).unwrap().0;
    *test.store.earlier_move.lock().unwrap() = Some((bo, earlier));
    let b = tell(&mut bob, accept(stamp, &[apples], &[bread])).await;
    nothing_swapped(&mut alice, a, "Trade confirmation failed...");
    nothing_swapped(&mut bob, b, "Trade confirmation failed...");
    assert_eq!(test.has().await, [(bread, 4, 0)]);
}

/// Nothing is swapped if the trade ended before the store starts to do it.
#[tokio::test]
async fn a_trade_can_end_while_the_store_is_busy() {
    let [x, y, z] = SPAWN;
    let far = stand_at(1, [x + 6.0, y, z]);
    for (leaves, message) in [(false, close()), (false, far), (true, close())] {
        let (test, mut alice, bo, mut bob) = two().await;
        let apples = test.give(APPLE, 5).await;
        let bread = test.give_to("Bo", BREAD, 4).await;
        let stamp = start(&mut alice, &mut bob, bo).await;
        test.offer(&mut alice, &mut bob, [apples, bread]).await;
        bob.send(accept(stamp, &[bread], &[apples])).await;
        alice.pushed();
        let agreeing = alice.send(accept(stamp, &[apples], &[bread]));
        // It has read what both have.
        let agreeing = test.store.start_after(4, agreeing);
        if leaves {
            bob.start_log_off().await;
        } else {
            bob.send(message).await;
        }
        let mut heard = agreeing.await;
        heard.extend(alice.pushed());
        heard.retain(|(opcode, _)| *opcode == GAME_EVENT);
        let mut ends = accepted(test.ari, "Ari")[0].to_vec();
        ends.extend(ENDS);
        assert_eq!(told(&heard), ends);
        assert_eq!(test.has().await, [(apples, 5, 0)]);
        assert_eq!(test.has_items(bo).await, [(bread, 4, 0)]);
        let told = tell(&mut alice, offer(apples)).await;
        assert_eq!(told.last(), cannot_offer(apples).last(), "it has ended");
    }
}

/// While the swap is being stored, neither of them can change it.
#[tokio::test]
async fn nothing_changes_during_the_swap() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let coin = test.give_to("Bo", PYREAL, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apples, bread]).await;
    bob.send(accept(stamp, &[bread], &[apples])).await;
    bob.pushed();
    let agreeing = tell(&mut alice, accept(stamp, &[apples], &[bread]));
    let agreeing = test.store.start_after(4, agreeing);
    assert_eq!(tell(&mut bob, reset()).await, accepted(test.ari, "Ari")[1]);
    assert_eq!(tell(&mut bob, decline()).await, []);
    let refused = Told::Refused(bread, WeenieError::TradeItemBeingTraded);
    assert_eq!(tell(&mut bob, drop_item(bread)).await, [refused]);
    // This is for the next swap.
    let offering = tell(&mut bob, offer(coin));
    let (told, offered, waited) = interrupt(agreeing, offering).await;
    assert!(waited);
    assert!(told.contains(&Told::TradeIsDone), "{told:?}");
    let done = offered.iter().position(|it| *it == Told::TradeIsDone);
    assert!(done.is_some(), "{offered:?}");
    assert_eq!(offered.last(), Some(&Told::Offers(coin)));
    assert_eq!(test.has().await, [(bread, 4, 0)]);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0), (coin, 1, 0)]);
}

/// Ari is at a vendor and trades with Bo, and offers 5 apples and 100 pyreals.
async fn trading_at_a_vendor() -> (Test, Player, Player, [u32; 2]) {
    let test = customer(vec![vendor()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let (mut alice, mut bob) = enter(&test, bo).await;
    let has = test.has().await;
    let [apples, coins] = [has[0].0, has[1].0];
    start(&mut alice, &mut bob, bo).await;
    for item in [apples, coins] {
        alice.send(offer(item)).await;
    }
    bob.pushed();
    (test, alice, bob, [apples, coins])
}

#[tokio::test]
async fn offered_items_are_not_sold() {
    let (test, mut alice, _bob, [apples, _]) = trading_at_a_vendor().await;
    let bread = test.give(BREAD, 1).await;
    let reason = "You can't sell what you offer in a trade.";
    let refusal = refused(&test, &mut alice, sell(&[(apples, 1)])).await;
    assert_eq!(refusal, reason);
    // Everything else is.
    let received = alice.send(sell(&[(apples, 5), (bread, 1)])).await;
    assert_eq!(texts(&received), [reason]);
    let has = test.has().await;
    assert!(has.iter().any(|item| item.0 == apples && item.1 == 5));
    assert!(!has.iter().any(|item| item.0 == bread));
    alice.send(reset()).await;
    let told = traded(&mut alice, sell(&[(apples, 1)])).await;
    assert!(
        matches!(told[1], Told::Size(id, 4, _) if id == apples),
        "{told:?}"
    );
}

/// Otherwise the other one would see more coins than they get.
#[tokio::test]
async fn nobody_pays_with_offered_coins() {
    let (test, mut alice, mut bob, [_, coins]) = trading_at_a_vendor().await;
    let reason = "You don't have enough pyreals.";
    let apple = [(APPLES, 1)];
    assert_eq!(refused(&test, &mut alice, buy(&apple)).await, reason);
    let more = test.give(PYREAL, 10).await;
    traded(&mut alice, buy(&apple)).await;
    let has = test.has().await;
    assert!(has.contains(&(coins, 100, 0)) && has.contains(&(more, 3, 0)));
    assert_eq!(refused(&test, &mut alice, buy(&apple)).await, reason);
    assert_eq!(hears(&mut bob), [], "nothing about it changed");
    alice.send(reset()).await;
    traded(&mut alice, buy(&apple)).await;
}

/// Otherwise the other one could agree to get what an NPC has already.
#[tokio::test]
async fn npcs_do_not_take_offered_items() {
    let npc = wanting(APPLE, 200);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let (mut alice, mut bob) = enter(&test, bo).await;
    let apples = test.give(APPLE, 5).await;
    start(&mut alice, &mut bob, bo).await;
    alice.send(offer(apples)).await;
    hears(&mut bob);
    for amount in [5, 1] {
        assert_eq!(
            tell(&mut alice, give(npc.id, apples, amount)).await,
            [Told::Refused(apples, WeenieError::TradeItemBeingTraded)]
        );
    }
    assert_eq!(test.has().await, [(apples, 5, 0)]);
    assert_eq!(hears(&mut bob), [], "nothing about it changed");
    alice.send(reset()).await;
    alice.send(give(npc.id, apples, 1)).await;
    assert!(test.has().await.contains(&(apples, 4, 0)));
}

/// How often the store is used until a swap is stored.
const USES: usize = 6;

fn last_burden(told: &[Told]) -> Option<&Told> {
    let mut burdens = told.iter().filter(|told| matches!(told, Told::Burden(_)));
    burdens.next_back()
}

/// Bo is about to give 4 loaves of bread for Ari's 5 apples, and has another one.
/// Bo agreed, and this is what Ari needs to say.
async fn about_to_swap() -> (Test, Player, Player, u32, [u32; 3], Vec<u8>) {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let more = test.give_to("Bo", BREAD, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apples, bread]).await;
    bob.send(accept(stamp, &[bread], &[apples])).await;
    bob.pushed();
    let agree = accept(stamp, &[apples], &[bread]);
    (test, alice, bob, bo, [apples, bread, more], agree)
}

/// The store has the swap, but Bo gets and drops something before they hear about
/// it.
#[tokio::test]
async fn totals_are_right_if_a_swap_arrives_late() {
    let (test, mut alice, mut bob, bo, [apples, _, more], agree) = about_to_swap().await;
    let cy = test.server.add("cat", "Cy").await;
    let gift = test.give_to("Cy", BREAD, 2).await;
    let mut cat = test.server.enter("cat", cy).await;
    let agreeing = test.store.start_after(USES, tell(&mut alice, agree));
    assert_eq!(test.has_items(bo).await[0], (apples, 5, 0), "stored");
    let others = async {
        // Bo doesn't know yet that they have the apples.
        let refused = Told::Refused(apples, WeenieError::TradeItemBeingTraded);
        assert_eq!(tell(&mut bob, drop_item(apples)).await, [refused]);
        assert_eq!(tell(&mut cat, give(bo, gift, 2)).await.len(), 3);
        tell(&mut bob, drop_item(more)).await
    };
    let (_, told, waited) = interrupt(agreeing, others).await;
    assert!(waited);
    let total = Told::Burden(250 + 2 * 35);
    assert_eq!(last_burden(&told), Some(&total));
    assert_eq!(last_burden(&hears(&mut bob)), None);
}

/// Each message only counts what Bo heard about until then.
#[tokio::test]
async fn totals_change_with_each_swap_and_gift_before_a_move() {
    for gift_first in [false, true] {
        let (test, mut alice, mut bob, bo, [.., more], agree) = about_to_swap().await;
        let cy = test.server.add("cat", "Cy").await;
        let gift = test.give_to("Cy", BREAD, 2).await;
        let mut cat = test.server.enter("cat", cy).await;
        hears(&mut bob);
        if gift_first {
            tell(&mut cat, give(bo, gift, 2)).await;
        }
        tell(&mut alice, agree).await;
        if !gift_first {
            tell(&mut cat, give(bo, gift, 2)).await;
        }
        let mut told = tell(&mut bob, drop_item(more)).await;
        told.retain(|told| matches!(told, Told::Burden(_)));
        let first = if gift_first { 7 * 35 } else { 250 + 35 };
        let burdens = [first, 250 + 3 * 35, 250 + 2 * 35];
        assert_eq!(told, burdens.map(Told::Burden));
    }
}

/// Bo hears at once about their own move, a swap that was stored later, and the
/// gift of what they just gave away.
#[tokio::test]
async fn totals_are_right_if_a_swap_is_stored_after_a_move() {
    for comes_back in [false, true] {
        let (test, mut alice, mut bob, bo, [_, bread, more], agree) = about_to_swap().await;
        let dropping = test.store.start_after(3, tell(&mut bob, drop_item(more)));
        let others = async {
            let told = tell(&mut alice, agree).await;
            assert!(told.contains(&Told::TradeIsDone), "{told:?}");
            if comes_back {
                assert_eq!(tell(&mut alice, give(bo, bread, 4)).await.len(), 3);
            }
        };
        let (_, (), waited) = interrupt(dropping, others).await;
        assert!(waited);
        let total = 250 + if comes_back { 4 * 35 } else { 0 };
        assert_eq!(last_burden(&hears(&mut bob)), Some(&Told::Burden(total)));
        // The next move starts from what the store has.
        let has = test.has_items(bo).await;
        assert_eq!(has.len(), 1 + usize::from(comes_back));
    }
}

/// Someone who left hears nothing, but still gets what was stored.
#[tokio::test]
async fn a_stored_swap_counts_even_if_someone_left() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    test.offer(&mut alice, &mut bob, [apples, bread]).await;
    bob.send(accept(stamp, &[bread], &[apples])).await;
    let agreeing = tell(&mut alice, accept(stamp, &[apples], &[bread]));
    // It has read everything, and the swap starts.
    let agreeing = test.store.start_after(5, agreeing);
    drop(bob);
    agreeing.await;
    assert_eq!(test.has().await, [(bread, 4, 0)]);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0)]);
    alice.pushed();
    let mut bob = test.server.enter("bob", bo).await;
    alice.pushed();
    bob.pushed();
    test.server.wait(10);
    start(&mut alice, &mut bob, bo).await;
}

/// The server sends what the other one did before an answer to something later.
#[tokio::test]
async fn refusals_come_after_what_happened_before() {
    let (test, mut alice, bo, mut bob) = two().await;
    let coin = test.give_to("Bo", PYREAL, 1).await;
    let stamp = start(&mut alice, &mut bob, bo).await;
    bob.send(offer(coin)).await;
    let shown = [Told::New(coin, bo, 1), Told::Shows(coin)];
    let told = tell(&mut alice, offer(0)).await;
    assert_eq!(told, [shown, cannot_offer(0)].concat());
    bob.send(reset()).await;
    let failed = status("Trade confirmation failed...");
    let told = tell(&mut alice, accept(stamp, &[], &[coin])).await;
    assert_eq!(told, [Told::Resets(bo), Told::Accepts(0), failed]);
}

/// The same, if the other one does it while the server looks for the item.
#[tokio::test]
async fn a_refused_offer_comes_after_the_end_of_the_trade() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    start(&mut alice, &mut bob, bo).await;
    let offering = test.store.start_after(1, alice.send(offer(apples)));
    bob.send(close()).await;
    let expected = [&ENDS[..], &cannot_offer(apples)].concat();
    assert_eq!(told(&offering.await), expected);
}

/// Otherwise, anyone could spoil the trade.
#[tokio::test]
async fn gifts_do_not_go_into_an_offered_pack() {
    let (test, mut alice, bo, mut bob) = two().await;
    let cy = test.server.add("cat", "Cy").await;
    let apples = test.give_to("Cy", APPLE, 9).await;
    let mut cat = test.server.enter("cat", cy).await;
    for player in [&mut cat, &mut alice, &mut bob] {
        player.pushed();
    }
    let sack = test.give(SACK, 1).await;
    for _ in 0..102 {
        test.give(PYREAL, 1).await;
    }
    start(&mut alice, &mut bob, bo).await;
    alice.send(offer(sack)).await;
    let full = Told::Error(WeenieErrorWithString::CannotCarryAnymore, "Ari".into());
    let told = tell(&mut cat, give(test.ari, apples, 1)).await;
    assert_eq!(told[0], full);

    // It's offered while the store is busy.
    alice.send(reset()).await;
    cat.pushed();
    // It has read what both have, but not how much Ari can carry.
    let giving = tell(&mut cat, give(test.ari, apples, 1));
    let giving = test.store.start_after(4, giving);
    alice.send(offer(sack)).await;
    let cancelled = Told::Refused(apples, WeenieError::ActionCancelled);
    assert_eq!(giving.await, [cancelled]);
    assert!(test.has().await.iter().all(|item| item.2 == 0));

    alice.send(close()).await;
    let told = tell(&mut cat, give(test.ari, apples, 1)).await;
    assert_eq!(told.last(), Some(&Told::Text("You give Ari Apple.".into())));
    assert_eq!(test.has().await.last().unwrap().2, sack);
}

/// The gift can be on its way already when the player offers the pack.
#[tokio::test]
async fn a_pack_cannot_be_offered_once_a_gift_is_in_it() {
    let (test, mut alice, bo, mut bob) = two().await;
    let cy = test.server.add("cat", "Cy").await;
    let apples = test.give_to("Cy", APPLE, 9).await;
    let mut cat = test.server.enter("cat", cy).await;
    for player in [&mut cat, &mut alice, &mut bob] {
        player.pushed();
    }
    let sack = test.give(SACK, 1).await;
    for _ in 0..102 {
        test.give(PYREAL, 1).await;
    }
    let stamp = start(&mut alice, &mut bob, bo).await;
    let giving = tell(&mut cat, give(test.ari, apples, 1));
    // The next use stores it.
    let giving = test.store.start_after(5, giving);
    let offering = tell(&mut alice, offer(sack));
    let (told, offered, waited) = interrupt(giving, offering).await;
    assert!(waited);
    assert_eq!(told.last(), Some(&Told::Text("You give Ari Apple.".into())));
    assert!(offered.ends_with(&cannot_offer(sack)), "{offered:?}");
    assert_eq!(hears(&mut bob), [Told::Hears(test.ari, Sound::ReceiveItem)]);
    // The trade goes on without it, and other gifts don't change it.
    let coin = test.has().await[1].0;
    assert_eq!(tell(&mut alice, offer(coin)).await, [Told::Offers(coin)]);
    bob.pushed();
    test.server.wait(2);
    cat.send(give(test.ari, apples, 1)).await;
    assert_eq!(hears(&mut bob), []);
    let told = tell(&mut bob, accept(stamp, &[], &[coin])).await;
    assert_eq!(told, accepted(bo, "Bo")[0]);
}

/// The client shows the option as it was, and sends all of them at once when it
/// quits.
#[tokio::test]
async fn ignoring_trades_is_one_of_all_options() {
    let ignores = CharacterOptions1::IGNORE_TRADE_REQUESTS;
    for first in [ignores, CharacterOptions1::empty()] {
        let (test, mut alice, bo, mut bob) = two().await;
        bob.send(ignore(u32::from(first.is_empty()))).await;
        bob.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
            .await;
        // Flags for the second set of options, the first set, no shortcuts or
        // spells, filters and the second set
        let mut all = vec![0x40 | 0x20 | 0x400, first.bits()];
        all.extend([0; 10]);
        bob.send(action(GameAction::CharacterCharacterOptionsEvent, &all))
            .await;
        alice.pushed();
        let told = tell(&mut alice, open(bo)).await;
        let refused = [status("Bo is not accepting trade requests")];
        assert_eq!(told == refused, !first.is_empty(), "{told:?}");

        drop(bob);
        test.server.wait(60);
        let mut bob = test.server.log_in("bob").await;
        let entered = bob.enter(bo).await;
        let kind = GameEvent::LoginPlayerDescription as u32;
        let is_description = |(opcode, payload): &&Received| {
            *opcode == GAME_EVENT && payload[8..12] == kind.to_le_bytes()
        };
        let (_, description) = entered.iter().find(is_description).unwrap();
        // The other options, empty lists and filters come after it.
        let start = description.len() - 12 - 4 - 9 * 4;
        let shown = u32::from_le_bytes(description[start..start + 4].try_into().unwrap());
        assert_eq!(shown & ignores.bits(), first.bits());
    }
}

/// Bo sees the dagger in Ari's hand. Returns what Bo hears when Ari offers it.
fn offered_from_hand(dagger: u32, ari: u32) -> Vec<Told> {
    let hand = Some(ParentLocation::RightHand);
    let mut told = put_away(dagger).to_vec();
    told.extend([
        Told::New(dagger, ari, 1),
        Told::Shows(dagger),
        Told::Worn(dagger, ari, HAND.bits(), hand),
    ]);
    told
}

/// Ari holds a dagger, which Bo sees, and offers it for Bo's bread. Bo agreed, and
/// this is what Ari needs to say.
async fn about_to_swap_a_held_one() -> (Test, Player, Player, u32, [u32; 2], Vec<u8>) {
    let (test, mut alice, bo, mut bob) = two().await;
    let dagger = test.give(DAGGER, 1).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    alice.send(wear(dagger, HAND)).await;
    bob.pushed();
    let stamp = start(&mut alice, &mut bob, bo).await;
    alice.send(offer(dagger)).await;
    assert_eq!(hears(&mut bob), offered_from_hand(dagger, test.ari));
    assert_eq!(hears(&mut bob), []);
    bob.send(offer(bread)).await;
    test.server.wait(2);
    bob.send(accept(stamp, &[bread], &[dagger])).await;
    alice.pushed();
    bob.pushed();
    let agree = accept(stamp, &[dagger], &[bread]);
    (test, alice, bob, bo, [dagger, bread], agree)
}

#[tokio::test]
async fn an_offered_item_stays_in_the_hand_until_the_swap() {
    let (test, mut alice, mut bob, bo, [dagger, bread], agree) = about_to_swap_a_held_one().await;
    let ari = test.ari;
    let refused = [Told::Refused(dagger, WeenieError::TradeItemBeingTraded)];
    for message in [put(dagger, ari, 0), wear(dagger, HAND)] {
        assert_eq!(tell(&mut alice, message).await, refused);
    }

    let told = tell(&mut alice, agree).await;
    let mut expected = taken_off(dagger, ari, true);
    expected.extend([
        Told::Contains(dagger, bo, 0),
        Told::ContainerIs(bread, ari),
        Told::TradeIsDone,
        Told::Resets(0),
    ]);
    assert!(told.ends_with(&expected), "{told:?}");
    let told = hears(&mut bob);
    assert_eq!(told[0], Told::Hears(ari, Sound::UnwieldObject));
    assert_eq!(told[1..3], put_away(dagger));
    assert!(told.contains(&Told::ContainerIs(dagger, bo)), "{told:?}");
    assert_eq!(hears(&mut bob), []);

    // It's Bo's to hold now, and Ari sees that.
    let hand = Some(ParentLocation::RightHand);
    let told = tell(&mut bob, wear(dagger, HAND)).await;
    assert_eq!(told, worn(dagger, bo, HAND, hand.clone()));
    let told = hears(&mut alice);
    let takes = Told::Hears(bo, Sound::WieldObject);
    assert_eq!(told, [takes, Told::Worn(dagger, bo, HAND.bits(), hand)]);
}

/// The same if Bo's own move is what brings the news.
#[tokio::test]
async fn an_item_leaves_the_hand_before_a_move_too() {
    let (test, mut alice, bo, mut bob) = two().await;
    let dagger = test.give(DAGGER, 1).await;
    let [bread, more] = [
        test.give_to("Bo", BREAD, 4).await,
        test.give_to("Bo", BREAD, 1).await,
    ];
    alice.send(wear(dagger, HAND)).await;
    bob.pushed();
    let stamp = start(&mut alice, &mut bob, bo).await;
    alice.send(offer(dagger)).await;
    let mut told = tell(&mut bob, drop_item(more)).await;
    told.extend(hears(&mut bob));
    let offered = offered_from_hand(dagger, test.ari);
    assert_eq!(told[..4], offered[..4]);
    assert!(told.contains(&offered[4]), "{told:?}");

    bob.send(offer(bread)).await;
    test.server.wait(2);
    bob.send(accept(stamp, &[bread], &[dagger])).await;
    bob.pushed();
    alice.send(accept(stamp, &[dagger], &[bread])).await;
    let told = tell(&mut bob, put(more, bo, 0)).await;
    assert_eq!(told[..2], put_away(dagger));
    let about = |told: &Told| matches!(told, Told::Taken(id) | Told::Vanishes(id) if *id == dagger);
    let rest = [&told[2..], &hears(&mut bob)].concat();
    assert!(!rest.iter().any(about), "{rest:?}");
}

/// Ari's own move was stored first, but only ends after the swap.
#[tokio::test]
async fn a_late_move_does_not_put_a_swapped_item_back_in_the_hand() {
    let (test, mut alice, mut bob, bo, [dagger, bread], _) = about_to_swap_a_held_one().await;
    let ari = test.ari;
    let apple = test.give(APPLE, 1).await;
    // Now Bo is the one whose consent is missing.
    bob.send(decline()).await;
    let stamp = {
        alice.send(close()).await;
        test.server.wait(10);
        bob.pushed();
        start(&mut alice, &mut bob, bo).await
    };
    test.offer(&mut alice, &mut bob, [dagger, bread]).await;
    alice.send(accept(stamp, &[dagger], &[bread])).await;
    bob.pushed();
    let moving = test
        .store
        .start_after(3, tell(&mut alice, put(apple, ari, 0)));
    let agreeing = tell(&mut bob, accept(stamp, &[bread], &[dagger]));
    let (_, told, _) = interrupt(moving, agreeing).await;
    assert!(told.contains(&Told::TradeIsDone), "{told:?}");
    alice.pushed();
    let takes_off = Told::Hears(ari, Sound::UnwieldObject);
    assert_eq!(hears(&mut bob), [takes_off]);
    assert_eq!(test.has_items(bo).await, [(dagger, 1, 0)]);
    let cy = test.server.add("cat", "Cy").await;
    let mut cat = test.server.log_in("cat").await;
    let mut seen = told_items(&cat.enter(cy).await);
    seen.extend(told_items(&cat.pushed()));
    assert_eq!(seen, []);
}

/// What someone who enters sees in others' hands.
fn told_items(received: &[Received]) -> Vec<Told> {
    let is_item = |(opcode, payload): &&Received| {
        *opcode == CREATE_OBJECT && payload[3] & 0x80 != 0 // An item's ID
    };
    let items: Vec<Received> = received.iter().filter(is_item).cloned().collect();
    told(&items)
}

/// Players need to see what they get. It works like for what they carry.
#[tokio::test]
async fn both_can_examine_what_is_offered() {
    let (test, mut alice, bo, mut bob) = two().await;
    let nothing = Seen::default();
    let sack = test.give(SACK, 1).await;
    alice.send(inscribe(sack, "Ari's")).await;
    let own = examine(&mut alice, sack).await;
    assert_ne!(own, nothing);
    let cy = test.server.add("cat", "Cy").await;
    let mut cat = test.server.enter("cat", cy).await;
    for player in [&mut alice, &mut bob] {
        player.pushed();
    }
    start(&mut alice, &mut bob, bo).await;
    assert_eq!(examine(&mut bob, sack).await, nothing);
    alice.send(offer(sack)).await;
    bob.pushed();
    cat.pushed();
    for player in [&mut alice, &mut bob] {
        assert_eq!(examine(player, sack).await, own);
    }
    assert_eq!(examine(&mut cat, sack).await, nothing);
    bob.send(reset()).await;
    assert_eq!(examine(&mut bob, sack).await, nothing);
    alice.send(offer(sack)).await;
    bob.send(close()).await;
    assert_eq!(examine(&mut bob, sack).await, nothing);
}
