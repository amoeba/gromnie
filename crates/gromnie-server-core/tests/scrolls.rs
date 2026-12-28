//! Integration tests for learning spells from scrolls. What the client is told, and the
//! order, are those of retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, CombatMode, Command, GameAction, GameEvent, PropertyString, S2CMessage,
    StanceMode, WeenieError,
};
use asheron_rs::gameevents::{ItemUseDone, MagicUpdateSpell};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, MovementSetObjectMovement,
};
use asheron_rs::types::MovementData;
use common::examining::*;
use common::items::*;
use common::*;
use gromnie_server_core::store::Store;

/// The class of the Scroll of Harm Other.
const SCROLL: u32 = 1554;
const HARM_OTHER: u16 = 7;

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// This character starts to read, or stands still.
    Reads(u32),
    Stands(u32),
    Learns(u16),
    Says(ChatFragmentType, String),
    /// An effect on this character.
    Effect(u32, i32),
    Done(WeenieError),
    Item(Told),
}
use Answer::*;

fn read_answers(received: &[Received]) -> Vec<Answer> {
    let one = |message: &Received| {
        let (opcode, payload) = message;
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::MovementSetObjectMovement) {
            let event: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            assert_eq!((data.autonomous, &data.stance), (0, &StanceMode::NonCombat));
            assert!(data.state.commands.is_empty());
            return match data.state.forward_command {
                Some(Command::Reading) => Reads(event.object_id.0),
                None => Stands(event.object_id.0),
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            return Says(text.type_, text.text);
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            assert_eq!(effect.speed, 1.0);
            return Effect(effect.object_id.0, effect.script_type);
        }
        if *opcode == GAME_EVENT {
            let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            let payload = &payload[12..];
            if event == GameEvent::ItemUseDone as u32 {
                return Done(read::<ItemUseDone>(payload).failure_type);
            }
            if event == GameEvent::MagicUpdateSpell as u32 {
                let spell = read::<MagicUpdateSpell>(payload).spell_id;
                assert_eq!(spell.layer, 0);
                return Learns(spell.id.0);
            }
        }
        Item(told(std::slice::from_ref(message)).remove(0))
    };
    received.iter().map(one).collect()
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

/// Someone whose client has loaded the world.
async fn play(test: &Test) -> Player {
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    ari.send(game_action(loaded, &[])).await;
    ari.pushed();
    ari
}

async fn send(player: &mut Player, message: Vec<u8>) -> Vec<Answer> {
    read_answers(&player.send(message).await)
}

/// Read a scroll to the end.
async fn finish(player: &mut Player, scroll: u32) -> Vec<Answer> {
    assert!(matches!(send(player, use_it(scroll)).await[..], [Reads(_)]));
    read_answers(&player.wake().await)
}

async fn known(test: &Test) -> Vec<u16> {
    let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.spells.known().iter().copied().collect()
}

#[tokio::test]
async fn a_scroll_teaches_its_spell_and_is_used_up() {
    let test = Test::new().await;
    let before = test.has().await;
    let scroll = test.give(SCROLL, 1).await;
    let me = test.ari;
    let mut ari = play(&test).await;
    assert_eq!(send(&mut ari, use_it(scroll)).await, [Reads(me)]);
    let reading = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((reading - 1.8).abs() < 0.001, "{reading}");
    assert_eq!(known(&test).await, []);

    let told = read_answers(&ari.wake().await);
    let expected = [
        Stands(me),
        Item(Told::Burden(0)),
        Learns(HARM_OTHER),
        Says(
            ChatFragmentType::Default,
            "You learn the Harm Other I spell.".into(),
        ),
        Effect(me, 0x1C),
        Item(Told::Gone(scroll)),
        Says(ChatFragmentType::Magic, "The scroll is destroyed.".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(told, expected);
    assert_eq!(known(&test).await, [HARM_OTHER]);
    assert_eq!(test.has().await, before);
    // It's gone.
    assert_eq!(
        send(&mut ari, use_it(scroll)).await,
        [Done(WeenieError::None)]
    );
}

#[tokio::test]
async fn scrolls_teach_spells_that_nobody_starts_with() {
    for (class, spell, name, does) in [
        (
            1588,
            35,
            "Aura of Blood Drinker Self I",
            "Increases a weapon's damage value by 2 points.",
        ),
        (
            1785,
            1177,
            "Revitalize Self I",
            "Restores 15-35 points of the caster's Stamina.",
        ),
        (
            1862,
            1278,
            "Health to Mana Self I",
            "Drains one-half of the caster's Health and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        (
            1872,
            1664,
            "Stamina to Health Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Health (maximum of 50).",
        ),
        (
            1874,
            1676,
            "Stamina to Mana Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        (
            8920,
            1796,
            "Flame Streak I",
            "Sends a bolt of flame streaking towards the target.  The bolt does 16-31 points of fire damage to the first thing it hits.",
        ),
        (
            21302,
            2739,
            "Flame Arc I",
            "Shoots a bolt of flame at the target.  The bolt does 16-30 points of fire damage to the first thing it hits.",
        ),
    ] {
        let test = Test::new().await;
        let scroll = test.give(class, 1).await;
        let mut ari = play(&test).await;
        let text = format!("Inscribed spell: {name}\n{does}");
        let using = "Use this item to attempt to learn its spell.";
        let strings = [
            (PropertyString::LongDesc, &*text),
            (PropertyString::Use, using),
        ];
        let mut seen = Seen::new(&[(VALUE, 1), (BURDEN, 30)], &strings);
        seen.flags |= 0x10; // It has a spell
        seen.spells = vec![spell];
        assert_eq!(examine(&mut ari, scroll).await, seen);

        let told = finish(&mut ari, scroll).await;
        let learned = format!("You learn the {name} spell.");
        assert!(told.contains(&Learns(spell)), "{told:?}");
        assert!(told.contains(&Says(ChatFragmentType::Default, learned)));
        assert_eq!(known(&test).await, [spell]);
    }
}

#[tokio::test]
async fn nobody_learns_a_spell_twice() {
    let test = Test::new().await;
    let first = test.give(SCROLL, 1).await;
    let second = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    finish(&mut ari, first).await;
    let before = test.has().await;
    let text = "You already know that spell!".into();
    let expected = [
        Stands(test.ari),
        Says(ChatFragmentType::Default, text),
        Done(WeenieError::None),
    ];
    assert_eq!(finish(&mut ari, second).await, expected);
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn nobody_reads_two_scrolls_at_once() {
    let test = Test::new().await;
    let first = test.give(SCROLL, 1).await;
    let second = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    assert_eq!(send(&mut ari, use_it(first)).await, [Reads(test.ari)]);
    for item in [first, second] {
        let busy = [Done(WeenieError::YoureTooBusy)];
        assert_eq!(send(&mut ari, use_it(item)).await, busy);
    }
    assert!(ari.wake().await.len() > 1);
    assert!(test.has().await.iter().any(|(id, ..)| *id == second));
}

#[tokio::test]
async fn a_scroll_that_is_gone_teaches_nothing() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    ari.send(action(GameAction::InventoryDropItem, &[scroll]))
        .await;
    let nothing = [Stands(test.ari), Done(WeenieError::None)];
    assert_eq!(read_answers(&ari.wake().await), nothing);
    assert_eq!(known(&test).await, []);
}

#[tokio::test]
async fn a_scroll_stays_if_something_is_wrong() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let before = test.has().await;
    let mut ari = play(&test).await;
    let failed = [Stands(test.ari), Done(WeenieError::ActionCancelled)];
    for failing in [&test.store.failing_spells, &test.store.failing_hand_ins] {
        failing.store(true, Ordering::Relaxed);
        assert_eq!(finish(&mut ari, scroll).await, failed);
        failing.store(false, Ordering::Relaxed);
    }
    assert_eq!(test.has().await, before);
    assert_eq!(known(&test).await, []);
}

#[tokio::test]
async fn others_see_someone_read() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = play(&test).await;
    let mut bob = test.server.enter("bob", bo).await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    bob.send(game_action(loaded, &[])).await;
    bob.pushed();
    let forward = |received: Vec<Received>| {
        let is_motion = |it: &&Received| it.0 == S2CMessage::MovementSetObjectMovement as u32;
        let motions = received.iter().filter(is_motion).map(|(_, payload)| {
            let event: MovementSetObjectMovement = read(payload);
            assert_eq!(event.object_id.0, test.ari);
            let MovementData::Type0(data) = event.movement_data else {
                panic!("not a motion: {event:?}");
            };
            data.state.forward_command
        });
        motions.collect::<Vec<_>>()
    };
    send(&mut ari, use_it(scroll)).await;
    assert_eq!(forward(bob.pushed()), [Some(Command::Reading)]);
    ari.wake().await;
    assert_eq!(forward(bob.pushed()), [None]);
}

/// Walk 217 m to the west, which is out of sight.
async fn walk_away(test: &Test, player: &mut Player) {
    let [_, y, z] = SPAWN;
    for (number, x) in (1..).zip([24.0, -36.0, -96.0, -133.0]) {
        test.server.wait(10);
        player.send(stand_at(number, [x, y, z])).await;
    }
}

#[tokio::test]
async fn everyone_near_sees_someone_learn() {
    let test = Test::new().await;
    let scrolls = [test.give(SCROLL, 1).await, test.give(SCROLL, 1).await];
    let mut ari = play(&test).await;
    let mut others = Vec::new();
    for (account, name) in [("near", "Near"), ("far", "Far")] {
        let id = test.server.add(account, name).await;
        let mut player = test.server.enter(account, id).await;
        let loaded = GameAction::CharacterLoginCompleteNotification as u32;
        player.send(game_action(loaded, &[])).await;
        others.push(player);
    }
    let [near, far] = &mut others[..] else {
        unreachable!()
    };
    walk_away(&test, far).await;
    for player in [&mut ari, &mut *near, &mut *far] {
        player.pushed();
    }
    let effects = |received: Vec<Received>| {
        let is_effect = |it: &&Received| it.0 == S2CMessage::EffectsPlayScriptType as u32;
        let effects = received.iter().filter(is_effect).map(|(_, payload)| {
            let effect: EffectsPlayScriptType = read(payload);
            (effect.object_id.0, effect.script_type, effect.speed)
        });
        effects.collect::<Vec<_>>()
    };
    let purple = [(test.ari, 0x1C, 1.0)];
    // The second scroll teaches nothing new.
    for (scroll, expected) in [(scrolls[0], &purple[..]), (scrolls[1], &[])] {
        ari.send(use_it(scroll)).await;
        let mut received = ari.wake().await;
        received.extend(ari.pushed());
        assert_eq!(effects(received), expected);
        assert_eq!(effects(near.pushed()), expected);
        assert_eq!(effects(far.pushed()), []);
    }
}

#[tokio::test]
async fn whoever_reads_stops_fighting() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    let mode = CombatMode::MELEE.bits();
    ari.send(action(GameAction::CombatChangeCombatMode, &[mode]))
        .await;
    let received = ari.send(use_it(scroll)).await;
    let reads = received.last().map(std::slice::from_ref).unwrap();
    // Not ready to fight anymore, which `read_answers` checks
    assert_eq!(read_answers(reads), [Reads(test.ari)]);
    assert!(received.len() > 1);
}

/// As retail showed those of higher levels.
#[tokio::test]
async fn a_scroll_says_what_it_teaches() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    let text = "Inscribed spell: Harm Other I\nDrains 4-6 points of the target's Health.";
    let using = "Use this item to attempt to learn its spell.";
    let strings = [
        (PropertyString::LongDesc, text),
        (PropertyString::Use, using),
    ];
    let mut seen = Seen::new(&[(VALUE, 1), (BURDEN, 30)], &strings);
    seen.flags |= 0x10; // It has a spell
    seen.spells = vec![HARM_OTHER];
    assert_eq!(examine(&mut ari, scroll).await, seen);
}

#[tokio::test]
async fn nobody_gets_ready_to_fight_while_reading() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    let fight = action(
        GameAction::CombatChangeCombatMode,
        &[CombatMode::MELEE.bits()],
    );
    let received = ari.send(fight).await;
    // The other message is about the mode.
    let [first, _, last] = &received[..] else {
        panic!("{received:?}");
    };
    let told = [first, last].map(|it| read_answers(std::slice::from_ref(it)).remove(0));
    let busy = Item(Told::Mistake(WeenieError::YoureTooBusy));
    assert_eq!(told, [Reads(test.ari), busy]);
    assert_eq!(read_answers(&ari.wake().await)[1], Item(Told::Burden(0)));
    assert_eq!(known(&test).await, [HARM_OTHER]);
}

/// As in ACE
#[tokio::test]
async fn nobody_recalls_while_reading() {
    let test = Test::new().await;
    let scroll = test.give(SCROLL, 1).await;
    let mut ari = play(&test).await;
    send(&mut ari, use_it(scroll)).await;
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let busy = Item(Told::Mistake(WeenieError::YoureTooBusy));
    assert_eq!(send(&mut ari, recall).await, [busy]);
    assert_eq!(
        read_answers(&ari.wake().await)[..2],
        [Stands(test.ari), Item(Told::Burden(0))]
    );
    assert_eq!(known(&test).await, [HARM_OTHER]);
}
