//! Integration tests for moving, merging and splitting the items that a
//! character carries. The messages are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ContainerProperties, GameAction, GameEvent, PropertyInstanceId, S2CMessage, WeenieError,
};
use asheron_rs::gameevents::{ItemOnViewContents, ItemServerSaysContainId, LoginPlayerDescription};
use asheron_rs::messages::s2c::{
    CharacterServerSaysAttemptFailed, ItemCreateObject, ItemServerSaysRemove, ItemUpdateStackSize,
    QualitiesUpdateInstanceId,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::ObjectId;
use common::*;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::{GiveItem, Stack};
use gromnie_server_core::store::Store;

// Class IDs
const SACK: u32 = 166;
const APPLE: u32 = 258;
const BREAD: u32 = 259;

struct Test {
    server: Server,
    store: Arc<FlakyStore>,
    ari: u32,
}

impl Test {
    async fn new() -> Self {
        let store = Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        let ari = server.add("alice", "Ari").await;
        Self { server, store, ari }
    }

    async fn give_to(&self, name: &str, class: u32, amount: u32) -> u32 {
        let mut found = self.store.inner.item_definitions(&[class]).await.unwrap();
        let item = Stack::new(found.remove(0), amount).unwrap();
        match self.store.inner.give_item(name, item).unwrap() {
            GiveItem::Given(id) => id,
            other => panic!("couldn't give it: {other:?}"),
        }
    }

    async fn give(&self, class: u32, amount: u32) -> u32 {
        self.give_to("Ari", class, amount).await
    }

    async fn play(&self) -> Player {
        self.server.enter("alice", self.ari).await
    }

    /// Everything Ari has: ID, amount, and the pack that it's in or 0.
    async fn has(&self) -> Vec<(u32, u32, u32)> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        let mut items: Vec<_> = items
            .iter()
            .map(|item| (item.id, item.amount, item.container))
            .collect();
        items.sort();
        items
    }
}

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64);
    value
}

/// What the server told the client, in short.
#[derive(Debug, PartialEq)]
enum Told {
    ContainerIs(u32, u32),
    /// Item, container and place.
    Contains(u32, u32, u32),
    /// The same for a pack, which has its place among the other packs.
    ContainsPack(u32, u32, u32),
    /// Item, amount and value.
    Size(u32, u32, u32),
    Gone(u32),
    /// Item, container and amount.
    New(u32, u32, u16),
    Refused(u32, WeenieError),
}

fn told(received: &[Received]) -> Vec<Told> {
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::QualitiesUpdateInstanceId) {
            let update: QualitiesUpdateInstanceId = read(payload);
            assert_eq!(update.key, PropertyInstanceId::Container);
            return Told::ContainerIs(update.object_id.0, update.value.0);
        }
        if is(S2CMessage::ItemUpdateStackSize) {
            let update: ItemUpdateStackSize = read(payload);
            return Told::Size(update.object_id.0, update.amount, update.new_value);
        }
        if is(S2CMessage::ItemServerSaysRemove) {
            return Told::Gone(read::<ItemServerSaysRemove>(payload).object_id.0);
        }
        if is(S2CMessage::ItemCreateObject) {
            let item: ItemCreateObject = read(payload);
            let about = item.weenie_description;
            let container = about.container_id.unwrap().0;
            return Told::New(item.object_id.0, container, about.stack_size.unwrap());
        }
        assert_eq!(*opcode, GAME_EVENT);
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        if event == GameEvent::ItemServerSaysContainId as u32 {
            let contain: ItemServerSaysContainId = read(&payload[12..]);
            let told = match contain.container_type {
                ContainerProperties::None => Told::Contains,
                ContainerProperties::Container => Told::ContainsPack,
                other => panic!("unexpected container type: {other:?}"),
            };
            return told(
                contain.object_id.0,
                contain.container_id.0,
                contain.slot_index,
            );
        }
        assert_eq!(event, S2CMessage::CharacterServerSaysAttemptFailed as u32);
        let failed: CharacterServerSaysAttemptFailed = read(&payload[12..]);
        Told::Refused(failed.object_id.0, failed.reason)
    };
    received.iter().map(one).collect()
}

fn action(action: GameAction, numbers: &[u32]) -> Vec<u8> {
    let data: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    game_action(action as u32, &data)
}

fn put(item: u32, container: u32, place: u32) -> Vec<u8> {
    action(
        GameAction::InventoryPutItemInContainer,
        &[item, container, place],
    )
}

fn merge(from: u32, to: u32, amount: u32) -> Vec<u8> {
    action(GameAction::InventoryStackableMerge, &[from, to, amount])
}

fn split(stack: u32, container: u32, place: u32, amount: u32) -> Vec<u8> {
    action(
        GameAction::InventoryStackableSplitToContainer,
        &[stack, container, place, amount],
    )
}

async fn tell(player: &mut Player, message: Vec<u8>) -> Vec<Told> {
    told(&player.send(message).await)
}

/// What the player has when they enter the world: the main pack in order, and
/// then each side pack with its contents.
fn packs(received: &[Received]) -> (Vec<u32>, Vec<(u32, Vec<u32>)>) {
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let mut main = Vec::new();
    let mut side = Vec::new();
    for (_, payload) in events {
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        if event == GameEvent::LoginPlayerDescription as u32 {
            let description: LoginPlayerDescription = read(&payload[12..]);
            main = description.content_profile.list;
        } else if event == GameEvent::ItemOnViewContents as u32 {
            let contents: ItemOnViewContents = read(&payload[12..]);
            let ids = contents.items.list.iter().map(|item| item.object_id.0);
            side.push((contents.container_id.0, ids.collect()));
        }
    }
    let containers: Vec<u32> = main
        .iter()
        .filter(|item| item.container_type == ContainerProperties::Container)
        .map(|item| item.object_id.0)
        .collect();
    let opened: Vec<u32> = side.iter().map(|(id, _)| *id).collect();
    assert_eq!(containers, opened);
    let items = main
        .iter()
        .filter(|item| item.container_type == ContainerProperties::None);
    (items.map(|item| item.object_id.0).collect(), side)
}

#[tokio::test]
async fn an_item_moves_to_a_side_pack_and_stays_there() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let apple = test.give(APPLE, 3).await;
    let bread = test.give(BREAD, 1).await;
    let mut alice = test.play().await;

    assert_eq!(
        tell(&mut alice, put(apple, sack, 0)).await,
        [
            Told::ContainerIs(apple, sack),
            Told::Contains(apple, sack, 0)
        ]
    );
    alice.log_off().await;
    let received = alice.enter(test.ari).await;
    assert_eq!(packs(&received), (vec![bread], vec![(sack, vec![apple])]));
    let creates = received.iter().filter(|(op, _)| *op == CREATE_OBJECT);
    let objects: Vec<ItemCreateObject> = creates.map(|(_, object)| read(object)).collect();
    let find = |id| {
        let found = objects
            .iter()
            .find(|object| object.object_id == ObjectId(id));
        &found.unwrap().weenie_description
    };
    assert_eq!(find(apple).container_id, Some(ObjectId(sack)));
    assert_eq!(find(sack).container_id, Some(ObjectId(test.ari)));
    assert_eq!(find(sack).items_capacity, Some(24));
    assert_eq!(find(sack).burden, Some(15 + 150), "with what's in it");
    assert_eq!(find(sack).value, Some(65), "without what's in it");

    assert_eq!(
        tell(&mut alice, put(apple, test.ari, 0)).await,
        [
            Told::ContainerIs(apple, test.ari),
            Told::Contains(apple, test.ari, 0)
        ]
    );
    assert_eq!(
        test.has().await,
        [(sack, 1, 0), (apple, 3, 0), (bread, 1, 0)]
    );
}

#[tokio::test]
async fn items_keep_the_order_that_the_player_puts_them_in() {
    let test = Test::new().await;
    let [a, b, c] = [
        test.give(APPLE, 1).await,
        test.give(APPLE, 2).await,
        test.give(APPLE, 3).await,
    ];
    let mut alice = test.play().await;
    let ari = test.ari;
    for (item, place, shown, order) in [
        (c, 0, 0, [c, a, b]),
        (c, 1, 1, [a, c, b]),
        (a, 9, 2, [c, b, a]),
        (b, u32::MAX, 2, [c, a, b]),
        (b, 2, 2, [c, a, b]),
    ] {
        assert_eq!(
            tell(&mut alice, put(item, ari, place)).await,
            [
                Told::ContainerIs(item, ari),
                Told::Contains(item, ari, shown)
            ]
        );
        alice.log_off().await;
        test.server.wait(60);
        assert_eq!(packs(&alice.enter(ari).await).0, order, "{place}");
    }
}

#[tokio::test]
async fn packs_keep_their_own_order() {
    let test = Test::new().await;
    let apple = test.give(APPLE, 1).await;
    let [a, b, c] = [
        test.give(SACK, 1).await,
        test.give(SACK, 1).await,
        test.give(SACK, 1).await,
    ];
    let mut alice = test.play().await;
    for (sack, place, shown, order) in [(c, 1, 1, [a, c, b]), (a, 9, 2, [c, b, a])] {
        assert_eq!(
            tell(&mut alice, put(sack, test.ari, place)).await,
            [
                Told::ContainerIs(sack, test.ari),
                Told::ContainsPack(sack, test.ari, shown)
            ]
        );
        alice.log_off().await;
        test.server.wait(60);
        let (items, packs) = packs(&alice.enter(test.ari).await);
        assert_eq!(items, [apple]);
        assert_eq!(packs, order.map(|sack| (sack, vec![])));
    }
}

#[tokio::test]
async fn stacks_merge_completely_or_in_part() {
    let test = Test::new().await;
    let few = test.give(APPLE, 3).await;
    let many = test.give(APPLE, 96).await;
    let mut alice = test.play().await;
    assert_eq!(
        tell(&mut alice, merge(few, many, 1)).await,
        [Told::Size(many, 97, 679), Told::Size(few, 2, 14)]
    );
    assert_eq!(test.has().await, [(few, 2, 0), (many, 97, 0)]);
    assert_eq!(
        tell(&mut alice, merge(few, many, 2)).await,
        [Told::Size(many, 99, 693), Told::Gone(few)]
    );
    assert_eq!(test.has().await, [(many, 99, 0)]);
    // Again, as if the client hadn't noticed
    assert_eq!(
        tell(&mut alice, merge(few, many, 2)).await,
        [Told::Refused(few, WeenieError::IllegalInventoryTransaction)]
    );
    assert_eq!(test.has().await, [(many, 99, 0)]);
}

#[tokio::test]
async fn a_stack_splits_into_a_pack() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 10).await;
    let mut alice = test.play().await;
    let new = apples + 1;
    assert_eq!(
        tell(&mut alice, split(apples, sack, 5, 4)).await,
        [
            Told::Size(apples, 6, 42),
            Told::Contains(new, sack, 0),
            Told::New(new, sack, 4),
        ]
    );
    assert_eq!(
        test.has().await,
        [(sack, 1, 0), (apples, 6, 0), (new, 4, sack)]
    );
}

/// Whatever a client asks for, nothing changes unless it's allowed.
#[tokio::test]
async fn impossible_moves_change_nothing() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 5).await;
    let their_sack = test.give_to("Bo", SACK, 1).await;
    let sack = test.give(SACK, 1).await;
    let other_sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 10).await;
    let full = test.give(APPLE, 95).await;
    let bread = test.give(BREAD, 2).await;
    let ari = test.ari;
    let before = test.has().await;
    let mut alice = test.play().await;
    test.server.enter("bob", bo).await;
    alice.pushed();

    use WeenieError::*;
    for (message, item, reason) in [
        (put(theirs, ari, 0), theirs, IllegalInventoryTransaction),
        (put(0, ari, 0), 0, IllegalInventoryTransaction),
        (put(ari, sack, 0), ari, IllegalInventoryTransaction),
        (put(apples, bo, 0), apples, BadContain),
        (put(apples, their_sack, 0), apples, BadContain),
        (put(apples, bread, 0), apples, BadContain),
        (put(apples, 0, 0), apples, BadContain),
        (put(sack, sack, 0), sack, BadContain),
        (put(sack, other_sack, 0), sack, BadContain),
        (merge(apples, apples, 1), apples, BadParam),
        (merge(apples, full, 6), apples, BadParam),
        (merge(apples, full, 0), apples, BadParam),
        (merge(apples, full, u32::MAX), apples, BadParam),
        (merge(full, apples, 96), full, BadParam),
        (
            merge(apples, bread, 1),
            apples,
            YouCannotMergeDifferentStacks,
        ),
        (
            merge(sack, other_sack, 1),
            sack,
            YouCannotMergeDifferentStacks,
        ),
        (
            merge(apples, theirs, 1),
            apples,
            IllegalInventoryTransaction,
        ),
        (
            merge(theirs, apples, 1),
            theirs,
            IllegalInventoryTransaction,
        ),
        (split(apples, sack, 0, 0), apples, BadParam),
        (split(apples, sack, 0, 10), apples, BadParam),
        (split(apples, sack, 0, u32::MAX), apples, BadParam),
        (split(apples, their_sack, 0, 1), apples, BadContain),
        (
            split(theirs, ari, 0, 1),
            theirs,
            IllegalInventoryTransaction,
        ),
        (split(sack, ari, 0, 1), sack, BadParam),
    ] {
        test.server.wait(2);
        assert_eq!(
            tell(&mut alice, message.clone()).await,
            [Told::Refused(item, reason)],
            "{message:x?}"
        );
        assert_eq!(test.has().await, before);
    }
    for message in [
        action(GameAction::InventoryPutItemInContainer, &[apples, ari]),
        action(GameAction::InventoryStackableMerge, &[apples]),
        action(GameAction::InventoryStackableSplitToContainer, &[]),
    ] {
        assert_eq!(tell(&mut alice, message).await, []);
        assert_eq!(test.has().await, before);
    }
}

#[tokio::test]
async fn packs_only_hold_as_much_as_fits() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let apples = test.give(APPLE, 100).await;
    let mut alice = test.play().await;
    for amount in 1..=24 {
        test.server.wait(2);
        let told = tell(&mut alice, split(apples, sack, 0, 1)).await;
        assert_eq!(told[0], Told::Size(apples, 100 - amount, 700 - 7 * amount));
    }
    test.server.wait(100);
    let full = test.has().await;
    for message in [split(apples, sack, 0, 1), put(apples, sack, 0)] {
        assert_eq!(
            tell(&mut alice, message).await,
            [Told::Refused(apples, WeenieError::BadContain)]
        );
    }
    assert_eq!(test.has().await, full);
    // Moving something within a full pack is fine
    let (inside, ..) = *full
        .iter()
        .find(|(.., container)| *container == sack)
        .unwrap();
    let told = tell(&mut alice, put(inside, sack, 3)).await;
    assert_eq!(told[1], Told::Contains(inside, sack, 3));
}

#[tokio::test]
async fn too_many_moves_at_once_are_refused() {
    let test = Test::new().await;
    let apple = test.give(APPLE, 1).await;
    let mut alice = test.play().await;
    let mut allowed = 0;
    let refused = loop {
        let told = tell(&mut alice, put(apple, test.ari, 0)).await;
        if told.len() == 1 {
            break told;
        }
        allowed += 1;
        assert!(allowed < 100);
    };
    assert_eq!(refused, [Told::Refused(apple, WeenieError::YoureTooBusy)]);
    test.server.wait(2);
    assert_eq!(tell(&mut alice, put(apple, test.ari, 0)).await.len(), 2);
}

#[tokio::test]
async fn nothing_moves_if_it_cannot_be_stored() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let before = test.has().await;
    let mut alice = test.play().await;
    for failing in [&test.store.failing_items, &test.store.failing_moves] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(
            tell(&mut alice, split(apples, test.ari, 0, 1)).await,
            [Told::Refused(apples, WeenieError::ActionCancelled)]
        );
        failing.store(false, Ordering::Relaxed);
        assert_eq!(test.has().await, before);
    }
}

/// Something else changes one of the two stacks between reading and writing them.
/// Then the merge must not touch the other, and the client has to be told.
#[tokio::test]
async fn an_outdated_move_is_refused_completely() {
    let test = Test::new().await;
    let from = test.give(APPLE, 5).await;
    let to = test.give(APPLE, 6).await;
    let mut alice = test.play().await;

    let records = test.store.inner.list_items(test.ari).await.unwrap();
    let found = test.store.inner.item_definitions(&[APPLE]).await.unwrap();
    let (has, _) = Inventory::new(records, &by_class(found));
    let earlier = has.split(from, 0, 9, 2).unwrap().0;
    *test.store.earlier_move.lock().unwrap() = Some(earlier);
    assert_eq!(
        tell(&mut alice, merge(from, to, 5)).await,
        [Told::Refused(from, WeenieError::ActionCancelled)]
    );
    let records = test.store.inner.list_items(test.ari).await.unwrap();
    let amounts: Vec<_> = records.iter().map(|item| (item.id, item.amount)).collect();
    assert_eq!(amounts, [(from, 3), (to, 6), (to + 1, 2)]);

    // Asking again works, with what's there now.
    let told = tell(&mut alice, merge(from, to, 3)).await;
    assert!(!told.iter().any(|told| matches!(told, Told::Refused(..))));
}

/// Someone who isn't in the world can't move anything.
#[tokio::test]
async fn items_only_move_in_the_world() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let before = test.has().await;
    let mut alice = test.play().await;
    alice.log_off().await;
    assert_eq!(tell(&mut alice, split(apples, test.ari, 0, 1)).await, []);
    assert_eq!(test.has().await, before);
}
