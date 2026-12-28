//! Integration tests for quests that count kills. What players read for each kill is what
//! retail servers sent in January 2017, and so is what the Royal Guard asks for.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{AttackHeight, CombatMode, GameAction, GameEvent, S2CMessage};
use common::allegiance::events;
use common::fellows::found_fellowship;
use common::items::*;
use common::scripts::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{MemoryStore, Store};

const COUNTER: &str = "KillTaskSmallFledglingMukkir0806";
const TIMER: &str = "KillTaskSmallFledglingMukkirCompleted0806";
/// Small Mukkir Squasher
const TITLE: u32 = 425;
const KILLED: u32 = GameEvent::CombatHandleVictimNotificationEventOther as u32;
const HOURS: u64 = 60 * 60;

/// A Small Fledgling Mukkir that stands 1 m north of where characters enter the world. It
/// dies of a single hit, doesn't fight back, and comes back at once.
fn mukkir() -> MonsterRecord {
    let mut all = monsters::all().into_iter();
    let mukkir = all.find(|it| it.name == "Small Fledgling Mukkir").unwrap();
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        z: SPAWN[2],
        health: 1,
        melee_defense: 0,
        attacks: Vec::new(),
        respawn: 1,
        ..mukkir
    }
}

async fn world() -> (Test, NpcRecord) {
    let guard = near("Royal Guard");
    let store = MemoryStore::new()
        .with_npcs(vec![guard.clone()])
        .with_monsters(vec![mukkir()]);
    (Test::with_store(store).await, guard)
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

/// What these messages say about how many the player killed.
fn counts(received: &[Received]) -> Vec<String> {
    let texts = told(&texts_of(received)).into_iter();
    let texts = texts.filter_map(|told| match told {
        Told::Text(text) if text.starts_with("You have killed") => Some(text),
        _ => None,
    });
    texts.collect()
}

fn texts_of(received: &[Received]) -> Vec<Received> {
    let is_text =
        |(opcode, _): &&Received| *opcode == S2CMessage::CommunicationTextboxString as u32;
    received.iter().filter(is_text).cloned().collect()
}

fn so_far(kills: u32) -> String {
    format!(
        "You have killed {kills} Small Fledgling Mukkirs! You must kill 15 to complete your task."
    )
}

fn complete() -> String {
    "You have killed 15 Small Fledgling Mukkirs! Your task is complete!".into()
}

/// Everything that the player gets while these seconds pass.
async fn pass(test: &Test, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(player.pushed());
        while player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.wake().await);
        }
    }
    received
}

/// Kill the Mukkir once. Returns what the player reads about how many that were.
async fn slay(test: &Test, player: &mut Player) -> Vec<String> {
    let id = mukkir().id;
    let mode = [CombatMode::MELEE.bits()];
    player
        .send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    let attack = [id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    let mut received = player.send(attack).await;
    for _ in 0..60 {
        received.extend(pass(test, player, 1).await);
        if !events(&received, KILLED).is_empty() {
            // It falls, comes back, and the player can attack again.
            received.extend(pass(test, player, 5).await);
            return counts(&received);
        }
    }
    panic!("it lives");
}

impl Test {
    async fn times(&self, id: u32, quest: &str) -> Option<u32> {
        let stamp = self.store.inner.stamp(id, quest).await.unwrap();
        stamp.map(|stamp| stamp.times)
    }

    async fn stats(&self) -> CharacterStats {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap()
    }
}

fn request(guard: &NpcRecord) -> Told {
    Told::Says(guard.id, "I have been sent by Queen Elysa to seek the aid of those willing to give it.  There is a small nest of those vile Mukkir just northeast of here.  If you will go thin out their number, say, kill 15 of the Small Mukkir Fledglings, I will reward you for your efforts.".into())
}

#[tokio::test]
async fn the_royal_guard_rewards_whoever_killed_15_mukkirs() {
    let (test, guard) = world().await;
    let mut ari = test.play().await;
    enter(&mut ari).await;

    // Those before the player has the quest don't count.
    assert_eq!(slay(&test, &mut ari).await, [""; 0]);
    let asks = [(0.0, request(&guard))];
    test.hears(&mut ari, &guard, &asks).await;
    assert_eq!(test.times(test.ari, COUNTER).await, Some(0));
    // Nothing is different until the first kill.
    test.hears(&mut ari, &guard, &asks).await;

    for kills in 1..=14 {
        assert_eq!(slay(&test, &mut ari).await, [so_far(kills)]);
    }
    let progress = [
        (
            0.0,
            text("You've killed 14 out of 15 Small Fledgling Mukkir."),
        ),
        (
            0.0,
            Told::Says(guard.id, "Return to me after you have killed 15 Small Mukkir Fledglings and I will reward you.".into()),
        ),
    ];
    test.hears(&mut ari, &guard, &progress).await;
    // It never gets higher than 15.
    for _ in 0..2 {
        assert_eq!(slay(&test, &mut ari).await, [complete()]);
    }

    let before = test.stats().await;
    assert_eq!(before.level, 10);
    let reward = [
        (
            0.0,
            Told::Says(guard.id, "Excellent! The Queen will be most pleased. With their numbers thinned, we should be able to keep the local infestation of Mukkir in check for a time. Here, you've earned this reward.".into()),
        ),
        // 1.33 times what there is between level 10 and the next one
        (0.0, text("You've earned 42,738 experience.")),
        (0.0, Told::Title(TITLE, false)),
        (0.0, Told::Status("You have been granted a new title.".into())),
        (
            0.0,
            text("The Royal Guard grants you the \"Small Mukkir Squasher\" Title."),
        ),
    ];
    test.hears(&mut ari, &guard, &reward).await;
    let after = test.stats().await;
    assert_eq!(after.total_experience - before.total_experience, 42_738);
    let titles = |stats: &CharacterStats| serde_json::to_value(&stats.titles).unwrap();
    assert_eq!(
        titles(&before),
        serde_json::json!({"earned": [1], "shown": 1})
    );
    assert_eq!(
        titles(&after),
        serde_json::json!({"earned": [1, TITLE], "shown": 1})
    );
    assert_eq!(test.times(test.ari, COUNTER).await, None);
    assert_eq!(test.times(test.ari, TIMER).await, Some(1));

    // Kills don't count anymore, and the quest isn't open for 20 hours.
    assert_eq!(slay(&test, &mut ari).await, [""; 0]);
    let stamp = test.store.inner.stamp(test.ari, TIMER).await.unwrap();
    let passed = test.server.now() - stamp.unwrap().stamped_at;
    let wait = |left: &str| {
        [
            (
                0.0,
                Told::Says(
                    guard.id,
                    "You have killed enough Small Mukkir Fledglings for now.".into(),
                ),
            ),
            (
                0.0,
                text(&format!("You may complete this quest again in {left}.")),
            ),
        ]
    };
    test.server.wait(HOURS - passed as u64);
    test.hears(&mut ari, &guard, &wait("19h 0s")).await;
    test.server.wait(19 * HOURS - 1);
    test.hears(&mut ari, &guard, &wait("1s")).await;
    test.server.wait(1);
    test.hears(&mut ari, &guard, &asks).await;
}

#[tokio::test]
async fn a_trinket_gives_more_experience_for_kills() {
    let (test, _) = world().await;
    test.learn_lore().await;
    let trinket = test.give(TRINKET, 1).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let start = test.stats().await.total_experience;
    slay(&test, &mut ari).await;
    let without = test.stats().await.total_experience - start;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    slay(&test, &mut ari).await;
    let with = test.stats().await.total_experience - start - without;
    assert_eq!([without, with], [5000, 5199]);
}

/// As in ACE: everyone who hurt it, and their fellows, if they have the quest too.
#[tokio::test]
async fn a_kill_counts_for_fellows_who_have_the_quest() {
    let (test, guard) = world().await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let (mut bob, bob_id) = visitor(&test, "Bob").await;
    let (mut cid, cid_id) = visitor(&test, "Cid").await;
    found_fellowship(&mut ari, &mut bob, bob_id, false).await;
    let asks = [(0.0, request(&guard))];
    test.hears(&mut bob, &guard, &asks).await;
    test.hears(&mut cid, &guard, &asks).await;

    // The one who killed it doesn't have the quest.
    assert_eq!(slay(&test, &mut ari).await, [""; 0]);
    assert_eq!(counts(&pass(&test, &mut bob, 1).await), [""; 0]);

    test.hears(&mut ari, &guard, &asks).await;
    assert_eq!(slay(&test, &mut ari).await, [so_far(1)]);
    assert_eq!(counts(&pass(&test, &mut bob, 1).await), [so_far(1)]);
    assert_eq!(counts(&pass(&test, &mut cid, 1).await), [""; 0]);
    assert_eq!(test.times(bob_id, COUNTER).await, Some(1));
    assert_eq!(test.times(cid_id, COUNTER).await, Some(0));
}

#[tokio::test]
async fn a_kill_still_counts_after_the_store_failed_and_after_coming_back() {
    let (test, guard) = world().await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    test.hears(&mut ari, &guard, &[(0.0, request(&guard))])
        .await;

    test.store.failing_counts.store(true, Ordering::Relaxed);
    assert_eq!(slay(&test, &mut ari).await, [""; 0]);
    let experience = test.stats().await.total_experience;
    test.store.failing_counts.store(false, Ordering::Relaxed);
    assert_eq!(counts(&pass(&test, &mut ari, 10).await), [so_far(1)]);
    // Only the count was missing.
    assert_eq!(test.stats().await.total_experience, experience);

    drop(ari);
    let mut ari = test.play().await;
    enter(&mut ari).await;
    assert_eq!(slay(&test, &mut ari).await, [so_far(2)]);
}

/// The store fails first, so that the kill isn't counted yet when they leave.
#[tokio::test]
async fn a_kill_that_was_not_counted_yet_counts_once_the_player_leaves() {
    let (test, guard) = world().await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    test.hears(&mut ari, &guard, &[(0.0, request(&guard))])
        .await;
    test.store.failing_counts.store(true, Ordering::Relaxed);
    assert_eq!(slay(&test, &mut ari).await, [""; 0]);
    test.store.failing_counts.store(false, Ordering::Relaxed);
    assert_eq!(test.times(test.ari, COUNTER).await, Some(0));

    ari.log_off().await;
    assert_eq!(test.times(test.ari, COUNTER).await, Some(1));

    let mut ari = test.play().await;
    enter(&mut ari).await;
    assert_eq!(slay(&test, &mut ari).await, [so_far(2)]);
}

/// Their last swing kills it. They hear about it before the character is gone, as retail's
/// clients did of experience.
#[tokio::test]
async fn a_kill_counts_while_the_player_logs_off() {
    let (test, guard) = world().await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    test.hears(&mut ari, &guard, &[(0.0, request(&guard))])
        .await;
    let start = test.stats().await.total_experience;
    let mode = [CombatMode::MELEE.bits()];
    ari.send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    // It can miss.
    for _ in 0..60 {
        let attack = [mukkir().id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
        let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
        // The swing begins at once.
        let before = ari.send(attack).await;
        assert!(events(&before, KILLED).is_empty());
        ari.start_log_off().await;
        // Hosts store at once how long it was played.
        ari.pushed();
        let received = pass(&test, &mut ari, 6).await;
        let place = |opcode: u32| received.iter().position(|it| it.0 == opcode);
        let gone = place(S2CMessage::LoginLogOffCharacter as u32).unwrap();
        if !events(&received, KILLED).is_empty() {
            assert_eq!(counts(&received[..gone]), [so_far(1)]);
            let told = place(S2CMessage::QualitiesPrivateUpdateInt64 as u32);
            assert!(told.is_some_and(|told| told < gone));
            assert_eq!(test.times(test.ari, COUNTER).await, Some(1));
            assert!(test.stats().await.total_experience > start);
            return;
        }
        ari.enter(test.ari).await;
        enter(&mut ari).await;
        ari.send(action(GameAction::CombatChangeCombatMode, &mode))
            .await;
    }
    panic!("it lives");
}
