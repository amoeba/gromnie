//! Integration tests for the hooks in and at houses: hanging items up, taking them off,
//! and who may. What isn't said to be ACE's is from the retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    CombatMode, Command, GameAction, GameEvent, HookType, ObjectDescriptionFlag, PhysicsState,
    PropertyBool, PropertyInt, PropertyString, S2CMessage, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::{
    ItemCreateObject, ItemUpdateObject, MovementSetObjectMovement, QualitiesUpdateBool,
};
use asheron_rs::types::{MovementData, ObjDesc};
use common::allegiance::{events, texts, word, words};
use common::houses::*;
use common::items::read;
use common::*;
use gromnie_server_core::fixtures::temporary;
use gromnie_server_core::looks::clothing::{Clothing, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::monsters::MonsterRecord;
use gromnie_server_core::store::Store;

const PUT: u32 = GameAction::InventoryPutItemInContainer as u32;
const SPLIT: u32 = GameAction::InventoryStackableSplitToContainer as u32;
const CONTENTS: u32 = GameEvent::ItemOnViewContents as u32;
const CONTAINS: u32 = GameEvent::ItemServerSaysContainId as u32;
const FAILED: u32 = GameEvent::CharacterServerSaysAttemptFailed as u32;
const STATE: u32 = S2CMessage::ItemSetState as u32;
const UPDATE: u32 = S2CMessage::ItemUpdateObject as u32;
const BOOL: u32 = S2CMessage::QualitiesUpdateBool as u32;
const SHOW_HOOKS: u32 = GameAction::HouseSetHooksVisibility as u32;

/// In the cottage in the north: a place near its hooks.
const INSIDE: (u32, [f32; 3]) = (0xB2B3_010B, [80.0, 157.0, 116.005]);
const WALL: u32 = 0x7B2B_301A;
const FLOOR: u32 = 0x7B2B_301B;
const CEILING: u32 = 0x7B2B_30D5;
const YARD: u32 = 0x7B2B_30EA;

const DAGGER: u32 = 314;
const BUCKLER: u32 = 44;
const HEALING: u32 = 377;
const APPLE: u32 = 258;
/// Attuned
const LETTER: u32 = 30492;
const CAP: u32 = 118;
const HELM: u32 = 33607;

async fn go_in(visitor: &mut Visitor, settlement: &Settlement) -> Vec<Received> {
    let mut received = visitor.pushed();
    received.extend(visitor.walk(settlement, INSIDE.0, INSIDE.1).await);
    received.extend(settle(visitor, settlement).await);
    received
}

/// Wait until everything has come into sight.
async fn settle(visitor: &mut Visitor, settlement: &Settlement) -> Vec<Received> {
    let mut received = visitor.pushed();
    settlement.server.wait(1);
    settlement.server.world.expire(settlement.server.now());
    received.extend(visitor.pushed());
    for _ in 0..12 {
        received.extend(visitor.player.wake().await);
    }
    received
}

/// Use a hook. Returns what the client is told is on it.
async fn open(visitor: &mut Visitor, settlement: &Settlement, hook: u32) -> Option<Vec<u32>> {
    settlement.server.wait(1);
    let received = visitor.act(USE, &[hook]).await;
    let lists = events(&received, CONTENTS);
    let list = lists.iter().find(|it| word(it, 0) == hook)?;
    let count = word(list, 4) as usize;
    Some((0..count).map(|i| word(list, 8 + 8 * i)).collect())
}

/// Move something to a hook or from it, and wait until the character has reached for that.
async fn put(visitor: &mut Visitor, settlement: &Settlement, item: u32, to: u32) -> Vec<Received> {
    settlement.server.wait(1);
    let received = visitor.act(PUT, &[item, to, 0]).await;
    reach(visitor, received).await
}

async fn reach(visitor: &mut Visitor, mut received: Vec<Received>) -> Vec<Received> {
    for _ in 0..5 {
        let is_done =
            |it: &Vec<Received>| !events(it, CONTAINS).is_empty() || !events(it, FAILED).is_empty();
        if is_done(&received) {
            break;
        }
        received.extend(visitor.player.wake().await);
    }
    received
}

/// What a character's hands do, with nothing for standing.
fn motions(received: &[Received], id: u32) -> Vec<Option<Command>> {
    let motions = all(received, S2CMessage::MovementSetObjectMovement as u32);
    let motions = motions.iter().filter(|it| word(it, 0) == id);
    let commands = motions.map(|it| {
        let event: MovementSetObjectMovement = read(it);
        let MovementData::Type0(data) = event.movement_data else {
            panic!("not a motion: {event:?}");
        };
        data.state.forward_command
    });
    commands.collect()
}

/// Use an empty hook, and put this on it.
async fn hang(
    visitor: &mut Visitor,
    settlement: &Settlement,
    item: u32,
    hook: u32,
) -> Vec<Received> {
    assert_eq!(open(visitor, settlement, hook).await, Some(vec![]));
    put(visitor, settlement, item, hook).await
}

fn failures(received: &[Received]) -> Vec<u32> {
    let failures = events(received, FAILED);
    failures.iter().map(|it| word(it, 4)).collect()
}

/// How the hook looks now, if the client was told about that.
fn update(received: &[Received], hook: u32) -> Option<ItemUpdateObject> {
    let updates = all(received, UPDATE);
    let last = updates.iter().rfind(|it| word(it, 0) == hook)?;
    Some(read(last))
}

fn name_of(received: &[Received], hook: u32) -> Option<String> {
    Some(update(received, hook)?.weenie_desc.name)
}

fn hooks(received: &[Received]) -> Vec<ItemCreateObject> {
    let objects = all(received, CREATE_OBJECT);
    let objects = objects.iter().map(|it| read::<ItemCreateObject>(it));
    let is_hook = |it: &ItemCreateObject| it.weenie_description.hook_type.is_some();
    objects.filter(is_hook).collect()
}

/// Which hooks the client was told to hide or to show.
fn turned(received: &[Received], is_hidden: bool) -> Vec<u32> {
    let mut state = PhysicsState::ETHEREAL | PhysicsState::IGNORE_COLLISION;
    state.set(PhysicsState::NO_DRAW, is_hidden);
    let states = all(received, STATE);
    let states = states.iter().filter(|it| word(it, 4) == state.bits());
    let states: Vec<u32> = states.map(|it| word(it, 0)).collect();
    let flags = all(received, BOOL);
    let flags = flags.iter().map(|it| read::<QualitiesUpdateBool>(it));
    let flags = flags.filter(|it| it.key == PropertyBool::UiHidden && it.value == is_hidden);
    let flags: Vec<u32> = flags.map(|it| it.object_id.0).collect();
    // One can also be about a hook that something was taken off.
    assert!(flags.iter().all(|id| states.contains(id)));
    flags
}

async fn show_hooks(visitor: &mut Visitor, settlement: &Settlement, on: bool) -> Vec<Received> {
    settlement.server.wait(1);
    visitor.act(SHOW_HOOKS, &[on.into()]).await
}

async fn stored(settlement: &Settlement, owner: u32) -> Vec<(u32, u32)> {
    let items = settlement.store.list_items(owner).await.unwrap();
    items.iter().map(|it| (it.class, it.amount)).collect()
}

#[tokio::test]
async fn every_cottage_has_50_hooks() {
    let settlement = Settlement::with_hooks();
    let id = settlement.add("Bo", "Bo", 20, ROAD).await;
    let (mut bo, mut received) = settlement.enter("Bo", id).await;
    received.extend(settle(&mut bo, &settlement).await);
    let hooks = hooks(&received);
    let count = |kind| {
        let hooks = hooks.iter();
        let kinds = hooks.filter(|it| it.weenie_description.hook_type == Some(kind));
        kinds.count()
    };
    let kinds = [
        HookType::WALL,
        HookType::FLOOR,
        HookType::CEILING,
        HookType::YARD,
    ];
    assert_eq!(kinds.map(count), [232, 120, 32, 16]);
}

#[tokio::test]
async fn an_owner_hangs_something_up_and_takes_it_off() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    let mut bo = settlement.visitor("Bo", ROAD).await;
    settle(&mut bo, &settlement).await;
    go_in(&mut ari, &settlement).await;

    let received = hang(&mut ari, &settlement, dagger, WALL).await;
    let contains = words(&[dagger, WALL, 0, 0]);
    assert_eq!(events(&received, CONTAINS), [contains]);
    assert_eq!(stored(&settlement, ari.id).await, []);
    assert_eq!(stored(&settlement, WALL).await, [(DAGGER, 1)]);
    // Everyone sees it.
    for received in [received, settle(&mut bo, &settlement).await] {
        let mut states = all(&received, STATE);
        states.retain(|it| word(it, 0) == WALL);
        let solid = PhysicsState::IGNORE_COLLISION.bits();
        assert_eq!(
            states
                .iter()
                .map(|it| (word(it, 0), word(it, 4)))
                .collect::<Vec<_>>(),
            [(WALL, solid)]
        );
        assert_eq!(name_of(&received, WALL).as_deref(), Some("Dagger"));
    }
    // Using it again closes it.
    assert_eq!(open(&mut ari, &settlement, WALL).await, None);
    assert_eq!(open(&mut ari, &settlement, WALL).await, Some(vec![dagger]));

    let own = ari.id;
    let received = put(&mut ari, &settlement, dagger, own).await;
    let contains = words(&[dagger, own, 0, 0]);
    assert_eq!(events(&received, CONTAINS), [contains]);
    assert_eq!(stored(&settlement, own).await, [(DAGGER, 1)]);
    assert_eq!(stored(&settlement, WALL).await, []);
    for received in [received, settle(&mut bo, &settlement).await] {
        let hook = update(&received, WALL).unwrap();
        assert_eq!(hook.weenie_desc.name, "Wall Hook");
        let state = PhysicsState::ETHEREAL | PhysicsState::IGNORE_COLLISION;
        assert_eq!(hook.physics_desc.state, state);
    }
}

/// What the client's data files have about the cap by itself, instead of on someone's head:
/// a texture, a model, and the palettes of its color.
fn cap() -> Tables {
    let changes = Changes {
        textures: vec![(0, 0x0500_0CA3, 0x0500_0EC9)],
        parts: vec![(0, 0x0100_0481)],
    };
    let dye = Dye {
        palettes: vec![0x0400_05AF, 0x0400_05AE, 0x0400_05B4, 0x0400_05B0],
        ranges: vec![(250, 6)],
    };
    let cap = Clothing {
        fits: [(0x0200_00D3, changes)].into(),
        colors: [(18, vec![dye])].into(),
    };
    Tables {
        clothing: [(0x1000_0009, cap)].into(),
        ..Tables::default()
    }
}

/// The palettes, textures and models of what's on a hook.
fn colors(desc: &ObjDesc) -> (Option<u32>, Vec<u32>, usize, usize) {
    let palettes = desc.subpalettes.iter().map(|it| it.palette.0);
    let palette = desc.palette.as_ref().map(|it| it.0);
    (
        palette,
        palettes.collect(),
        desc.tm_changes.len(),
        desc.ap_changes.len(),
    )
}

#[tokio::test]
async fn clothes_hang_there_in_their_colors() {
    let settlement = Settlement::with_hooks();
    settlement.store.inner.set_look_tables(cap()).unwrap();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(CAP, 1), (CAP, 1)]).await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    settle(&mut bo, &settlement).await;
    go_in(&mut ari, &settlement).await;

    let received = hang(&mut ari, &settlement, items[0], WALL).await;
    let cap = (Some(0x7E), vec![0x5AE], 1, 1);
    for received in [received, settle(&mut bo, &settlement).await] {
        let hook = update(&received, WALL).unwrap();
        assert_eq!(hook.weenie_desc.name, "Cloth Cap");
        assert_eq!(colors(&hook.object_desc), cap);
    }
    // Without it, the hook looks as before.
    let own = ari.id;
    let received = put(&mut ari, &settlement, items[0], own).await;
    let hook = update(&received, WALL).unwrap();
    assert_eq!(colors(&hook.object_desc), (None, vec![], 0, 0));

    // It also has them after a restart.
    open(&mut ari, &settlement, WALL).await; // Close it
    hang(&mut ari, &settlement, items[1], WALL).await;
    let settlement = settlement.restarted();
    let id = settlement.add("Cy", "Cy", 20, ROAD).await;
    let (mut cy, mut received) = settlement.enter("Cy", id).await;
    received.extend(settle(&mut cy, &settlement).await);
    let hook = shown(&received, WALL);
    assert_eq!(hook.weenie_description.name, "Cloth Cap");
    assert_eq!(colors(&hook.object_description), cap);
}

#[tokio::test]
async fn nothing_moves_if_the_store_cannot_tell_how_it_looks() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let cap = settlement.give("Ari", &[(CAP, 1)]).await[0];
    go_in(&mut ari, &settlement).await;
    let failing = &settlement.store.failing_clothing;
    failing.store(true, Ordering::Relaxed);
    let received = hang(&mut ari, &settlement, cap, WALL).await;
    let cancelled = WeenieError::ActionCancelled as u32;
    assert_eq!(failures(&received), [cancelled]);
    assert_eq!(stored(&settlement, WALL).await, []);
    failing.store(false, Ordering::Relaxed);
    let received = put(&mut ari, &settlement, cap, WALL).await;
    // Nobody imported any looks.
    let hook = update(&received, WALL).unwrap();
    assert_eq!(colors(&hook.object_desc), (None, vec![], 0, 0));
}

/// The times are medians of 536 times in the captures.
#[tokio::test]
async fn characters_reach_for_hooks_first() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let give = [(DAGGER, 1), (HEALING, 1)];
    let items = settlement.give("Ari", &give).await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    settle(&mut bo, &settlement).await;
    go_in(&mut ari, &settlement).await;
    let own = ari.id;
    for (item, hook, motion, time) in [
        (items[0], WALL, Command::Pickup20, 0.7),
        (items[1], FLOOR, Command::Pickup, 0.77),
    ] {
        for to in [hook, own] {
            if to == hook {
                assert_eq!(open(&mut ari, &settlement, hook).await, Some(vec![]));
            }
            settle(&mut ari, &settlement).await;
            settle(&mut bo, &settlement).await;
            let received = ari.act(PUT, &[item, to, 0]).await;
            assert_eq!(motions(&received, own), [Some(motion.clone())]);
            assert_eq!(events(&received, CONTAINS), [[0; 0]; 0]);
            assert_eq!(motions(&bo.pushed(), own), [Some(motion.clone())]);
            let left = ari.player.conn.wakes_in().unwrap().as_secs_f64();
            assert!((left - time).abs() < 0.002, "{left}");

            // Nothing else moves until then.
            let received = ari.act(PUT, &[items[1], own, 0]).await;
            let busy = [WeenieError::YoureTooBusy as u32];
            assert_eq!(failures(&received), busy);

            let received = reach(&mut ari, Vec::new()).await;
            assert_eq!(motions(&received, own), [None]);
            assert_eq!(events(&received, CONTAINS), [words(&[item, to, 0, 0])]);
            assert_eq!(motions(&bo.pushed(), own), [None]);
        }
    }
}

#[tokio::test]
async fn characters_go_on_reaching_when_they_get_ready_to_fight() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    go_in(&mut ari, &settlement).await;
    open(&mut ari, &settlement, WALL).await;
    settlement.server.wait(1);
    ari.act(PUT, &[dagger, WALL, 0]).await;
    let mode = GameAction::CombatChangeCombatMode as u32;
    let received = ari.act(mode, &[CombatMode::MELEE.bits()]).await;
    assert_eq!(motions(&received, ari.id), [Some(Command::Pickup20)]);
    let received = reach(&mut ari, Vec::new()).await;
    assert_eq!(motions(&received, ari.id), [None]);
    assert_eq!(stored(&settlement, WALL).await, [(DAGGER, 1)]);
}

#[tokio::test]
async fn the_dead_do_not_finish_reaching() {
    // Whether the client hears about the death before the time is up
    for hears in [true, false] {
        let [x, y, z] = INSIDE.1;
        let monster = MonsterRecord {
            cell: INSIDE.0,
            x: x + 1.0,
            y,
            z,
            ..killer()
        };
        let settlement = Settlement::with(|store| {
            store
                .with_fixtures(temporary())
                .with_monsters(vec![monster])
        });
        let mut ari = settlement.owner("Ari").await;
        let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
        ari.act(LOADED, &[]).await;
        ari.walk(&settlement, INSIDE.0, INSIDE.1).await;
        assert_eq!(open(&mut ari, &settlement, WALL).await, Some(vec![]));
        let mut received = ari.act(PUT, &[dagger, WALL, 0]).await;
        assert_eq!(motions(&received, ari.id), [Some(Command::Pickup20)]);
        for _ in 0..10 {
            settlement.server.wait(1);
            settlement.server.world.expire(settlement.server.now());
            if hears {
                received.extend(ari.pushed());
            }
        }
        for _ in 0..5 {
            received.extend(ari.player.woken().await);
        }
        let died = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
        assert_eq!(events(&received, died).len(), 1);
        let cancelled = [WeenieError::ActionCancelled as u32];
        assert_eq!(failures(&received), cancelled, "{hears}");
        // They leave it in their corpse.
        let contains = events(&received, CONTAINS);
        assert!(contains.iter().all(|it| word(it, 4) != WALL), "{hears}");
        assert_eq!(stored(&settlement, WALL).await, []);
    }
}

#[tokio::test]
async fn nothing_moves_if_the_character_leaves_first() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    go_in(&mut ari, &settlement).await;
    open(&mut ari, &settlement, WALL).await;
    settlement.server.wait(1);
    ari.act(PUT, &[dagger, WALL, 0]).await;
    // Too far away from the hook
    ari.walk(&settlement, INSIDE.0, [80.0, 140.0, 116.005])
        .await;
    let received = reach(&mut ari, Vec::new()).await;
    let too_far = [WeenieError::YouHaveMovedTooFar as u32];
    assert_eq!(failures(&received), too_far);
    assert_eq!(stored(&settlement, WALL).await, []);

    go_in(&mut ari, &settlement).await;
    settlement.server.wait(1);
    ari.act(PUT, &[dagger, WALL, 0]).await;
    ari.player.log_off().await;
    assert_eq!(stored(&settlement, WALL).await, []);
    assert_eq!(stored(&settlement, ari.id).await, [(DAGGER, 1)]);
}

#[tokio::test]
async fn what_hangs_there_is_still_there_after_a_restart() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(BUCKLER, 1), (HEALING, 3)]).await;
    go_in(&mut ari, &settlement).await;
    hang(&mut ari, &settlement, items[0], WALL).await;
    // A part of a stack
    open(&mut ari, &settlement, FLOOR).await;
    settlement.server.wait(1);
    let received = ari.act(SPLIT, &[items[1], FLOOR, 0, 2]).await;
    reach(&mut ari, received).await;
    assert_eq!(stored(&settlement, FLOOR).await, [(HEALING, 2)]);

    let settlement = settlement.restarted();
    let id = settlement.add("Bo", "Bo", 20, ROAD).await;
    let (mut bo, mut received) = settlement.enter("Bo", id).await;
    received.extend(settle(&mut bo, &settlement).await);
    let hung = shown(&received, WALL);
    assert_eq!(hung.weenie_description.name, "Buckler");
    // With the hook's own, which is 5
    assert_eq!(hung.weenie_description.burden, Some(425));
    let hung = shown(&received, FLOOR);
    assert_eq!(hung.weenie_description.burden, Some(35));
    settlement.place(ari.id, FRONT).await;
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    go_in(&mut ari, &settlement).await;
    assert_eq!(
        open(&mut ari, &settlement, WALL).await,
        Some(vec![items[0]])
    );
}

/// Which error a hook with nothing on it has is only from what others' hooks said.
#[tokio::test]
async fn only_the_owners_account_can_use_hooks() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    let mut bo = settlement.visitor("Bo", ROAD).await;
    // Not even guests who can use the chest
    let mut data = words(&[90, GameAction::HouseChangeStoragePermission as u32]);
    data.extend(string_bytes("Bo"));
    data.extend(1u32.to_le_bytes());
    ari.player.send(message(0xF7B1, &data)).await;
    ari.sequence = 90;
    go_in(&mut ari, &settlement).await;
    hang(&mut ari, &settlement, dagger, WALL).await;
    go_in(&mut bo, &settlement).await;

    settlement.server.wait(1);
    let received = bo.act(USE, &[FLOOR]).await;
    let empty = WeenieError::HookItemNotUsableCannotOpen as u32;
    assert_eq!(errors(&received), [empty]);
    assert_eq!(events(&received, CONTENTS).len(), 0);
    settlement.server.wait(1);
    let received = bo.act(USE, &[WALL]).await;
    let filled = WeenieErrorWithString::ItemUnusableOnHookCannotOpen as u32;
    assert_eq!(errors(&received), [filled]);
    let error = &events(&received, ERROR_ABOUT)[0];
    assert!(error[4..].starts_with(&string_bytes("Dagger")));
    assert_eq!(events(&received, CONTENTS).len(), 0);
    assert_eq!(events(&received, USED).len(), 1);
}

#[tokio::test]
async fn only_what_fits_goes_on_a_hook() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let give = [
        (DAGGER, 1),
        (HEALING, 1),
        (APPLE, 1),
        (LETTER, 1),
        (BUCKLER, 1),
        (HELM, 1),
    ];
    let items = settlement.give("Ari", &give).await;
    go_in(&mut ari, &settlement).await;
    let wrong = [WeenieError::ItemIsWrongTypeForHook as u32];
    let attuned = [WeenieError::AttunedItem as u32];
    let full = [WeenieError::BadContain as u32];
    for (item, hook, why) in [
        (0, FLOOR, wrong),
        (0, YARD, wrong),
        (0, CEILING, wrong),
        (1, CEILING, wrong),
        (2, WALL, wrong),
        (3, WALL, attuned),
        (5, WALL, attuned),
    ] {
        assert_eq!(open(&mut ari, &settlement, hook).await, Some(vec![]));
        settlement.server.wait(1);
        // The character doesn't even try.
        let received = ari.act(PUT, &[items[item], hook, 0]).await;
        assert_eq!(failures(&received), why, "{item} on {hook:X}");
        assert_eq!(motions(&received, ari.id), []);
        assert_eq!(update(&received, hook), None);
        open(&mut ari, &settlement, hook).await; // Close it
    }
    for (item, hook) in [(0, WALL), (1, YARD)] {
        let received = hang(&mut ari, &settlement, items[item], hook).await;
        assert_eq!(failures(&received), []);
    }
    open(&mut ari, &settlement, WALL).await;
    let received = put(&mut ari, &settlement, items[4], WALL).await;
    assert_eq!(failures(&received), full);
    assert_eq!(stored(&settlement, WALL).await, [(DAGGER, 1)]);
}

#[tokio::test]
async fn a_cottage_has_no_more_than_25_hooks_in_use() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(HEALING, 1); 26]).await;
    let mut hooks: Vec<u32> = (0x12..=0x25).chain(0xCE..=0xD4).collect();
    hooks.iter_mut().for_each(|it| *it += 0x7B2B_3000);
    go_in(&mut ari, &settlement).await;
    let reached = [WeenieError::YouAreNowUsingMaxHooks as u32];
    for (i, (item, hook)) in items.iter().zip(&hooks).enumerate().take(25) {
        let received = hang(&mut ari, &settlement, *item, *hook).await;
        assert_eq!(failures(&received), [], "{i}");
        let told = if i == 24 { &reached[..] } else { &[] };
        assert_eq!(errors(&received), told, "{i}");
        // The last one hides all others.
        let hidden = if i == 24 { 25 } else { 0 };
        assert_eq!(turned(&received, true).len(), hidden, "{i}");
    }
    settlement.server.wait(1);
    let received = ari.act(USE, &[hooks[3]]).await;
    let hidden = WeenieErrorWithString::ItemUnusableOnHookCanOpen as u32;
    assert_eq!(errors(&received), [hidden]);
    // The owner can show them anyway.
    let received = show_hooks(&mut ari, &settlement, true).await;
    assert_eq!(turned(&received, false).len(), 25);
    let received = hang(&mut ari, &settlement, items[25], hooks[25]).await;
    let refused = [WeenieError::YouHaveUsedAllTheHooks as u32];
    assert_eq!(failures(&received), refused);

    open(&mut ari, &settlement, hooks[3]).await;
    let own = ari.id;
    let received = put(&mut ari, &settlement, items[3], own).await;
    let below = [WeenieError::YouAreNoLongerUsingMaxHooks as u32];
    assert_eq!(errors(&received), below);
    let received = hang(&mut ari, &settlement, items[25], hooks[25]).await;
    assert_eq!(failures(&received), []);
}

/// Once something is taken off, those that the limit hid are shown again.
#[tokio::test]
async fn the_limit_hides_hooks_until_something_is_taken_off() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(HEALING, 1); 25]).await;
    let hooks: Vec<u32> = (0x12..=0x25).chain(0xCE..=0xD2).collect();
    go_in(&mut ari, &settlement).await;
    for (item, hook) in items.iter().zip(&hooks).take(24) {
        hang(&mut ari, &settlement, *item, 0x7B2B_3000 + hook).await;
    }
    let last = 0x7B2B_3000 + hooks[24];
    let received = hang(&mut ari, &settlement, items[24], last).await;
    assert_eq!(turned(&received, true).len(), 25);
    // It's still open.
    let own = ari.id;
    let received = put(&mut ari, &settlement, items[24], own).await;
    let shown = turned(&received, false);
    assert_eq!(shown.len(), 26);
    assert!(shown.contains(&last));
}

#[tokio::test]
async fn an_owner_hides_and_shows_the_empty_hooks() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    let mut bo = settlement.visitor("Bo", ROAD).await;
    settle(&mut bo, &settlement).await;
    go_in(&mut ari, &settlement).await;
    let received = hang(&mut ari, &settlement, dagger, WALL).await;
    let flags = all(&received, BOOL);
    let flag: QualitiesUpdateBool = read(&flags[0]);
    let told = (flag.object_id.0, flag.key, flag.value);
    assert_eq!(told, (WALL, PropertyBool::UiHidden, false));
    settle(&mut bo, &settlement).await;

    open(&mut ari, &settlement, WALL).await; // Close it
    let received = show_hooks(&mut bo, &settlement, false).await;
    let others = [WeenieError::YouMustOwnHouseToUseCommand as u32];
    assert_eq!(errors(&received), others);
    assert_eq!(turned(&settle(&mut bo, &settlement).await, true), []);

    let told = show_hooks(&mut ari, &settlement, false).await;
    for received in [told, settle(&mut bo, &settlement).await] {
        let hidden = turned(&received, true);
        assert_eq!(hidden.len(), 49);
        assert!(!hidden.contains(&WALL));
        assert_eq!(texts(&received), [""; 0]);
    }
    for (hook, error) in [
        (
            WALL,
            WeenieErrorWithString::ItemUnusableOnHookCanOpen as u32,
        ),
        (FLOOR, WeenieError::HookItemNotUsableCanOpen as u32),
    ] {
        settlement.server.wait(1);
        let received = ari.act(USE, &[hook]).await;
        assert_eq!(errors(&received), [error]);
        assert_eq!(events(&received, CONTENTS).len(), 0);
        assert_eq!(events(&received, USED).len(), 1);
    }

    // Also after a restart, and for those who come later.
    let settlement = settlement.restarted();
    settlement.place(ari.id, FRONT).await;
    let (mut ari, mut received) = settlement.enter("Ari", ari.id).await;
    received.extend(go_in(&mut ari, &settlement).await);
    for (hook, is_hidden) in [(WALL, false), (FLOOR, true)] {
        let hook = shown(&received, hook);
        let state = hook.physics_description.state;
        assert_eq!(state.contains(PhysicsState::NO_DRAW), is_hidden);
        let behavior = hook.weenie_description.behavior;
        let is_in_ui = !behavior.contains(ObjectDescriptionFlag::UI_HIDDEN);
        assert_eq!(is_in_ui, !is_hidden);
    }
    let received = show_hooks(&mut ari, &settlement, true).await;
    assert_eq!(turned(&received, false).len(), 49);
    assert_eq!(open(&mut ari, &settlement, FLOOR).await, Some(vec![]));

    // The next owner starts with all of them.
    show_hooks(&mut ari, &settlement, false).await;
    settlement.server.wait(1);
    let received = ari.act(ABANDON, &[]).await;
    assert_eq!(turned(&received, false).len(), 49);
}

#[tokio::test]
async fn hooks_say_whose_they_are_and_what_hangs_there() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(DAGGER, 1)]).await;
    go_in(&mut ari, &settlement).await;
    let received = ari.act(EXAMINE, &[WALL]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    let texts = info.string_properties.unwrap().table;
    let (about, usage) = (PropertyString::LongDesc, PropertyString::Use);
    assert_eq!(texts[&about], "This hook is owned by Ari. ");
    assert_eq!(
        texts[&usage],
        "Use this item to open it and see its contents."
    );

    hang(&mut ari, &settlement, items[0], WALL).await;
    settlement.server.wait(1);
    let received = ari.act(EXAMINE, &[WALL]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    assert_eq!(info.object_id.0, WALL);
    let texts = info.string_properties.unwrap().table;
    let about = &texts[&about];
    assert!(about.starts_with("This hook is owned by Ari. It contains: \n"));
    let value = info.int_properties.unwrap().table[&PropertyInt::Value];
    assert!(value > 10, "the dagger's, not the hook's");
    assert!(info.hook_profile.is_some());
}

/// As in ACE, and like what's in the chest. Nobody could take it then.
#[tokio::test]
async fn what_hangs_there_goes_with_the_house() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(DAGGER, 1)]).await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    settle(&mut bo, &settlement).await;
    go_in(&mut ari, &settlement).await;
    hang(&mut ari, &settlement, items[0], WALL).await;
    settle(&mut bo, &settlement).await;
    settlement.server.wait(1);
    ari.act(ABANDON, &[]).await;
    let received = settle(&mut bo, &settlement).await;
    assert_eq!(name_of(&received, WALL).as_deref(), Some("Wall Hook"));

    // Also after a restart
    let settlement = settlement.restarted();
    let id = settlement.add("Cy", "Cy", 20, FRONT).await;
    let price = settlement.give("Cy", &price()).await;
    let (mut cy, mut received) = settlement.enter("Cy", id).await;
    received.extend(settle(&mut cy, &settlement).await);
    let hook = shown(&received, WALL).weenie_description;
    assert_eq!((hook.name.as_str(), hook.owner_id), ("Wall Hook", None));
    let received = cy.buy(CRYSTAL, &price).await;
    assert!(bought(&received));
    assert_eq!(stored(&settlement, WALL).await, []);
    go_in(&mut cy, &settlement).await;
    assert_eq!(open(&mut cy, &settlement, WALL).await, Some(vec![]));
}

/// A hook has no width, but looks like what's on it, and the server doesn't know how wide
/// that is. The client stops walking 10 m away from it, however wide it is.
#[tokio::test]
async fn players_walk_up_to_hooks_until_the_client_keeps_them_open() {
    let settlement = Settlement::with_hooks();
    let mut ari = settlement.owner("Ari").await;
    let dagger = settlement.give("Ari", &[(DAGGER, 1)]).await[0];
    go_in(&mut ari, &settlement).await;
    let hook = temporary().into_iter().find(|it| it.id == WALL).unwrap();
    // This far north of it. A human reaches 0.679 m from the center.
    let away = |meters: f32| [hook.x, hook.y + meters, hook.z];

    ari.walk(&settlement, hook.cell, away(10.9)).await;
    assert_eq!(open(&mut ari, &settlement, WALL).await, None);
    // They're on their way, so it opens as soon as they're there.
    let received = ari.walk(&settlement, hook.cell, away(10.6)).await;
    assert_eq!(events(&received, CONTENTS), [words(&[WALL, 0])]);
    put(&mut ari, &settlement, dagger, WALL).await;
    assert_eq!(open(&mut ari, &settlement, WALL).await, None, "closed");
    // The client would close it again right away, unless the item is wide enough.
    ari.walk(&settlement, hook.cell, away(10.9)).await;
    assert_eq!(open(&mut ari, &settlement, WALL).await, None);
    // It stops there if it is.
    let received = ari.player.wake().await;
    let opened = [WALL, 1, dagger, 0];
    assert_eq!(events(&received, CONTENTS), [words(&opened)]);
}
