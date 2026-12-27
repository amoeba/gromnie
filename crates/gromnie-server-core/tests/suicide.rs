//! Integration tests for `/die`. The lines, their times and what players are told about
//! the death are those of 21 uses in the retail captures of January 2017, on five servers.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, CombatMode, GameAction, GameEvent, PropertyString, S2CMessage,
    WeenieError,
};
use asheron_rs::gameevents::CommunicationWeenieError;
use asheron_rs::messages::s2c::{CombatHandlePlayerDeathEvent, CommunicationHearSpeech};
use common::allegiance::{events, words};
use common::examining::examine;
use common::items::{APPLE, PYREAL, Test, Told, action, put, read, stand_at, told};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::store::{MemoryStore, Store};

const LINES: [&str; 5] = [
    "I feel faint...",
    "My sight is growing dim...",
    "My life is flashing before my eyes...",
    "I see a light...",
    "Oh cruel, cruel world!",
];

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

fn die() -> Vec<u8> {
    action(GameAction::CharacterSuicide, &[])
}

/// Ari, who has 7 pyreals and can lose some.
async fn ari() -> (Test, Player) {
    let test = Test::with_store(MemoryStore::new()).await;
    let mut stats = CharacterStats::new();
    stats.level = 10;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    test.give(PYREAL, 7).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.pushed();
    (test, ari)
}

/// What players say, and who.
fn speech(received: &[Received]) -> Vec<(u32, String)> {
    let speech = received
        .iter()
        .filter(|it| it.0 == S2CMessage::CommunicationHearSpeech as u32)
        .map(|(_, payload)| read::<CommunicationHearSpeech>(payload));
    speech
        .map(|it| {
            assert_eq!(it.type_, ChatFragmentType::Speech);
            (it.sender_id.0, it.message)
        })
        .collect()
}

fn deaths(received: &[Received]) -> Vec<(String, u32, u32)> {
    let deaths = received
        .iter()
        .filter(|it| it.0 == S2CMessage::CombatHandlePlayerDeathEvent as u32)
        .map(|(_, payload)| read::<CombatHandlePlayerDeathEvent>(payload));
    deaths
        .map(|it| (it.message, it.killed_id.0, it.killer_id.0))
        .collect()
}

fn errors(received: &[Received]) -> Vec<WeenieError> {
    let errors = events(received, GameEvent::CommunicationWeenieError as u32);
    let errors = errors.iter().map(|it| read::<CommunicationWeenieError>(it));
    errors.map(|it| it.type_).collect()
}

/// Let time pass, as a host does. Returns what this client is told.
async fn pass(server: &Server, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        server.wait(1);
        server.world.expire(server.now());
        received.extend(player.pushed());
        if player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.woken().await);
        }
    }
    received
}

#[tokio::test]
async fn players_say_five_lines_and_die() {
    let (test, mut ari) = ari().await;
    let server = &test.server;
    let bo = server.add("bo", "Bo").await;
    let mut bo = server.enter("bo", bo).await;
    bo.send(loaded()).await;
    let mut heard = speech(&ari.send(die()).await);
    let mut told = Vec::new();
    for second in 1..15 {
        if second == 7 {
            // It goes on as before.
            assert_eq!(errors(&ari.send(die()).await), []);
        }
        let more = pass(server, &mut ari, 1).await;
        heard.extend(speech(&more));
        assert_eq!(heard.len(), 1 + second / 3, "{second}");
        told.extend(more);
    }
    assert_eq!(heard, LINES.map(|line| (test.ari, line.to_string())));
    assert_eq!(deaths(&told), []);

    let told = pass(server, &mut ari, 1).await;
    let death = [(String::new(), test.ari, test.ari)];
    assert_eq!(deaths(&told), death);
    assert_eq!(errors(&told), [WeenieError::YouKilledYourself]);
    let text = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
    assert!(events(&told, text).is_empty());
    let by_bo = bo.pushed();
    assert_eq!(speech(&by_bo), heard);
    assert_eq!(deaths(&by_bo), death);
    assert_eq!(errors(&by_bo), []);

    // The rest is like any other death.
    pass(server, &mut ari, 2).await;
    let [corpse] = &test.store.inner.corpses().await.unwrap()[..] else {
        panic!("there's no corpse");
    };
    assert_eq!(corpse.looter, None);
    assert_eq!(test.has().await[0].1, 3);
    let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(stats.enchantments.vitae(), 5);
    ari.send(loaded()).await;
    pass(server, &mut ari, 1).await;
    let examined = examine(&mut ari, corpse.id).await;
    let text = &examined.strings[&(PropertyString::LongDesc as u32)];
    assert_eq!(text, "Killed by Ari.");
    // It's over, and doesn't go on when they're back.
    let after = pass(server, &mut ari, 20).await;
    assert_eq!((speech(&after), deaths(&after)), (vec![], vec![]));
}

/// Which of these don't work is from ACE.
#[tokio::test]
async fn players_can_hardly_do_anything_else_meanwhile() {
    let (test, mut ari) = ari().await;
    let apple = test.give(APPLE, 1).await;
    ari.log_off().await;
    ari.enter(test.ari).await;
    ari.send(loaded()).await;
    ari.send(die()).await;
    let busy = WeenieError::YoureTooBusy;
    let refused = told(&ari.send(put(apple, test.ari, 0)).await);
    assert_eq!(refused, [Told::Refused(apple, busy.clone())]);
    let give = action(
        GameAction::InventoryGiveObjectRequest,
        &[test.ari, apple, 1],
    );
    let refused = told(&ari.send(give).await);
    assert_eq!(refused, [Told::Refused(apple, busy.clone())]);
    let eat = action(GameAction::InventoryUseEvent, &[apple]);
    let refused = told(&ari.send(eat).await);
    assert!(
        refused.contains(&Told::Mistake(busy.clone())),
        "{refused:?}"
    );
    let mode = words(&[CombatMode::MELEE.bits()]);
    ari.send(game_action(
        GameAction::CombatChangeCombatMode as u32,
        &mode,
    ))
    .await;
    for refused in [
        action(GameAction::CharacterTeleToLifestone, &[]),
        action(GameAction::CharacterEnterPKLite, &[]),
        action(
            GameAction::CombatTargetedMeleeAttack,
            &[1, AttackHeight::High as u32, 0],
        ),
    ] {
        assert_eq!(
            errors(&ari.send(refused).await),
            std::slice::from_ref(&busy)
        );
    }

    // But they can walk.
    let [x, y, z] = common::items::SPAWN;
    ari.send(stand_at(1, [x + 3.0, y, z])).await;
    pass(&test.server, &mut ari, 18).await;
    let corpse = &test.store.inner.corpses().await.unwrap()[0];
    assert!(corpse.place.contains(" 87 "), "{}", corpse.place);
}

#[tokio::test]
async fn the_dead_and_those_who_are_loading_cannot() {
    let (test, mut ari) = ari().await;
    let busy = [WeenieError::YoureTooBusy];
    ari.send(die()).await;
    pass(&test.server, &mut ari, 15).await;
    let refused = ari.send(die()).await;
    assert_eq!(
        (errors(&refused), speech(&refused)),
        (busy.to_vec(), vec![])
    );
    pass(&test.server, &mut ari, 2).await;
    // They're back, and the client loads that place.
    assert_eq!(errors(&ari.send(die()).await), busy);
    ari.send(loaded()).await;
    // The lifestone doesn't protect them from it.
    assert_eq!(speech(&ari.send(die()).await).len(), 1);
    let told = pass(&test.server, &mut ari, 15).await;
    assert_eq!(deaths(&told).len(), 1);
}

/// As in ACE, they only get away if they're gone before it's over.
#[tokio::test]
async fn logging_off_does_not_stop_it() {
    for (seconds, dies) in [(5, false), (12, true)] {
        let (test, mut ari) = ari().await;
        ari.send(die()).await;
        pass(&test.server, &mut ari, seconds).await;
        ari.conn.close().await;
        drop(ari);
        for _ in 0..15 {
            test.server.wait(1);
            test.server.world.expire(test.server.now());
            let store: Arc<dyn Store> = test.server.store.clone();
            let cleared = test.server.world.clear_ground(&*store, test.server.now());
            cleared.await.unwrap();
        }
        let corpses = test.store.inner.corpses().await.unwrap();
        assert_eq!(corpses.len(), usize::from(dies), "{seconds}");
    }
}
