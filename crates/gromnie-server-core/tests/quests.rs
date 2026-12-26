//! Integration tests for quests: NPCs who want an item and give something for it.
//! The messages are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{WeenieError, WeenieErrorWithString};
use common::items::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::quests::{Progress, QuestRecord};
use gromnie_server_core::store::Store;

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

fn tomas() -> NpcRecord {
    let [_, tomas] = temporary();
    tomas
}

/// Tomas with only his first quest, changed like this.
fn with(change: impl FnOnce(&mut QuestRecord)) -> NpcRecord {
    let mut tomas = tomas();
    tomas.quests.truncate(1);
    change(&mut tomas.quests[0]);
    tomas
}

/// Ari with 5 apples, in the world, and their ID.
async fn ready(npc: NpcRecord) -> (Test, Player, u32) {
    let test = Test::with_npcs(vec![npc]).await;
    let apples = test.give(APPLE, 5).await;
    let player = test.play().await;
    (test, player, apples)
}

impl Test {
    async fn progress(&self) -> Option<Progress> {
        let progress = self.store.inner.quest_progress(self.ari, 1).await;
        progress.unwrap()
    }

    async fn experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }

    /// Nothing happened: Ari has 5 apples, and only what everyone starts with.
    async fn is_as_before(&self, apples: u32) {
        assert_eq!(self.has().await, [(apples, 5, 0)]);
        assert_eq!(self.experience().await, 1000);
        assert_eq!(self.progress().await, None);
    }
}

/// What the client is told when Tomas looks at an apple and doesn't take it.
fn shown(apples: u32) -> [Told; 2] {
    [
        text("You allow Tomas Reed to examine your Apple."),
        Told::Refused(apples, WeenieError::TradeAiRefuseEmote),
    ]
}

/// Tomas wants an apple every 20 hours, for 25 pyreals and 200 experience.
#[tokio::test]
async fn an_npc_takes_the_item_that_it_wants_and_gives_a_reward() {
    let test = Test::with_npcs(temporary().into()).await;
    let apples = test.give(APPLE, 5).await;
    let mut ari = test.play().await;
    let before = test.store.get_stats(test.ari).await.unwrap().unwrap();
    let quest = &tomas().quests[0];
    let coins = apples + 1;
    assert_eq!(
        tell(&mut ari, give(tomas().id, apples, 5)).await,
        [
            text("You allow Tomas Reed to examine your Apple."),
            Told::Refused(apples, WeenieError::TradeAiRefuseEmote),
            Told::Burden(200),
            text("You hand over 1 of your Apples."),
            Told::Says(tomas().id, quest.thanks.clone()),
            Told::Experience(before.total_experience as i64 + 200),
            Told::Unspent(before.available_experience as i64 + 200),
            text("You've earned 200 experience."),
            Told::Coins(25),
            text("Tomas Reed gives you 25 Pyreals."),
            Told::New(coins, test.ari, 25),
            Told::Size(apples, 4, 28),
        ]
    );
    assert_eq!(test.has().await, [(apples, 4, 0), (coins, 25, 0)]);
    let after = test.store.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(after.total_experience, before.total_experience + 200);
}

#[tokio::test]
async fn a_quest_can_be_completed_again_after_the_wait() {
    let (test, mut ari, apples) = ready(tomas()).await;
    let again = tomas().quests[0].again.clone();
    let start = test.server.now();
    assert_eq!(tell(&mut ari, give(tomas().id, apples, 1)).await.len(), 12);
    let once = test.progress().await.unwrap();
    assert_eq!(once.times, 1);
    assert!((once.completed_at - start).abs() < 1.0);

    test.server.wait(100);
    let has = test.has().await;
    let [look, refusal] = shown(apples);
    assert_eq!(
        tell(&mut ari, give(tomas().id, apples, 1)).await,
        [
            look,
            refusal,
            Told::Says(tomas().id, again),
            text("You must wait 19h 58m 20s to complete this quest again."),
        ]
    );
    assert_eq!(test.has().await, has);
    assert_eq!(test.progress().await, Some(once));
    assert_eq!(test.experience().await, 1200);

    // Also for someone who came back, as the server remembers it.
    drop(ari);
    test.server.wait(20 * 60 * 60 - 100);
    let mut ari = test.play().await;
    assert_eq!(tell(&mut ari, give(tomas().id, apples, 1)).await.len(), 12);
    assert_eq!(test.progress().await.unwrap().times, 2);
    assert_eq!(test.experience().await, 1400);
}

#[tokio::test]
async fn a_quest_without_a_wait_works_once_per_character() {
    let npc = with(|quest| quest.wait = 0);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let bo = test.server.add("bob", "Bo").await;
    let bread = test.give_to("Bo", APPLE, 1).await;
    assert_eq!(tell(&mut ari, give(npc.id, apples, 5)).await.len(), 12);
    test.server.wait(10_000_000);
    let mut ari = test.play().await;
    let [look, refusal] = shown(apples);
    let again = Told::Says(npc.id, npc.quests[0].again.clone());
    assert_eq!(
        tell(&mut ari, give(npc.id, apples, 4)).await,
        [look, refusal, again]
    );
    assert_eq!(test.has().await[0], (apples, 4, 0));
    let mut bob = test.server.enter("bob", bo).await;
    let received = tell(&mut bob, give(npc.id, bread, 1)).await;
    assert_eq!(received.last(), Some(&Told::Gone(bread)));
}

#[tokio::test]
async fn a_quest_can_give_no_experience() {
    let npc = with(|quest| quest.experience = 0);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let coins = apples + 1;
    assert_eq!(
        tell(&mut ari, give(npc.id, apples, 5)).await[4..],
        [
            Told::Says(npc.id, npc.quests[0].thanks.clone()),
            Told::Coins(25),
            text("Tomas Reed gives you 25 Pyreals."),
            Told::New(coins, test.ari, 25),
            Told::Size(apples, 4, 28),
        ]
    );
    assert_eq!(test.has().await, [(apples, 4, 0), (coins, 25, 0)]);
    assert_eq!(test.experience().await, 1000);
    assert_eq!(test.progress().await.unwrap().times, 1);
}

#[tokio::test]
async fn a_quest_can_have_no_reward_but_a_level() {
    let npc = with(|quest| (quest.amount, quest.experience) = (0, 1777));
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let received = tell(&mut ari, give(npc.id, apples, 5)).await;
    let stats = test.store.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(stats.level, 3);
    let credits = stats.available_skill_credits(1);
    assert_eq!(
        received[5..],
        [
            Told::Experience(2777),
            Told::Unspent(2777),
            Told::Level(3),
            Told::Credits(credits as i32),
            Told::Advanced(format!(
                "You are now level 3!\nYou have 2,777 experience points and {credits} skill credits available to raise skills and attributes.\nYou will earn another skill credit at level 4."
            )),
            text("You've earned 1,777 experience."),
            Told::Size(apples, 4, 28),
        ]
    );
    assert_eq!(test.has().await, [(apples, 4, 0)]);
}

#[tokio::test]
async fn an_npc_does_not_take_what_it_does_not_want() {
    let quiet = NpcRecord {
        id: tomas().id + 1,
        quests: vec![],
        ..tomas()
    };
    let test = Test::with_npcs(vec![with(|_| {}), quiet.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 1).await;
    let mut ari = test.play().await;
    for (npc, item) in [(tomas().id, bread), (quiet.id, apples)] {
        let error = WeenieErrorWithString::DoesntKnowWhatToDoWithThat;
        assert_eq!(
            tell(&mut ari, give(npc, item, 1)).await,
            [
                Told::Refused(item, WeenieError::TradeAiDoesntWant),
                Told::Error(error, tomas().name),
            ]
        );
    }
    assert_eq!(test.has().await, [(apples, 5, 0), (bread, 1, 0)]);
}

#[tokio::test]
async fn an_impossible_request_is_refused() {
    let far = NpcRecord {
        id: tomas().id + 1,
        y: 108.0 + 5.5,
        x: 108.0,
        ..tomas()
    };
    let hidden = NpcRecord {
        id: tomas().id + 2,
        cell: 0x0101_0001,
        x: 1.0,
        y: 1.0,
        ..tomas()
    };
    let test = Test::with_npcs(vec![tomas(), far.clone(), hidden.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut ari = test.play().await;
    for (npc, item, amount, reason) in [
        (far.id, apples, 1, WeenieError::YouHaveMovedTooFar),
        (hidden.id, apples, 1, WeenieError::NoObject),
        (tomas().id + 3, apples, 1, WeenieError::NoObject),
        (
            tomas().id,
            theirs,
            1,
            WeenieError::IllegalInventoryTransaction,
        ),
        (tomas().id, 0, 1, WeenieError::IllegalInventoryTransaction),
        (tomas().id, apples, 0, WeenieError::BadParam),
        (tomas().id, apples, 6, WeenieError::BadParam),
        (tomas().id, apples, u32::MAX, WeenieError::BadParam),
    ] {
        test.server.wait(10);
        assert_eq!(
            tell(&mut ari, give(npc, item, amount)).await,
            [Told::Refused(item, reason)],
            "{amount} of 0x{item:X} to 0x{npc:X}"
        );
    }
    test.is_as_before(apples).await;
}

#[tokio::test]
async fn a_player_without_room_keeps_the_item() {
    let (test, mut ari, apples) = ready(tomas()).await;
    // The main pack is full, and the stack of apples keeps its place.
    for _ in 0..101 {
        test.give(BREAD, 1).await;
    }
    let has = test.has().await;
    let [look, refusal] = shown(apples);
    let reason = text(
        "Tomas Reed tries to give you 25 Pyreals, but you don't have enough room in your main pack.",
    );
    assert_eq!(
        tell(&mut ari, give(tomas().id, apples, 1)).await,
        [look, refusal, reason]
    );
    assert_eq!(test.has().await, has);
    assert_eq!(test.progress().await, None);
    assert_eq!(test.experience().await, 1000);
}

#[tokio::test]
async fn a_player_who_could_not_carry_the_reward_keeps_the_item() {
    // Everyone can carry 4,500 at first, and an apple weighs 50.
    let npc = with(|quest| (quest.gives, quest.amount) = (APPLE, 87));
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let [look, refusal] = shown(apples);
    let reason = text("Tomas Reed tries to give you 87 Apples, but you can't carry that much.");
    assert_eq!(
        tell(&mut ari, give(npc.id, apples, 1)).await,
        [look, refusal, reason]
    );
    test.is_as_before(apples).await;

    let npc = with(|quest| (quest.gives, quest.amount) = (APPLE, 86));
    let (_test, mut ari, apples) = ready(npc.clone()).await;
    let received = tell(&mut ari, give(npc.id, apples, 1)).await;
    assert!(received.contains(&Told::Burden(4500)), "{received:?}");
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let (test, mut ari, apples) = ready(tomas()).await;
    let cancelled = [Told::Refused(apples, WeenieError::ActionCancelled)];
    for flag in [&test.store.failing, &test.store.failing_quests] {
        flag.store(true, Ordering::Relaxed);
        assert_eq!(tell(&mut ari, give(tomas().id, apples, 1)).await, cancelled);
        flag.store(false, Ordering::Relaxed);
        test.is_as_before(apples).await;
    }
    assert_eq!(tell(&mut ari, give(tomas().id, apples, 1)).await.len(), 12);
}

/// Everything that a request reads can change before it's stored.
#[tokio::test]
async fn nothing_changes_if_something_else_did_meanwhile() {
    // What's read: items, definitions, progress, stats. Then it's stored.
    for uses in 1..=4 {
        let (test, mut ari, apples) = ready(tomas()).await;
        let request = ari.send(give(tomas().id, apples, 1));
        let waiting = test.store.start_after(uses, request);
        let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
        let mut richer = stats.clone();
        richer.gain_experience(5);
        test.store
            .inner
            .save_stats(test.ari, &richer)
            .await
            .unwrap();
        let received = told(&waiting.await);
        let total = test.experience().await;
        if uses < 4 {
            assert_eq!(total, 1205, "it knew about it after {uses}");
        } else {
            let cancelled = Told::Refused(apples, WeenieError::ActionCancelled);
            assert_eq!(received, [cancelled]);
            assert_eq!(total, 1005);
            assert_eq!(test.has().await, [(apples, 5, 0)]);
            assert_eq!(test.progress().await, None);
        }
    }
}

/// Someone who logs in again while a quest is stored can't complete it twice.
#[tokio::test]
async fn two_sessions_complete_a_quest_once() {
    for uses in 0..=4 {
        let (test, mut first, apples) = ready(tomas()).await;
        let request = first.send(give(tomas().id, apples, 1));
        let waiting = test.store.start_after(uses, request);
        let mut second = test.play().await;
        let received = tell(&mut second, give(tomas().id, apples, 1)).await;
        assert_eq!(received.len(), 12, "after {uses}: {received:?}");
        waiting.await;
        let coins = apples + 1;
        let has = [(apples, 4, 0), (coins, 25, 0)];
        assert_eq!(test.has().await, has, "after {uses}");
        assert_eq!(test.experience().await, 1200, "after {uses}");
        assert_eq!(test.progress().await.unwrap().times, 1, "after {uses}");
    }
}

/// A player who left before anything is stored keeps the item.
#[tokio::test]
async fn someone_who_was_replaced_completes_nothing() {
    let (test, mut first, apples) = ready(tomas()).await;
    let request = first.send(give(tomas().id, apples, 1));
    let waiting = test.store.start_after(3, request);
    let _second = test.play().await;
    waiting.await;
    test.is_as_before(apples).await;
}

#[tokio::test]
async fn requests_are_limited() {
    let (test, mut ari, apples) = ready(tomas()).await;
    let mut busy = 0;
    for _ in 0..100 {
        let received = tell(&mut ari, give(tomas().id, apples, 1)).await;
        busy += u32::from(received == [Told::Refused(apples, WeenieError::YoureTooBusy)]);
    }
    assert!(busy > 50, "{busy}");
    assert_eq!(test.progress().await.unwrap().times, 1);
}

#[tokio::test]
async fn quests_that_make_no_sense_are_left_out() {
    let mut npc = with(|_| {});
    let [good] = &npc.quests[..] else { panic!() };
    let unknown = QuestRecord {
        id: 8,
        gives: 1,
        wants: SACK,
        ..good.clone()
    };
    let second = QuestRecord {
        id: 9,
        experience: 9999,
        ..good.clone()
    };
    npc.quests.extend([unknown, second]);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let sack = test.give(SACK, 1).await;
    let received = tell(&mut ari, give(npc.id, sack, 1)).await;
    let refusal = Told::Refused(sack, WeenieError::TradeAiDoesntWant);
    assert_eq!(received[0], refusal);
    // The first of two that want the same counts.
    assert_eq!(tell(&mut ari, give(npc.id, apples, 1)).await.len(), 12);
    assert_eq!(test.experience().await, 1200);
}

/// Otherwise what's in it would be gone.
#[tokio::test]
async fn an_npc_does_not_take_a_pack_that_is_not_empty() {
    let npc = with(|quest| quest.wants = SACK);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let sack = test.give(SACK, 1).await;
    tell(&mut ari, put(apples, sack, 0)).await;
    let full = [(apples, 5, sack), (sack, 1, 0)];
    assert_eq!(test.has().await, full);
    assert_eq!(
        tell(&mut ari, give(npc.id, sack, 1)).await,
        [Told::Refused(sack, WeenieError::TradeNonEmptyContainer)]
    );
    assert_eq!(test.has().await, full);
    assert_eq!(test.progress().await, None);

    tell(&mut ari, put(apples, test.ari, 0)).await;
    let received = tell(&mut ari, give(npc.id, sack, 1)).await;
    assert_eq!(received.last(), Some(&Told::Gone(sack)));
    assert_eq!(test.has().await[0], (apples, 5, 0));
}

/// The client never offers a vendor anything, so nobody could complete it.
#[tokio::test]
async fn a_vendor_can_not_have_quests() {
    let [orla, tomas] = temporary();
    let vendor = NpcRecord {
        shop: orla.shop,
        ..tomas
    };
    let (test, mut ari, apples) = ready(vendor.clone()).await;
    let received = tell(&mut ari, give(vendor.id, apples, 1)).await;
    let refusal = Told::Refused(apples, WeenieError::TradeAiDoesntWant);
    assert_eq!(received[0], refusal);
    test.is_as_before(apples).await;
}

#[test]
fn the_temporary_quests_belong_to_who_can_complete_them() {
    let [orla, tomas] = temporary();
    assert!(orla.shop.is_some() && orla.quests.is_empty());
    assert!(tomas.shop.is_none() && tomas.quests.len() == 2);
}

/// The container that the store has for what's worn or held.
const WORN: u32 = 2;

/// It comes off like when a player gets it, and stays on if the NPC doesn't take it.
#[tokio::test]
async fn an_npc_can_take_a_worn_item() {
    let npc = with(|quest| {
        quest.wants = DAGGER;
        quest.wait = 0;
    });
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    tell(&mut ari, wear(dagger, HAND)).await;
    bob.pushed();
    let held = [(dagger, 1, WORN)];
    assert_eq!(test.has().await, held);
    let hand_in = || give(npc.id, dagger, 1);

    test.store.failing_quests.store(true, Ordering::Relaxed);
    let failed = [Told::Refused(dagger, WeenieError::ActionCancelled)];
    assert_eq!(tell(&mut ari, hand_in()).await, failed);
    test.store.failing_quests.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, held);
    assert!(bob.pushed().is_empty());
    assert_eq!(tell(&mut ari, wear(dagger, HAND)).await.len(), 5);

    let told = tell(&mut ari, hand_in()).await;
    let off = taken_off(dagger, true);
    assert_eq!(told[..off.len()], off);
    assert_eq!(told.last(), Some(&Told::Gone(dagger)));
    let has = test.has().await;
    assert!(has.iter().all(|item| item.0 != dagger), "{has:?}");
    assert_eq!(told_about(dagger, bob.pushed()), put_away(dagger));

    // The hand is free now.
    let other = test.give(DAGGER, 1).await;
    assert_eq!(tell(&mut ari, wear(other, HAND)).await.len(), 5);
    let told = tell(&mut ari, give(npc.id, other, 1)).await;
    assert!(told.contains(&Told::Refused(other, WeenieError::TradeAiRefuseEmote)));
    assert!(test.has().await.contains(&(other, 1, WORN)));
}

/// Otherwise the partner would agree to something that's gone.
#[tokio::test]
async fn an_npc_does_not_take_a_worn_item_during_a_trade() {
    let npc = with(|quest| quest.wants = DAGGER);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let dagger = test.give(DAGGER, 1).await;
    let mut ari = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.pushed();
    tell(&mut ari, wear(dagger, HAND)).await;
    tell(&mut ari, open(bo)).await;
    tell(&mut ari, offer(dagger)).await;
    let refused = [Told::Refused(dagger, WeenieError::TradeItemBeingTraded)];
    assert_eq!(tell(&mut ari, give(npc.id, dagger, 1)).await, refused);
    assert_eq!(test.has().await, [(dagger, 1, WORN)]);
}

/// What someone else hears about an item that they see.
fn told_about(item: u32, received: Vec<Received>) -> Vec<Told> {
    let id = item.to_le_bytes();
    let is_about = |(_, payload): &Received| payload.windows(4).any(|part| part == id);
    told(&received.into_iter().filter(is_about).collect::<Vec<_>>())
}
