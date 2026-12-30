//! Integration tests for handing items to NPCs who want them. The messages and
//! their order are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use asheron_rs::enums::{
    EmoteType, EquipMask, GameEvent, S2CMessage, Sound, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::MagicDispelEnchantment;
use common::allegiance::{events, sworn, texts};
use common::fellows::found_fellowship;
use common::items::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::experience::level_for;
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::Store;

const AXE: u32 = 5027;
const LETTER: u32 = 30492;

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

/// Ari with 5 apples, in the world, and their ID.
async fn ready(npc: NpcRecord) -> (Test, Player, u32) {
    let test = Test::with_npcs(vec![npc]).await;
    let apples = test.give(APPLE, 5).await;
    let player = test.play().await;
    (test, player, apples)
}

impl Test {
    async fn experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }

    /// Nothing happened: Ari has 5 apples, and only what everyone starts with.
    async fn is_as_before(&self, apples: u32) {
        assert_eq!(self.has().await, [(apples, 5, 0)]);
        assert_eq!(self.experience().await, 1000);
    }

    /// What the player hears after this many more seconds.
    async fn after(&self, seconds: u64, player: &mut Player) -> Vec<Told> {
        self.server.wait(seconds);
        let mut received = player.pushed();
        while player.conn.wakes_in() == Some(Duration::ZERO) {
            received.extend(player.wake().await);
        }
        // See `gestures.rs` for how the NPC turns.
        let turns = [
            S2CMessage::MovementPositionEvent as u32,
            S2CMessage::MovementSetObjectMovement as u32,
        ];
        received.retain(|(opcode, _)| !turns.contains(opcode));
        told(&received)
    }
}

/// What the client is told when `npc` takes its last one of an item.
fn taken(npc: &NpcRecord, item: u32, name: &str, burden: i32) -> Vec<Told> {
    vec![
        Told::Burden(burden),
        Told::Contains(item, npc.id, 0),
        text(&format!("You give {} {name}.", npc.name)),
        Told::Gone(item),
    ]
}

/// What it's told when it can't give this to someone who's talking.
fn busy(npc: &NpcRecord, item: u32) -> [Told; 2] {
    [
        Told::Error(
            WeenieErrorWithString::AiRefuseItemDuringEmote,
            npc.name.clone(),
        ),
        Told::Refused(item, WeenieError::AiRefuseItemDuringEmote),
    ]
}

/// The lines and the pauses between them are those of retail.
#[tokio::test]
async fn flinrala_takes_the_axe_and_gives_a_reward() {
    let test = Test::with_npcs(vec![flinrala()]).await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    let says = |text: &str| Told::Says(flinrala().id, text.into());
    let mut at_once = taken(&flinrala(), axe, "Brogord's Axe", 0);
    at_once.push(says(
        "You found one of my father's axes! Oh, thank you so much! You know, he was going to make me an axe of my own, as soon as I was big enough to hold one ...",
    ));
    assert_eq!(tell(&mut ari, give(flinrala().id, axe, 1)).await, at_once);
    // It's stored at once, so nobody loses it by leaving.
    assert!(test.has().await.is_empty());
    assert_eq!(test.experience().await, 16_000);

    assert!(test.after(0, &mut ari).await.is_empty());
    let second = says("I'm sorry ... I just miss him still ...");
    assert_eq!(test.after(1, &mut ari).await, [second]);
    let received = test.after(1, &mut ari).await;
    let last = "No, no, I'm okay ... Allow me to reward you. It's the least I can do, really.";
    assert_eq!(
        received[..3],
        [says(last), Told::Experience(16_000), Told::Unspent(16_000)]
    );
    assert_eq!(
        received.last(),
        Some(&text("You've earned 15,000 experience."))
    );
    assert!(test.after(100, &mut ari).await.is_empty());
}

#[tokio::test]
async fn flinrala_goes_on_after_the_reward_for_the_letter() {
    let test = Test::with_npcs(vec![flinrala()]).await;
    let letter = test.give(LETTER, 1).await;
    let mut ari = test.play().await;
    let received = tell(&mut ari, give(flinrala().id, letter, 1)).await;
    assert_eq!(
        received[..4],
        taken(&flinrala(), letter, "Letter to Ryndya", 0)
    );
    let line = |told: &Told| match told {
        Told::Says(id, text) if *id == flinrala().id => text[..19].to_string(),
        other => panic!("{other:?}"),
    };
    assert_eq!(line(&received[4]), "What's this? A lett");
    let received = test.after(1, &mut ari).await;
    assert_eq!(line(&received[0]), "No, no, I'll be alr");
    let earned = text("You've earned 15,000 experience.");
    assert_eq!(received.last(), Some(&earned));
    let received = test.after(1, &mut ari).await;
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(line(&received[0]), "You have been so ki");
}

/// The wait is only for picking them up.
#[tokio::test]
async fn an_npc_takes_as_many_as_someone_brings() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let npc = flinrala().id;
    for left in [4, 3] {
        let received = tell(&mut ari, give(npc, apples, left as u32 + 1)).await;
        assert_eq!(
            received,
            [
                Told::Burden(left * 50),
                Told::Size(apples, left as u32, left as u32 * 7),
                text("You give Flinrala Ryndmad Apple."),
                Told::Says(npc, "Thanks!".into()),
            ]
        );
        assert_eq!(test.has().await, [(apples, left as u32, 0)]);
        assert_eq!(test.after(1, &mut ari).await.len(), 3);
    }
    assert_eq!(test.experience().await, 1400);
}

#[tokio::test]
async fn an_npc_that_is_talking_takes_nothing_from_anyone() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    let npc = wanting(APPLE, 200);
    tell(&mut ari, give(npc.id, apples, 1)).await;
    let refused = busy(&npc, apples);
    assert_eq!(tell(&mut ari, give(npc.id, apples, 1)).await, refused);
    let refused = busy(&npc, theirs);
    assert_eq!(tell(&mut bob, give(npc.id, theirs, 1)).await, refused);
    assert_eq!(test.has().await, [(apples, 4, 0)]);
    assert_eq!(test.experience().await, 1200);

    // Also if the one that it talks to leaves.
    drop(ari);
    let refused = busy(&npc, theirs);
    assert_eq!(tell(&mut bob, give(npc.id, theirs, 1)).await, refused);
    test.server.wait(1);
    let received = tell(&mut bob, give(npc.id, theirs, 1)).await;
    assert!(received.contains(&Told::Gone(theirs)), "{received:?}");
}

#[tokio::test]
async fn a_clock_that_is_set_back_does_not_keep_an_npc_busy() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    test.server.set_back(3600);
    assert_eq!(test.after(0, &mut ari).await.len(), 3);
    // Ari's own limit doesn't know that the clock went back.
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    let received = tell(&mut bob, give(flinrala().id, theirs, 1)).await;
    assert!(received.contains(&Told::Gone(theirs)), "{received:?}");
}

/// The lines are only for who's there, but the reward is safe.
#[tokio::test]
async fn someone_who_leaves_keeps_the_reward() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    ari.log_off().await;
    assert!(test.after(10, &mut ari).await.is_empty());
    let mut ari = test.play().await;
    ari.pushed();
    assert!(test.after(10, &mut ari).await.is_empty());
    assert_eq!(test.experience().await, 1200);
}

/// Of 200, a new vassal generates 101, and a patron without Leadership receives half.
#[tokio::test]
async fn patrons_get_some_of_the_experience() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let bo_id = test.server.add("bob", "Bo").await;
    let mut bo = test.server.enter("bob", bo_id).await;
    sworn(&mut ari, &mut bo, bo_id).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    bo.wake().await;
    let stats = test.store.inner.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 1051);
}

/// Fellows don't hear about a new level before the player does.
#[tokio::test]
async fn fellows_hear_about_a_level_when_the_npc_gives_the_experience() {
    let test = Test::with_npcs(vec![flinrala()]).await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    let bo_id = test.server.add("bo", "bo").await;
    let mut bo = test.server.enter("bo", bo_id).await;
    found_fellowship(&mut ari, &mut bo, bo_id, true).await;
    ari.pushed();
    let update = GameEvent::FellowshipUpdateFellow as u32;
    ari.send(give(flinrala().id, axe, 1)).await;
    assert_eq!(test.experience().await, 16_000);
    for received in [ari.pushed(), bo.pushed()] {
        assert!(events(&received, update).is_empty());
    }

    test.after(1, &mut ari).await;
    assert!(texts(&bo.pushed()).is_empty());
    test.after(1, &mut ari).await;
    let seen = bo.pushed();
    let level = level_for(16_000);
    assert_eq!(texts(&seen), [format!("Ari is now level {level}!")]);
    assert_eq!(events(&seen, update).len(), 1);
}

/// Retail cut off the rest: 200 gives 207.99. The text has the whole amount, and patrons get
/// some of that.
#[tokio::test]
async fn the_spell_of_a_trinket_gives_more_experience() {
    let test = Test::with_npcs(vec![wanting(APPLE, 200)]).await;
    test.learn_lore().await;
    let apples = test.give(APPLE, 5).await;
    let trinket = test.give(TRINKET, 1).await;
    let mut ari = test.play().await;
    let bo_id = test.server.add("bob", "Bo").await;
    let mut bo = test.server.enter("bob", bo_id).await;
    sworn(&mut ari, &mut bo, bo_id).await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    assert_eq!(test.experience().await, 1207);
    let more = [
        Told::Experience(1207),
        Told::Unspent(1207),
        text("You've earned 207 experience."),
    ];
    assert_eq!(test.after(1, &mut ari).await, more);
    bo.wake().await;
    let stats = test.store.inner.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 1052);

    ari.send(put(trinket, test.ari, 0)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    assert_eq!(test.experience().await, 1407);
}

/// What they spend while the NPC talks doesn't come back on the screen.
#[tokio::test]
async fn the_client_hears_what_is_left_of_the_experience() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    let mut stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.available_experience -= 150;
    let saved = test.store.inner.save_stats(test.ari, &stats).await;
    saved.unwrap();
    assert_eq!(
        test.after(1, &mut ari).await,
        [
            Told::Experience(1200),
            Told::Unspent(1050),
            text("You've earned 200 experience."),
        ]
    );
}

#[tokio::test]
async fn the_reward_is_shown_even_if_the_store_fails_by_then() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    tell(&mut ari, give(flinrala().id, apples, 1)).await;
    test.store.failing.store(true, Ordering::Relaxed);
    assert_eq!(
        test.after(1, &mut ari).await,
        [
            Told::Experience(1200),
            Told::Unspent(1200),
            text("You've earned 200 experience."),
        ]
    );
}

#[tokio::test]
async fn experience_can_raise_the_level() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 1777)).await;
    tell(&mut ari, give(flinrala().id, apples, 5)).await;
    let stats = test.store.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(stats.level, 3);
    let credits = stats.available_skill_credits(1);
    assert_eq!(
        test.after(1, &mut ari).await,
        [
            Told::Experience(2777),
            Told::Unspent(2777),
            Told::Level(3),
            Told::Credits(credits as i32),
            Told::Advanced(format!(
                "You are now level 3!\nYou have 2,777 experience points and {credits} skill credits available to raise skills and attributes.\nYou will earn another skill credit at level 4."
            )),
            text("You've earned 1,777 experience."),
        ]
    );
}

/// Each reward is shown when the NPC gives it, though all are stored at once.
#[tokio::test]
async fn several_rewards_are_shown_one_after_the_other() {
    let mut npc = wanting(APPLE, 200);
    let more = EmoteRecord {
        step: 3,
        amount: 1577,
        ..npc.emotes[1].clone()
    };
    npc.emotes.push(more);
    for is_failing in [false, true] {
        let (test, mut ari, apples) = ready(npc.clone()).await;
        tell(&mut ari, give(npc.id, apples, 1)).await;
        assert_eq!(test.experience().await, 2777);
        test.store.failing.store(is_failing, Ordering::Relaxed);
        assert_eq!(
            test.after(1, &mut ari).await,
            [
                Told::Experience(1200),
                Told::Unspent(1200),
                text("You've earned 200 experience."),
            ]
        );
        let received = test.after(1, &mut ari).await;
        assert_eq!(
            received[..3],
            [Told::Experience(2777), Told::Unspent(2777), Told::Level(3)]
        );
        let earned = text("You've earned 1,577 experience.");
        assert_eq!(received.last(), Some(&earned));
    }
}

/// The same if two NPCs do it at once.
#[tokio::test]
async fn rewards_of_two_npcs_are_shown_one_after_the_other() {
    let first = wanting(APPLE, 200);
    let mut second = NpcRecord {
        id: first.id + 1,
        ..wanting(APPLE, 1577)
    };
    second.emotes[1].delay = 2.0;
    for is_failing in [false, true] {
        // The one with the longer pause can be the first or the last.
        for order in [[first.id, second.id], [second.id, first.id]] {
            let test = Test::with_npcs(vec![first.clone(), second.clone()]).await;
            let apples = test.give(APPLE, 5).await;
            let mut ari = test.play().await;
            for npc in order {
                tell(&mut ari, give(npc, apples, 1)).await;
            }
            assert_eq!(test.experience().await, 2777);
            test.store.failing.store(is_failing, Ordering::Relaxed);
            let received = test.after(1, &mut ari).await;
            assert_eq!(received[..2], [Told::Experience(1200), Told::Unspent(1200)]);
            assert_eq!(received.len(), 3, "{received:?}");
            let received = test.after(1, &mut ari).await;
            assert_eq!(received[..2], [Told::Experience(2777), Told::Unspent(2777)]);
            assert_eq!(received[2], Told::Level(3));
        }
    }
}

/// Hosts stop waiting for what others do several times a second, so an NPC can't use
/// the store there.
#[tokio::test]
async fn a_slow_store_does_not_hold_up_what_others_do() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let npc = flinrala().id;
    tell(&mut ari, give(npc, apples, 1)).await;
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(1)));
    // It's too early.
    assert!(ari.conn.wake().await.is_empty());

    test.server.wait(1);
    let bo = test.server.add("bob", "Bo").await;
    let _bob = test.server.enter("bob", bo).await;
    test.store.hanging_reads.store(true, Ordering::Relaxed);
    let is_bo = |(opcode, _): &Received| *opcode == S2CMessage::ItemCreateObject as u32;
    assert!(ari.pushed().iter().any(is_bo));
    test.store.hanging_reads.store(false, Ordering::Relaxed);

    assert_eq!(ari.conn.wakes_in(), Some(Duration::ZERO));
    let wake = ari.wake();
    let received = test.store.start(wake).await;
    assert_eq!(told(&received).len(), 3);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// The pauses start when the item is stored, however long that takes.
#[tokio::test]
async fn a_slow_store_does_not_shorten_the_pauses() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    let npc = wanting(APPLE, 200);
    let refused = busy(&npc, theirs);
    // That Bo is there
    ari.pushed();

    let request = ari.send(give(npc.id, apples, 1));
    let waiting = test.store.start_after(3, request);
    test.server.wait(5);
    assert_eq!(tell(&mut bob, give(npc.id, theirs, 1)).await, refused);
    let received = told(&waiting.await);
    assert_eq!(received.last(), Some(&Told::Says(npc.id, "Thanks!".into())));
    assert!(test.after(0, &mut ari).await.is_empty());
    assert_eq!(tell(&mut bob, give(npc.id, theirs, 1)).await, refused);
    assert_eq!(test.after(1, &mut ari).await.len(), 3);
    let received = tell(&mut bob, give(npc.id, theirs, 1)).await;
    assert!(received.contains(&Told::Gone(theirs)), "{received:?}");
}

/// Such as when a player's connection ends while the store is busy.
#[tokio::test]
async fn a_request_that_ends_early_does_not_keep_an_npc_busy() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let bo = test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    let npc = flinrala().id;
    let request = ari.send(give(npc, apples, 1));
    drop(test.store.start_after(3, request));
    let received = tell(&mut bob, give(npc, theirs, 1)).await;
    assert!(received.contains(&Told::Gone(theirs)), "{received:?}");
}

/// A level can come from an operator, before there's enough experience for it. Then
/// reaching that much is nothing new.
#[tokio::test]
async fn nobody_reaches_a_level_that_they_have() {
    let mut npc = wanting(APPLE, 1777);
    let more = EmoteRecord {
        step: 3,
        amount: 2920,
        ..npc.emotes[1].clone()
    };
    npc.emotes.push(more);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let mut stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.level = 3;
    let saved = test.store.inner.save_stats(test.ari, &stats).await;
    saved.unwrap();
    tell(&mut ari, give(npc.id, apples, 1)).await;
    assert_eq!(
        test.after(1, &mut ari).await,
        [
            Told::Experience(2777),
            Told::Unspent(2777),
            text("You've earned 1,777 experience.")
        ]
    );
    let received = test.after(1, &mut ari).await;
    assert_eq!(received[2], Told::Level(4), "{received:?}");
    let earned = text("You've earned 2,920 experience.");
    assert_eq!(received.last(), Some(&earned));
}

#[tokio::test]
async fn an_npc_does_not_take_what_it_does_not_want() {
    let quiet = NpcRecord {
        id: flinrala().id + 1,
        emotes: vec![],
        ..flinrala()
    };
    let test = Test::with_npcs(vec![flinrala(), quiet.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    for (npc, item) in [(flinrala().id, apples), (quiet.id, axe)] {
        let error = WeenieErrorWithString::DoesntKnowWhatToDoWithThat;
        assert_eq!(
            tell(&mut ari, give(npc, item, 1)).await,
            [
                Told::Refused(item, WeenieError::TradeAiDoesntWant),
                Told::Error(error, flinrala().name),
            ]
        );
    }
    assert_eq!(test.has().await, [(apples, 5, 0), (axe, 1, 0)]);
}

#[tokio::test]
async fn an_impossible_request_is_refused() {
    let hidden = NpcRecord {
        id: flinrala().id + 1,
        cell: 0x0101_0001,
        x: 1.0,
        y: 1.0,
        ..flinrala()
    };
    let test = Test::with_npcs(vec![wanting(APPLE, 200), hidden.clone()]).await;
    let apples = test.give(APPLE, 5).await;
    test.server.add("bob", "Bo").await;
    let theirs = test.give_to("Bo", APPLE, 1).await;
    let mut ari = test.play().await;
    for (npc, item, amount, reason) in [
        (hidden.id, apples, 1, WeenieError::NoObject),
        (flinrala().id + 2, apples, 1, WeenieError::NoObject),
        (
            flinrala().id,
            theirs,
            1,
            WeenieError::IllegalInventoryTransaction,
        ),
        (
            flinrala().id,
            0,
            1,
            WeenieError::IllegalInventoryTransaction,
        ),
        (flinrala().id, apples, 0, WeenieError::BadParam),
        (flinrala().id, apples, 6, WeenieError::BadParam),
        (flinrala().id, apples, u32::MAX, WeenieError::BadParam),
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
async fn nothing_changes_if_the_store_fails() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let cancelled = [Told::Refused(apples, WeenieError::ActionCancelled)];
    for flag in [&test.store.failing, &test.store.failing_hand_ins] {
        flag.store(true, Ordering::Relaxed);
        assert_eq!(
            tell(&mut ari, give(flinrala().id, apples, 1)).await,
            cancelled
        );
        flag.store(false, Ordering::Relaxed);
        test.is_as_before(apples).await;
        assert!(test.after(10, &mut ari).await.is_empty());
    }
    // The NPC isn't busy because of that.
    let received = tell(&mut ari, give(flinrala().id, apples, 1)).await;
    assert_eq!(received.len(), 4, "{received:?}");
}

/// Everything that a request reads can change before it's stored.
#[tokio::test]
async fn nothing_changes_if_something_else_did_meanwhile() {
    // What's read: items, definitions, stats. Then it's stored.
    for uses in 1..=3 {
        let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
        let request = ari.send(give(flinrala().id, apples, 1));
        let waiting = test.store.start_after(uses, request);
        let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
        let mut richer = stats.clone();
        richer.gain_experience(5);
        let saved = test.store.inner.save_stats(test.ari, &richer).await;
        saved.unwrap();
        let received = told(&waiting.await);
        let total = test.experience().await;
        if uses < 3 {
            assert_eq!(total, 1205, "it knew about it after {uses}");
        } else {
            let cancelled = Told::Refused(apples, WeenieError::ActionCancelled);
            assert_eq!(received, [cancelled]);
            assert_eq!(total, 1005);
            assert_eq!(test.has().await, [(apples, 5, 0)]);
        }
    }
}

/// Someone who logs in again while it's stored can't get the reward twice.
#[tokio::test]
async fn two_sessions_get_one_reward() {
    for uses in 0..=3 {
        let (test, mut first, apples) = ready(wanting(APPLE, 200)).await;
        let request = first.send(give(flinrala().id, apples, 1));
        let waiting = test.store.start_after(uses, request);
        let again = async {
            let mut second = test.play().await;
            tell(&mut second, give(flinrala().id, apples, 1)).await
        };
        let (_, received, _) = interrupt(waiting, again).await;
        assert_eq!(test.has().await, [(apples, 4, 0)], "after {uses}");
        assert_eq!(test.experience().await, 1200, "after {uses}: {received:?}");
    }
}

/// A player who left before anything is stored keeps the item.
#[tokio::test]
async fn someone_who_was_replaced_gives_nothing() {
    let (test, mut first, apples) = ready(wanting(APPLE, 200)).await;
    let request = first.send(give(flinrala().id, apples, 1));
    // Once it reads the stats, the second session would wait for it.
    let waiting = test.store.start_after(1, request);
    let _second = test.play().await;
    waiting.await;
    test.is_as_before(apples).await;
}

#[tokio::test]
async fn requests_are_limited() {
    let (test, mut ari, apples) = ready(wanting(APPLE, 200)).await;
    let mut too_many = 0;
    for _ in 0..100 {
        let received = tell(&mut ari, give(flinrala().id, apples, 1)).await;
        too_many += u32::from(received == [Told::Refused(apples, WeenieError::YoureTooBusy)]);
    }
    assert!(too_many > 50, "{too_many}");
    assert_eq!(test.has().await, [(apples, 4, 0)]);
}

/// Emotes that the server doesn't know are left out with all others for the same
/// item, or players would get only a part.
#[tokio::test]
async fn emotes_that_make_no_sense_are_left_out() {
    let mut npc = wanting(APPLE, 200);
    let bread = wanting(BREAD, 200).emotes;
    let turn = EmoteRecord {
        action: EmoteType::TurnEmoteType as u32,
        ..bread[1].clone()
    };
    npc.emotes.extend([bread[0].clone(), turn]);
    let (test, mut ari, apples) = ready(npc.clone()).await;
    let bread = test.give(BREAD, 1).await;
    let received = tell(&mut ari, give(npc.id, bread, 1)).await;
    let refusal = Told::Refused(bread, WeenieError::TradeAiDoesntWant);
    assert_eq!(received[0], refusal);
    assert!(ari.log().contains("UNUSABLE_EMOTES"), "{}", ari.log());
    let received = tell(&mut ari, give(npc.id, apples, 1)).await;
    assert_eq!(received.len(), 4, "{received:?}");
}

/// Otherwise what's in it would be gone.
#[tokio::test]
async fn an_npc_does_not_take_a_pack_that_is_not_empty() {
    let npc = wanting(SACK, 200);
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

    tell(&mut ari, put(apples, test.ari, 0)).await;
    let received = tell(&mut ari, give(npc.id, sack, 1)).await;
    assert!(received.contains(&Told::ContainsPack(sack, npc.id, 0)));
    assert!(received.contains(&Told::Gone(sack)));
    assert_eq!(test.has().await, [(apples, 5, 0)]);
}

/// The client never offers a vendor anything, so nobody could give it that.
#[tokio::test]
async fn a_vendor_wants_nothing() {
    let [orla, ..] = temporary();
    let vendor = NpcRecord {
        shop: orla.shop,
        ..wanting(APPLE, 200)
    };
    let (test, mut ari, apples) = ready(vendor.clone()).await;
    let received = tell(&mut ari, give(vendor.id, apples, 1)).await;
    let refusal = Told::Refused(apples, WeenieError::TradeAiDoesntWant);
    assert_eq!(received[0], refusal);
    test.is_as_before(apples).await;
}

/// The container that the store has for what's worn or held.
const WORN: u32 = 2;

/// It comes off like when a player gets it, and stays on if the NPC doesn't take it.
#[tokio::test]
async fn an_npc_can_take_a_worn_item() {
    let npc = wanting(DAGGER, 200);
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

    test.store.failing_hand_ins.store(true, Ordering::Relaxed);
    let failed = [Told::Refused(dagger, WeenieError::ActionCancelled)];
    assert_eq!(tell(&mut ari, hand_in()).await, failed);
    test.store.failing_hand_ins.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await, held);
    assert!(bob.pushed().is_empty());
    assert_eq!(tell(&mut ari, wear(dagger, HAND)).await.len(), 6);

    let told = tell(&mut ari, hand_in()).await;
    let off = taken_off(dagger, test.ari, true);
    assert_eq!(told[..off.len()], off);
    assert!(told.contains(&Told::Gone(dagger)));
    assert!(test.has().await.is_empty());
    let mut heard = told_about(dagger, bob.pushed());
    let of_ari = |sound| Told::Hears(test.ari, sound);
    let sounds = [Sound::WieldObject, Sound::UnwieldObject].map(of_ari);
    assert_eq!(heard.drain(..2).collect::<Vec<_>>(), sounds);
    assert_eq!(heard, put_away(dagger));

    // The hand is free now.
    let other = test.give(DAGGER, 1).await;
    assert_eq!(tell(&mut ari, wear(other, HAND)).await.len(), 6);
}

/// The same as when the player takes it off.
#[tokio::test]
async fn spells_of_a_worn_item_end_when_an_npc_takes_it() {
    let npc = wanting(HELM, 200);
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let helm = test.give(HELM, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    let received = ari.send(give(npc.id, helm, 1)).await;
    assert!(test.has().await.is_empty());
    let ended = events(&received, GameEvent::MagicDispelEnchantment as u32);
    let ended = ended.iter().map(|it| read::<MagicDispelEnchantment>(it));
    let ended: Vec<u16> = ended.map(|it| it.spell_id.id.0).collect();
    assert_eq!(ended, [1422, 1446]);
}

/// Otherwise the partner would agree to something that's gone.
#[tokio::test]
async fn an_npc_does_not_take_a_worn_item_during_a_trade() {
    let npc = wanting(DAGGER, 200);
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
