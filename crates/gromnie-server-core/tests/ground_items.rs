//! Integration tests for dropping items and picking them up. The messages are
//! those that retail servers sent, in the same order.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, S2CMessage, Sound, WeenieError};
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::GroundRow;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::world::World;

const USE: u32 = GameAction::InventoryUseEvent as u32;

/// How long valuable items stay on the ground, in seconds.
const LASTS: u64 = 600;

/// The client closes the connection (a packet flag).
const DISCONNECT: u32 = 0x8000;

impl Test {
    /// Bo, who's in the world too.
    async fn with_bo(&self) -> (u32, Player) {
        let bo = self.server.add("bob", "Bo").await;
        (bo, self.server.enter("bob", bo).await)
    }

    /// The IDs and amounts of what's on the ground.
    async fn on_ground(&self) -> Vec<(u32, u32)> {
        let rows = self.store.inner.ground_items().await.unwrap();
        rows.iter()
            .map(|GroundRow { id, amount, .. }| (*id, *amount))
            .collect()
    }

    /// The server restarts, and everyone is gone.
    fn restart(&mut self) {
        self.server.world = Arc::new(World::new());
    }

    async fn clean_up(&self) {
        let now = self.server.now();
        let store = &*self.server.store;
        self.server.world.clear_ground(store, now).await.unwrap();
    }
}

/// What a player is told without asking, about items.
fn hears(player: &mut Player) -> Vec<Told> {
    told(&items_only(player.pushed()))
}

fn items_only(received: Vec<Received>) -> Vec<Received> {
    let about_item = |(opcode, payload): &Received| {
        let about_object = (CREATE_OBJECT..=0xF74A).contains(opcode);
        about_object && payload[3] & 0x80 != 0
    };
    received.into_iter().filter(about_item).collect()
}

fn refusal(told: &[Told]) -> Option<WeenieError> {
    match told {
        [Told::Refused(_, reason)] => Some(reason.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn others_see_a_dropped_item_and_can_take_it() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    alice.pushed();
    bob.pushed();

    assert_eq!(
        tell(&mut alice, drop_item(apples)).await,
        [
            Told::Burden(0),
            Told::ContainerIs(apples, 0),
            Told::Dropped(apples),
            Told::Hears(test.ari, Sound::DropItem),
            Told::Lies(apples, SPAWN),
        ]
    );
    assert_eq!(hears(&mut alice), [], "she has been told");
    assert_eq!(hears(&mut bob), [Told::Appears(apples, 5, SPAWN)]);
    assert_eq!(test.has().await, []);
    assert_eq!(test.on_ground().await, [(apples, 5)]);

    assert_eq!(
        tell(&mut bob, put(apples, bo, 0)).await,
        [
            Told::Burden(250),
            Told::Hears(bo, Sound::PickUpItem),
            Told::Contains(apples, bo, 0),
            Told::Taken(apples),
            Told::ContainerIs(apples, bo),
        ]
    );
    assert_eq!(hears(&mut bob), []);
    let received = alice.pushed();
    let sounds = received.iter();
    let sounds = sounds.filter(|it| it.0 == S2CMessage::EffectsSoundEvent as u32);
    let sounds: Vec<_> = sounds.cloned().collect();
    assert_eq!(told(&sounds), [Told::Hears(bo, Sound::PickUpItem)]);
    assert_eq!(told(&items_only(received)), [Told::Vanishes(apples)]);
    assert_eq!(test.on_ground().await, []);
    let has = test.store.inner.list_items(bo).await.unwrap();
    assert_eq!((has[0].id, has[0].amount), (apples, 5));

    // Alice doesn't have it anymore, and it's not on the ground.
    for message in [
        drop_item(apples),
        put(apples, test.ari, 0),
        split_to_ground(apples, 1),
    ] {
        let told = tell(&mut alice, message).await;
        let gone = WeenieError::IllegalInventoryTransaction;
        assert_eq!(told, [Told::Refused(apples, gone)]);
    }
    // It goes round again, and the client believes it.
    assert_eq!(tell(&mut bob, drop_item(apples)).await.len(), 5);
    assert_eq!(hears(&mut alice), [Told::Appears(apples, 5, SPAWN)]);
    assert_eq!(tell(&mut alice, put(apples, test.ari, 0)).await.len(), 5);
    assert_eq!(hears(&mut bob), [Told::Vanishes(apples)]);
}

/// Players see both, and can't confuse the server with the wrong one.
#[tokio::test]
async fn items_lie_near_npcs() {
    let mut test = Test::new().await;
    let [npc, ..] = temporary();
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(vec![npc.clone()]);
    test.store = Arc::new(store);
    test.server = Server::with_store(test.store.clone());
    test.ari = test.server.add("alice", "Ari").await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(apples)).await;
    alice.pushed();

    // Someone who arrives later sees both, once.
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.log_in("bob").await;
    let received = bob.enter(bo).await;
    let shown = |id: u32| {
        let objects = received
            .iter()
            .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
        objects
            .filter(|(_, payload)| payload[..4] == id.to_le_bytes())
            .count()
    };
    assert_eq!([shown(npc.id), shown(apples)], [1, 1]);

    // Nobody can take the NPC, and it isn't a pack either.
    let requests = [
        put(npc.id, bo, 0),
        put(apples, npc.id, 0),
        drop_item(npc.id),
    ];
    for (number, request) in requests.into_iter().enumerate() {
        let told = tell(&mut bob, request).await;
        assert!(refusal(&told).is_some(), "request {number}: {told:?}");
    }
    // Using what lies there does nothing.
    bob.send(game_action(USE, &apples.to_le_bytes())).await;
    assert_eq!(test.on_ground().await, [(apples, 5)]);
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await.len(), 5);
    assert_eq!(hears(&mut alice), [Told::Vanishes(apples)]);
}

#[tokio::test]
async fn coins_change_how_much_money_someone_has() {
    let test = Test::new().await;
    let coins = test.give(PYREAL, 50).await;
    let mut alice = test.play().await;
    let told = tell(&mut alice, split_to_ground(coins, 20)).await;
    assert!(told.contains(&Told::Coins(30)), "{told:?}");
    let told = tell(&mut alice, merge(coins + 1, coins, 20)).await;
    assert!(told.contains(&Told::Coins(50)), "{told:?}");
}

#[tokio::test]
async fn stacks_can_be_dropped_and_taken_in_part() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 10).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    alice.pushed();
    bob.pushed();
    let dropped = apples + 1;
    assert_eq!(
        tell(&mut alice, split_to_ground(apples, 4)).await,
        [
            Told::Burden(300),
            Told::Size(apples, 6, 42),
            Told::Appears(dropped, 4, SPAWN),
        ]
    );
    assert_eq!(hears(&mut alice), []);
    assert_eq!(hears(&mut bob), [Told::Appears(dropped, 4, SPAWN)]);

    // The client does this when there's a stack to add it to.
    assert_eq!(
        tell(&mut alice, merge(dropped, apples, 1)).await,
        [
            Told::Burden(350),
            Told::Size(apples, 7, 49),
            Told::Size(dropped, 3, 21),
        ]
    );
    assert_eq!(hears(&mut alice), []);
    let again = [Told::Vanishes(dropped), Told::Appears(dropped, 3, SPAWN)];
    assert_eq!(hears(&mut bob), again);

    let taken = dropped + 1;
    assert_eq!(
        tell(&mut bob, split(dropped, bo, 0, 2)).await,
        [
            Told::Burden(100),
            Told::Size(dropped, 1, 7),
            Told::Contains(taken, bo, 0),
            Told::New(taken, bo, 2),
        ]
    );
    alice.pushed();
    assert_eq!(
        tell(&mut alice, merge(dropped, apples, 1)).await,
        [
            Told::Burden(400),
            Told::Size(apples, 8, 56),
            Told::Vanishes(dropped),
        ]
    );
    assert_eq!(hears(&mut bob), [Told::Vanishes(dropped)]);
    assert_eq!(test.on_ground().await, []);
    assert_eq!(test.has().await, [(apples, 8, 0)]);
}

/// Two players reach for the same item. The store is slow, so the second one asks
/// before the first one has it.
#[tokio::test]
async fn only_one_of_two_players_gets_an_item() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    tell(&mut alice, drop_item(apples)).await;
    bob.pushed();

    let first = test
        .store
        .start_after(2, alice.send(put(apples, test.ari, 0)));
    let second = bob.send(put(apples, bo, 0));
    let (first, second) = tokio::join!(first, second);
    assert_eq!(told(&first).len(), 5);
    let gone = WeenieError::IllegalInventoryTransaction;
    assert_eq!(told(&second), [Told::Refused(apples, gone)]);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
    assert_eq!(test.store.inner.list_items(bo).await.unwrap(), []);
    assert_eq!(test.on_ground().await, []);
}

#[tokio::test]
async fn items_have_to_be_near() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    tell(&mut alice, drop_item(apples)).await;
    bob.pushed();

    let [x, y, z] = SPAWN;
    test.server.wait(5);
    bob.send(stand_at(1, [x + 20.0, y, z])).await;
    let too_far = WeenieError::CantGetThere;
    for message in [
        put(apples, bo, 0),
        split(apples, bo, 0, 1),
        merge(apples, apples, 1),
    ] {
        let received = bob.send(message).await;
        assert_eq!(opcodes(&received), [MOTION], "Bo has to walk there");
        let mut received = bob.wake().await;
        received.retain(|(opcode, _)| *opcode != MOTION);
        assert_eq!(refusal(&told(&received)), Some(too_far.clone()));
    }
    assert_eq!(test.on_ground().await, [(apples, 5)]);

    // What a player drops lies where they are.
    test.server.wait(5);
    bob.send(stand_at(2, [x + 2.0, y, z])).await;
    bob.pushed();
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await.len(), 5);
    let place = [x + 2.0, y, z];
    let told = tell(&mut bob, drop_item(apples)).await;
    assert_eq!(told[4], Told::Lies(apples, place));
}

#[tokio::test]
async fn items_appear_when_someone_comes_near() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(apples)).await;
    let (_, mut bob) = test.with_bo().await;
    bob.pushed();
    let [_, y, z] = SPAWN;
    // Lost from sight at 216 m, and seen again at 192 m
    let steps = [
        (24.0, None),
        (-36.0, None),
        (-96.0, None),
        (-131.0, None),
        (-133.0, Some(Told::Vanishes(apples))),
        (-109.0, None),
        (-107.0, Some(Told::Appears(apples, 5, SPAWN))),
        (-47.0, None),
        (13.0, None),
        (84.0, None),
    ];
    for (number, (x, sees)) in steps.into_iter().enumerate() {
        test.server.wait(10);
        let mut seen = told(&items_only(
            bob.send(stand_at(number as u32 + 1, [x, y, z])).await,
        ));
        seen.extend(hears(&mut bob));
        assert_eq!(seen, Vec::from_iter(sees), "{x}");
    }

    let bo = test.store.find("Bo").await;
    bob.log_off().await;
    let received = items_only(bob.enter(bo).await);
    assert_eq!(told(&received), [Told::Appears(apples, 5, SPAWN)]);
}

/// Nobody can use the ground to change anything that they couldn't otherwise.
#[tokio::test]
async fn impossible_requests_change_nothing() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 10).await;
    let bread = test.give(BREAD, 5).await;
    let dropped = test.give(APPLE, 10).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(dropped)).await;
    tell(&mut alice, put(bread, sack, 0)).await;
    let before = (test.has().await, test.on_ground().await);

    use WeenieError::*;
    let nowhere = u32::MAX;
    for (message, item, reason) in [
        (drop_item(0), 0, IllegalInventoryTransaction),
        (drop_item(test.ari), test.ari, IllegalInventoryTransaction),
        (drop_item(theirs), theirs, IllegalInventoryTransaction),
        (drop_item(dropped), dropped, IllegalInventoryTransaction),
        (drop_item(sack), sack, TradeNonEmptyContainer),
        (split_to_ground(apples, 0), apples, BadParam),
        (split_to_ground(apples, 10), apples, BadParam),
        (split_to_ground(apples, u32::MAX), apples, BadParam),
        (
            split_to_ground(dropped, 1),
            dropped,
            IllegalInventoryTransaction,
        ),
        (
            split_to_ground(theirs, 1),
            theirs,
            IllegalInventoryTransaction,
        ),
        (put(dropped, bo, 0), dropped, BadContain),
        (put(dropped, nowhere, 0), dropped, BadContain),
        (put(apples, nowhere, 0), apples, BadContain),
        (split(apples, nowhere, 0, 1), apples, BadContain),
        (split(dropped, nowhere, 0, 1), dropped, BadContain),
        (split(dropped, test.ari, 0, 10), dropped, BadParam),
        (
            merge(apples, dropped, 1),
            apples,
            IllegalInventoryTransaction,
        ),
        (merge(dropped, dropped, 1), dropped, BadParam),
        (merge(dropped, apples, 11), dropped, BadParam),
        (
            merge(dropped, bread, 1),
            dropped,
            YouCannotMergeDifferentStacks,
        ),
    ] {
        test.server.wait(2);
        assert_eq!(
            tell(&mut alice, message.clone()).await,
            [Told::Refused(item, reason)],
            "{message:x?}"
        );
        assert_eq!((test.has().await, test.on_ground().await), before);
    }
    for message in [
        action(GameAction::InventoryDropItem, &[]),
        action(GameAction::InventoryStackableSplitTo3D, &[apples]),
    ] {
        assert_eq!(tell(&mut alice, message).await, []);
    }
    alice.log_off().await;
    assert_eq!(tell(&mut alice, drop_item(apples)).await, []);
    assert_eq!((test.has().await, test.on_ground().await), before);
}

#[tokio::test]
async fn an_empty_pack_can_be_dropped() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let mut alice = test.play().await;
    assert_eq!(tell(&mut alice, drop_item(sack)).await.len(), 5);
    assert_eq!(
        tell(&mut alice, put(sack, test.ari, 0)).await,
        [
            Told::Burden(15),
            Told::Holds(sack, vec![]),
            Told::Hears(test.ari, Sound::PickUpItem),
            Told::ContainsPack(sack, test.ari, 0),
            Told::Taken(sack),
            Told::ContainerIs(sack, test.ari),
        ]
    );
    assert_eq!(test.has().await, [(sack, 1, 0)]);
}

/// A full area refuses more, and the item stays with the player.
#[tokio::test]
async fn an_area_only_holds_so_much() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 100).await;
    let more = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let mut dropped = 0;
    let refused = loop {
        test.server.wait(1);
        let from = if dropped < 99 { apples } else { more };
        let told = tell(&mut alice, split_to_ground(from, 1)).await;
        if refusal(&told).is_some() {
            break told;
        }
        dropped += 1;
        assert!(dropped < 200);
    };
    assert_eq!(dropped, 100);
    assert_eq!(refused, [Told::Refused(more, WeenieError::BadDrop)]);
    let has = test.has().await;
    assert_eq!(has, [(apples, 1, 0), (more, 4, 0)]);
    let told = tell(&mut alice, drop_item(apples)).await;
    assert_eq!(told, [Told::Refused(apples, WeenieError::BadDrop)]);
    assert_eq!(test.has().await, has);

    // Someone who comes sees all of it, and once they take one, there's room.
    let (bo, mut bob) = test.with_bo().await;
    let bob_sees = test.on_ground().await;
    assert_eq!(bob_sees.len(), 100);
    assert_eq!(tell(&mut bob, put(bob_sees[0].0, bo, 0)).await.len(), 5);
    test.server.wait(5);
    assert_eq!(tell(&mut alice, drop_item(apples)).await.len(), 5);
}

#[tokio::test]
async fn nobody_can_carry_more_than_three_times_their_capacity() {
    let test = Test::new().await;
    let stats = test.store.inner.get_stats(test.ari).await.unwrap();
    let strength = stats.unwrap_or_else(CharacterStats::new).attributes[0].base();
    let most = strength * 150 * 3 / 50; // apples
    assert!((20..100).contains(&most), "{strength}");
    let apples = test.give(APPLE, most - 10).await;
    let (_, mut bob) = test.with_bo().await;
    let on_ground = test.give_to("Bo", APPLE, 11).await;
    tell(&mut bob, drop_item(on_ground)).await;

    let mut alice = test.play().await;
    let heavy = [Told::Refused(on_ground, WeenieError::YouAreTooEncumbered)];
    assert_eq!(tell(&mut alice, put(on_ground, test.ari, 0)).await, heavy);
    let all = split(on_ground, test.ari, 0, 10);
    assert_eq!(tell(&mut alice, all).await.len(), 4);
    assert_eq!(tell(&mut alice, put(on_ground, test.ari, 0)).await, heavy);
    let last = tell(&mut alice, merge(on_ground, apples, 1)).await;
    assert_eq!(last, heavy);
    assert_eq!(test.on_ground().await, [(on_ground, 1)]);
    // Everything that they have can still move around and be dropped.
    let around = tell(&mut alice, put(apples, test.ari, 1)).await;
    assert_eq!(refusal(&around), None);
    assert_eq!(refusal(&tell(&mut alice, drop_item(apples)).await), None);
}

/// If the store fails, nobody knows what it did. So the server asks it again
/// before anything else happens on the ground.
#[tokio::test]
async fn nothing_is_lost_if_the_store_fails() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let cancelled = [Told::Refused(apples, WeenieError::ActionCancelled)];
    for failing in [&test.store.failing_items, &test.store.failing_moves] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(tell(&mut alice, drop_item(apples)).await, cancelled);
        failing.store(false, Ordering::Relaxed);
        assert_eq!(test.has().await, [(apples, 5, 0)]);
    }
    assert_eq!(tell(&mut alice, drop_item(apples)).await.len(), 5);
    let pick_up = put(apples, test.ari, 0);
    for failing in [&test.store.failing_items, &test.store.failing_moves] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(tell(&mut alice, pick_up.clone()).await, cancelled);
        failing.store(false, Ordering::Relaxed);
        assert_eq!(test.on_ground().await, [(apples, 5)]);
    }
    assert_eq!(hears(&mut alice), []);
    assert_eq!(tell(&mut alice, pick_up).await.len(), 5);
}

/// The store did what it was asked to, but the answer got lost.
#[tokio::test]
async fn the_world_finds_out_what_the_store_did() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 1).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    let cancelled = [Told::Refused(apples, WeenieError::ActionCancelled)];

    test.store.lost_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut alice, drop_item(apples)).await, cancelled);
    test.store.lost_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.on_ground().await, [(apples, 5)]);
    assert_eq!(hears(&mut bob), []);
    // Whatever happens next on the ground
    tell(&mut alice, drop_item(bread)).await;
    let mut seen = hears(&mut bob);
    seen.extend(hears(&mut bob));
    assert!(seen.contains(&Told::Appears(apples, 5, SPAWN)), "{seen:?}");

    test.store.lost_moves.store(true, Ordering::Relaxed);
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await, cancelled);
    test.store.lost_moves.store(false, Ordering::Relaxed);
    let told = tell(&mut alice, put(apples, test.ari, 0)).await;
    let gone = Some(WeenieError::IllegalInventoryTransaction);
    assert_eq!(refusal(&told), gone);
    assert_eq!(test.on_ground().await, [(bread, 1)]);
    assert_eq!(test.has().await, []);
    assert_eq!(test.store.inner.list_items(bo).await.unwrap().len(), 1);
}

/// The client can only have a name for an item that it was told about.
#[tokio::test]
async fn nobody_can_take_what_they_have_not_seen() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    bob.pushed();
    tell(&mut alice, drop_item(apples)).await;
    let unknown = [Told::Refused(
        apples,
        WeenieError::IllegalInventoryTransaction,
    )];
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await, unknown);
    assert_eq!(hears(&mut bob).len(), 1);
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await.len(), 5);
}

/// A restart doesn't give them more time. Otherwise, a world that only runs for a
/// few minutes at once would fill up.
#[tokio::test]
async fn items_are_still_there_after_a_restart() {
    let mut test = Test::new().await;
    let first = test.give(PYREAL, 500).await;
    let second = test.give(CAP, 1).await;
    let third = test.give(PYREAL, 600).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(first)).await;
    test.server.wait(100);
    tell(&mut alice, drop_item(second)).await;
    tell(&mut alice, drop_item(third)).await;
    test.restart();
    drop(alice);
    test.server.wait(LASTS - 100);

    // The time of the first is up, so nobody sees it again.
    let mut alice = test.server.log_in("alice").await;
    let received = items_only(alice.enter(test.ari).await);
    let appears = [(second, 1, SPAWN), (third, 600, SPAWN)];
    let appears = appears.map(|(id, amount, spot)| Told::Appears(id, amount, spot));
    assert_eq!(told(&received), appears);
    assert_eq!(test.on_ground().await, [(second, 1), (third, 600)]);
    assert_eq!(tell(&mut alice, put(second, test.ari, 0)).await.len(), 5);

    test.server.wait(99);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, [(third, 600)]);
    test.server.wait(1);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, []);
    assert_eq!(hears(&mut alice), [Told::Vanishes(third)]);
}

/// What's left of a stack doesn't stay longer because someone took a part.
#[tokio::test]
async fn taking_some_of_a_stack_gives_it_no_more_time() {
    let test = Test::new().await;
    let coins = test.give(PYREAL, 1005).await;
    let more = test.give(PYREAL, 1).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(coins)).await;
    test.server.wait(LASTS - 1);
    tell(&mut alice, split(coins, test.ari, 0, 2)).await;
    tell(&mut alice, merge(coins, more, 3)).await;
    test.clean_up().await;
    assert_eq!(test.on_ground().await, [(coins, 1000)]);
    test.server.wait(1);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, []);
}

/// What's left can be cheap, but isn't gone at once.
#[tokio::test]
async fn taking_most_of_a_stack_gives_the_rest_no_less_time() {
    let mut test = Test::new().await;
    let coins = test.give(PYREAL, 500).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(coins)).await;
    test.server.wait(300);
    tell(&mut alice, split(coins, test.ari, 0, 400)).await;
    // The store knows that, too.
    test.restart();
    drop(alice);
    test.server.wait(LASTS - 301);
    let _alice = test.play().await;
    test.clean_up().await;
    assert_eq!(test.on_ground().await, [(coins, 100)]);
    test.server.wait(1);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, []);
}

/// In retail captures, an item or stack that was worth up to 250 pyreals disappeared after
/// half a minute and a second for each of them.
#[tokio::test]
async fn cheap_items_disappear_sooner() {
    let test = Test::new().await;
    // Worth 1, 7, 35, 250 and 260
    let cheap = [
        (PYREAL, 1),
        (APPLE, 1),
        (APPLE, 5),
        (PYREAL, 250),
        (PYREAL, 260),
    ];
    let mut alice = test.play().await;
    for (class, amount) in cheap {
        let id = test.give(class, amount).await;
        tell(&mut alice, drop_item(id)).await;
    }
    let mut waited = 0;
    for (left, lasts) in [(4, 31), (3, 37), (2, 65), (1, 280), (0, 600)] {
        test.server.wait(lasts - 1 - waited);
        test.clean_up().await;
        assert_eq!(test.on_ground().await.len(), left + 1, "{lasts}");
        test.server.wait(1);
        test.clean_up().await;
        assert_eq!(test.on_ground().await.len(), left, "{lasts}");
        waited = lasts;
    }
}

/// Most of those in the captures were from quests.
#[tokio::test]
async fn items_without_a_value_stay_as_long_as_valuable_ones() {
    let test = Test::new().await;
    let values = Values {
        value: Some(0),
        ..Values::default()
    };
    let dagger = test.fill(&[special(DAGGER, values)]).await[0];
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(dagger)).await;
    test.server.wait(LASTS - 1);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, [(dagger, 1)]);
}

#[tokio::test]
async fn items_disappear_after_a_while() {
    let test = Test::new().await;
    let first = test.give(PYREAL, 500).await;
    let second = test.give(CAP, 1).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(first)).await;
    test.server.wait(100);
    tell(&mut alice, drop_item(second)).await;
    test.server.wait(LASTS - 101);
    test.clean_up().await;
    assert_eq!(hears(&mut alice), []);

    test.server.wait(1);
    // The store isn't there for a moment, so it's tried again.
    test.store.failing.store(true, Ordering::Relaxed);
    let now = test.server.now();
    let store = &*test.server.store;
    assert!(test.server.world.clear_ground(store, now).await.is_err());
    test.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(test.on_ground().await.len(), 2);
    test.server.wait(10);
    test.clean_up().await;
    assert_eq!(hears(&mut alice), [Told::Vanishes(first)]);
    assert_eq!(test.on_ground().await, [(second, 1)]);
    let told = tell(&mut alice, put(first, test.ari, 0)).await;
    assert_eq!(
        refusal(&told),
        Some(WeenieError::IllegalInventoryTransaction)
    );

    // Picking an item up starts its time again.
    tell(&mut alice, put(second, test.ari, 0)).await;
    tell(&mut alice, drop_item(second)).await;
    test.server.wait(LASTS - 1);
    test.clean_up().await;
    assert_eq!(test.on_ground().await, [(second, 1)]);
}

/// The character stands there for another 5 seconds, but can't do anything
/// with items anymore.
#[tokio::test]
async fn nothing_moves_while_someone_logs_off() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 10).await;
    let more = test.give(APPLE, 5).await;
    let mut alice = test.play().await;
    let (bo, mut bob) = test.with_bo().await;
    let dropped = more + 1;
    tell(&mut alice, split_to_ground(apples, 3)).await;
    let (has, on_ground) = (test.has().await, test.on_ground().await);
    assert_eq!(on_ground, [(dropped, 3)]);
    bob.pushed();
    alice.pushed();

    for disconnects in [false, true] {
        if disconnects {
            alice.send(packet(DISCONNECT, &[])).await;
        } else {
            alice.start_log_off().await;
        }
        for message in [
            put(apples, sack, 0),
            merge(apples, more, 1),
            split(apples, sack, 0, 1),
            drop_item(apples),
            split_to_ground(apples, 1),
            put(dropped, test.ari, 0),
            merge(dropped, more, 1),
        ] {
            assert_eq!(alice.send(message.clone()).await, [], "{message:x?}");
        }
        assert_eq!(test.has().await, has);
        assert_eq!(test.on_ground().await, on_ground);
        assert_eq!(hears(&mut bob), []);

        test.server.wait(5);
        test.server.world.expire(test.server.now());
        alice = test.play().await;
    }
    // What was dropped before that is anyone's.
    assert_eq!(tell(&mut bob, put(dropped, bo, 0)).await.len(), 5);
    assert_eq!(hears(&mut alice), [Told::Vanishes(dropped)]);
    let told = tell(&mut alice, put(apples, sack, 0)).await;
    assert_eq!(told[1], Told::Contains(apples, sack, 0));
}

/// Otherwise, a store that never answers one player would keep everyone else out. It can
/// stop at any point.
#[tokio::test]
async fn nobody_waits_for_someone_who_drops_an_item_to_enter_the_world() {
    let mut stops = 0;
    loop {
        let test = Test::new().await;
        let apples = test.give(APPLE, 5).await;
        let mut ari = test.play().await;
        let bo = test.server.add("bob", "Bo").await;

        let dropping = ari.send(drop_item(apples));
        let Ok(dropping) = test.store.pause_after(stops, dropping) else {
            break;
        };
        stops += 1;
        let mut bob = finish_soon(test.server.enter("bob", bo));
        assert_eq!(hears(&mut bob), []);

        // The store answers after all, and Bo sees the apples.
        dropping.await;
        assert_eq!(test.on_ground().await, [(apples, 5)]);
        assert!(!hears(&mut bob).is_empty());
    }
    assert!(stops > 1, "{stops}");
}
