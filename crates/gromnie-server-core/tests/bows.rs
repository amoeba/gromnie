//! Integration tests for holding a bow and its arrows. The messages are those that
//! retail servers sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    AmmoType, CombatMode, CombatUse, Command, EquipMask, GameAction, ParentLocation, Placement,
    StanceMode, WeenieError,
};
use asheron_rs::messages::s2c::{
    InventoryPickupEvent, ItemCreateObject, ItemParentEvent, MovementSetObjectMovement,
};
use asheron_rs::types::{MovementData, MovementDataType0};
use common::allegiance::words;
use common::items::*;
use common::*;

const BOW: u32 = 12741;
const ARROW: u32 = 31717;
const CROSSBOW: u32 = 12749;
const QUARREL: u32 = 31716;
const ATLATL: u32 = 12746;
const DART: u32 = 31715;
const THROWING_DAGGER: u32 = 315;
const BOW_SLOT: EquipMask = EquipMask::MISSILE_WEAPON;
const ARROW_SLOT: EquipMask = EquipMask::AMMUNITION;

const MOTION: u32 = 0xF74C;
const PARENT: u32 = 0xF749;
const PICKUP: u32 = 0xF74A;

fn change_mode(mode: CombatMode) -> Vec<u8> {
    let kind = GameAction::CombatChangeCombatMode as u32;
    game_action(kind, &words(&[mode.bits()]))
}

/// Say that the client has loaded the world.
fn loaded() -> Vec<u8> {
    let kind = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(kind, &[])
}

/// What a client is shown of someone with a bow.
#[derive(Debug, PartialEq)]
enum Shown {
    /// The stance, and what they do, how fast
    Moves(StanceMode, Option<(Command, f32)>),
    /// An item is in their hand.
    Holds(u32, ParentLocation, Placement),
    /// An item isn't in the world anymore.
    Gone(u32),
}

fn shown(received: &[Received], who: u32) -> Vec<Shown> {
    let one = |(opcode, payload): &Received| match *opcode {
        MOTION => {
            let motion: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(MovementDataType0 { stance, state, .. }) = motion.movement_data
            else {
                panic!("{motion:?}");
            };
            let forward = state.forward_command.zip(state.forward_speed);
            (motion.object_id.0 == who).then_some(Shown::Moves(stance, forward))
        }
        PARENT => {
            let held: ItemParentEvent = read(payload);
            assert_eq!(held.parent_id.0, who);
            Some(Shown::Holds(held.child_id.0, held.location, held.placement))
        }
        CREATE_OBJECT => {
            let item: ItemCreateObject = read(payload);
            let physics = item.physics_description;
            let frame = physics.animation_frame?;
            (physics.parent_id?.0 == who).then(|| {
                let placement = Placement::try_from(frame).unwrap();
                Shown::Holds(
                    item.object_id.0,
                    physics.parent_location.unwrap(),
                    placement,
                )
            })
        }
        PICKUP => Some(Shown::Gone(
            read::<InventoryPickupEvent>(payload).object_id.0,
        )),
        _ => None,
    };
    received.iter().filter_map(one).collect()
}

fn nocked(arrows: u32) -> Shown {
    let location = ParentLocation::RightHand;
    Shown::Holds(arrows, location, Placement::RightHandCombat)
}

fn stands(stance: StanceMode) -> Shown {
    Shown::Moves(stance, None)
}

/// Let time pass in steps of a tenth of a second. Returns what each of them is shown of
/// `who`.
fn pass(test: &Test, seconds: f64, players: [&mut Player; 2], who: u32) -> [Vec<Shown>; 2] {
    let mut all = [Vec::new(), Vec::new()];
    let mut players = players;
    for _ in 0..(seconds * 10.0).round() as u32 {
        test.server.wait_millis(100);
        test.server.world.expire(test.server.now());
        for (all, player) in all.iter_mut().zip(&mut players) {
            all.extend(shown(&player.pushed(), who));
        }
    }
    all
}

struct Archer {
    test: Test,
    ari: Player,
    bo: Player,
    bow: u32,
    arrows: u32,
    apple: u32,
}

/// Ari, who holds a bow and has arrows ready, and Bo, who sees them.
async fn archer() -> Archer {
    let test = Test::new().await;
    let bow = test.give(BOW, 1).await;
    let arrows = test.give(ARROW, 250).await;
    let apple = test.give(APPLE, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let mut bo = test.server.enter("bob", bo).await;
    bo.send(loaded()).await;
    tell(&mut ari, wear(bow, BOW_SLOT)).await;
    tell(&mut ari, wear(arrows, ARROW_SLOT)).await;
    bo.pushed();
    Archer {
        test,
        ari,
        bo,
        bow,
        arrows,
        apple,
    }
}

#[tokio::test]
async fn a_bow_is_in_the_left_hand_and_arrows_are_in_no_hand() {
    let test = Test::new().await;
    let bow = test.give(BOW, 1).await;
    let arrows = test.give(ARROW, 250).await;
    let me = test.ari;
    let mut ari = test.play().await;

    let received = ari.send(wear(bow, BOW_SLOT)).await;
    let left = ParentLocation::LeftHand;
    let expected = worn(bow, me, BOW_SLOT, Some(left.clone()));
    assert_eq!(told(&received), expected);
    let held = Shown::Holds(bow, left, Placement::LeftHand);
    assert_eq!(shown(&received, me), [held]);
    let told = tell(&mut ari, wear(arrows, ARROW_SLOT)).await;
    assert_eq!(told, worn(arrows, me, ARROW_SLOT, None));

    let told = tell(&mut ari, put(arrows, me, 0)).await;
    assert_eq!(told[..3], taken_off(arrows, me, false));
    assert_eq!(told[3], Told::ContainerIs(arrows, me));
}

/// Those who held an atlatl in the captures had it in the right hand, as well as the dart.
#[tokio::test]
async fn everyone_sees_how_a_crossbow_and_an_atlatl_are_held() {
    let left = (ParentLocation::LeftHand, Placement::LeftHand);
    let right = (ParentLocation::RightHand, Placement::RightHandCombat);
    for (weapon, ammunition, (hand, placement), stance) in [
        (CROSSBOW, QUARREL, left, StanceMode::CrossbowCombat),
        (ATLATL, DART, right, StanceMode::AtlatlCombat),
    ] {
        let test = Test::new().await;
        let me = test.ari;
        let weapon = test.give(weapon, 1).await;
        let arrows = test.give(ARROW, 5).await;
        let ammunition = test.give(ammunition, 5).await;
        let bo = test.server.add("bob", "Bo").await;
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        let mut bo = test.server.enter("bob", bo).await;
        bo.send(loaded()).await;
        let holds = [Shown::Holds(weapon, hand, placement)];
        let received = ari.send(wear(weapon, BOW_SLOT)).await;
        assert_eq!(shown(&received, me), holds);
        assert_eq!(shown(&bo.pushed(), me), holds);

        // Arrows don't fit.
        ari.send(wear(arrows, ARROW_SLOT)).await;
        let received = ari.send(change_mode(CombatMode::MISSLE)).await;
        assert_eq!(shown(&received, me), [stands(StanceMode::NonCombat)]);
        ari.send(put(arrows, me, 0)).await;
        ari.send(wear(ammunition, ARROW_SLOT)).await;
        let received = ari.send(change_mode(CombatMode::MISSLE)).await;
        assert_eq!(shown(&received, me), [stands(stance)]);
        bo.pushed();
        for shown in pass(&test, 2.0, [&mut ari, &mut bo], me) {
            assert_eq!(shown.last(), Some(&nocked(ammunition)));
        }
    }
}

/// Those who held something to throw in the captures had the whole stack in the right hand,
/// some of them with a shield.
#[tokio::test]
async fn daggers_to_throw_leave_a_hand_for_a_shield() {
    let test = Test::new().await;
    let me = test.ari;
    let daggers = test.give(THROWING_DAGGER, 20).await;
    let shield = test.give(BUCKLER, 1).await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    let received = ari.send(wear(daggers, BOW_SLOT)).await;
    assert_eq!(shown(&received, me), [nocked(daggers)]);
    let received = ari.send(wear(shield, SHIELD)).await;
    let held = Shown::Holds(shield, ParentLocation::Shield, Placement::Shield);
    assert_eq!(shown(&received, me), [held]);
    let refused = Told::Refused(dagger, WeenieError::ConflictingInventoryLocation);
    assert_eq!(tell(&mut ari, wear(dagger, HAND)).await, [refused]);
    // In the other order too
    tell(&mut ari, put(daggers, me, 0)).await;
    let received = ari.send(wear(daggers, BOW_SLOT)).await;
    assert_eq!(shown(&received, me), [nocked(daggers)]);
}

/// The client looks for arrows that go with the bow.
#[tokio::test]
async fn the_client_hears_what_a_bow_shoots() {
    let test = Test::new().await;
    test.give(BOW, 1).await;
    test.give(ARROW, 250).await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let created = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let created = created.map(|(_, payload)| read::<ItemCreateObject>(payload).weenie_description);
    let created: Vec<_> = created.filter(|it| it.ammunition_type.is_some()).collect();
    let [bow, arrows] = &created[..] else {
        panic!("{created:?}");
    };
    // The flags, without the one for hooks in houses
    assert_eq!((bow.header, arrows.header), (0x0021_4318, 0x0021_7318));
    assert_eq!(bow.ammunition_type, Some(AmmoType::ARROW));
    assert_eq!(arrows.ammunition_type, Some(AmmoType::ARROW));
    assert_eq!(bow.combat_use, Some(CombatUse::Missile));
    assert_eq!(arrows.combat_use, Some(CombatUse::Ammo));
    assert_eq!((bow.value, bow.burden), (Some(25), Some(100)));
    assert_eq!((arrows.value, arrows.burden), (Some(250), Some(1750)));
}

#[tokio::test]
async fn an_archer_nocks_an_arrow_and_puts_it_away() {
    let Archer {
        test,
        mut ari,
        mut bo,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    let received = ari.send(change_mode(CombatMode::MISSLE)).await;
    assert_eq!(shown(&received, me), [stands(StanceMode::BowCombat)]);
    assert_eq!(shown(&bo.pushed(), me), [stands(StanceMode::BowCombat)]);

    let all = pass(&test, 0.4, [&mut ari, &mut bo], me);
    assert_eq!(all, [[], []], "they still raise the bow");
    let reloads = |shown: &Shown| match shown {
        Shown::Moves(StanceMode::BowCombat, Some((Command::Reload, speed))) => *speed,
        other => panic!("{other:?}"),
    };
    for shown in pass(&test, 1.0, [&mut ari, &mut bo], me) {
        let [reload, rest @ ..] = &shown[..] else {
            panic!("nothing happens");
        };
        // With quickness 10, and the bow's time of 40
        assert!((reloads(reload) - 0.811).abs() < 0.001);
        assert_eq!(rest, [stands(StanceMode::BowCombat), nocked(arrows)]);
    }
    // Asking again changes nothing.
    let received = ari.send(change_mode(CombatMode::MISSLE)).await;
    assert_eq!(shown(&received, me), [stands(StanceMode::BowCombat)]);
    let all = pass(&test, 3.0, [&mut ari, &mut bo], me);
    assert_eq!(all, [[], []]);

    let received = ari.send(change_mode(CombatMode::NON_COMBAT)).await;
    let expected = [stands(StanceMode::NonCombat), Shown::Gone(arrows)];
    assert_eq!(shown(&received, me), expected);
    assert_eq!(shown(&bo.pushed(), me), expected);
}

#[tokio::test]
async fn someone_who_comes_later_sees_the_arrow() {
    let Archer {
        test,
        mut ari,
        mut bo,
        bow,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let cy = test.server.add("cy", "Cy").await;
    let mut late = test.server.log_in("cy").await;
    let mut received = late.enter(cy).await;
    received.extend(late.send(loaded()).await);
    let shown = shown(&received, me);
    let held = Shown::Holds(bow, ParentLocation::LeftHand, Placement::LeftHand);
    assert!(shown.contains(&held), "{shown:?}");
    assert!(shown.contains(&nocked(arrows)), "{shown:?}");
}

/// As in ACE.
#[tokio::test]
async fn nobody_shoots_without_arrows() {
    let Archer {
        test,
        mut ari,
        mut bo,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    // Away with them in the middle of it
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let mut received = ari.send(put(arrows, me, 0)).await;
    received.extend(ari.pushed());
    let expected = [stands(StanceMode::NonCombat), Shown::Gone(arrows)];
    assert_eq!(shown(&received, me), expected);
    ari.wake().await;
    assert_eq!(pass(&test, 1.5, [&mut ari, &mut bo], me)[0], []);

    let received = ari.send(change_mode(CombatMode::MISSLE)).await;
    assert_eq!(shown(&received, me), [stands(StanceMode::NonCombat)]);
    let texts: Vec<_> = received
        .iter()
        .filter(|(opcode, _)| *opcode == GAME_EVENT)
        .cloned()
        .collect();
    let text = "You are out of ammunition!".to_string();
    assert_eq!(told(&texts), [Told::Status(text)]);
}

/// As in the captures: they get an arrow ready before the bow is in their hand.
#[tokio::test]
async fn fighters_can_take_a_bow() {
    let Archer {
        test,
        mut ari,
        mut bo,
        bow,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let mut received = ari.send(put(bow, me, 0)).await;
    received.extend(ari.pushed());
    let shows = shown(&received, me);
    assert!(shows.contains(&stands(StanceMode::HandCombat)), "{shows:?}");
    assert!(shows.contains(&Shown::Gone(arrows)), "{shows:?}");
    test.server.wait_millis(1112);
    assert_eq!(told(&ari.woken().await), []);
    test.server.wait_millis(2); // The clock isn't exact.
    assert!(told(&ari.woken().await).contains(&Told::Contains(bow, me, 0)));
    bo.pushed();

    let mut received = ari.send(wear(bow, EquipMask::MISSILE_WEAPON)).await;
    received.extend(ari.pushed());
    let shows = shown(&received, me);
    assert_eq!(shows, [stands(StanceMode::BowCombat)]);
    // In steps of 10 ms
    let mut sees = Vec::new();
    for step in 1..=300 {
        test.server.wait_millis(10);
        test.server.world.expire(test.server.now());
        ari.woken().await;
        ari.pushed();
        let new = shown(&bo.pushed(), me).into_iter();
        sees.extend(new.map(|it| (step, it)));
    }
    let reload = Some(Command::Reload);
    let commands = |it: &Shown| match it {
        Shown::Moves(StanceMode::BowCombat, forward) => forward.as_ref().map(|it| it.0.clone()),
        _ => None,
    };
    let reloads = sees.iter().find(|(_, it)| commands(it) == reload);
    // From bare hands to the peaceful stance, and from there to the one for bows
    assert_eq!(reloads.unwrap().0, 112);
    let find = |wanted: &Shown| sees.iter().find(|(_, it)| it == wanted).unwrap().0;
    let is_ready = find(&nocked(arrows));
    assert!(is_ready > 112, "{sees:?}");
    let left = Shown::Holds(bow, ParentLocation::LeftHand, Placement::LeftHand);
    let takes = find(&left) - is_ready;
    assert!((73..=75).contains(&takes), "{sees:?}");
}

/// Taking some of the arrows doesn't change what's in the hand.
#[tokio::test]
async fn an_archer_can_put_some_arrows_away() {
    let Archer {
        test,
        mut ari,
        mut bo,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let received = ari.send(split(arrows, me, 0, 50)).await;
    assert_eq!(shown(&received, me), []);
    assert_eq!(shown(&bo.pushed(), me), []);
    let worn = 2; // The container of what's worn
    assert!(test.has().await.contains(&(arrows, 200, worn)));
}

/// The client would let them vanish from the ground if it heard that later.
#[tokio::test]
async fn arrows_leave_the_hand_before_they_lie_on_the_ground() {
    let Archer {
        test,
        mut ari,
        mut bo,
        arrows,
        ..
    } = archer().await;
    let me = test.ari;
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let mut received = ari.send(drop_item(arrows)).await;
    received.extend(ari.pushed());
    // Without how they stand, and the mode that the client is in
    received.retain(|(opcode, _)| ![MOTION, 0x02CD].contains(opcode));
    let told = told(&received);
    let place = |is: fn(&Told) -> bool| told.iter().rposition(is).unwrap();
    let taken = place(|it| matches!(it, Told::Taken(_)));
    assert!(taken < place(|it| matches!(it, Told::Lies(..))), "{told:?}");
}

/// Whoever eats lowers the bow.
#[tokio::test]
async fn an_archer_reloads_after_a_meal() {
    let Archer {
        test,
        mut ari,
        mut bo,
        arrows,
        apple,
        ..
    } = archer().await;
    let me = test.ari;
    ari.send(change_mode(CombatMode::MISSLE)).await;
    pass(&test, 1.5, [&mut ari, &mut bo], me);
    let apple = action(GameAction::InventoryUseEvent, &[apple]);
    let received = ari.send(apple).await;
    assert!(shown(&received, me).contains(&Shown::Gone(arrows)));
    assert!(shown(&bo.pushed(), me).contains(&Shown::Gone(arrows)));
    ari.wake().await; // They start to eat.
    ari.wake().await; // They're done.
    ari.wake().await; // They raise the bow again.
    assert_eq!(
        shown(&bo.pushed(), me).last(),
        Some(&stands(StanceMode::BowCombat))
    );
    for shown in pass(&test, 1.5, [&mut ari, &mut bo], me) {
        assert_eq!(shown.last(), Some(&nocked(arrows)));
    }
}

#[tokio::test]
async fn a_bow_leaves_no_hand_for_anything_else() {
    let test = Test::new().await;
    let me = test.ari;
    let bow = test.give(BOW, 1).await;
    let arrows = test.give(ARROW, 10).await;
    let others = [(DAGGER, HAND), (BUCKLER, SHIELD)];
    let mut ari = test.play().await;
    tell(&mut ari, wear(arrows, ARROW_SLOT)).await;
    for (class, slots) in others {
        let other = test.give(class, 1).await;
        let refused = |item| Told::Refused(item, WeenieError::ConflictingInventoryLocation);
        tell(&mut ari, wear(bow, BOW_SLOT)).await;
        let told = tell(&mut ari, wear(other, slots)).await;
        assert_eq!(told, [refused(other)]);
        tell(&mut ari, put(bow, me, 0)).await;
        // Arrows aren't in the way.
        assert_eq!(tell(&mut ari, wear(other, slots)).await.len(), 6);
        let told = tell(&mut ari, wear(bow, BOW_SLOT)).await;
        assert_eq!(told, [refused(bow)]);
        tell(&mut ari, put(other, me, 0)).await;
    }
}
