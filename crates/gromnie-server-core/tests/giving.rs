//! Integration tests for giving items to other players. The messages are those
//! that retail servers sent, in the same order.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    CharacterOptions1, GameAction, MaterialType, Sound, WeenieError, WeenieErrorWithString,
};
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::store::Store;

/// The number of the option to accept gifts, from ACE's `CharacterOption`.
const ACCEPT_GIFTS: u32 = 0x06;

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

impl Test {
    /// What someone has: ID, amount and pack, in the order of the IDs.
    async fn has_items(&self, id: u32) -> Vec<(u32, u32, u32)> {
        let items = self.store.inner.list_items(id).await.unwrap();
        let items = items
            .iter()
            .map(|item| (item.id, item.amount, item.container));
        items.collect()
    }
}

/// What someone has, to plan something with.
async fn inventory(test: &Test, id: u32) -> Inventory {
    let records = test.store.inner.list_items(id).await.unwrap();
    let classes: Vec<u32> = records.iter().map(|record| record.class).collect();
    let found = test.store.inner.item_definitions(&classes).await.unwrap();
    Inventory::new(records, &by_class(found)).0
}

/// Turn gifts on or off.
fn accept(on: u32) -> Vec<u8> {
    let change = GameAction::CharacterPlayerOptionChangedEvent;
    action(change, &[ACCEPT_GIFTS, on])
}

/// What the giver is told if Bo turned gifts off.
fn not_accepted(item: u32) -> [Told; 2] {
    let error = WeenieErrorWithString::IsNotAcceptingGiftsRightNow;
    [
        Told::Error(error, "Bo".into()),
        Told::Refused(item, WeenieError::IsNotAcceptingGiftsRightNow),
    ]
}

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

fn hears(player: &mut Player) -> Vec<Told> {
    told(&player.pushed())
}

#[tokio::test]
async fn a_player_gives_a_whole_stack() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let coins = test.give(PYREAL, 1500).await;
    assert_eq!(
        tell(&mut alice, give(bo, apples, 5)).await,
        [
            Told::Burden(0),
            Told::Contains(apples, bo, 0),
            text("You give Bo 5 Apples."),
        ]
    );
    assert_eq!(
        hears(&mut bob),
        [
            Told::Burden(250),
            text("Ari gives you 5 Apples."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(apples, bo, 5),
        ]
    );
    assert_eq!(
        tell(&mut alice, give(bo, coins, 1500)).await,
        [
            Told::Coins(0),
            Told::Contains(coins, bo, 0),
            text("You give Bo 1,500 Pyreals."),
        ]
    );
    assert_eq!(
        hears(&mut bob),
        [
            Told::Coins(1500),
            text("Ari gives you 1,500 Pyreals."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(coins, bo, 1500),
        ]
    );
    assert_eq!(test.has().await, []);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0), (coins, 1500, 0)]);
    // Bo's client shows what's new first, as nothing tells it where to put it.
    let has = inventory(&test, bo).await;
    let order: Vec<u32> = has.contents(0).map(|item| item.id).collect();
    assert_eq!(order, [coins, apples]);
    let heard = Told::Hears(bo, Sound::ReceiveItem);
    assert_eq!(hears(&mut alice), [heard.clone(), heard]);

    // It isn't Ari's anymore, but Bo can give it back.
    let gone = WeenieError::IllegalInventoryTransaction;
    assert_eq!(
        tell(&mut alice, give(bo, apples, 5)).await,
        [Told::Refused(apples, gone)]
    );
    assert_eq!(tell(&mut bob, give(test.ari, apples, 5)).await.len(), 3);
    assert_eq!(hears(&mut alice).len(), 4);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

/// So did retail for everything with a material: 1,119 times for whoever gave it, and 1,262
/// times for whoever got it, and never without.
#[tokio::test]
async fn both_read_what_a_gift_is_made_of() {
    let (test, mut alice, bo, mut bob) = two().await;
    for (material, name) in [
        (MaterialType::Steel, "Steel Buckler"),
        (MaterialType::SmokeyQuartz, "Smoky Quartz Buckler"),
        (MaterialType::ReedSharkHide, "Reed Shark Hide Buckler"),
    ] {
        let values = Values {
            material: Some(material as u32),
            ..Values::default()
        };
        let id = test.fill(&[special(BUCKLER, values)]).await[0];
        let told = tell(&mut alice, give(bo, id, 1)).await;
        assert!(
            told.contains(&text(&format!("You give Bo {name}."))),
            "{told:?}"
        );
        let told = hears(&mut bob);
        assert!(
            told.contains(&text(&format!("Ari gives you {name}."))),
            "{told:?}"
        );
    }
}

#[tokio::test]
async fn a_player_gives_some_of_a_stack() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let new = apples + 1;
    assert_eq!(
        tell(&mut alice, give(bo, apples, 1)).await,
        [
            Told::Burden(200),
            Told::Size(apples, 4, 28),
            text("You give Bo Apple."),
        ]
    );
    assert_eq!(
        hears(&mut bob),
        [
            Told::Burden(50),
            text("Ari gives you Apple."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(new, bo, 1),
        ]
    );
    assert_eq!(test.has().await, [(apples, 4, 0)]);
    assert_eq!(test.has_items(bo).await, [(new, 1, 0)]);
}

/// What the client does with a gift has to work, and so does everything after
/// logging in again.
#[tokio::test]
async fn a_gift_can_be_used_and_stays() {
    let (test, mut alice, bo, mut bob) = two().await;
    let sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 5).await;
    tell(&mut alice, give(bo, sack, 1)).await;
    let given = hears(&mut bob);
    assert_eq!(
        given[3..],
        [Told::New(sack, bo, 1), Told::Holds(sack, vec![])]
    );
    tell(&mut alice, give(bo, apples, 5)).await;
    assert_eq!(hears(&mut bob).len(), 4);
    let told = tell(&mut bob, put(apples, sack, 0)).await;
    assert_eq!(told[1], Told::Contains(apples, sack, 0));
    drop(bob);
    test.server.wait(60);
    let mut bob = test.server.log_in("bob").await;
    assert!(entered(&bob.enter(bo).await));
    assert_eq!(test.has_items(bo).await, [(sack, 1, 0), (apples, 5, sack)]);
}

/// Whatever a client asks for, nothing changes unless it's allowed.
#[tokio::test]
async fn impossible_gifts_change_nothing() {
    let (test, mut alice, bo, mut bob) = two().await;
    let far = test.server.add("cat", "Cy").await;
    let apples = test.give(APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    let inside = test.give(BREAD, 1).await;
    let theirs = test.give_to("Bo", APPLE, 5).await;
    tell(&mut alice, put(inside, sack, 0)).await;
    let before = test.has().await;

    use WeenieError::*;
    for (to, item, amount, reason) in [
        (bo, theirs, 5, IllegalInventoryTransaction),
        (bo, 0, 1, IllegalInventoryTransaction),
        (bo, test.ari, 1, IllegalInventoryTransaction),
        (bo, apples, 0, BadParam),
        (bo, apples, 6, BadParam),
        (bo, apples, u32::MAX, BadParam),
        (bo, sack, 0, BadParam),
        (bo, sack, 2, BadParam),
        (bo, sack, 1, TradeNonEmptyContainer),
        (test.ari, apples, 5, NoObject),
        (0, apples, 5, NoObject),
        (1, apples, 5, NoObject),
        (theirs, apples, 5, NoObject),
        (far, apples, 5, NoObject), // Not in the world
        (0x5000_FFFF, apples, 5, NoObject),
    ] {
        test.server.wait(2);
        assert_eq!(
            tell(&mut alice, give(to, item, amount)).await,
            [Told::Refused(item, reason)],
            "{to:x} {item:x} {amount}"
        );
        assert_eq!(test.has().await, before);
        assert_eq!(test.has_items(bo).await, [(theirs, 5, 0)]);
    }
    let incomplete = action(GameAction::InventoryGiveObjectRequest, &[bo, apples]);
    assert_eq!(tell(&mut alice, incomplete).await, []);
    assert_eq!(test.has().await, before);
    assert_eq!(hears(&mut bob), []);
}

#[tokio::test]
async fn both_have_to_be_near() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let [x, y, z] = SPAWN;
    let steps = [
        (x + 6.0, Some(WeenieError::CantGetThere)),
        (24.0, Some(WeenieError::CantGetThere)),
        (-36.0, Some(WeenieError::CantGetThere)),
        (-96.0, Some(WeenieError::CantGetThere)),
        (-133.0, Some(WeenieError::NoObject)), // Out of sight
        (-84.0, Some(WeenieError::CantGetThere)),
        (-24.0, Some(WeenieError::CantGetThere)),
        (36.0, Some(WeenieError::CantGetThere)),
        (x - 4.0, None),
    ];
    for (number, (x, refused)) in steps.into_iter().enumerate() {
        test.server.wait(10);
        bob.send(stand_at(number as u32 + 1, [x, y, z])).await;
        alice.pushed();
        let request = give(bo, apples, 1);
        let told = match refused {
            Some(WeenieError::NoObject) => tell(&mut alice, request).await,
            _ => tell_from_afar(&mut alice, request).await,
        };
        match refused {
            Some(reason) => assert_eq!(told, [Told::Refused(apples, reason)], "{x}"),
            None => assert_eq!(told.len(), 3, "{told:?}"),
        }
    }
}

#[tokio::test]
async fn nobody_gets_what_they_do_not_want() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let refused = not_accepted(apples);
    bob.send(accept(0)).await;
    assert_eq!(tell(&mut alice, give(bo, apples, 5)).await, refused);
    assert_eq!(hears(&mut bob), [text("Ari tries to give you 5 Apples.")]);
    // The choice is stored.
    drop((alice, bob));
    test.server.wait(60);
    let (mut alice, mut bob) = enter(&test, bo).await;
    assert_eq!(tell(&mut alice, give(bo, apples, 5)).await, refused);
    hears(&mut bob);
    assert_eq!(test.has().await, [(apples, 5, 0)]);

    bob.send(accept(1)).await;
    assert_eq!(tell(&mut alice, give(bo, apples, 5)).await.len(), 3);
}

/// The spell of the hauberk is worth 6,750 more units of burden, and the hauberk has 2,500.
#[tokio::test]
async fn those_who_are_stronger_because_of_an_item_can_be_given_more() {
    for is_worn in [false, true] {
        let (test, mut alice, bo, mut bob) = two().await;
        let hauberk = test.give_to("Bo", HAUBERK, 1).await;
        if is_worn {
            bob.send(wear(hauberk, HAUBERK_SLOTS)).await;
        }
        let mut fits = CharacterStats::new().attributes[0].base() * 9;
        while fits > 0 {
            test.give_to("Bo", APPLE, fits.min(100)).await;
            fits = fits.saturating_sub(100);
        }
        let apple = test.give(APPLE, 1).await;
        tell(&mut alice, give(bo, apple, 1)).await;
        assert_eq!(test.has().await.is_empty(), is_worn);
    }
}

/// Clients also send all options at once.
#[tokio::test]
async fn gifts_can_be_turned_off_with_all_options() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    bob.send(action(loaded, &[])).await;
    let all = |first: CharacterOptions1| {
        // Flags for the second set of options, the first set, no spells, and the
        // second set
        let options = [0x40, first.bits(), 0, 0];
        action(GameAction::CharacterCharacterOptionsEvent, &options)
    };
    bob.send(all(CharacterOptions1::empty())).await;
    let told = tell(&mut alice, give(bo, apples, 5)).await;
    assert_eq!(told, not_accepted(apples));
    bob.send(all(CharacterOptions1::ALLOW_GIVE)).await;
    assert_eq!(tell(&mut alice, give(bo, apples, 5)).await.len(), 3);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0)]);
}

#[tokio::test]
async fn nobody_gets_more_than_they_can_carry() {
    let (test, mut alice, bo, mut bob) = two().await;
    let too_much = |item| {
        let error = WeenieErrorWithString::CannotCarryAnymore;
        [
            Told::Error(error, "Bo".into()),
            Told::Refused(item, WeenieError::CannotCarryAnymore),
        ]
    };
    // 3 × 150 units for each point of strength. An apple has 50.
    let stats = test.store.inner.get_stats(bo).await.unwrap();
    let strength = stats.unwrap_or_else(CharacterStats::new).attributes[0].base();
    let mut fits = strength * 9;
    while fits > 0 {
        test.give_to("Bo", APPLE, fits.min(100)).await;
        fits = fits.saturating_sub(100);
    }
    let apple = test.give(APPLE, 1).await;
    let coins = test.give(PYREAL, 200).await;
    assert_eq!(tell(&mut alice, give(bo, apple, 1)).await, too_much(apple));
    assert_eq!(hears(&mut bob), []);

    // Coins weigh nothing, but need room.
    let has = test.has_items(bo).await.len();
    for _ in has..102 {
        test.give_to("Bo", PYREAL, 1).await;
    }
    assert_eq!(tell(&mut alice, give(bo, coins, 1)).await, too_much(coins));
    assert_eq!(test.has().await, [(apple, 1, 0), (coins, 200, 0)]);
    // A pack has more of it.
    let sack = test.give_to("Bo", SACK, 1).await;
    test.server.wait(5);
    assert_eq!(tell(&mut alice, give(bo, coins, 1)).await.len(), 3);
    assert_eq!(hears(&mut bob).last(), Some(&Told::New(sack + 1, sack, 1)));
}

/// One of the two changes something between reading and writing it. Then nobody
/// gets or loses anything, and the giver has to be told.
#[tokio::test]
async fn an_outdated_gift_is_refused_completely() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    for owner in [test.ari, bo] {
        let id = if owner == bo { bread } else { apples };
        let has = inventory(&test, owner).await;
        let earlier = has.split(id, 0, 9, 1).unwrap().0;
        *test.store.earlier_move.lock().unwrap() = Some((owner, earlier));
        let left = if owner == bo { 4 } else { 5 };
        assert_eq!(
            tell(&mut alice, give(bo, apples, left)).await,
            [Told::Refused(apples, WeenieError::ActionCancelled)]
        );
        assert_eq!(hears(&mut bob), []);
    }
    let new = bread + 1;
    let before = [(apples, 4, 0), (new, 1, 0)];
    assert_eq!(test.has().await, before);
    assert_eq!(test.has_items(bo).await, [(bread, 3, 0), (new + 1, 1, 0)]);
    // Asking again works, but only once.
    assert_eq!(tell(&mut alice, give(bo, apples, 4)).await.len(), 3);
    assert_eq!(tell(&mut alice, give(bo, apples, 4)).await.len(), 1);
    assert_eq!(test.has_items(bo).await.len(), 3);
}

#[tokio::test]
async fn a_failing_store_does_not_double_or_lose_a_gift() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let cancelled = [Told::Refused(apples, WeenieError::ActionCancelled)];
    for failing in [&test.store.failing_items, &test.store.failing_moves] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(tell(&mut alice, give(bo, apples, 5)).await, cancelled);
        failing.store(false, Ordering::Relaxed);
        assert_eq!(test.has().await, [(apples, 5, 0)]);
    }
    // The store made the move, but nobody knows.
    test.store.lost_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut alice, give(bo, apples, 5)).await, cancelled);
    test.store.lost_moves.store(false, Ordering::Relaxed);
    let told = tell(&mut alice, give(bo, apples, 5)).await;
    let gone = WeenieError::IllegalInventoryTransaction;
    assert_eq!(told, [Told::Refused(apples, gone)]);
    assert_eq!(test.has().await, []);
    assert_eq!(test.has_items(bo).await, [(apples, 5, 0)]);
    assert_eq!(hears(&mut bob), []);
}

/// Bo gets something and moves something else before the server told them.
#[tokio::test]
async fn totals_are_right_after_a_gift_and_a_move() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    tell(&mut alice, give(bo, apples, 5)).await;
    let told = tell(&mut bob, drop_item(bread)).await;
    let burdens = told.iter().filter(|told| matches!(told, Told::Burden(_)));
    let burdens: Vec<_> = burdens.collect();
    assert_eq!(burdens, [&Told::Burden(250 + 4 * 35), &Told::Burden(250)]);
}

/// Bo sees apples on the ground, and gets them from Ari before the server told
/// them that Ari took those.
async fn taken_and_given() -> (Test, Player, u32, Player, u32) {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    tell(&mut alice, drop_item(apples)).await;
    assert_eq!(
        hears(&mut bob),
        [
            Told::Hears(test.ari, Sound::DropItem),
            Told::Appears(apples, 5, SPAWN)
        ]
    );
    tell(&mut alice, put(apples, test.ari, 0)).await;
    tell(&mut alice, give(bo, apples, 5)).await;
    (test, alice, bo, bob, apples)
}

/// Otherwise the client would delete what Bo just got.
#[tokio::test]
async fn an_item_leaves_the_ground_before_it_is_given() {
    let (test, _alice, bo, mut bob, apples) = taken_and_given().await;
    assert_eq!(
        hears(&mut bob),
        [
            Told::Hears(test.ari, Sound::PickUpItem),
            Told::Vanishes(apples),
            Told::Burden(250),
            text("Ari gives you 5 Apples."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(apples, bo, 5),
        ]
    );
    assert_eq!(hears(&mut bob), []);
}

#[tokio::test]
async fn an_item_leaves_the_ground_before_it_is_given_during_a_move() {
    let (test, _alice, bo, mut bob, apples) = taken_and_given().await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let told = tell(&mut bob, drop_item(bread)).await;
    assert_eq!(
        told[..5],
        [
            Told::Vanishes(apples),
            Told::Burden(250 + 4 * 35),
            text("Ari gives you 5 Apples."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(apples, bo, 5),
        ]
    );
    assert_eq!(hears(&mut bob), [Told::Hears(test.ari, Sound::PickUpItem)]);
}

/// Bo drops the gift itself before they were told about it.
#[tokio::test]
async fn a_gift_can_be_dropped_at_once() {
    let (test, mut alice, bo, mut bob, apples) = taken_and_given().await;
    assert_eq!(
        tell(&mut bob, drop_item(apples)).await,
        [
            Told::Vanishes(apples),
            Told::Burden(250),
            text("Ari gives you 5 Apples."),
            Told::Hears(bo, Sound::ReceiveItem),
            Told::New(apples, bo, 5),
            Told::Burden(0),
            Told::ContainerIs(apples, 0),
            Told::Dropped(apples),
            Told::Hears(bo, Sound::DropItem),
            Told::Lies(apples, SPAWN),
        ]
    );
    assert_eq!(hears(&mut bob), [Told::Hears(test.ari, Sound::PickUpItem)]);
    assert_eq!(
        hears(&mut alice),
        [
            Told::Hears(bo, Sound::ReceiveItem),
            Told::Hears(bo, Sound::DropItem),
            Told::Appears(apples, 5, SPAWN)
        ]
    );
}

/// How often the store is used until a gift that weighs something is stored.
const USES: usize = 6;

/// The last total of its kind that someone was told.
fn last_burden(told: &[Told]) -> Option<&Told> {
    let mut burdens = told.iter().filter(|told| matches!(told, Told::Burden(_)));
    burdens.next_back()
}

/// Bo hears about the second gift before the first one.
#[tokio::test]
async fn totals_are_right_if_gifts_arrive_in_another_order() {
    let (test, mut alice, bo, mut bob) = two().await;
    let cy = test.server.add("carol", "Cy").await;
    let apples = test.give(APPLE, 5).await;
    let coins = test.give(PYREAL, 100).await;
    let bread = test.give_to("Cy", BREAD, 4).await;
    let more = test.give_to("Cy", PYREAL, 50).await;
    let mut carol = test.server.enter("carol", cy).await;
    // Coins weigh nothing, so nobody asks how much Bo can carry.
    for (uses, first, second, total) in [
        (
            USES,
            give(bo, apples, 5),
            give(bo, bread, 4),
            Told::Burden(390),
        ),
        (
            USES - 1,
            give(bo, coins, 100),
            give(bo, more, 50),
            Told::Coins(150),
        ),
    ] {
        let giving = test.store.start_after(uses, tell(&mut alice, first));
        let (first, second, _) = interrupt(giving, tell(&mut carol, second)).await;
        assert_eq!([first.len(), second.len()], [3, 3]);
        let told = hears(&mut bob);
        let is_total = |told: &&Told| match total {
            Told::Burden(_) => matches!(told, Told::Burden(_)),
            _ => matches!(told, Told::Coins(_)),
        };
        assert_eq!(told.iter().rfind(is_total), Some(&total));
    }
}

/// Each gift only adds itself to what Bo has.
#[tokio::test]
async fn totals_grow_with_each_gift_before_a_move() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let more = test.give(APPLE, 2).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    tell(&mut alice, give(bo, apples, 5)).await;
    tell(&mut alice, give(bo, more, 2)).await;
    let mut told = tell(&mut bob, drop_item(bread)).await;
    told.retain(|told| matches!(told, Told::Burden(_)));
    let bread = 4 * 35;
    let burdens = [250 + bread, 350 + bread, 350];
    assert_eq!(told, burdens.map(Told::Burden));
}

/// The store has the gift, but Bo moves something before they hear about it.
#[tokio::test]
async fn totals_are_right_if_a_gift_arrives_after_a_move() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let giving = test
        .store
        .start_after(USES, tell(&mut alice, give(bo, apples, 5)));
    let dropping = tell(&mut bob, drop_item(bread));
    let (given, told, waited) = interrupt(giving, dropping).await;
    assert!(waited);
    assert_eq!(given.len(), 3);
    assert_eq!(last_burden(&told), Some(&Told::Burden(250)));
    assert_eq!(hears(&mut bob), []);
}

/// Someone gives Bo something after Bo's move is stored, but they hear about both
/// at once.
#[tokio::test]
async fn totals_are_right_if_a_gift_is_stored_after_a_move() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give_to("Bo", BREAD, 4).await;
    let dropping = test.store.start_after(3, tell(&mut bob, drop_item(bread)));
    assert_eq!(test.has_items(bo).await, []);
    let giving = tell(&mut alice, give(bo, apples, 5));
    let (dropped, given, waited) = interrupt(dropping, giving).await;
    assert!(waited);
    assert_eq!(given.len(), 3);
    assert_eq!(last_burden(&dropped), Some(&Told::Burden(0)));
    assert_eq!(last_burden(&hears(&mut bob)), Some(&Told::Burden(250)));
}

#[tokio::test]
async fn nobody_gives_or_gets_anything_while_logging_off() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    bob.start_log_off().await;
    alice.pushed();
    assert_eq!(
        tell(&mut alice, give(bo, apples, 5)).await,
        [Told::Refused(apples, WeenieError::NoObject)]
    );
    test.server.wait(5);
    test.server.world.expire(test.server.now());
    drop(bob);
    let mut bob = test.server.enter("bob", bo).await;
    alice.pushed();
    bob.pushed();
    alice.start_log_off().await;
    assert_eq!(alice.send(give(bo, apples, 5)).await, []);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
    assert_eq!(test.has_items(bo).await, []);
}

#[tokio::test]
async fn nobody_gets_anything_who_left_while_the_store_was_busy() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    // It has read what both have.
    let giving = tell(&mut alice, give(bo, apples, 5));
    let giving = test.store.start_after(4, giving);
    bob.start_log_off().await;
    let gone = [Told::Refused(apples, WeenieError::NoObject)];
    assert_eq!(giving.await, gone);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

#[tokio::test]
async fn nobody_gets_anything_who_turned_gifts_off_while_the_store_was_busy() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 5).await;
    let giving = tell(&mut alice, give(bo, apples, 5));
    let giving = test.store.start_after(4, giving);
    bob.send(accept(0)).await;
    assert_eq!(giving.await, not_accepted(apples));
    assert_eq!(hears(&mut bob), [text("Ari tries to give you 5 Apples.")]);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

#[tokio::test]
async fn too_many_gifts_at_once_are_refused() {
    let (test, mut alice, bo, mut bob) = two().await;
    let apples = test.give(APPLE, 100).await;
    let mut given = 0;
    let refused = loop {
        let told = tell(&mut alice, give(bo, apples, 1)).await;
        if told.len() == 1 {
            break told;
        }
        given += 1;
        assert!(given < 60);
    };
    assert_eq!(refused, [Told::Refused(apples, WeenieError::YoureTooBusy)]);
    // The client hears of every one, even if it didn't listen for a while.
    let told = hears(&mut bob);
    let new = told.iter().filter(|told| matches!(told, Told::New(..)));
    assert_eq!(new.count(), given);
}
