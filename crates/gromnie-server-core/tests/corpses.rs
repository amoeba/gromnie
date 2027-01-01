//! Integration tests for the corpses of monsters, and for looking into containers that
//! aren't the player's own. The messages are those that retail servers sent in January
//! 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, CombatMode, GameAction, GameEvent, IconHighlight, MaterialType, PropertyFloat,
    PropertyInt, PropertyString, S2CMessage, Sound, WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::ItemCreateObject;
use common::examining::{Seen, appraise, examine};
use common::fellows::{found_fellowship, share_loot};
use common::items::{
    APPLE, DAGGER, HAND, PYREAL, SACK, SPAWN, Test, Told, action, merge, put, read, split,
    stand_at, told, wear,
};
use common::*;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::monsters::{DropRecord, MonsterRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::treasure::{
    ChanceRecord, ColorRecord, DetailsRecord, MagicRecord, TreasureItemRecord, TreasureRecord,
    WeaponRecord,
};

const CHAINMAIL_GIRTH: u32 = 415;
const LIGHT_CROSSBOW: u32 = 312;
const WAR_AXE: u32 = 31769;
const STAFF: u32 = 2547;
const SPINE_GLAIVE: u32 = 31779;
const CLOTH_GLOVES: u32 = 121;
const DOUBLET: u32 = 2596;

/// A drudge that stands 1 m north of where characters enter the world. It dies of a
/// single hit, doesn't fight back, and doesn't come back.
fn prey() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        treasure: 0,
        mundane: TreasureRecord::default(),
        plain: TreasureRecord::default(),
        magic: TreasureRecord::default(),
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        health: 1,
        melee_defense: 0,
        attacks: Vec::new(),
        respawn: 100_000,
        ..drudge
    }
}

async fn world(monsters: Vec<MonsterRecord>) -> Test {
    Test::with_store(MemoryStore::new().with_monsters(monsters)).await
}

async fn enter(player: &mut Player) {
    let loaded = GameAction::CharacterLoginCompleteNotification;
    player.send(action(loaded, &[])).await;
}

/// Another player, next to where characters enter the world.
async fn visitor(test: &Test, name: &str) -> (Player, u32) {
    let id = test.server.add(name, name).await;
    let mut player = test.server.enter(name, id).await;
    enter(&mut player).await;
    (player, id)
}

fn pass(test: &Test, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(player.pushed());
    }
    received
}

fn corpses(received: &[Received]) -> Vec<ItemCreateObject> {
    let created = received
        .iter()
        .filter(|(opcode, _)| *opcode == S2CMessage::ItemCreateObject as u32);
    let created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    created
        .filter(|it| it.weenie_description.name.starts_with("Corpse of "))
        .collect()
}

/// Kill the monster, and wait for its corpse.
async fn slay(test: &Test, player: &mut Player, id: u32) -> ItemCreateObject {
    let fight = [CombatMode::MELEE.bits()];
    player
        .send(action(GameAction::CombatChangeCombatMode, &fight))
        .await;
    let attack = [id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    player.send(attack).await;
    for _ in 0..60 {
        let mut found = corpses(&pass(test, player, 1));
        if let Some(corpse) = found.pop() {
            assert!(found.is_empty());
            return corpse;
        }
    }
    panic!("there's no corpse");
}

fn use_object(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// What the client is told about items and containers, and when it can go on.
fn news(received: &[Received]) -> Vec<Told> {
    let relevant = [
        S2CMessage::ItemCreateObject,
        S2CMessage::ItemDeleteObject,
        S2CMessage::QualitiesUpdateInstanceId,
        S2CMessage::ItemUpdateStackSize,
        S2CMessage::ItemServerSaysRemove,
        S2CMessage::InventoryPickupEvent,
    ]
    .map(|message| message as u32);
    let events = [
        GameEvent::ItemOnViewContents,
        GameEvent::ItemStopViewingObjectContents,
        GameEvent::ItemServerSaysContainId,
        GameEvent::ItemWearItem,
        GameEvent::ItemUseDone,
        GameEvent::CommunicationTransientString,
        GameEvent::CharacterServerSaysAttemptFailed,
    ]
    .map(|event| event as u32);
    let is_relevant = |(opcode, payload): &&Received| match *opcode {
        GAME_EVENT => {
            let event = payload[8..12].try_into().unwrap();
            events.contains(&u32::from_le_bytes(event))
        }
        opcode => relevant.contains(&opcode),
    };
    let received: Vec<_> = received.iter().filter(is_relevant).cloned().collect();
    told(&received)
}

const DONE: Told = Told::Used(WeenieError::None);

#[tokio::test]
async fn a_player_loots_what_they_killed() {
    let monster = with_drops(&[(PYREAL, 30)]);
    let test = world(vec![monster.clone()]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await;
    assert_eq!(corpse.weenie_description.name, "Corpse of Drudge Skulker");
    let corpse = corpse.object_id.0;

    let opened = news(&ari.send(use_object(corpse)).await);
    let [Told::Holds(_, inside), Told::New(coins, _, amount), _] = &opened[..] else {
        panic!("{opened:?}");
    };
    assert_eq!(inside, &[*coins]);
    let (coins, amount) = (*coins, *amount);
    let expected = [
        Told::Holds(corpse, vec![coins]),
        Told::New(coins, corpse, amount),
        DONE,
    ];
    assert_eq!(opened, expected);

    let had = test.has().await;
    let taken = news(&ari.send(put(coins, test.ari, 0)).await);
    let expected = [
        Told::ContainerIs(coins, test.ari),
        Told::Contains(coins, test.ari, 0),
    ];
    assert_eq!(taken, expected);
    let mut has = had.clone();
    has.push((coins, amount.into(), 0));
    has.sort();
    assert_eq!(test.has().await, has);

    // Using it again closes it, and it's gone soon, as it's empty.
    let closed = news(&ari.send(use_object(corpse)).await);
    assert_eq!(closed, [Told::Closes(corpse), DONE]);
    assert_eq!(news(&pass(&test, &mut ari, 5)), []);
    assert_eq!(news(&pass(&test, &mut ari, 2)), [Told::Vanishes(corpse)]);
}

/// The same, but its corpse has exactly these: each class, and how many.
fn with_drops(drops: &[(u32, u32)]) -> MonsterRecord {
    let drops = drops.iter().map(|(item, amount)| DropRecord {
        item: *item,
        least: *amount,
        most: *amount,
        chance: 1.0,
        own_values: String::new(),
    });
    MonsterRecord {
        drops: drops.collect(),
        ..prey()
    }
}

/// Open a container. Returns what's in it.
async fn open(player: &mut Player, id: u32) -> Vec<u32> {
    let told = news(&player.send(use_object(id)).await);
    match &told[..] {
        [Told::Holds(container, items), .., DONE] if *container == id => items.clone(),
        _ => panic!("{told:?}"),
    }
}

fn refused(message: &str) -> [Told; 2] {
    [Told::Status(message.into()), DONE]
}

/// Ari, who killed this monster, and its corpse.
async fn after_a_kill(drops: &[(u32, u32)]) -> (Test, Player, u32) {
    let monster = with_drops(drops);
    let id = monster.id;
    let test = world(vec![monster]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, id).await.object_id.0;
    (test, ari, corpse)
}

/// How near someone has to be depends on how wide the monster was. This drudge reaches
/// 0.586 m from its center, a human 0.679 m, and there can be 2 m in between.
#[tokio::test]
async fn players_walk_up_to_a_corpse_until_the_client_keeps_it_open() {
    let (_test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let [x, y, z] = SPAWN;
    // The corpse is 1 m further north.
    ari.send(stand_at(1, [x, y - 2.3, z])).await;
    let received = ari.send(use_object(corpse)).await;
    assert!(opcodes(&received).contains(&MOTION));
    assert_eq!(news(&received), []);
    let received = ari.send(stand_at(2, [x, y - 2.2, z])).await;
    assert!(matches!(news(&received)[..], [Told::Holds(..), .., DONE]));
}

/// As in the captures. Clients would close it.
#[tokio::test]
async fn a_corpse_stays_closed_for_whoever_cannot_get_there() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let [x, y, z] = SPAWN;
    ari.send(stand_at(1, [x, y - 2.3, z])).await;
    ari.send(use_object(corpse)).await;
    test.server.wait(2);
    let received = ari.woken().await;
    assert_eq!(news(&received), [DONE]);
    let error = GameEvent::CommunicationWeenieError as u32;
    let reason = (WeenieError::CantGetThere as u32).to_le_bytes();
    let is_told = |(opcode, payload): &Received| {
        *opcode == GAME_EVENT && payload[8..12] == error.to_le_bytes() && payload[12..] == reason
    };
    assert!(received.iter().any(is_told));
}

#[tokio::test]
async fn others_have_to_wait_until_the_killer_is_done() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, _) = visitor(&test, "bo").await;
    let not_yet = refused("You do not yet have the right to loot the Corpse of Drudge Skulker.");
    assert_eq!(news(&bo.send(use_object(corpse)).await), not_yet);
    let [coins] = open(&mut ari, corpse).await[..] else {
        panic!("it only has coins");
    };
    let in_use = refused("The Corpse of Drudge Skulker is already in use by someone else!");
    assert_eq!(news(&bo.send(use_object(corpse)).await), in_use);
    // Nobody can take something from a container that they don't look into.
    let id = test.store.find("bo").await;
    let refusal = Told::Refused(coins, WeenieError::IllegalInventoryTransaction);
    assert_eq!(news(&bo.send(put(coins, id, 0)).await), [refusal]);
    ari.send(use_object(corpse)).await;
    assert_eq!(open(&mut bo, corpse).await, [coins]);
    assert_eq!(news(&bo.send(put(coins, id, 0)).await).len(), 2);
    let items = test.store.inner.list_items(id).await.unwrap();
    assert!(items.iter().any(|item| item.id == coins));
}

/// In the captures, fellows opened 5,580 of 5,587 corpses right away that others had killed, if
/// both shared loot. If only one of them did, they often had to wait.
#[tokio::test]
async fn fellows_who_share_loot_can_open_each_others_kills() {
    let refusal = refused("You do not yet have the right to loot the Corpse of Drudge Skulker.");
    for (ari_shares, bo_shares) in [(true, true), (true, false), (false, true)] {
        let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
        let (mut bo, bo_id) = visitor(&test, "bo").await;
        share_loot(&mut ari, ari_shares).await;
        share_loot(&mut bo, bo_shares).await;
        found_fellowship(&mut ari, &mut bo, bo_id, false).await;
        // Someone else still has to wait.
        let (mut cy, _) = visitor(&test, "cy").await;
        assert_eq!(news(&cy.send(use_object(corpse)).await), refusal);
        if ari_shares && bo_shares {
            assert_eq!(open(&mut bo, corpse).await.len(), 1);
        } else {
            assert_eq!(news(&bo.send(use_object(corpse)).await), refusal);
        }
    }
}

#[tokio::test]
async fn whoever_left_the_fellowship_cannot_open_its_kills() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, bo_id) = visitor(&test, "bo").await;
    share_loot(&mut ari, true).await;
    share_loot(&mut bo, true).await;
    found_fellowship(&mut ari, &mut bo, bo_id, false).await;
    bo.send(action(GameAction::FellowshipQuit, &[0])).await;
    let refusal = refused("You do not yet have the right to loot the Corpse of Drudge Skulker.");
    assert_eq!(news(&bo.send(use_object(corpse)).await), refusal);
}

#[tokio::test]
async fn everyone_can_loot_a_corpse_after_two_minutes() {
    let (test, _ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, _) = visitor(&test, "bo").await;
    pass(&test, &mut bo, 118);
    assert_eq!(news(&bo.send(use_object(corpse)).await).len(), 2);
    pass(&test, &mut bo, 2);
    assert_eq!(open(&mut bo, corpse).await.len(), 1);
}

#[tokio::test]
async fn a_corpse_goes_away_with_what_is_in_it() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    open(&mut ari, corpse).await;
    // Not while somebody looks into it
    assert_eq!(news(&pass(&test, &mut ari, 310)), []);
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap().len(), 1);
    ari.send(use_object(corpse)).await;
    assert_eq!(news(&pass(&test, &mut ari, 1)), [Told::Vanishes(corpse)]);
    assert_eq!(news(&ari.send(use_object(corpse)).await), [DONE]);

    // If the store fails, that's done later.
    let clear = || {
        test.server
            .world
            .clear_ground(&*test.server.store, test.server.now())
    };
    test.store.failing.store(true, Ordering::Relaxed);
    assert!(clear().await.is_err());
    test.store.failing.store(false, Ordering::Relaxed);
    test.server.wait(10);
    clear().await.unwrap();
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap(), []);
}

#[tokio::test]
async fn an_empty_corpse_is_gone_soon() {
    let (test, mut ari, corpse) = after_a_kill(&[]).await;
    assert_eq!(open(&mut ari, corpse).await, [0; 0]);
    ari.send(use_object(corpse)).await;
    let told = news(&pass(&test, &mut ari, 6));
    assert_eq!(told, [Told::Vanishes(corpse)]);
}

#[tokio::test]
async fn players_look_into_one_container_at_a_time() {
    let test = world(vec![
        with_drops(&[(PYREAL, 5)]),
        MonsterRecord {
            id: prey().id + 5,
            x: SPAWN[0] + 1.0,
            y: SPAWN[1],
            ..with_drops(&[(PYREAL, 6)])
        },
    ])
    .await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let mut corpses = Vec::new();
    for id in [prey().id, prey().id + 5] {
        corpses.push(slay(&test, &mut ari, id).await.object_id.0);
    }
    let first = open(&mut ari, corpses[0]).await[0];
    let told = news(&ari.send(use_object(corpses[1])).await);
    assert_eq!(told[0], Told::Closes(corpses[0]));
    let Told::Holds(_, inside) = &told[1] else {
        panic!("{told:?}");
    };
    let second = inside[0];
    let refusal = Told::Refused(first, WeenieError::IllegalInventoryTransaction);
    assert_eq!(news(&ari.send(put(first, test.ari, 0)).await), [refusal]);
    assert_eq!(news(&ari.send(put(second, test.ari, 0)).await).len(), 2);
    // The first one isn't in use anymore.
    let (mut bo, _) = visitor(&test, "bo").await;
    assert_eq!(open(&mut bo, corpses[0]).await, [first]);
}

#[tokio::test]
async fn whoever_goes_away_leaves_the_corpse_to_others() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, _) = visitor(&test, "bo").await;
    let closed = action(GameAction::InventoryNoLongerViewingContents, &[corpse]);
    // Clients say so when they close it by themselves. Others can't.
    let coins = open(&mut ari, corpse).await;
    bo.send(closed.clone()).await;
    assert_eq!(news(&bo.send(use_object(corpse)).await).len(), 2);
    assert_eq!(news(&ari.send(closed.clone()).await), []);
    assert_eq!(open(&mut bo, corpse).await, coins);
    bo.send(closed.clone()).await;

    // Too far to take something, and then out of sight
    open(&mut ari, corpse).await;
    let [x, y, z] = SPAWN;
    ari.send(stand_at(1, [x, y + 30.0, z])).await;
    let refusal = Told::Refused(coins[0], WeenieError::YouHaveMovedTooFar);
    assert_eq!(news(&ari.send(put(coins[0], test.ari, 0)).await), [refusal]);
    assert_eq!(news(&bo.send(use_object(corpse)).await).len(), 2);
    for step in 1..5u8 {
        pass(&test, &mut ari, 4);
        let far = f32::from(step) * 50.0;
        ari.send(stand_at(1 + u32::from(step), [x - far, y + 30.0, z]))
            .await;
    }
    pass(&test, &mut ari, 4);
    ari.send(stand_at(6, [x - 210.0, y + 80.0, z])).await;
    pass(&test, &mut ari, 1);
    assert_eq!(open(&mut bo, corpse).await, coins);

    // Another client, or none
    bo.log_off().await;
    let (mut bo, _) = {
        let id = test.store.find("bo").await;
        let mut bo = test.server.enter("bo", id).await;
        enter(&mut bo).await;
        (bo, id)
    };
    pass(&test, &mut bo, 1);
    assert_eq!(open(&mut bo, corpse).await, coins);
}

#[tokio::test]
async fn players_take_a_part_and_hold_what_they_find() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 50), (DAGGER, 1)]).await;
    let inside = open(&mut ari, corpse).await;
    let [coins, dagger] = inside[..] else {
        panic!("{inside:?}");
    };
    let own = test.give(PYREAL, 100).await;
    let told = news(&ari.send(split(coins, test.ari, 0, 10)).await);
    assert_eq!(told[0], Told::Size(coins, 40, 40));
    let told = news(&ari.send(merge(coins, own, 15)).await);
    assert_eq!(told, [Told::Size(own, 115, 115), Told::Size(coins, 25, 25)]);
    let told = news(&ari.send(merge(coins, own, 25)).await);
    assert_eq!(told, [Told::Size(own, 140, 140), Told::Gone(coins)]);
    let received = ari.send(wear(dagger, HAND)).await;
    assert_eq!(news(&received)[0], Told::Wears(dagger, HAND.bits()));
    let mut heard = common::items::told(&received);
    heard.retain(|told| matches!(told, Told::Hears(..)));
    let sounds = [Sound::PickUpItem, Sound::WieldObject];
    assert_eq!(heard, sounds.map(|sound| Told::Hears(test.ari, sound)));
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap(), []);
    let amounts = test.has().await.iter().map(|it| it.1).sum::<u32>();
    assert_eq!(amounts, 100 + 50 + 1);
}

#[tokio::test]
async fn nobody_can_put_something_into_a_corpse() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    open(&mut ari, corpse).await;
    let own = test.give(DAGGER, 1).await;
    let refusal = Told::Refused(own, WeenieError::BadContain);
    assert_eq!(news(&ari.send(put(own, corpse, 0)).await), [refusal]);
}

/// What someone sees who examines a corpse of a monster that Ari killed.
fn weighing(burden: i32) -> Seen {
    let burden = (PropertyInt::EncumbranceVal, burden);
    let killed = [(PropertyString::LongDesc, "Killed by Ari.")];
    Seen::new(&[(PropertyInt::Value, 0), burden], &killed)
}

#[tokio::test]
async fn players_can_examine_a_corpse_and_what_is_in_it() {
    let (_test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    assert_eq!(examine(&mut ari, corpse).await, weighing(6000));
    let coins = open(&mut ari, corpse).await[0];
    let seen = examine(&mut ari, coins).await;
    assert_eq!(seen.ints[&(PropertyInt::Value as u32)], 5);
    ari.send(use_object(corpse)).await;
    assert!(!examine(&mut ari, coins).await.success);
}

/// In the captures from Solclaim, a corpse weighed 6000 more than what was in it, also when
/// players had taken some of that.
#[tokio::test]
async fn a_corpse_weighs_more_with_what_is_in_it() {
    let (test, mut ari, corpse) = after_a_kill(&[(DAGGER, 1), (APPLE, 3)]).await;
    let [dagger, apple] = burdens(&test, [DAGGER, APPLE]).await;
    let all = weighing(6000 + dagger + 3 * apple);
    assert_eq!(examine(&mut ari, corpse).await, all, "nobody opened it yet");
    let stored = test.store.list_items(corpse).await.unwrap();
    assert_eq!(stored, [], "looking at it stores nothing");
    let items = open(&mut ari, corpse).await;
    assert_eq!(examine(&mut ari, corpse).await, all);
    ari.send(put(items[0], test.ari, 0)).await;
    let rest = weighing(6000 + 3 * apple);
    assert_eq!(examine(&mut ari, corpse).await, rest);

    // The world knows it without the store.
    test.store.failing.store(true, Ordering::Relaxed);
    assert_eq!(examine(&mut ari, corpse).await, rest);
}

/// The same for the message with which it appears.
#[tokio::test]
async fn a_corpse_appears_with_the_burden_of_what_is_in_it() {
    let monster = with_drops(&[(DAGGER, 1), (APPLE, 3)]);
    let drudge = monster.id;
    let test = world(vec![monster]).await;
    let [dagger, apple] = burdens(&test, [DAGGER, APPLE]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let burden = |corpse: &ItemCreateObject| corpse.weenie_description.burden.map(i32::from);
    let corpse = slay(&test, &mut ari, drudge).await;
    assert_eq!(burden(&corpse), Some(6000 + dagger + 3 * apple));

    let id = corpse.object_id.0;
    let items = open(&mut ari, id).await;
    let received = ari.send(split(items[1], test.ari, 0, 2)).await;
    assert_eq!(corpses(&received), [], "its burden isn't news");
    let bo = test.server.add("bob", "Bo").await;
    let mut player = test.server.log_in("bob").await;
    let seen = corpses(&player.enter(bo).await);
    let seen: Vec<_> = seen.iter().map(burden).collect();
    assert_eq!(seen, [Some(6000 + dagger + apple)]);
}

async fn burdens<const N: usize>(test: &Test, classes: [u32; N]) -> [i32; N] {
    let definitions = test.store.item_definitions(&classes).await.unwrap();
    classes.map(|class| {
        let found = definitions.iter().find(|it| it.class == class);
        let burden = found.unwrap().burden;
        assert_ne!(burden, 0);
        burden as i32
    })
}

#[tokio::test]
async fn a_corpse_can_be_opened_again_after_the_store_failed() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let failed = [Told::Used(WeenieError::ActionCancelled)];
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(news(&ari.send(use_object(corpse)).await), failed);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    // Even if it was stored, and nobody heard about that
    test.store.lost_moves.store(true, Ordering::Relaxed);
    assert_eq!(news(&ari.send(use_object(corpse)).await), failed);
    test.store.lost_moves.store(false, Ordering::Relaxed);
    assert_eq!(open(&mut ari, corpse).await.len(), 1);
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap().len(), 1);
}

/// Clients can't put anything into a pack without that.
#[tokio::test]
async fn players_are_told_that_a_pack_they_find_is_empty() {
    let (test, mut ari, corpse) = after_a_kill(&[(SACK, 1)]).await;
    let sack = open(&mut ari, corpse).await[0];
    let taken = news(&ari.send(put(sack, test.ari, 0)).await);
    let expected = [
        Told::Holds(sack, vec![]),
        Told::ContainerIs(sack, test.ari),
        Told::ContainsPack(sack, test.ari, 0),
    ];
    assert_eq!(taken, expected);
    // They already know that about their own.
    let moved = news(&ari.send(put(sack, test.ari, 0)).await);
    assert!(!moved.contains(&expected[0]), "{moved:?}");
}

#[tokio::test]
async fn a_corpse_that_could_not_be_opened_is_still_kept_for_the_killer() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, _) = visitor(&test, "bo").await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    ari.send(use_object(corpse)).await;
    test.store.failing_moves.store(false, Ordering::Relaxed);
    let not_yet = refused("You do not yet have the right to loot the Corpse of Drudge Skulker.");
    assert_eq!(news(&bo.send(use_object(corpse)).await), not_yet);
    assert_eq!(open(&mut ari, corpse).await.len(), 1);
}

#[tokio::test]
async fn an_emptied_corpse_is_gone_soon_after_the_player_left() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    let (mut bo, _) = visitor(&test, "bo").await;
    let coins = open(&mut ari, corpse).await[0];
    ari.send(put(coins, test.ari, 0)).await;
    drop(ari);
    let told = news(&pass(&test, &mut bo, 8));
    assert!(told.contains(&Told::Vanishes(corpse)), "{told:?}");
}

#[tokio::test]
async fn nothing_stays_in_the_store_after_a_failed_opening() {
    let (test, mut ari, corpse) = after_a_kill(&[(PYREAL, 5)]).await;
    // It was stored, but nobody heard about that.
    test.store.lost_moves.store(true, Ordering::Relaxed);
    ari.send(use_object(corpse)).await;
    test.store.lost_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap().len(), 1);
    pass(&test, &mut ari, 301);
    let (world, store) = (&test.server.world, &test.server.store);
    world
        .clear_ground(&**store, test.server.now())
        .await
        .unwrap();
    assert_eq!(test.store.inner.list_items(corpse).await.unwrap(), []);
}

/// Each item has a chance of its own, so a corpse can have all of them, some or none.
#[tokio::test]
async fn a_monster_leaves_some_items_only_sometimes() {
    let mut monster = with_drops(&[(PYREAL, 5), (APPLE, 1), (DAGGER, 1)]);
    monster.drops[0].chance = 0.0;
    monster.drops[2].chance = 0.0;
    let test = world(vec![monster.clone()]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await;
    // It weighs as much as what's there, not what could be.
    let [burden] = burdens(&test, [APPLE]).await;
    let shown = corpse.weenie_description.burden.map(i32::from);
    assert_eq!(shown, Some(6000 + burden));
    let corpse = corpse.object_id.0;
    let opened = news(&ari.send(use_object(corpse)).await);
    let [Told::Holds(_, inside), Told::New(apple, _, 1), DONE] = &opened[..] else {
        panic!("{opened:?}");
    };
    assert_eq!(inside, &[*apple]);
    assert_eq!(
        test.store.inner.list_items(corpse).await.unwrap()[0].class,
        APPLE
    );
}

/// An item can weigh something else than others of its class, but not one that can be in a stack.
#[tokio::test]
async fn a_corpse_weighs_as_much_as_the_own_burden_of_its_items() {
    let mut monster = with_drops(&[(DAGGER, 1), (APPLE, 1)]);
    for drop in &mut monster.drops {
        drop.own_values = "burden=77".into();
    }
    let test = world(vec![monster.clone()]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await;
    let [apple] = burdens(&test, [APPLE]).await;
    let shown = corpse.weenie_description.burden.map(i32::from);
    assert_eq!(shown, Some(6000 + 77 + apple));
}

/// Treasure of exactly these: how many things, and what each of them is.
fn hoard(things: u32, item: u32, amount: u32) -> TreasureRecord {
    let always = |result| {
        vec![ChanceRecord {
            result,
            chance: 1.0,
        }]
    };
    TreasureRecord {
        amounts: always(things),
        kinds: always(1),
        items: vec![TreasureItemRecord {
            tier: 1,
            kind: 1,
            item,
            least: amount,
            most: amount,
            chance: 1.0,
        }],
    }
}

/// Random treasure is there on top of the trophies, each thing by itself. Something that the
/// server has no item for isn't there.
#[tokio::test]
async fn a_corpse_has_random_treasure() {
    const NOTHING: u32 = u32::MAX; // No item has this class.
    const LEAD_PEA: u32 = 8329;
    // The item, how many of it are in each stack, and what the corpse has
    for (item, amount, expected) in [
        (PYREAL, 7, vec![(APPLE, 1), (PYREAL, 7), (PYREAL, 7)]),
        (LEAD_PEA, 3, vec![(APPLE, 1), (LEAD_PEA, 3), (LEAD_PEA, 3)]),
        (NOTHING, 7, vec![(APPLE, 1)]),
    ] {
        let monster = MonsterRecord {
            treasure: 1,
            mundane: hoard(2, item, amount),
            plain: hoard(0, APPLE, 1),
            magic: hoard(0, APPLE, 1),
            ..with_drops(&[(APPLE, 1)])
        };
        let test = world(vec![monster.clone()]).await;
        let mut ari = test.play().await;
        enter(&mut ari).await;
        let corpse = slay(&test, &mut ari, monster.id).await;
        let [apple, pea] = burdens(&test, [APPLE, LEAD_PEA]).await;
        let peas = if item == LEAD_PEA { 6 * pea } else { 0 };
        let shown = corpse.weenie_description.burden.map(i32::from);
        assert_eq!(shown, Some(6000 + apple + peas));
        let corpse = corpse.object_id.0;
        assert_eq!(open(&mut ari, corpse).await.len(), expected.len());
        let items = test.store.inner.list_items(corpse).await.unwrap();
        let mut items: Vec<_> = items.iter().map(|it| (it.class, it.amount)).collect();
        items.sort_unstable();
        assert_eq!(items, expected);
    }
}

/// The clothing file of the girth, as far as the test needs it: a color for each of these
/// palettes, with its icon.
fn girth_looks(palettes: &[u32]) -> Tables {
    let color = |palette: u32| Color {
        icon: 0x0600_1000 + palette,
        dyes: vec![Dye {
            palettes: vec![0x0400_0100 + palette],
            ranges: vec![(10, 2)],
        }],
    };
    let girth = Clothing {
        fits: [(0x0200_00D7, Changes::default())].into(),
        colors: palettes.iter().map(|it| (*it, color(*it))).collect(),
    };
    Tables {
        clothing: [(0x1000_0041, girth)].into(),
        ..Tables::default()
    }
}

/// A list that always has this result.
fn always(result: u32) -> Vec<ChanceRecord> {
    vec![ChanceRecord {
        result,
        chance: 1.0,
    }]
}

/// Girths of copper, in one color.
fn copper_girths() -> DetailsRecord {
    let copper = MaterialType::Copper as u32;
    DetailsRecord {
        tier: 1,
        item: CHAINMAIL_GIRTH,
        workmanships: always(4),
        materials: always(copper),
        colors: Some(vec![ColorRecord {
            material: copper,
            palette: 19,
            chance: 1.0,
        }]),
        armors: Some(always(150)),
        worth: 1000.0,
        lighter: 1,
        weapon: None,
        magic: None,
    }
}

/// What a client is told about an item that a corpse has: when it's opened, and then when
/// it's examined.
async fn found(details: DetailsRecord, looks: Tables) -> (ItemCreateObject, ItemSetAppraiseInfo) {
    // Those with spells are the magic part.
    let is_magic = u32::from(details.magic.is_some());
    let monster = MonsterRecord {
        treasure: 1,
        mundane: hoard(0, APPLE, 1),
        plain: hoard(1 - is_magic, details.item, 1),
        magic: hoard(is_magic, details.item, 1),
        ..with_drops(&[])
    };
    let store = MemoryStore::new()
        .with_monsters(vec![monster.clone()])
        .with_treasure_details(vec![details]);
    store.set_look_tables(looks).unwrap();
    let test = Test::with_store(store).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await;
    let opened = ari.send(use_object(corpse.object_id.0)).await;
    let items = opened.iter().filter(|(other, _)| *other == CREATE_OBJECT);
    let mut items = items.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let item = items.next().unwrap();
    assert!(items.next().is_none());

    // The corpse weighs as much more as this one does, not as others of its class.
    let all = corpse.weenie_description.burden.map(i32::from).unwrap();
    let burden = item.weenie_description.burden.map(i32::from).unwrap();
    assert_eq!(all, 6000 + burden);

    // It stays as it is for whoever takes it.
    ari.send(put(item.object_id.0, test.ari, 0)).await;
    let info = appraise(&mut ari, item.object_id.0).await;
    (item, info)
}

/// Plain items come out different each time. Everything here has only one possible result, apart
/// from the value, the burden and the armor level, which are around these.
#[tokio::test]
async fn a_corpse_has_an_item_of_a_material() {
    let (girth, info) = found(copper_girths(), girth_looks(&[19, 39])).await;
    let shown = &girth.weenie_description;
    assert_eq!(shown.name, "Chainmail Girth");
    assert_eq!(shown.material, Some(MaterialType::Copper));
    assert_eq!(shown.workmanship, Some(4.0));
    assert_eq!(shown.icon.0 & 0xFF_FFFF, 0x1013);
    let palettes = girth.object_description.subpalettes.iter();
    let palettes: Vec<_> = palettes.map(|it| it.palette.0).collect();
    assert_eq!(palettes, [0x113]);
    let value = shown.value.unwrap();
    assert!((560..=1500).contains(&value), "{value}");
    let burden = i32::from(shown.burden.unwrap());
    assert!(burden == 466 || (396..=442).contains(&burden), "{burden}");

    let ints = info.int_properties.unwrap().table;
    assert!((145..=155).contains(&ints[&PropertyInt::ArmorLevel]));
    assert_eq!(ints[&PropertyInt::EncumbranceVal], burden);
    assert_eq!(ints[&PropertyInt::Value], value as i32);
    assert_eq!(ints[&PropertyInt::ItemWorkmanship], 4);
}

/// Weapons of pine that always roll the same, apart from their speed and burden. For axes and
/// spears, and not for bows: those have a factor instead of damage.
fn pine_weapons(item: u32) -> DetailsRecord {
    DetailsRecord {
        item,
        materials: always(MaterialType::Pine as u32),
        colors: None,
        armors: None,
        worth: 360.0,
        weapon: Some(WeaponRecord {
            damages: Some(always(18)),
            variances: Some(always(63)),
            attacks: Some(always(3)),
            defenses: Some(always(1)),
            factors: None,
            mana_conversions: None,
            faster: 1,
        }),
        ..copper_girths()
    }
}

#[tokio::test]
async fn a_corpse_has_a_weapon_that_is_better_than_others() {
    let (glaive, info) = found(pine_weapons(SPINE_GLAIVE), Tables::default()).await;
    let shown = &glaive.weenie_description;
    assert_eq!(shown.name, "Spine Glaive");
    assert_eq!(shown.material, Some(MaterialType::Pine));
    // 240, and 0.7 to 1.25 times what 160 is with workmanship 4
    let value = shown.value.unwrap();
    assert!((402..=529).contains(&value), "{value}");
    let burden = shown.burden.unwrap();
    assert!(burden == 750 || (637..=712).contains(&burden), "{burden}");

    let weapon = info.weapon_profile.unwrap();
    assert_eq!((weapon.damage, weapon.variance as f32), (18, 0.63));
    assert_eq!(weapon.offsense, 1.03);
    assert!((32..=35).contains(&weapon.speed), "{}", weapon.speed);
    let floats = info.float_properties.unwrap().table;
    assert_eq!(floats[&PropertyFloat::WeaponDefense], 1.01);
}

#[tokio::test]
async fn a_corpse_has_a_crossbow_that_is_better_than_others() {
    let mut crossbows = pine_weapons(LIGHT_CROSSBOW);
    crossbows.weapon = Some(WeaponRecord {
        damages: None,
        variances: None,
        attacks: None,
        defenses: Some(always(5)),
        factors: Some(always(220)),
        mana_conversions: None,
        faster: 1,
    });
    let (crossbow, info) = found(crossbows, Tables::default()).await;
    assert_eq!(crossbow.weenie_description.name, "Light Crossbow");
    let weapon = info.weapon_profile.unwrap();
    assert_eq!((weapon.damage, weapon.modifier as f32), (0, 2.2));
    assert_eq!((weapon.offsense, weapon.max_velocity as f32), (1.0, 24.9));
    assert!((55..=60).contains(&weapon.speed), "{}", weapon.speed);
    let floats = info.float_properties.unwrap().table;
    assert_eq!(floats[&PropertyFloat::WeaponDefense], 1.05);
}

/// Magic axes always have Blood Drinker II and Defender I here. The rest follows from these: how strong they are, how much
/// mana fits, and what they need. The numbers are around those of captured ones.
#[tokio::test]
async fn a_corpse_has_an_axe_with_spells() {
    let spell = |slot, spell, level, name: &str| MagicRecord {
        slot,
        spell,
        level,
        chance: 1.0,
        name: name.into(),
    };
    let axes = DetailsRecord {
        magic: Some(vec![
            spell(1, 1612, 2, "Blood Drinker"),
            spell(2, 1599, 1, "Defender"),
        ]),
        ..pine_weapons(WAR_AXE)
    };
    let (axe, info) = found(axes, Tables::default()).await;
    let shown = &axe.weenie_description;
    assert_eq!(shown.name, "War Axe");
    assert_eq!(shown.effects, Some(IconHighlight::MAGICAL));

    let spells = info.spell_book.unwrap().list;
    let spells: Vec<_> = spells.iter().map(|it| it.id.0).collect();
    assert_eq!(spells, [1612, 1599]);
    let ints = info.int_properties.unwrap().table;
    let spellcraft = ints[&PropertyInt::ItemSpellcraft];
    assert!((45..=55).contains(&spellcraft), "{spellcraft}");
    let skill = ints[&PropertyInt::ItemSkillLevelLimit];
    assert_eq!(skill, spellcraft + 20);
    let lore = ints[&PropertyInt::ItemDifficulty];
    assert!((0..=18).contains(&lore), "{lore}");
    // 6 to 15 times 20, and a third more for workmanship 4
    let mana = ints[&PropertyInt::ItemMaxMana];
    assert!((161..=401).contains(&mana), "{mana}");
    assert_eq!(ints[&PropertyInt::ItemCurMana], mana);
    // As a plain one, and 2 for each point of mana and 10 for each level of the spells
    let more = 2 * mana + 30;
    let value = ints[&PropertyInt::Value];
    assert!((402 + more..=529 + more).contains(&value), "{value}");
    let text = &info.string_properties.unwrap().table[&PropertyString::LongDesc];
    assert_eq!(text, "War Axe of Blood Drinker");
}

/// What someone's Staff of Flame could be like: it casts, and has a spell of its own.
#[tokio::test]
async fn a_corpse_has_a_staff_that_casts() {
    let spell = |slot, spell, level, name: &str| MagicRecord {
        slot,
        spell,
        level,
        chance: 1.0,
        name: name.into(),
    };
    let staffs = DetailsRecord {
        item: STAFF,
        materials: always(MaterialType::Silver as u32),
        colors: None,
        armors: None,
        worth: 200.0,
        lighter: 0,
        magic: Some(vec![spell(1, 81, 2, "Flame"), spell(2, 1475, 1, "")]),
        ..copper_girths()
    };
    let (staff, info) = found(staffs, Tables::default()).await;
    let shown = &staff.weenie_description;
    assert_eq!(shown.effects, Some(IconHighlight::MAGICAL));
    assert_eq!(shown.spell_id.map(|it| it.0), Some(81));
    let spells = info.spell_book.unwrap().list;
    let spells: Vec<_> = spells.iter().map(|it| it.id.0).collect();
    assert_eq!(spells, [81, 1475]);
    let text = &info.string_properties.unwrap().table[&PropertyString::LongDesc];
    assert_eq!(text, "Staff of Flame");
    let ints = info.int_properties.unwrap().table;
    assert!(!ints.contains_key(&PropertyInt::ItemSkillLevelLimit));
    // 6 to 15 times 5 times 10, and a third more for workmanship 4
    let mana = ints[&PropertyInt::ItemMaxMana];
    assert!((401..=1001).contains(&mana), "{mana}");
}

/// It has no spells, so nobody can cast any with it.
#[tokio::test]
async fn a_corpse_has_a_plain_staff() {
    let staffs = DetailsRecord {
        item: STAFF,
        materials: always(MaterialType::Silver as u32),
        colors: None,
        armors: None,
        worth: 200.0,
        lighter: 0,
        weapon: Some(WeaponRecord {
            defenses: Some(always(3)),
            mana_conversions: Some(always(2)),
            ..WeaponRecord::default()
        }),
        ..copper_girths()
    };
    let (staff, info) = found(staffs, Tables::default()).await;
    let shown = &staff.weenie_description;
    assert_eq!((&*shown.name, shown.burden), ("Staff", Some(50)));
    assert_eq!(
        (shown.spell_id.is_none(), shown.effects.is_none()),
        (true, true)
    );
    // 133.3, and 0.7 to 1.25 times what 112.7 is with workmanship 4
    let value = shown.value.unwrap();
    assert!((247..=337).contains(&value), "{value}");
    let floats = info.float_properties.unwrap().table;
    assert_eq!(floats[&PropertyFloat::WeaponDefense], 1.03);
    let conversion = floats[&PropertyFloat::ManaConversionMod];
    assert_eq!(conversion as f32, 0.02);
    assert!(info.spell_book.is_none());
}

/// Something of linen that always rolls the same, apart from its burden and value.
fn linen(item: u32) -> DetailsRecord {
    DetailsRecord {
        item,
        materials: always(MaterialType::Linen as u32),
        colors: None,
        armors: None,
        worth: 10.0,
        lighter: 0,
        ..copper_girths()
    }
}

#[tokio::test]
async fn a_corpse_has_gloves_with_an_armor_level_of_their_own() {
    let gloves = DetailsRecord {
        armors: Some(always(200)),
        worth: 2950.0,
        lighter: 1,
        ..linen(CLOTH_GLOVES)
    };
    let (gloves, info) = found(gloves, Tables::default()).await;
    let shown = &gloves.weenie_description;
    assert_eq!(shown.name, "Cloth Gloves");
    assert_eq!(shown.material, Some(MaterialType::Linen));
    let value = shown.value.unwrap();
    assert!((1652..=4425).contains(&value), "{value}");
    let burden = shown.burden.unwrap();
    assert!(burden == 38 || (32..=36).contains(&burden), "{burden}");
    let ints = info.int_properties.unwrap().table;
    assert!((195..=205).contains(&ints[&PropertyInt::ArmorLevel]));
}

/// Its value also depends on the workmanship, as nothing else makes it better.
#[tokio::test]
async fn a_corpse_has_a_doublet_without_armor() {
    let (doublet, info) = found(linen(DOUBLET), Tables::default()).await;
    let shown = &doublet.weenie_description;
    assert_eq!((&*shown.name, shown.burden), ("Doublet", Some(38)));
    // 6.7, and 0.7 to 1.25 times what 38.3 is with workmanship 4
    let value = shown.value.unwrap();
    assert!((46..=76).contains(&value), "{value}");
    let ints = info.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::ArmorLevel], 0);
    let armor = info.armor_profile.unwrap();
    let protects = [armor.prot_slashing, armor.prot_piercing, armor.prot_acid];
    assert_eq!(protects, [0.8, 0.8, 0.1]);
}

/// Then nobody knows which icon goes with a color.
#[tokio::test]
async fn items_have_their_usual_color_until_the_operator_imports_looks() {
    // The second has some, but not the one that the item should have.
    for looks in [Tables::default(), girth_looks(&[39])] {
        let (girth, _) = found(copper_girths(), looks).await;
        let shown = &girth.weenie_description;
        assert_eq!(shown.material, Some(MaterialType::Copper));
        assert_eq!(shown.icon.0 & 0xFF_FFFF, 0x12EE);
    }
}

/// The monsters come with the next player then, rather than without the colors of their treasure.
#[tokio::test]
async fn monsters_with_treasure_wait_until_the_store_knows_the_looks() {
    let monster = MonsterRecord {
        treasure: 1,
        mundane: hoard(0, APPLE, 1),
        plain: hoard(1, CHAINMAIL_GIRTH, 1),
        magic: hoard(0, APPLE, 1),
        ..with_drops(&[])
    };
    let test = world(vec![monster.clone()]).await;
    let sees = |received: &[Received]| {
        let objects = received.iter().filter(|(it, _)| *it == CREATE_OBJECT);
        let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
        objects.any(|it| it.object_id.0 == monster.id)
    };
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    let mut ari = test.server.log_in("alice").await;
    assert!(!sees(&ari.enter(test.ari).await));
    assert!(ari.log().contains("STORE_ERROR monsters"));
    test.store.failing_clothing.store(false, Ordering::Relaxed);
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.log_in("bob").await;
    assert!(sees(&bob.enter(bo).await));
}

/// Only that item is left out, and the log says which one.
#[tokio::test]
async fn the_log_names_a_treasure_item_that_makes_no_sense() {
    let monster = MonsterRecord {
        treasure: 1,
        mundane: hoard(0, APPLE, 1),
        plain: hoard(1, CHAINMAIL_GIRTH, 1),
        magic: hoard(0, APPLE, 1),
        ..with_drops(&[(APPLE, 1)])
    };
    let mut bad = copper_girths();
    bad.materials[0].chance = 0.5;
    let store = MemoryStore::new()
        .with_monsters(vec![monster.clone()])
        .with_treasure_details(vec![bad]);
    let test = Test::with_store(store).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let log = ari.log();
    let line = format!("UNUSABLE_TREASURE_ITEM 1 {CHAINMAIL_GIRTH}");
    assert_eq!(log.matches(&line).count(), 1, "{log}");
    let corpse = slay(&test, &mut ari, monster.id).await.object_id.0;
    assert_eq!(open(&mut ari, corpse).await.len(), 1);
}

/// Many monsters share a type, so a single wrong row leaves out all of them. The log says which
/// type that was, once.
#[tokio::test]
async fn the_log_names_a_treasure_type_that_makes_no_sense() {
    let mut mundane = hoard(1, PYREAL, 7);
    mundane.kinds[0].chance = 0.9;
    let bad = MonsterRecord {
        treasure: 453,
        mundane,
        ..prey()
    };
    let another = MonsterRecord {
        id: bad.id + 1,
        ..bad.clone()
    };
    let good = MonsterRecord {
        id: bad.id + 2,
        ..prey()
    };
    let test = world(vec![bad.clone(), another.clone(), good.clone()]).await;
    let log = test.play().await.log();
    assert_eq!(log.matches("UNUSABLE_TREASURE 453").count(), 1, "{log}");
    for (id, count) in [(bad.id, 1), (another.id, 1), (good.id, 0)] {
        let line = format!("UNUSABLE_MONSTER 0x{id:08X}");
        assert_eq!(log.matches(&line).count(), count, "{log}");
    }
}

/// Nothing else is in there, even if all of its trophies are.
#[tokio::test]
async fn skulkers_leave_only_trophies_and_random_treasure() {
    const DRUDGE_CHARM: u32 = 3669;
    const PEPPERMINT_STICK: u32 = 13222;
    const ACADEMY_STAMP: u32 = 20854;
    let mut monster = MonsterRecord {
        treasure: 1,
        mundane: hoard(1, PYREAL, 7),
        plain: hoard(0, APPLE, 1),
        magic: hoard(0, APPLE, 1),
        ..prey()
    };
    for drop in &mut monster.drops {
        drop.chance = 1.0;
    }
    let test = world(vec![monster.clone()]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await.object_id.0;
    assert_eq!(open(&mut ari, corpse).await.len(), 4);
    let items = test.store.inner.list_items(corpse).await.unwrap();
    let mut items: Vec<_> = items.iter().map(|it| (it.class, it.amount)).collect();
    items.sort_unstable();
    let trophies = [DRUDGE_CHARM, PEPPERMINT_STICK, ACADEMY_STAMP].map(|class| (class, 1));
    assert_eq!(items, [&[(PYREAL, 7)], &trophies[..]].concat());
}

/// The operator can have a monster leave such items. What these two are like is from captures.
#[tokio::test]
async fn a_corpse_has_items_with_workmanship() {
    let mut monster = with_drops(&[(CHAINMAIL_GIRTH, 1), (WAR_AXE, 1)]);
    for (drop, values) in monster.drops.iter_mut().zip([
        "value=2030;armor=130;material=64;workmanship=3",
        "value=583;burden=700;damage=16;melee_defense=2;attack=4;material=76;workmanship=5",
    ]) {
        drop.own_values = values.into();
    }
    let test = world(vec![monster.clone()]).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let corpse = slay(&test, &mut ari, monster.id).await.object_id.0;
    let opened = ari.send(use_object(corpse)).await;
    let opcode = S2CMessage::ItemCreateObject as u32;
    let items = opened.iter().filter(|(other, _)| *other == opcode);
    let items = items.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let items: Vec<_> = items
        .map(|it| (it.object_id.0, it.weenie_description))
        .collect();
    let shown = items
        .iter()
        .map(|(_, it)| (&*it.name, it.value, it.workmanship, it.material.clone()));
    let expected = [
        (
            "Chainmail Girth",
            Some(2030),
            Some(3.0),
            Some(MaterialType::Steel),
        ),
        ("War Axe", Some(583), Some(5.0), Some(MaterialType::Pine)),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), expected);
    let burdens = items.iter().map(|(_, it)| it.burden);
    assert_eq!(burdens.collect::<Vec<_>>(), [Some(466), Some(700)]);

    // They stay as they are for whoever takes them.
    let [(girth, _), (axe, _)] = &items[..] else {
        panic!("{items:?}");
    };
    for item in [*girth, *axe] {
        ari.send(put(item, test.ari, 0)).await;
        assert!(test.has().await.contains(&(item, 1, 0)));
    }
    let info = appraise(&mut ari, *girth).await;
    let ints = info.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::ArmorLevel], 130);
    assert_eq!(ints[&PropertyInt::ItemWorkmanship], 3);
    let info = appraise(&mut ari, *axe).await;
    let weapon = info.weapon_profile.unwrap();
    assert_eq!((weapon.damage, weapon.variance as f32), (16, 0.93));
    assert_eq!(weapon.offsense, 1.04);
    let floats = info.float_properties.unwrap().table;
    assert_eq!(floats[&PropertyFloat::WeaponDefense], 1.02);
    let ints = info.int_properties.unwrap().table;
    assert_eq!(ints[&PropertyInt::ItemWorkmanship], 5);
}

/// As one that lies in the world: a quest item from a monster's corpse gives a stamp, and
/// nobody can take the next one until they waited. ACE does that too.
#[tokio::test]
async fn nobody_takes_a_quest_item_from_a_corpse_again_too_early() {
    const AXE: u32 = 5027;
    const QUEST: &str = "AxeBrogordQuest";
    let twin = MonsterRecord {
        id: prey().id + 1,
        ..with_drops(&[(AXE, 1), (APPLE, 1)])
    };
    let test = world(vec![with_drops(&[(AXE, 1), (APPLE, 1)]), twin.clone()]).await;
    let mut alice = test.play().await;
    enter(&mut alice).await;
    let mut taken = Vec::new();
    for (id, is_first) in [(prey().id, true), (twin.id, false)] {
        let corpse = slay(&test, &mut alice, id).await.object_id.0;
        let stamp = test.store.inner.stamp(test.ari, QUEST).await.unwrap();
        assert_eq!(stamp.is_none(), is_first);
        let seen = news(&alice.send(use_object(corpse)).await);
        let items = seen.iter().find_map(|it| match it {
            Told::Holds(id, items) if *id == corpse => Some(items.clone()),
            _ => None,
        });
        let items = items.unwrap();
        let received = alice.send(put(items[0], test.ari, 0)).await;
        if is_first {
            let stamp = test.store.inner.stamp(test.ari, QUEST).await.unwrap();
            assert_eq!(stamp.unwrap().times, 1);
            taken.push(items[0]);
        } else {
            let refused = told(&received);
            let reason = WeenieError::YouHaveSolvedThisQuestTooRecently;
            let [
                Told::Mistake(why),
                Told::Text(text),
                Told::Refused(item, last),
            ] = &refused[..]
            else {
                panic!("{refused:?}");
            };
            assert_eq!((why, *item, last), (&reason, items[0], &reason));
            assert!(text.starts_with("You may complete this quest again in 19h 59m "));
            // Other items are for everyone.
            alice.send(put(items[1], test.ari, 0)).await;
        }
        alice.send(use_object(corpse)).await;
    }
    let has = test.has().await;
    assert!(has.iter().any(|(id, ..)| *id == taken[0]));
    assert_eq!(has.len(), 2, "one axe and one apple");
}
