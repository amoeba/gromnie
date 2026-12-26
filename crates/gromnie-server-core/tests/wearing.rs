//! Integration tests for wearing clothes and holding weapons. The messages are
//! those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{EquipMask, GameEvent, ParentLocation, WeenieError};
use asheron_rs::gameevents::LoginPlayerDescription;
use common::items::*;
use common::*;

const DAGGER: u32 = 314;
const BUCKLER: u32 = 44;
const CAP: u32 = 118;
const SHIRT: u32 = 130;

const HAND: EquipMask = EquipMask::MELEE_WEAPON;
const SHIELD: EquipMask = EquipMask::SHIELD;

/// Everything that a shirt covers.
fn shirt() -> EquipMask {
    EquipMask::CHEST_UNDERWEAR
        | EquipMask::ABDOMEN_UNDERWEAR
        | EquipMask::UPPER_ARMS_UNDERWEAR
        | EquipMask::LOWER_ARMS_UNDERWEAR
}

/// What the client is told when a player puts something on that they carried.
fn worn(item: u32, by: u32, slots: EquipMask, hand: Option<ParentLocation>) -> Vec<Told> {
    let slots = slots.bits();
    let mut told = vec![
        Told::Wears(item, slots),
        Told::ContainerIs(item, 0),
        Told::WielderIs(item, by),
        Told::SlotsAre(item, slots),
    ];
    told.extend(hand.map(|hand| Told::Held(item, by, hand)));
    told
}

/// What it's told before it hears where the item goes.
fn taken_off(item: u32, is_held: bool) -> Vec<Told> {
    let mut told = vec![Told::WielderIs(item, 0), Told::SlotsAre(item, 0)];
    told.extend(is_held.then_some(Told::Taken(item)));
    told
}

/// Enter the world again after a minute. Returns what the client is told about
/// the items, and the items and slots in the list of what the character wears.
async fn enter_again(test: &Test) -> (Player, Vec<Told>, Vec<(u32, u32)>) {
    test.server.wait(60);
    let mut player = test.server.log_in("alice").await;
    let received = player.enter(test.ari).await;
    player.pushed();
    let description = received.iter().find_map(|(opcode, payload)| {
        let kind = (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
        (*opcode == GAME_EVENT && payload[8..12] == kind)
            .then(|| read::<LoginPlayerDescription>(&payload[12..]))
    });
    let worn = description.unwrap().inventory_placement.list.into_iter();
    let worn = worn.map(|item| (item.object_id.0, item.location.bits()));
    let objects = received.into_iter().filter(|(opcode, payload)| {
        *opcode == CREATE_OBJECT && payload[3] & 0x80 != 0 // An item's ID
    });
    let objects: Vec<_> = objects.collect();
    (player, told(&objects), worn.collect())
}

#[tokio::test]
async fn a_player_wears_and_holds_things_until_they_put_them_away() {
    let test = Test::new().await;
    let dagger = test.give(DAGGER, 1).await;
    let buckler = test.give(BUCKLER, 1).await;
    let shirt_id = test.give(SHIRT, 1).await;
    let me = test.ari;
    let (right, left) = (ParentLocation::RightHand, ParentLocation::Shield);
    let mut ari = test.play().await;
    for (item, slots, hand) in [
        (dagger, HAND, Some(right.clone())),
        (buckler, SHIELD, Some(left.clone())),
        (shirt_id, shirt(), None),
    ] {
        let told = tell(&mut ari, wear(item, slots)).await;
        assert_eq!(told, worn(item, me, slots, hand));
    }
    drop(ari);

    let (mut ari, objects, list) = enter_again(&test).await;
    let all = [
        (shirt_id, shirt(), None),
        (dagger, HAND, Some(right)),
        (buckler, SHIELD, Some(left)),
    ];
    let expected = all.clone().map(|(id, slots, _)| (id, slots.bits()));
    assert_eq!(list, expected);
    let expected = all.map(|(id, slots, hand)| Told::Worn(id, me, slots.bits(), hand));
    assert_eq!(objects, expected);

    for (item, is_held) in [(dagger, true), (shirt_id, false)] {
        let told = tell(&mut ari, put(item, me, 0)).await;
        let mut expected = taken_off(item, is_held);
        expected.extend([Told::ContainerIs(item, me), Told::Contains(item, me, 0)]);
        assert_eq!(told, expected);
    }
    drop(ari);
    let (_ari, objects, list) = enter_again(&test).await;
    assert_eq!(list, [(buckler, SHIELD.bits())]);
    assert_eq!(objects.len(), 3);
}

/// The client puts what's there away first, and only then asks for this.
#[tokio::test]
async fn only_one_thing_fits_in_a_slot() {
    let test = Test::new().await;
    let [one, other] = [test.give(DAGGER, 1).await, test.give(DAGGER, 1).await];
    let mut ari = test.play().await;
    tell(&mut ari, wear(one, HAND)).await;
    let refused = tell(&mut ari, wear(other, HAND)).await;
    let reason = WeenieError::ConflictingInventoryLocation;
    assert_eq!(refused, [Told::Refused(other, reason)]);
    // The same again is fine.
    assert_eq!(tell(&mut ari, wear(one, HAND)).await.len(), 5);
    tell(&mut ari, put(one, test.ari, 0)).await;
    assert_eq!(tell(&mut ari, wear(other, HAND)).await.len(), 5);
}

#[tokio::test]
async fn items_only_go_where_they_belong() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let dagger = test.give(DAGGER, 1).await;
    let shirt_id = test.give(SHIRT, 1).await;
    let apples = test.give(APPLE, 5).await;
    let theirs = test.give_to("Bo", DAGGER, 1).await;
    let mut ari = test.play().await;
    let before = test.has().await;
    let wrong_slot = WeenieError::InvalidInventoryLocation;
    let not_mine = WeenieError::IllegalInventoryTransaction;
    for (item, slots, reason) in [
        (dagger, EquipMask::empty(), &wrong_slot),
        (dagger, SHIELD, &wrong_slot),
        (dagger, HAND | SHIELD, &wrong_slot),
        (dagger, EquipMask::from_bits_retain(u32::MAX), &wrong_slot),
        (shirt_id, EquipMask::CHEST_UNDERWEAR, &wrong_slot),
        (apples, HAND, &wrong_slot),
        (theirs, HAND, &not_mine),
        (theirs + 1, HAND, &not_mine),
        (bo, HAND, &not_mine),
        (0, HAND, &not_mine),
    ] {
        let told = tell(&mut ari, wear(item, slots)).await;
        assert_eq!(told, [Told::Refused(item, reason.clone())], "{slots:?}");
    }
    // Nothing goes there through a pack that the client makes up.
    for container in 1..5 {
        let told = tell(&mut ari, put(dagger, container, 0)).await;
        assert_eq!(told, [Told::Refused(dagger, WeenieError::BadContain)]);
    }
    assert_eq!(test.has().await, before);
}

/// What's worn weighs as much as before, and can go anywhere from there.
#[tokio::test]
async fn worn_items_can_be_dropped_and_given_away() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let dagger = test.give(DAGGER, 1).await;
    let cap = test.give(CAP, 1).await;
    let mut ari = test.play().await;
    let _bob = test.server.enter("bob", bo).await;
    ari.pushed();
    tell(&mut ari, wear(dagger, HAND)).await;
    tell(&mut ari, wear(cap, EquipMask::HEAD)).await;

    let told = tell(&mut ari, drop_item(dagger)).await;
    let mut expected = taken_off(dagger, true);
    expected.extend([
        Told::Burden(23),
        Told::ContainerIs(dagger, 0),
        Told::Dropped(dagger),
        Told::Lies(dagger, SPAWN),
    ]);
    assert_eq!(told, expected);
    let told = tell(&mut ari, give(bo, cap, 1)).await;
    let mut expected = taken_off(cap, false);
    expected.push(Told::Burden(0));
    assert!(told.starts_with(&expected), "{told:?}");
    assert_eq!(test.has().await, []);

    // From the ground, it can go straight to the hand.
    let told = tell(&mut ari, wear(dagger, HAND)).await;
    let mut expected = vec![Told::Burden(135), Told::Taken(dagger)];
    expected.extend(worn(
        dagger,
        test.ari,
        HAND,
        Some(ParentLocation::RightHand),
    ));
    assert_eq!(told, expected);
}
