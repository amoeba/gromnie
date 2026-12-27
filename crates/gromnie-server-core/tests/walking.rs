//! Integration tests for walking up to something that's too far away, before the
//! character does something with it. The messages are those that retail servers sent
//! in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    CombatMode, Command, GameAction, GameEvent, S2CMessage, SkillId, StanceMode, WeenieError,
};
use asheron_rs::messages::s2c::MovementSetObjectMovement;
use asheron_rs::types::{MoveToMovementParameters, MovementData, MovementDataType6};
use common::allegiance::{events, words};
use common::items::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::skills;
use gromnie_server_core::store::{Played, Store};

const JUMP: u32 = GameAction::MovementJump as u32;
/// This one takes no time.
const RECALL: u32 = GameAction::CharacterTeleToMarketplace as u32;
const DONE: Told = Told::Used(WeenieError::None);
/// In the captures, uses that didn't happen ended with one of these before `DONE`: the
/// first when the player moved, the other when they did something else.
const LOST: Told = Told::Mistake(WeenieError::CantGetThere);
const CANCELLED: Told = Told::Mistake(WeenieError::ActionCancelled);
const WALK_FORWARD: u32 = 0x4500_0005;
const TURN_RIGHT: u32 = 0x6500_000D;

/// An NPC this far north of where characters enter the world. It says one line.
fn npc(meters: f32) -> NpcRecord {
    let [greeter, ..] = temporary();
    NpcRecord {
        x: SPAWN[0],
        y: SPAWN[1] + meters,
        shop: None,
        emotes: Vec::new(),
        ..greeter
    }
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// Say that the character got this far north by itself.
async fn walk_to(test: &Test, player: &mut Player, number: u32, meters: f32) -> Vec<Received> {
    test.server.wait(1);
    let [x, y, z] = SPAWN;
    player.send(stand_at(number, [x, y + meters, z])).await
}

/// The number that a client reports once it heard about this. In the captures, all did.
fn control(received: &[Received], id: u32) -> u16 {
    let motions = received.iter().filter(|(opcode, _)| *opcode == MOTION);
    let mut motions = motions.map(|(_, payload)| read::<MovementSetObjectMovement>(payload));
    let last = motions.rfind(|motion| motion.object_id.0 == id);
    match last.unwrap().movement_data {
        MovementData::Type0(motion) => motion.object_server_control_sequence,
        MovementData::Type6(walk) => walk.object_server_control_sequence,
        other => panic!("{other:?}"),
    }
}

/// Say that the player presses a key or none, and what the client heard about last.
async fn press(player: &mut Player, number: u32, key: Option<u32>, control: u16) -> Vec<Received> {
    let mut standing = stand_at(number, SPAWN);
    let end = standing.len();
    standing[end - 10..end - 8].copy_from_slice(&control.to_le_bytes());
    // What comes after the number and the kind of the action is the same.
    let place = &standing[end - 44..];
    let flag = match key {
        None => 0,
        Some(TURN_RIGHT) => 0x100,
        Some(_) => 0x4,
    };
    let mut data = words(&[number, GameAction::MovementMoveToState as u32]);
    data.extend(words(&[0x3 | flag, 1, 0x8000_003D]));
    data.extend(key.into_iter().flat_map(u32::to_le_bytes));
    data.extend(place);
    player.send(message(0xF7B1, &data)).await
}

/// Say that the character jumps where characters enter the world.
fn jump(number: u32, control: u16) -> Vec<u8> {
    let mut standing = stand_at(number, SPAWN);
    let end = standing.len();
    standing[end - 10..end - 8].copy_from_slice(&control.to_le_bytes());
    let place = &standing[end - 44..end - 4];
    let mut data = words(&[number, JUMP]);
    data.extend([0.5f32, 0.0, 0.0, 5.0].map(f32::to_le_bytes).concat());
    data.extend(place);
    message(0xF7B1, &data)
}

fn motions(received: &[Received], id: u32) -> Vec<MovementData> {
    let motions = received.iter().filter(|(opcode, _)| *opcode == MOTION);
    let motions = motions.map(|(_, payload)| read::<MovementSetObjectMovement>(payload));
    let own = motions.filter(|motion| motion.object_id.0 == id);
    own.map(|motion| motion.movement_data).collect()
}

/// The only walk that a client is told about.
fn walk(received: &[Received], id: u32) -> MovementDataType6 {
    let mut motions = motions(received, id);
    assert_eq!(motions.len(), 1, "{motions:?}");
    match motions.remove(0) {
        MovementData::Type6(walk) => walk,
        other => panic!("{other:?}"),
    }
}

/// Whether the client is told that its character stands still now.
fn stops(received: &[Received], id: u32) -> bool {
    let motions = motions(received, id);
    let stands = |motion: &MovementData| match motion {
        MovementData::Type0(motion) => motion.state.forward_command.is_none(),
        _ => false,
    };
    motions.last().is_some_and(stands)
}

/// What the client is told, apart from how characters move, where they are, and
/// whether they're hidden.
fn without_motions(received: Vec<Received>) -> Vec<Told> {
    const STATE: u32 = S2CMessage::ItemSetState as u32;
    const POSITION: u32 = S2CMessage::MovementPositionEvent as u32;
    let rest = received.into_iter().filter(|(opcode, payload)| {
        let is_character = payload[3] & 0x80 == 0;
        !(*opcode == MOTION || [STATE, POSITION].contains(opcode) && is_character)
    });
    told(&rest.collect::<Vec<_>>())
}

/// How many events of this kind the client is told about.
fn told_events(received: &[Received], kind: GameEvent) -> usize {
    events(received, kind as u32).len()
}

fn distances(how: &MoveToMovementParameters) -> [f32; 6] {
    [
        how.distance_to_object,
        how.min_distance,
        how.fail_distance,
        how.animation_speed,
        how.walk_run_threshold,
        how.desired_heading,
    ]
}

async fn ready(npcs: Vec<NpcRecord>) -> (Test, Player) {
    let test = Test::with_npcs(npcs).await;
    let mut ari = test.play().await;
    ari.pushed();
    (test, ari)
}

#[tokio::test]
async fn a_player_walks_up_to_an_npc_and_then_uses_it() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.pushed();
    ari.pushed();

    let received = ari.send(use_it(npc.id)).await;
    let how = walk(&received, test.ari);
    assert_eq!(how.target.0, npc.id);
    assert_eq!(how.origin.landcell.0, npc.cell);
    assert_eq!(how.origin.location.y, npc.y);
    assert_eq!((how.autonomous, how.stance), (0, StanceMode::NonCombat));
    assert_eq!(how.move_to_params.bitmember, 0x0041_EE4F);
    let expected = [3.0, 0.0, f32::MAX, 1.0, 15.0, 0.0];
    assert_eq!(distances(&how.move_to_params), expected);
    assert!((how.my_run_rate - 1.1919).abs() < 1e-4);
    assert_eq!(without_motions(received), [], "the client has to wait");
    assert_eq!(walk(&bob.pushed(), test.ari).target.0, npc.id);

    let received = walk_to(&test, &mut ari, 1, 6.0).await;
    assert_eq!(without_motions(received), []);
    // Within 3 m and a bit for how wide both are
    let received = walk_to(&test, &mut ari, 2, 8.0).await;
    let said = Told::Says(npc.id, npc.greeting.clone());
    assert_eq!(without_motions(received), [DONE, said]);
    // Only once
    let received = walk_to(&test, &mut ari, 3, 8.5).await;
    assert_eq!(without_motions(received), []);
    assert_eq!(ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn nobody_walks_to_an_npc_that_is_near() {
    let npc = npc(4.4);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let received = ari.send(use_it(npc.id)).await;
    assert!(motions(&received, test.ari).is_empty());
    let said = Told::Says(npc.id, npc.greeting.clone());
    assert_eq!(told(&received), [DONE, said]);
}

#[tokio::test]
async fn a_player_walks_up_to_an_item_and_then_picks_it_up() {
    let (test, mut ari) = ready(vec![]).await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = {
        ari.log_off().await;
        test.play().await
    };
    tell(&mut ari, drop_item(apples)).await;
    walk_to(&test, &mut ari, 1, 10.0).await;
    ari.pushed();

    let received = ari.send(put(apples, test.ari, 0)).await;
    let how = walk(&received, test.ari);
    assert_eq!(how.target.0, apples);
    assert_eq!(how.move_to_params.bitmember, 0x0041_EE0F);
    let expected = [0.6, 0.0, f32::MAX, 1.0, 15.0, 0.0];
    assert_eq!(distances(&how.move_to_params), expected);
    assert_eq!(without_motions(received), []);

    assert_eq!(
        without_motions(walk_to(&test, &mut ari, 2, 4.0).await),
        [],
        "4 m is too far"
    );
    assert_eq!(test.has().await, []);
    let received = walk_to(&test, &mut ari, 3, 1.5).await;
    let taken = [
        Told::Burden(250),
        Told::Contains(apples, test.ari, 0),
        Told::Taken(apples),
        Told::ContainerIs(apples, test.ari),
    ];
    assert_eq!(without_motions(received), taken);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

#[tokio::test]
async fn an_item_that_someone_else_took_meanwhile_is_not_picked_up() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    tell(&mut ari, drop_item(apples)).await;
    walk_to(&test, &mut ari, 1, 10.0).await;
    ari.send(put(apples, test.ari, 0)).await;
    bob.pushed();
    assert_eq!(tell(&mut bob, put(apples, bo, 0)).await.len(), 4);
    let received = walk_to(&test, &mut ari, 2, 9.0).await;
    let gone = Told::Refused(apples, WeenieError::IllegalInventoryTransaction);
    assert!(stops(&received, test.ari));
    let told = without_motions(received);
    assert_eq!(told, [Told::Vanishes(apples), gone]);
    assert_eq!(test.has().await, []);
}

#[tokio::test]
async fn moving_ends_the_walk() {
    let npc = npc(12.0);
    for key in [WALK_FORWARD, TURN_RIGHT] {
        let (test, mut ari) = ready(vec![npc.clone()]).await;
        let control = control(&ari.send(use_it(npc.id)).await, test.ari);
        // The player let go of a key before the walk began.
        let received = press(&mut ari, 1, None, control).await;
        assert_eq!(without_motions(received), []);
        let received = press(&mut ari, 2, Some(key), control).await;
        assert!(motions(&received, test.ari).is_empty(), "they go on");
        assert_eq!(without_motions(received), [LOST, DONE], "{key:x}");
        let received = walk_to(&test, &mut ari, 3, 10.0).await;
        assert_eq!(without_motions(received), []);
    }
}

#[tokio::test]
async fn jumping_ends_the_walk() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let control = control(&ari.send(use_it(npc.id)).await, test.ari);
    let received = ari.send(jump(1, control)).await;
    assert_eq!(without_motions(received), [LOST, DONE]);
    let received = walk_to(&test, &mut ari, 2, 10.0).await;
    assert_eq!(without_motions(received), []);
}

#[tokio::test]
async fn who_never_arrives_gets_an_answer_and_stops() {
    let npc = npc(12.0);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    tell(&mut ari, drop_item(apples)).await;
    let failed = Told::Refused(apples, WeenieError::CantGetThere);
    assert_eq!(WeenieError::CantGetThere as u32, 0x39);
    assert_eq!(WeenieError::ActionCancelled as u32, 0x36);
    walk_to(&test, &mut ari, 1, -6.0).await;
    for (message, answer) in [
        (use_it(npc.id), vec![LOST, DONE]),
        (put(apples, test.ari, 0), vec![failed]),
    ] {
        ari.send(message).await;
        assert_eq!(ari.conn.wakes_in().unwrap().as_secs(), 15);
        let received = ari.wake().await;
        assert!(stops(&received, test.ari));
        assert_eq!(without_motions(received), answer);
        assert_eq!(ari.conn.wakes_in(), None);
    }
}

#[tokio::test]
async fn doing_something_else_ends_the_walk() {
    let far = npc(12.0);
    let near = NpcRecord {
        id: far.id + 1,
        greeting: "Hello.".into(),
        ..npc(2.0)
    };
    let (test, mut ari) = ready(vec![far.clone(), near.clone()]).await;

    // Something near: the character stays.
    ari.send(use_it(far.id)).await;
    let received = ari.send(use_it(near.id)).await;
    assert!(stops(&received, test.ari));
    let said = Told::Says(near.id, near.greeting.clone());
    assert_eq!(without_motions(received), [CANCELLED, DONE, DONE, said]);

    // The same again starts again.
    ari.send(use_it(far.id)).await;
    let received = ari.send(use_it(far.id)).await;
    assert!(matches!(
        motions(&received, test.ari)[..],
        [_, MovementData::Type6(_)]
    ));
    assert_eq!(without_motions(received), [CANCELLED, DONE]);

    // An attack, even if it's refused
    let attack = GameAction::CombatTargetedMeleeAttack;
    let received = ari.send(action(attack, &[far.id, 1, 0])).await;
    assert!(received.iter().any(|(opcode, _)| *opcode == MOTION));
    assert_eq!(ari.conn.wakes_in(), None);

    test.server.wait(10);
    ari.send(use_it(far.id)).await;
    ari.send(game_action(RECALL, &[])).await;
    assert_eq!(ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn someone_ready_to_fight_walks_too() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let mode = [CombatMode::MELEE.bits()];
    ari.send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    let received = ari.send(use_it(npc.id)).await;
    assert_eq!(walk(&received, test.ari).stance, StanceMode::HandCombat);
}

#[tokio::test]
async fn logging_off_ends_the_walk() {
    let npc = npc(12.0);
    let (_test, mut ari) = ready(vec![npc.clone()]).await;
    ari.send(use_it(npc.id)).await;
    ari.start_log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Some things are so wide that the client stops a bit further away.
#[tokio::test]
async fn who_stops_a_bit_too_early_still_does_it() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let said = Told::Says(npc.id, npc.greeting.clone());
    ari.send(use_it(npc.id)).await;
    let received = walk_to(&test, &mut ari, 1, 7.2).await;
    assert_eq!(without_motions(received), [], "still walking");
    test.server.wait(1);
    assert_eq!(without_motions(ari.woken().await), []);
    walk_to(&test, &mut ari, 2, 7.3).await;
    // The same place again
    walk_to(&test, &mut ari, 3, 7.3).await;
    assert_eq!(ari.conn.wakes_in().unwrap().as_secs(), 1);
    let received = ari.wake().await;
    assert!(stops(&received, test.ari));
    assert_eq!(without_motions(received), [DONE, said]);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Such as gromnie-client, which can't walk.
#[tokio::test]
async fn a_client_that_never_walks_can_use_what_is_within_5_meters() {
    let npc = npc(4.9);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let received = ari.send(use_it(npc.id)).await;
    assert_eq!(walk(&received, test.ari).target.0, npc.id);
    assert_eq!(ari.conn.wakes_in().unwrap().as_secs(), 2);
    let said = Told::Says(npc.id, npc.greeting.clone());
    assert_eq!(without_motions(ari.wake().await), [DONE, said]);

    tell(&mut ari, drop_item(apples)).await;
    walk_to(&test, &mut ari, 1, -4.9).await;
    ari.send(put(apples, test.ari, 0)).await;
    assert_eq!(without_motions(ari.wake().await).len(), 4);
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

/// The server tells the client how its character moves then, which replaces the walk.
#[tokio::test]
async fn other_motions_end_the_walk() {
    let npc = npc(12.0);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let flour = test.give(FLOUR, 1).await;
    let water = test.give(WATER, 1).await;
    let mut ari = test.play().await;
    let mode = GameAction::CombatChangeCombatMode;
    for message in [
        action(mode.clone(), &[CombatMode::MELEE.bits()]),
        action(mode, &[CombatMode::NON_COMBAT.bits()]),
        action(GameAction::InventoryUseWithTargetEvent, &[flour, water]),
        action(GameAction::CharacterEnterPKLite, &[]),
    ] {
        test.server.wait(10);
        ari.send(use_it(npc.id)).await;
        let received = ari.send(message).await;
        assert!(opcodes(&received).contains(&MOTION));
        assert_eq!(told_events(&received, GameEvent::ItemUseDone), 1);
        ari.wake().await; // Whatever that takes
        let received = walk_to(&test, &mut ari, test.server.now() as u32, 0.0).await;
        assert!(!opcodes(&received).contains(&GAME_EVENT));
    }
}

/// The client hears about the stance before the walk then, so it still walks.
#[tokio::test]
async fn a_fight_that_ended_before_the_walk_does_not_end_it() {
    let npc = npc(12.0);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    let mode = GameAction::CombatChangeCombatMode;
    ari.send(action(mode, &[CombatMode::MELEE.bits()])).await;
    ari.send(wear(dagger, HAND)).await;
    let received = ari.send(use_it(npc.id)).await;
    assert!(matches!(
        motions(&received, test.ari)[..],
        [MovementData::Type0(_), MovementData::Type6(_)]
    ));
    assert_eq!(told_events(&received, GameEvent::ItemUseDone), 0);
    let received = walk_to(&test, &mut ari, 1, 10.0).await;
    let said = Told::Says(npc.id, npc.greeting.clone());
    assert_eq!(without_motions(received), [DONE, said]);
}

/// Holding something ends a fight with bare hands, and the client is told to stand.
#[tokio::test]
async fn the_end_of_a_fight_ends_the_walk() {
    let npc = npc(12.0);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    let mode = GameAction::CombatChangeCombatMode;
    ari.send(action(mode, &[CombatMode::MELEE.bits()])).await;
    ari.send(use_it(npc.id)).await;
    let mut received = ari.send(wear(dagger, HAND)).await;
    received.extend(ari.pushed());
    assert!(opcodes(&received).contains(&MOTION));
    let done = told_events(&received, GameEvent::ItemUseDone);
    assert_eq!(done, 1);
    assert_eq!(ari.conn.wakes_in(), None);

    // In peace, it doesn't matter.
    ari.send(use_it(npc.id)).await;
    ari.send(put(dagger, test.ari, 0)).await;
    assert!(ari.conn.wakes_in().is_some());
}

#[tokio::test]
async fn others_see_someone_walk_who_was_in_the_air() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.send(jump(1, 0)).await;
    bob.pushed();
    ari.send(use_it(npc.id)).await;
    let mut seen = bob.pushed();
    walk_to(&test, &mut ari, 2, 0.5).await;
    seen.extend(bob.pushed());
    let last = motions(&seen, test.ari).pop();
    assert!(matches!(last, Some(MovementData::Type6(_))), "{last:?}");
}

/// The player let go of a key before the walk began.
#[tokio::test]
async fn letting_go_of_a_key_does_not_hide_the_walk_from_others() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    press(&mut ari, 1, Some(WALK_FORWARD), 0).await;
    bob.pushed();
    let control = control(&ari.send(use_it(npc.id)).await, test.ari);
    walk(&bob.pushed(), test.ari);
    press(&mut ari, 2, None, control).await;
    test.server.wait(1);
    assert_eq!(motions(&bob.pushed(), test.ari).len(), 0);
    // Moving still shows.
    press(&mut ari, 3, Some(WALK_FORWARD), control).await;
    let seen = motions(&bob.pushed(), test.ari);
    assert!(matches!(seen[..], [MovementData::Type0(_)]), "{seen:?}");
}

/// The client starts to walk when it hears about that, whatever it did before.
#[tokio::test]
async fn what_the_player_did_before_the_client_heard_of_the_walk_does_not_end_it() {
    let npc = npc(12.0);
    let said = Told::Says(npc.id, npc.greeting.clone());
    for jumps in [false, true] {
        let (test, mut ari) = ready(vec![npc.clone()]).await;
        let bo = test.server.add("bob", "Bo").await;
        let mut bob = test.server.enter("bob", bo).await;
        bob.pushed();
        let before = control(&ari.send(use_it(npc.id)).await, test.ari) - 1;
        walk(&bob.pushed(), test.ari);
        let received = if jumps {
            ari.send(jump(1, before)).await
        } else {
            press(&mut ari, 1, Some(WALK_FORWARD), before).await
        };
        assert_eq!(without_motions(received), []);
        if !jumps {
            test.server.wait(1);
            assert_eq!(motions(&bob.pushed(), test.ari).len(), 0);
        }
        let received = walk_to(&test, &mut ari, 2, 10.0).await;
        assert_eq!(without_motions(received), [DONE, said.clone()]);
    }
}

/// The client is told to stand, as someone can't get ready to fight then.
#[tokio::test]
async fn others_see_someone_stop_who_is_turning_into_a_player_killer_lite() {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    for start in [
        GameAction::CharacterLoginCompleteNotification,
        GameAction::CharacterEnterPKLite,
    ] {
        ari.send(action(start, &[])).await;
    }
    assert!(ari.conn.wakes_in().is_some(), "it has begun");
    bob.pushed();
    ari.send(use_it(npc.id)).await;
    walk(&bob.pushed(), test.ari);
    let mode = GameAction::CombatChangeCombatMode;
    let received = ari.send(action(mode, &[CombatMode::MELEE.bits()])).await;
    assert_eq!(told_events(&received, GameEvent::ItemUseDone), 1);
    test.server.wait(1);
    assert!(stops(&bob.pushed(), test.ari));
}

const HANDY_HEALING_KIT: u32 = 628;

async fn learn_to_heal(test: &Test) {
    let mut stats = CharacterStats::new();
    let healing = skills::info(SkillId::Healing as u32).unwrap();
    let price = healing.training_cost;
    stats.train_skill(healing, price, 1).unwrap();
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
}

async fn hurt(test: &Test, id: u32) {
    let hurt = Played {
        vitals: Some([10, 60, 60]),
        ..Played::default()
    };
    test.store.inner.save_played(id, hurt).await.unwrap();
}

#[tokio::test]
async fn a_player_walks_up_to_whom_they_want_to_heal() {
    let test = Test::new().await;
    learn_to_heal(&test).await;
    let kit = test.give(HANDY_HEALING_KIT, 1).await;
    let mut ari = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    hurt(&test, bo).await;
    let mut bob = test.server.enter("bob", bo).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded.clone(), &[])).await;
    bob.send(action(loaded, &[])).await;
    test.server.wait(10);
    walk_to(&test, &mut bob, 1, 8.0).await;
    ari.pushed();

    let heal = action(GameAction::InventoryUseWithTargetEvent, &[kit, bo]);
    let received = ari.send(heal.clone()).await;
    assert_eq!(without_motions(received.clone()), []);
    let walk = walk(&received, test.ari);
    assert_eq!(walk.target.0, bo);
    // As for the only walk with a kit in the captures
    assert_eq!(walk.move_to_params.bitmember, 0x0041_EE0F);
    let expected = [0.0, 0.0, f32::MAX, 1.0, 15.0, 0.0];
    assert_eq!(distances(&walk.move_to_params), expected);

    let received = walk_to(&test, &mut ari, 1, 5.0).await;
    assert_eq!(without_motions(received), [], "3 m is too far");
    walk_to(&test, &mut ari, 2, 7.5).await;
    // The motion takes this long.
    let takes = ari.conn.wakes_in().unwrap().as_millis();
    assert!((2070..=2080).contains(&takes), "{takes}");
    ari.wake().await;
    assert_eq!(ari.conn.wakes_in(), None);
    let rest = test.store.inner.list_items(test.ari).await.unwrap();
    assert!(rest[0].uses.is_some(), "used once");

    // Those who don't get there keep it as it is.
    walk_to(&test, &mut bob, 2, 20.0).await;
    ari.pushed();
    let control = control(&ari.send(heal).await, test.ari);
    let received = press(&mut ari, 3, Some(WALK_FORWARD), control).await;
    assert_eq!(without_motions(received), [LOST, DONE]);
    let same = test.store.inner.list_items(test.ari).await.unwrap();
    assert_eq!(same[0].uses, rest[0].uses);
}

/// A healing kit too.
#[tokio::test]
async fn healing_ends_the_walk() {
    let far = npc(20.0);
    let id = far.id;
    let test = Test::with_npcs(vec![far]).await;
    let kit = test.give(HANDY_HEALING_KIT, 1).await;
    learn_to_heal(&test).await;
    hurt(&test, test.ari).await;
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    ari.pushed();
    walk(&ari.send(use_it(id)).await, test.ari);
    let heal = action(GameAction::InventoryUseWithTargetEvent, &[kit, test.ari]);
    let mut received = ari.send(heal).await;
    received.retain(|(opcode, payload)| {
        let over = GameEvent::CombatHandleAttackDoneEvent as u32;
        *opcode != GAME_EVENT || payload[8..12] != over.to_le_bytes()
    });
    // This is the answer about the NPC.
    assert_eq!(without_motions(received), [CANCELLED, DONE]);
    ari.wake().await;
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Food is used right away, wherever the character was going.
#[tokio::test]
async fn eating_ends_the_walk() {
    let far = npc(20.0);
    let id = far.id;
    let test = Test::with_npcs(vec![far]).await;
    let apples = test.give(APPLE, 2).await;
    for mode in [CombatMode::NON_COMBAT, CombatMode::MELEE] {
        let mut ari = test.play().await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        ari.send(action(loaded, &[])).await;
        ari.send(action(GameAction::CombatChangeCombatMode, &[mode.bits()]))
            .await;
        ari.pushed();
        walk(&ari.send(use_it(id)).await, test.ari);
        let eats = ari.send(use_it(apples)).await;
        // This is the answer about the NPC.
        assert_eq!(without_motions(eats), [CANCELLED, DONE], "{mode:?}");
        // Nothing is left to wait for once the meal is over.
        while ari.conn.wakes_in().is_some() {
            ari.wake().await;
        }
        assert!(told(&ari.pushed()).is_empty());
    }
}

/// Someone else, this far north, whom the player can see.
async fn someone(test: &Test, ari: &mut Player, meters: f32) -> (u32, Player) {
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    test.server.wait(10);
    walk_to(test, &mut bob, 1, meters).await;
    bob.pushed();
    ari.pushed();
    (bo, bob)
}

/// The numbers are those of all walks to give something in the captures.
#[tokio::test]
async fn a_player_walks_up_to_whoever_gets_something() {
    let flinrala = NpcRecord {
        y: SPAWN[1] + 8.0,
        ..wanting(APPLE, 200)
    };
    for to_npc in [false, true] {
        let test = Test::with_npcs(vec![flinrala.clone()]).await;
        let apples = test.give(APPLE, 5).await;
        let mut ari = test.play().await;
        let (bo, mut bob) = someone(&test, &mut ari, 8.0).await;
        let to = if to_npc { flinrala.id } else { bo };
        let received = ari.send(give(to, apples, 1)).await;
        assert_eq!(without_motions(received.clone()), []);
        let walk = walk(&received, test.ari);
        assert_eq!(walk.target.0, to);
        assert_eq!(walk.move_to_params.bitmember, 0x0041_EE4F);
        let expected = [0.6, 0.0, 100.0, 1.0, 15.0, 0.0];
        assert_eq!(distances(&walk.move_to_params), expected);

        let received = walk_to(&test, &mut ari, 1, 5.0).await;
        assert_eq!(without_motions(received), [], "3 m is too far");
        assert_eq!(test.has().await, [(apples, 5, 0)]);
        assert_eq!(
            told_events(&bob.pushed(), GameEvent::ItemServerSaysContainId),
            0
        );
        let received = walk_to(&test, &mut ari, 2, 7.0).await;
        assert!(!without_motions(received).is_empty());
        assert_eq!(test.has().await, [(apples, 4, 0)]);
        // The NPC has more to say.
        assert_eq!(ari.conn.wakes_in().is_some(), to_npc);
    }
}

/// The numbers are those of all walks to a trade in the captures.
#[tokio::test]
async fn a_player_walks_up_to_whom_they_want_to_trade_with() {
    let (test, mut ari) = ready(Vec::new()).await;
    let (bo, mut bob) = someone(&test, &mut ari, 8.0).await;
    let received = ari.send(open(bo)).await;
    assert_eq!(without_motions(received.clone()), []);
    let walk = walk(&received, test.ari);
    assert_eq!(walk.target.0, bo);
    assert_eq!(walk.move_to_params.bitmember, 0x0041_EE4F);
    let expected = [0.6, 0.0, f32::MAX, 1.0, 15.0, 0.0];
    assert_eq!(distances(&walk.move_to_params), expected);
    assert_eq!(told_events(&bob.pushed(), GameEvent::TradeRegisterTrade), 0);

    let received = walk_to(&test, &mut ari, 1, 7.0).await;
    assert!(matches!(
        without_motions(received)[..],
        [Told::TradeStarts(by, with, _)] if by == test.ari && with == bo
    ));
    assert_eq!(told_events(&bob.pushed(), GameEvent::TradeRegisterTrade), 1);
}

#[tokio::test]
async fn gifts_and_trades_that_do_not_happen_get_an_answer() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let (bo, _bob) = someone(&test, &mut ari, 8.0).await;
    let refused = |reason| Told::Refused(apples, reason);
    let mut number = 0;
    for (request, answers) in [
        (
            give(bo, apples, 5),
            [WeenieError::CantGetThere, WeenieError::ActionCancelled].map(refused),
        ),
        (open(bo), [LOST, CANCELLED]),
    ] {
        test.server.wait(10);
        let control = control(&ari.send(request.clone()).await, test.ari);
        number += 1;
        let received = press(&mut ari, number, Some(WALK_FORWARD), control).await;
        assert_eq!(without_motions(received), answers[..1]);
        ari.send(request).await;
        let mode = [CombatMode::NON_COMBAT.bits()];
        let received = ari.send(action(GameAction::CombatChangeCombatMode, &mode));
        assert_eq!(without_motions(received.await), answers[1..]);
    }
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

/// The client follows them.
#[tokio::test]
async fn a_player_follows_someone_who_walks_away() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let (bo, mut bob) = someone(&test, &mut ari, 4.0).await;
    ari.send(give(bo, apples, 5)).await;
    assert_eq!(ari.conn.wakes_in().unwrap().as_secs(), 2);
    walk_to(&test, &mut bob, 2, 8.0).await;
    ari.pushed();
    let received = ari.wake().await;
    assert_eq!(without_motions(received), []);
    assert!(ari.conn.wakes_in().unwrap().as_secs() > 10);
    walk_to(&test, &mut ari, 1, 6.5).await;
    assert_eq!(test.has().await, []);

    // Whoever leaves can't get anything.
    let more = test.give(APPLE, 5).await;
    walk_to(&test, &mut bob, 3, 14.0).await;
    ari.pushed();
    test.server.wait(5);
    ari.send(give(bo, more, 5)).await;
    bob.log_off().await;
    ari.pushed();
    let received = walk_to(&test, &mut ari, 2, 7.0).await;
    assert!(stops(&received, test.ari));
    let refused = [Told::Refused(more, WeenieError::NoObject)];
    assert_eq!(without_motions(received), refused);
}

#[tokio::test]
async fn a_player_hears_that_whom_they_want_to_trade_with_left() {
    let (test, mut ari) = ready(Vec::new()).await;
    let (bo, mut bob) = someone(&test, &mut ari, 8.0).await;
    ari.send(open(bo)).await;
    bob.log_off().await;
    ari.pushed();
    let received = walk_to(&test, &mut ari, 1, 3.0).await;
    assert!(stops(&received, test.ari));
    assert_eq!(without_motions(received), [LOST]);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// The class of the Scroll of Harm Other.
const SCROLL: u32 = 1554;

/// Someone who has loaded the world and has a scroll, and an NPC that's far away.
async fn ready_to_read() -> (Test, Player, NpcRecord, u32) {
    let npc = npc(12.0);
    let (test, mut ari) = ready(vec![npc.clone()]).await;
    let scroll = test.give(SCROLL, 1).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    ari.pushed();
    (test, ari, npc, scroll)
}

/// The client stops walking to read.
#[tokio::test]
async fn reading_a_scroll_ends_the_walk() {
    let (test, mut ari, npc, scroll) = ready_to_read().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    ari.send(use_it(npc.id)).await;
    bob.pushed();
    let received = ari.send(use_it(scroll)).await;
    let reads = |received: &[Received]| {
        let last = motions(received, test.ari).pop();
        let Some(MovementData::Type0(motion)) = last else {
            panic!("{last:?}");
        };
        motion.state.forward_command == Some(Command::Reading)
    };
    assert!(reads(&received));
    test.server.wait(1);
    assert!(reads(&bob.pushed()));
    assert_eq!(told_events(&received, GameEvent::ItemUseDone), 1);
    // Only the scroll is left to wait for.
    let received = ari.wake().await;
    assert_eq!(told_events(&received, GameEvent::MagicUpdateSpell), 1);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// They still learn the spell, on their way.
#[tokio::test]
async fn the_end_of_reading_does_not_stop_a_walk() {
    let (test, mut ari, npc, scroll) = ready_to_read().await;
    ari.send(use_it(scroll)).await;
    walk(&ari.send(use_it(npc.id)).await, test.ari);
    let received = ari.wake().await;
    assert_eq!(told_events(&received, GameEvent::MagicUpdateSpell), 1);
    assert!(motions(&received, test.ari).is_empty());
    let received = walk_to(&test, &mut ari, 1, 8.0).await;
    let said = Told::Says(npc.id, npc.greeting.clone());
    assert_eq!(without_motions(received), [DONE, said]);
}

/// The client starts to read when it hears about that, whatever it did before. Letting
/// go of a key later doesn't end that either.
#[tokio::test]
async fn old_reports_and_letting_go_of_a_key_do_not_end_the_reading() {
    for (key, late) in [(None, 1), (Some(WALK_FORWARD), 1), (None, 0)] {
        let (test, mut ari, _, scroll) = ready_to_read().await;
        let bo = test.server.add("bob", "Bo").await;
        let mut bob = test.server.enter("bob", bo).await;
        ari.pushed();
        let control = control(&ari.send(use_it(scroll)).await, test.ari);
        bob.pushed();
        press(&mut ari, 1, key, control - late).await;
        test.server.wait(1);
        assert_eq!(motions(&bob.pushed(), test.ari).len(), 0, "{key:?} {late}");
        assert!(stops(&ari.wake().await, test.ari), "{key:?} {late}");
        assert!(stops(&bob.pushed(), test.ari), "{key:?} {late}");
    }
}

/// The client knew about the reading, so the character moves there too.
#[tokio::test]
async fn moving_ends_the_reading_pose() {
    let (test, mut ari, _, scroll) = ready_to_read().await;
    let control = control(&ari.send(use_it(scroll)).await, test.ari);
    press(&mut ari, 1, Some(WALK_FORWARD), control).await;
    let received = ari.wake().await;
    assert!(motions(&received, test.ari).is_empty());
    assert_eq!(told_events(&received, GameEvent::MagicUpdateSpell), 1);
}

/// Walking away would end the trade that they have.
#[tokio::test]
async fn nobody_walks_to_a_trade_while_they_have_another() {
    let (test, mut ari) = ready(Vec::new()).await;
    let (bo, _bob) = someone(&test, &mut ari, 1.0).await;
    let cy = test.server.add("cat", "Cy").await;
    let mut cat = test.server.enter("cat", cy).await;
    test.server.wait(10);
    walk_to(&test, &mut cat, 1, 8.0).await;
    ari.send(open(bo)).await;
    ari.pushed();
    let received = ari.send(open(cy)).await;
    let refusal = Told::Status("You are already trading".into());
    assert_eq!(told(&received), [refusal]);
    assert_eq!(ari.conn.wakes_in(), None);
    test.server.world.expire(test.server.now());
    assert_eq!(told_events(&ari.pushed(), GameEvent::TradeCloseTrade), 0);
}

#[tokio::test]
async fn asking_too_often_for_a_trade_does_not_start_a_walk() {
    let (test, mut ari) = ready(Vec::new()).await;
    let (bo, _bob) = someone(&test, &mut ari, 8.0).await;
    for _ in 0..5 {
        let received = ari.send(open(bo)).await;
        assert!(opcodes(&received).contains(&MOTION));
    }
    ari.wake().await;
    let received = ari.send(open(bo)).await;
    // The 15 seconds were enough for another one, which is this.
    assert!(opcodes(&received).contains(&MOTION));
    let received = ari.send(open(bo)).await;
    let refusal = Told::Status("You must wait a while before trading again".into());
    assert_eq!(told(&received), [refusal]);
    // One that worked counts once.
    assert!(ari.conn.wakes_in().is_some(), "still on the way");
}

/// Walking away would end the trade, and they could give it away after all.
#[tokio::test]
async fn nobody_walks_to_give_away_what_they_offer_in_a_trade() {
    let flinrala = NpcRecord {
        y: SPAWN[1] + 8.0,
        ..wanting(APPLE, 200)
    };
    let test = Test::with_npcs(vec![flinrala.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let (bo, _bob) = someone(&test, &mut ari, 1.0).await;
    ari.send(open(bo)).await;
    ari.send(offer(apples)).await;
    ari.pushed();
    let received = ari.send(give(flinrala.id, apples, 5)).await;
    let refusal = Told::Refused(apples, WeenieError::TradeItemBeingTraded);
    assert_eq!(told(&received), [refusal]);
    assert_eq!(ari.conn.wakes_in(), None);
}
