//! Integration tests for wearing clothes and holding weapons. The messages are
//! those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    EquipMask, GameEvent, ParentLocation, PropertyString, S2CMessage, Sound, WeaponType,
    WeenieError,
};
use asheron_rs::gameevents::LoginPlayerDescription;
use common::examining::*;
use common::items::*;
use common::*;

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
        let mut expected = taken_off(item, me, is_held);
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
    assert_eq!(tell(&mut ari, wear(one, HAND)).await.len(), 6);
    tell(&mut ari, put(one, test.ari, 0)).await;
    assert_eq!(tell(&mut ari, wear(other, HAND)).await.len(), 6);
}

/// Everyone near sees it in the right hand, as in the captures.
#[tokio::test]
async fn a_weapon_for_two_hands_leaves_none_for_anything_else() {
    let test = Test::new().await;
    let me = test.ari;
    let spadone = test.give(SPADONE, 1).await;
    let mut ari = test.play().await;
    let refused = |item| Told::Refused(item, WeenieError::ConflictingInventoryLocation);
    for (class, slots) in [
        (DAGGER, HAND),
        (BUCKLER, SHIELD),
        (12741, EquipMask::MISSILE_WEAPON), // Training Shortbow
        (12748, EquipMask::WAND),           // Training Wand
    ] {
        let other = test.give(class, 1).await;
        let told = tell(&mut ari, wear(spadone, BOTH_HANDS)).await;
        let right = Some(ParentLocation::RightHand);
        assert_eq!(told, worn(spadone, me, BOTH_HANDS, right));
        assert_eq!(tell(&mut ari, wear(other, slots)).await, [refused(other)]);
        tell(&mut ari, put(spadone, me, 0)).await;
        assert_eq!(tell(&mut ari, wear(other, slots)).await.len(), 6);
        let told = tell(&mut ari, wear(spadone, BOTH_HANDS)).await;
        assert_eq!(told, [refused(spadone)]);
        tell(&mut ari, put(other, me, 0)).await;
    }
}

/// The slot for shields takes a second weapon for one hand, and everyone near sees that in
/// the left hand, as in the captures. What it goes together with is from ACE.
#[tokio::test]
async fn a_second_weapon_goes_into_the_left_hand() {
    let test = Test::new().await;
    let me = test.ari;
    let [right, left] = [test.give(DAGGER, 1).await, test.give(DAGGER, 1).await];
    let mut ari = test.play().await;
    let left_hand = Some(ParentLocation::LeftWeapon);
    let told = tell(&mut ari, wear(left, SHIELD)).await;
    assert_eq!(told, worn(left, me, SHIELD, left_hand.clone()));
    let refused = |item| Told::Refused(item, WeenieError::ConflictingInventoryLocation);
    for (class, slots) in [
        (BUCKLER, SHIELD),
        (SPADONE, BOTH_HANDS),
        (12741, EquipMask::MISSILE_WEAPON), // Training Shortbow
        (315, EquipMask::MISSILE_WEAPON),   // Throwing Dagger
        (12748, EquipMask::WAND),           // Training Wand
    ] {
        // Nobody may move this many things at once.
        test.server.wait(5);
        let other = test.give(class, 1).await;
        assert_eq!(tell(&mut ari, wear(other, slots)).await, [refused(other)]);
        tell(&mut ari, put(left, me, 0)).await;
        assert_eq!(tell(&mut ari, wear(other, slots)).await.len(), 6, "{class}");
        assert_eq!(tell(&mut ari, wear(left, SHIELD)).await, [refused(left)]);
        tell(&mut ari, put(other, me, 0)).await;
        let told = tell(&mut ari, wear(left, SHIELD)).await;
        assert_eq!(told, worn(left, me, SHIELD, left_hand.clone()), "{class}");
    }
    let told = tell(&mut ari, wear(right, HAND)).await;
    assert_eq!(told, worn(right, me, HAND, Some(ParentLocation::RightHand)));
    // From one hand to the other
    assert_eq!(tell(&mut ari, wear(right, SHIELD)).await, [refused(right)]);
    tell(&mut ari, put(left, me, 0)).await;
    let mut expected = worn(right, me, SHIELD, left_hand.clone());
    expected.insert(1, Told::Hears(me, Sound::UnwieldObject));
    assert_eq!(tell(&mut ari, wear(right, SHIELD)).await, expected);
    drop(ari);

    let (_ari, objects, _) = enter_again(&test).await;
    assert!(objects.contains(&Told::Worn(right, me, SHIELD.bits(), left_hand)));
}

/// Both take the abdomen's slot, but only one covers it. Many players in retail
/// captures wore such pairs, and none wore two that cover the same.
#[tokio::test]
async fn clothes_only_conflict_if_they_cover_the_same() {
    let test = Test::new().await;
    let [one, other] = [test.give(SHIRT, 1).await, test.give(SHIRT, 1).await];
    let pants = test.give(PANTS, 1).await;
    let trousers = EquipMask::ABDOMEN_UNDERWEAR
        | EquipMask::UPPER_LEGS_UNDERWEAR
        | EquipMask::LOWER_LEGS_UNDERWEAR;
    let mut ari = test.play().await;
    for (item, slots) in [(one, shirt()), (pants, trousers)] {
        let told = tell(&mut ari, wear(item, slots)).await;
        assert_eq!(told, worn(item, test.ari, slots, None));
    }
    let refused = tell(&mut ari, wear(other, shirt())).await;
    let reason = WeenieError::ConflictingInventoryLocation;
    assert_eq!(refused, [Told::Refused(other, reason)]);
    drop(ari);
    let (_ari, _, list) = enter_again(&test).await;
    assert_eq!(list, [(one, shirt().bits()), (pants, trousers.bits())]);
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
        (shirt_id, SHIELD, &wrong_slot),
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
    let mut expected = taken_off(dagger, test.ari, true);
    expected.extend([
        Told::Burden(23),
        Told::ContainerIs(dagger, 0),
        Told::Dropped(dagger),
        Told::Hears(test.ari, Sound::DropItem),
        Told::Lies(dagger, SPAWN),
    ]);
    assert_eq!(told, expected);
    let told = tell(&mut ari, give(bo, cap, 1)).await;
    let mut expected = taken_off(cap, test.ari, false);
    expected.push(Told::Burden(0));
    assert!(told.starts_with(&expected), "{told:?}");
    assert_eq!(test.has().await, []);

    // From the ground, it can go straight to the hand.
    let told = tell(&mut ari, wear(dagger, HAND)).await;
    let mut expected = vec![
        Told::Burden(135),
        Told::Hears(test.ari, Sound::PickUpItem),
        Told::Taken(dagger),
    ];
    expected.extend(worn(
        dagger,
        test.ari,
        HAND,
        Some(ParentLocation::RightHand),
    ));
    assert_eq!(told, expected);
}

/// What a player is told without asking, about items.
fn hears(player: &mut Player) -> Vec<Told> {
    let about_item = |(opcode, payload): &Received| {
        let id = match *opcode {
            0xF749 => 7, // The parent comes before the item in this one.
            0x2DA => 4,
            CREATE_OBJECT..=0xF74A => 3,
            _ => return false,
        };
        payload[id] & 0x80 != 0
    };
    let received = player.pushed().into_iter().filter(about_item);
    told(&received.collect::<Vec<_>>())
}

#[tokio::test]
async fn others_see_what_a_player_holds() {
    let test = Test::new().await;
    let me = test.ari;
    let [dagger, other] = [test.give(DAGGER, 1).await, test.give(DAGGER, 1).await];
    let shirt_id = test.give(SHIRT, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    hears(&mut bob);
    let in_hand = |item| Told::Worn(item, me, HAND.bits(), Some(ParentLocation::RightHand));

    tell(&mut ari, wear(dagger, HAND)).await;
    assert_eq!(hears(&mut bob), [in_hand(dagger)]);
    // Clothes are only a part of how someone looks.
    tell(&mut ari, wear(shirt_id, shirt())).await;
    assert_eq!(hears(&mut bob), []);
    // Everyone who sees it can examine it, but it stays unknown in a pack.
    let known = examine(&mut bob, dagger).await;
    let expected = Seen::new(&[(VALUE, 40), (BURDEN, 135)], &[]);
    assert_eq!(known, expected.weapon(WeaponType::Dagger, 160));
    for hidden in [shirt_id, other] {
        assert_eq!(examine(&mut bob, hidden).await, Seen::default());
    }

    tell(&mut ari, put(dagger, me, 0)).await;
    tell(&mut ari, wear(other, HAND)).await;
    assert_eq!(
        hears(&mut bob),
        [&put_away(dagger)[..], &[in_hand(other)]].concat()
    );
    assert_eq!(examine(&mut bob, dagger).await, Seen::default());

    // Someone who comes later sees it too, and it leaves with whoever holds it.
    let mut cy = {
        let cy = test.server.add("carol", "Cy").await;
        let mut carol = test.server.log_in("carol").await;
        let received = carol.enter(cy).await;
        let items = received
            .into_iter()
            .filter(|(opcode, payload)| *opcode == CREATE_OBJECT && payload[3] & 0x80 != 0);
        let items: Vec<_> = items.collect();
        assert_eq!(told(&items), [in_hand(other)]);
        carol
    };
    ari.log_off().await;
    test.server.wait(60);
    for player in [&mut bob, &mut cy] {
        assert_eq!(hears(player), []);
        assert_eq!(examine(player, other).await, Seen::default());
    }
}

/// As in the captures. The client plays the sounds by these numbers.
#[test]
fn the_sounds_have_the_numbers_of_the_captures() {
    let sounds = [Sound::WieldObject, Sound::UnwieldObject, Sound::DropItem];
    assert_eq!(sounds.map(|it| it as u32), [0x8C, 0x8D, 0x90]);
}

/// The sounds from others that a player hears.
fn sounds(player: &mut Player) -> Vec<Told> {
    let mut received = player.pushed();
    received.retain(|(opcode, _)| *opcode == S2CMessage::EffectsSoundEvent as u32);
    told(&received)
}

#[tokio::test]
async fn everyone_near_hears_what_a_player_does_with_items() {
    let test = Test::new().await;
    let me = test.ari;
    let dagger = test.give(DAGGER, 1).await;
    let shirt_id = test.give(SHIRT, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    assert_eq!(sounds(&mut bob), []);
    let [on, off, dropped, taken] = [
        Sound::WieldObject,
        Sound::UnwieldObject,
        Sound::DropItem,
        Sound::PickUpItem,
    ]
    .map(|sound| Told::Hears(me, sound));
    for (request, expected) in [
        (wear(dagger, HAND), vec![on.clone()]),
        (put(dagger, me, 0), vec![off.clone()]),
        // Clothes too, even though they're only a part of how someone looks
        (wear(shirt_id, shirt()), vec![on.clone()]),
        (drop_item(shirt_id), vec![off.clone(), dropped.clone()]),
        (drop_item(dagger), vec![dropped]),
        (wear(dagger, HAND), vec![taken, on]),
        (give(bo, dagger, 1), vec![off]),
    ] {
        test.server.wait(1);
        let told = tell(&mut ari, request).await;
        let mut heard = sounds(&mut bob);
        // The gift has its own.
        heard.retain(|it| *it != Told::Hears(bo, Sound::ReceiveItem));
        assert_eq!(heard, expected, "{told:?}");
    }
}

/// The client can't have the same item twice.
#[tokio::test]
async fn an_item_goes_from_a_hand_to_the_ground_or_to_someone_else() {
    let test = Test::new().await;
    let me = test.ari;
    let dagger = test.give(DAGGER, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    hears(&mut bob);
    let in_hand = Told::Worn(dagger, me, HAND.bits(), Some(ParentLocation::RightHand));
    tell(&mut ari, wear(dagger, HAND)).await;
    tell(&mut ari, drop_item(dagger)).await;
    let lies = Told::Appears(dagger, 1, SPAWN);
    assert_eq!(hears(&mut bob), [lies]);
    tell(&mut ari, wear(dagger, HAND)).await;
    assert_eq!(hears(&mut bob), [Told::Vanishes(dagger), in_hand.clone()]);
    tell(&mut ari, drop_item(dagger)).await;
    let lies = Told::Appears(dagger, 1, SPAWN);
    assert_eq!(hears(&mut bob), [&put_away(dagger)[..], &[lies]].concat());
    tell(&mut ari, wear(dagger, HAND)).await;
    hears(&mut bob);

    // Bo hears of the gift before, or along with, that it left Ari's hand.
    tell(&mut ari, give(bo, dagger, 1)).await;
    let told = hears(&mut bob);
    let gift = Told::New(dagger, bo, 1);
    assert_eq!(told.last(), Some(&gift), "{told:?}");
    assert_eq!(tell(&mut bob, wear(dagger, HAND)).await.len(), 6);
    assert_eq!(hears(&mut bob), []);
    let told = hears(&mut ari);
    let theirs = Told::Worn(dagger, bo, HAND.bits(), Some(ParentLocation::RightHand));
    assert_eq!(told.last(), Some(&theirs), "{told:?}");
}

/// Wearing an item changes nothing about looking at it and writing on it.
#[tokio::test]
async fn worn_items_can_be_examined_and_inscribed() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let dagger = test.give(DAGGER, 1).await;
    let cap = test.give(CAP, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    let before = [
        examine(&mut ari, dagger).await,
        examine(&mut ari, cap).await,
    ];
    tell(&mut ari, wear(dagger, HAND)).await;
    tell(&mut ari, wear(cap, EquipMask::HEAD)).await;
    bob.pushed();
    for (item, before) in [dagger, cap].into_iter().zip(before) {
        assert!(before.success);
        assert_eq!(examine(&mut ari, item).await, before);
        assert_eq!(tell(&mut ari, inscribe(item, "Ari's")).await, []);
        // Seeing it doesn't make it Bo's to write on.
        bob.send(inscribe(item, "Bo's")).await;
        let text = [
            (PropertyString::Inscription, "Ari's"),
            (PropertyString::ScribeName, "Ari"),
        ];
        let written = Seen::new(&[], &text);
        let inscribed = Seen {
            flags: before.flags | written.flags,
            strings: written.strings,
            ..before
        };
        assert_eq!(examine(&mut ari, item).await, inscribed);
        let others = if item == dagger {
            inscribed
        } else {
            Seen::default()
        };
        assert_eq!(examine(&mut bob, item).await, others);
    }
}
