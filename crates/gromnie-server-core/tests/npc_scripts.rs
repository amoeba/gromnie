//! Integration tests for what NPCs do when a player uses them. The messages, their
//! order and the pauses are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{EmoteCategory, EmoteType, Sound, WeenieError, WeenieErrorWithString};
use common::contracts::*;
use common::items::*;
use common::running::SPAWN;
use common::scripts::*;
use common::*;
use gromnie_server_core::hand_ins::HandIn;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::{Position, Spot};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::stamps::StampChange;
use gromnie_server_core::store::Store;

const ALCOTT: &str = "Alcott";
const BUCKMINSTER: &str = "Buckminster";
const THOROLF: &str = "Pathwarden Thorolf";
const QUEST: &str = "LifestoneFound1111";

/// An emote in the set of this category, and of this quest if it has one.
fn emote(category: EmoteCategory, quest: &str, action: EmoteType) -> EmoteRecord {
    EmoteRecord {
        category: category as u32,
        quest: quest.into(),
        action: action as u32,
        ..Default::default()
    }
}

/// Number the steps of these sets.
fn numbered(mut emotes: Vec<EmoteRecord>) -> Vec<EmoteRecord> {
    for (step, emote) in (1..).zip(&mut emotes) {
        emote.step = step;
    }
    emotes
}

/// Someone who says "First!" to a player who can do the quest, stamps them, gives 200
/// experience and 30 pyreals a second later, and says "Again?" to anyone else.
fn giver() -> NpcRecord {
    let (used, done, open) = (
        EmoteCategory::UseEmoteCategory,
        EmoteCategory::QuestSuccessEmoteCategory,
        EmoteCategory::QuestFailureEmoteCategory,
    );
    let quest = EmoteRecord {
        text: QUEST.into(),
        min_delta: Some(0),
        max_solves: Some(1),
        ..Default::default()
    };
    let emotes = vec![
        EmoteRecord {
            action: EmoteType::InqQuestEmoteType as u32,
            category: used as u32,
            ..quest.clone()
        },
        EmoteRecord {
            text: "Again?".into(),
            ..emote(done, QUEST, EmoteType::TellEmoteType)
        },
        EmoteRecord {
            text: "First!".into(),
            ..emote(open.clone(), QUEST, EmoteType::TellEmoteType)
        },
        EmoteRecord {
            action: EmoteType::StampQuestEmoteType as u32,
            category: open.clone() as u32,
            quest: QUEST.into(),
            ..quest
        },
        EmoteRecord {
            amount: 200,
            delay: 1.0,
            ..emote(open.clone(), QUEST, EmoteType::AwardNoShareXPEmoteType)
        },
        EmoteRecord {
            gift: PYREAL,
            amount: 30,
            ..emote(open, QUEST, EmoteType::GiveEmoteType)
        },
    ];
    NpcRecord {
        emotes: numbered(emotes),
        ..near(ALCOTT)
    }
}

/// Ari in the world with this NPC.
async fn ready(npc: &NpcRecord) -> (Test, Player) {
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let player = test.play().await;
    (test, player)
}

impl Test {
    async fn experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }

    async fn times(&self, quest: &str) -> u32 {
        let stamp = self.store.inner.stamp(self.ari, quest).await.unwrap();
        stamp.map_or(0, |stamp| stamp.times)
    }

    /// How much Ari has of everything, in total.
    async fn amount(&self) -> u32 {
        self.has().await.iter().map(|(_, amount, _)| amount).sum()
    }

    /// What Ari has got from `giver`: experience, stamps and coins.
    async fn got(&self) -> (u64, u32, u32) {
        let experience = self.experience().await - 1000;
        (experience, self.times(QUEST).await, self.amount().await)
    }

    async fn inventory(&self) -> Inventory {
        let store = &self.store.inner;
        let records = store.list_items(self.ari).await.unwrap();
        let classes: Vec<_> = records.iter().map(|record| record.class).collect();
        let found = store.item_definitions(&classes).await.unwrap();
        Inventory::new(records, &by_class(found)).0
    }

    /// Give Ari a stamp for the quest behind the connection's back.
    async fn stamp_now(&self) {
        let mut inventory = self.inventory().await;
        inventory.stamp_with(StampChange::new(QUEST, None, 0.0));
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        let stats = stats.unwrap();
        let hand_in = HandIn {
            deal: inventory.hand_in(None, &[]).unwrap().deal,
            old_stats: stats.clone(),
            stats,
            contract: None,
            second_stamp: None,
        };
        let stamped = self.store.inner.hand_in(self.ari, &hand_in).await;
        assert!(stamped.unwrap().is_some());
    }

    /// Have Ari lose all but this much of a stack behind the connection's back.
    async fn keep_only(&self, stack: u32, left: u32) {
        let inventory = self.inventory().await;
        let amount = inventory.items().iter().find(|item| item.id == stack);
        let amount = u32::from(amount.unwrap().stack.amount());
        let spot = Spot {
            position: Position::from_text("3991797797 108 108 0.005 1 0").unwrap(),
            since: 0.0,
        };
        let lost = match left {
            0 => inventory.drop(stack, spot).unwrap().0,
            _ => {
                inventory
                    .split_to_ground(stack, amount - left, spot)
                    .unwrap()
                    .0
            }
        };
        let moved = self.store.inner.move_items(self.ari, &lost).await;
        assert!(moved.unwrap().is_some());
    }
}

#[tokio::test]
async fn alcott_buckminster_and_thorolf_send_newcomers_on() {
    let npcs = [ALCOTT, BUCKMINSTER, THOROLF].map(near);
    let [alcott, buckminster, thorolf] = &npcs;
    let test = Test::with_npcs(npcs.to_vec()).await;
    let mut ari = test.play().await;
    let says = |npc: &NpcRecord, text: &str| Told::Says(npc.id, text.into());
    let popup = |text: &str| Told::PopUp(text.into());

    let lines = [
        (
            0.0,
            says(
                alcott,
                "Ahh welcome newcomer. Let me be the first to guide you through these lands.",
            ),
        ),
        (
            1.0,
            says(
                alcott,
                "This blue crystal next to me is a lifestone. When you use the crystal you attune your spirit to this location.",
            ),
        ),
        (0.5, text("Double click the lifestone to use it.")),
        (
            1.0,
            says(
                alcott,
                "Attuning your spirit will allow you to return to this location anytime you wish, or if the creatures of this land get the best of you.",
            ),
        ),
        (
            0.5,
            text("Type /lifestone anytime you wish to return to this location."),
        ),
        (
            2.0,
            says(
                alcott,
                "The next step in your journey should be to seek out Buckminster inside the tavern located at 42.2N 33.7E.",
            ),
        ),
        (0.0, starts(BARKEEPER)),
        (
            1.0,
            says(
                alcott,
                "I have given you a contract that includes his information.",
            ),
        ),
        (0.0, Told::Contract(BARKEEPER, IN_PROGRESS)),
        (0.5, text("You've earned 7,000 experience.")),
        (
            0.0,
            popup("Click on the quill icon in the lower right corner to open your contract tab."),
        ),
    ];
    test.hears(&mut ari, alcott, &lines).await;
    assert_eq!(test.experience().await, 8_000);
    assert_eq!(test.times("LifestoneFound1111").await, 1);

    let lines = [
        (
            0.0,
            says(
                alcott,
                "Don't forget to visit the bartender. You can find his location in the contract I gave you.",
            ),
        ),
        (
            1.0,
            text("Click on the quill icon in the lower right corner to open your contract panel."),
        ),
        (
            1.0,
            text(
                "Remember, if you ever get lost in this world simply type /lifestone to return to town.",
            ),
        ),
    ];
    test.hears(&mut ari, alcott, &lines).await;
    assert_eq!(test.experience().await, 8_000);

    let visit = "You may want to visit Buckminster in the tavern at 42.2N 33.7E, he will help you find your way in Dereth.";
    let jump_in = "However, if you just want to jump right in, hand me the Pathwarden Token from your backpack and I'll give you a key to this nice chest over here.";
    let lines = [(0.0, says(thorolf, visit)), (1.0, says(thorolf, jump_in))];
    test.hears(&mut ari, thorolf, &lines).await;

    let pathwarden = "Make sure you stop by the Pathwarden over at 42.2N 33.7E before you go off to make a name for yourself. Speak with him to learn how you can gain access to a suit of armor that isn't to be sneezed at.";
    let coins = 0x8000_0000;
    let lines = [
        (
            0.0,
            says(
                buckminster,
                "Hey there pal. Always a pleasure to see a new face in town.",
            ),
        ),
        (
            1.0,
            says(
                buckminster,
                "The bartender next to me sells a few contracts. Contracts are a great way to find work around here. Sometimes people will even reward you with a pretty penny for your efforts.",
            ),
        ),
        (
            1.0,
            says(
                buckminster,
                "The contracts are sealed with different colored wax to denote their difficulty. A greenhorn like you should stick to the blue contracts for now.",
            ),
        ),
        (1.0, says(buckminster, pathwarden)),
        (
            1.0,
            says(
                buckminster,
                "Oh yeah, one last thing. If you're ever finished with a contract simply abandon it.",
            ),
        ),
        (0.0, starts(PATHWARDEN)),
        (0.0, Told::Contract(BARKEEPER, FINISHED)),
        (0.0, Told::Contract(PATHWARDEN, IN_PROGRESS)),
        (0.5, text("You've earned 9,300 experience.")),
        (0.0, Told::Coins(500)),
        (0.0, text("Buckminster gives you 500 Pyreals.")),
        (0.0, Told::Hears(test.ari, Sound::ReceiveItem)),
        (0.0, Told::New(coins, test.ari, 500)),
        (
            0.0,
            popup(
                "To view the different categories of items for sale at a vendor, click the green arrow in the trade window. Contracts are located in the gems tab.",
            ),
        ),
        (
            1.0,
            text(
                "Remember, if you ever get lost in this world simply type /lifestone to return to town.",
            ),
        ),
    ];
    test.hears(&mut ari, buckminster, &lines).await;
    assert_eq!(test.has().await, [(coins, 500, 0)]);
    assert_eq!(test.experience().await, 17_300);
    test.hears(
        &mut ari,
        buckminster,
        &[(0.0, says(buckminster, pathwarden))],
    )
    .await;

    let lines = [
        (0.0, says(thorolf, "So Buckminster sent you huh?")),
        (
            1.0,
            says(
                thorolf,
                "I'll tell you what. You give me that Pathwarden Token you've got in your main pack and I'll give you a key to this pretty chest. Won't get a better deal than that.",
            ),
        ),
        (0.0, Told::Contract(PATHWARDEN, FINISHED)),
        (0.0, text("You've earned 12,500 experience.")),
        (
            0.0,
            popup(
                "Don't forget to talk with your fellow adventurers. Simply type /cg before your message in chat to talk with the whole server.",
            ),
        ),
    ];
    test.hears(&mut ari, thorolf, &lines).await;
    assert_eq!(test.experience().await, 29_800);
    let hand_me = "Simply hand me that token and I'll give you a key to the chest beside me.";
    test.hears(&mut ari, thorolf, &[(0.0, says(thorolf, hand_me))])
        .await;
    let stop_by = "Make sure you stop by Pathwarden Thorolf over at 42.2N, 33.6E before you go off to make a name for yourself.";
    test.hears(&mut ari, alcott, &[(0.0, says(alcott, stop_by))])
        .await;
    assert_eq!(test.experience().await, 29_800);
    assert_eq!(test.amount().await, 500);
}

/// Everything that `giver` says to someone new, with the pauses.
fn first(test: &Test, npc: &NpcRecord, coins: u32) -> [(f64, Told); 6] {
    [
        (0.0, Told::Says(npc.id, "First!".into())),
        (1.0, text("You've earned 200 experience.")),
        (0.0, Told::Coins(30)),
        (0.0, text("Alcott gives you 30 Pyreals.")),
        (0.0, Told::Hears(test.ari, Sound::ReceiveItem)),
        (0.0, Told::New(coins, test.ari, 30)),
    ]
}

const COINS: u32 = 0x8000_0000;
const DONE: Told = Told::Used(WeenieError::None);
/// What `Test::got` returns for someone who got everything from `giver` once.
const ONCE: (u64, u32, u32) = (200, 1, 30);
const NOTHING: (u64, u32, u32) = (0, 0, 0);

#[tokio::test]
async fn a_reward_is_safe_before_the_npc_mentions_it() {
    let npc = giver();
    let (test, mut ari) = ready(&npc).await;
    let says = Told::Says(npc.id, "First!".into());
    assert_eq!(tell(&mut ari, use_npc(&npc)).await, [DONE, says]);
    assert_eq!(test.got().await, ONCE);
    ari.log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);

    let mut ari = test.play().await;
    let again = [(0.0, Told::Says(npc.id, "Again?".into()))];
    test.hears(&mut ari, &npc, &again).await;
    assert_eq!(test.got().await, ONCE);
}

/// In retail, someone who used an NPC again while it talked only heard that this was
/// done. Nobody else can interrupt it either.
#[tokio::test]
async fn an_npc_that_is_talking_says_nothing_else() {
    let mut npc = giver();
    npc.emotes.extend(wanting(APPLE, 5).emotes);
    let (test, mut ari) = ready(&npc).await;
    let bo = test.server.add("bob", "Bo").await;
    let apple = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    tell(&mut ari, use_npc(&npc)).await;
    assert_eq!(tell(&mut ari, use_npc(&npc)).await, [DONE]);
    assert_eq!(tell(&mut bob, use_npc(&npc)).await, [DONE]);
    let error = WeenieErrorWithString::AiRefuseItemDuringEmote;
    assert_eq!(
        tell(&mut bob, give(npc.id, apple, 1)).await,
        [
            Told::Error(error, npc.name.clone()),
            Told::Refused(apple, WeenieError::AiRefuseItemDuringEmote),
        ]
    );
    assert_eq!(next(&mut ari).await.1.len(), 7);
    assert_eq!(test.got().await, ONCE);
    // Everyone has stamps of their own.
    let says = Told::Says(npc.id, "First!".into());
    assert_eq!(tell(&mut bob, use_npc(&npc)).await, [DONE, says]);
}

#[tokio::test]
async fn a_quest_can_be_open_again_after_a_while() {
    let mut npc = giver();
    for emote in &mut npc.emotes {
        emote.min_delta = emote.min_delta.map(|_| 60);
        emote.max_solves = emote.max_solves.map(|_| 2);
    }
    let (test, mut ari) = ready(&npc).await;
    let again = [(0.0, Told::Says(npc.id, "Again?".into()))];
    test.hears(&mut ari, &npc, &first(&test, &npc, COINS)).await;
    test.server.wait(58);
    test.hears(&mut ari, &npc, &again).await;
    test.server.wait(1);
    tell(&mut ari, use_npc(&npc)).await;
    next(&mut ari).await;
    assert_eq!(test.got().await, (400, 2, 60));
    test.server.wait(1000);
    test.hears(&mut ari, &npc, &again).await;
    assert_eq!(test.got().await, (400, 2, 60));
}

/// The gift is lost, as it most likely was in retail, but everything else counts.
#[tokio::test]
async fn a_gift_that_does_not_fit_is_lost() {
    let npc = giver();
    let (test, mut ari) = ready(&npc).await;
    for _ in 0..102 {
        test.give(BREAD, 1).await;
    }
    let lines = [
        (0.0, Told::Says(npc.id, "First!".into())),
        (1.0, text("You've earned 200 experience.")),
        (0.0, text("Alcott tries to give you 30 Pyreals.")),
    ];
    test.hears(&mut ari, &npc, &lines).await;
    assert_eq!(test.got().await, (200, 1, 102));
    // They can't get it later.
    let again = [(0.0, Told::Says(npc.id, "Again?".into()))];
    test.hears(&mut ari, &npc, &again).await;
}

/// Coins weigh nothing, so someone who can't carry any more still gets those.
#[tokio::test]
async fn a_gift_that_is_too_heavy_is_lost_and_others_are_not() {
    let mut npc = giver();
    let apples = EmoteRecord {
        gift: APPLE,
        amount: 2,
        step: 7,
        ..npc.emotes.last().unwrap().clone()
    };
    npc.emotes.push(apples);
    // Then someone puts on what makes them stronger, and can carry it.
    for is_stronger in [false, true] {
        let (test, mut ari) = ready(&npc).await;
        let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
        // Three times 150 for each point of strength is the most that someone can carry.
        let max = stats.attributes[0].base() * 450;
        let mut burden = 0;
        while burden + 100 <= max {
            let amount = ((max - burden - 50) / 50).min(100);
            test.give(APPLE, amount).await;
            burden += amount * 50;
        }
        if is_stronger {
            let hauberk = test.give(HAUBERK, 1).await;
            ari.send(wear(hauberk, HAUBERK_SLOTS)).await;
        }
        tell(&mut ari, use_npc(&npc)).await;
        let (_, told) = next(&mut ari).await;
        let heavy = text("Alcott tries to give you 2 Apples.");
        assert_eq!(told.contains(&heavy), !is_stronger, "{told:?}");
        assert!(told.contains(&Told::Coins(30)), "{told:?}");
    }
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let npc = giver();
    let (test, mut ari) = ready(&npc).await;
    for flag in [&test.store.failing, &test.store.failing_hand_ins] {
        flag.store(true, Ordering::Relaxed);
        let failed = [Told::Used(WeenieError::ActionCancelled)];
        assert_eq!(tell(&mut ari, use_npc(&npc)).await, failed);
        flag.store(false, Ordering::Relaxed);
        assert_eq!(ari.conn.wakes_in(), None);
        assert_eq!(test.got().await, NOTHING);
    }
    // The NPC isn't busy because of that.
    assert_eq!(tell(&mut ari, use_npc(&npc)).await.len(), 2);
    assert_eq!(test.got().await, ONCE);
}

/// Everything that a use reads can change before it's stored: the stamp, the items,
/// their definitions and the stats.
#[tokio::test]
async fn two_sessions_get_one_reward() {
    for uses in 0..=5 {
        let npc = giver();
        let (test, mut old) = ready(&npc).await;
        let request = old.send(use_npc(&npc));
        let waiting = test.store.start_after(uses, request);
        let again = async {
            let mut new = test.play().await;
            tell(&mut new, use_npc(&npc)).await
        };
        interrupt(waiting, again).await;
        assert_eq!(test.got().await, ONCE, "after {uses}");
    }
}

/// The NPC's answer depends on a stamp, so it must be the same when it's stored.
#[tokio::test]
async fn a_stamp_that_came_meanwhile_stops_the_reward() {
    for uses in 1..=4 {
        let npc = giver();
        let (test, mut ari) = ready(&npc).await;
        let request = ari.send(use_npc(&npc));
        let waiting = test.store.start_after(uses, request);
        test.stamp_now().await;
        assert_eq!(
            told(&waiting.await),
            [Told::Used(WeenieError::ActionCancelled)],
            "after {uses}"
        );
        assert_eq!(test.got().await, (0, 1, 0), "after {uses}");
    }
}

/// A gift is stored before the client hears of it, and coins can be spent until then.
#[tokio::test]
async fn the_client_hears_what_is_left_of_a_gift() {
    for (left, expected) in [(10, vec![Told::New(COINS, 0, 10)]), (0, vec![])] {
        let npc = giver();
        let (test, mut ari) = ready(&npc).await;
        tell(&mut ari, use_npc(&npc)).await;
        test.keep_only(COINS, left).await;
        let (_, told) = next(&mut ari).await;
        let given = told
            .iter()
            .position(|told| *told == text("Alcott gives you 30 Pyreals."));
        let sound = Told::Hears(test.ari, Sound::ReceiveItem);
        assert_eq!(told[given.unwrap() + 1], sound);
        let new: Vec<_> = told[given.unwrap() + 2..].to_vec();
        let expected: Vec<_> = expected
            .into_iter()
            .map(|it| match it {
                Told::New(id, _, amount) => Told::New(id, test.ari, amount),
                other => other,
            })
            .collect();
        assert_eq!(new, expected);
    }
}

/// Until the NPC speaks of them, given coins don't count for the client, whatever else the player
/// does.
#[tokio::test]
async fn given_coins_do_not_count_before_they_are_told() {
    let coins = |told: Vec<Told>| -> Vec<i32> {
        let coins = told.into_iter().filter_map(|told| match told {
            Told::Coins(coins) => Some(coins),
            _ => None,
        });
        coins.collect()
    };
    let npc = giver();
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let dropped = test.give(PYREAL, 7).await;
    test.give(PYREAL, 3).await;
    let mut ari = test.play().await;
    assert_eq!(coins(tell(&mut ari, use_npc(&npc)).await), []);
    assert_eq!(test.amount().await, 40, "the 30 are stored already");
    assert_eq!(coins(tell(&mut ari, drop_item(dropped)).await), [3]);
    assert_eq!(coins(next(&mut ari).await.1), [33]);
}

#[tokio::test]
async fn a_gift_is_shown_even_if_the_store_fails_by_then() {
    let npc = giver();
    let (test, mut ari) = ready(&npc).await;
    tell(&mut ari, use_npc(&npc)).await;
    test.store.failing.store(true, Ordering::Relaxed);
    let (_, told) = next(&mut ari).await;
    assert_eq!(told.last(), Some(&Told::New(COINS, test.ari, 30)));
}

/// An NPC can also give something for an item, which makes room for it.
#[tokio::test]
async fn an_npc_can_give_an_item_for_another() {
    let mut npc = wanting(DAGGER, 5);
    npc.emotes[1] = EmoteRecord {
        action: EmoteType::GiveEmoteType as u32,
        gift: BUCKLER,
        amount: 1,
        ..npc.emotes[1].clone()
    };
    let (test, mut ari) = ready(&npc).await;
    let dagger = test.give(DAGGER, 1).await;
    for _ in 0..101 {
        test.give(BREAD, 1).await;
    }
    let received = tell(&mut ari, give(npc.id, dagger, 1)).await;
    assert_eq!(received.last(), Some(&Told::Says(npc.id, "Thanks!".into())));
    // The buckler isn't mentioned yet, and the dagger is gone.
    let Told::Burden(without) = received[0] else {
        panic!("{received:?}")
    };
    let (_, received) = next(&mut ari).await;
    let Told::Burden(with) = received[0] else {
        panic!("{received:?}")
    };
    assert!(with > without);
    let gives = text(&format!("{} gives you Buckler.", npc.name));
    assert_eq!(received[1], gives);
    assert_eq!(received[2], Told::Hears(test.ari, Sound::ReceiveItem));
    assert!(matches!(received[3], Told::New(_, owner, 1) if owner == test.ari));
    assert_eq!(received.len(), 4);
    assert_eq!(test.has().await.len(), 102);
}

/// Then the NPC says its greeting, if it has one.
#[tokio::test]
async fn a_script_that_makes_no_sense_is_left_out() {
    let mut npc = giver();
    npc.greeting = "Hello.".into();
    npc.emotes[3].max_solves = None; // No such quest
    let (test, mut ari) = ready(&npc).await;
    let hello = [(0.0, Told::Says(npc.id, "Hello.".into()))];
    test.hears(&mut ari, &npc, &hello).await;
    let bad = &npc.emotes[3];
    let (id, category, step) = (npc.id, bad.category, bad.step);
    let line = format!(
        "UNUSABLE_EMOTES of 0x{id:08X}: category 7, item 0, quest \"\": bad row: category {category}, item 0, quest {QUEST:?}, step {step}"
    );
    assert!(ari.log().contains(&line), "{}", ari.log());
    assert_eq!(test.got().await, NOTHING);
}

/// Using a vendor shows what it sells, whoever it talks to.
#[tokio::test]
async fn a_vendor_has_no_script() {
    let [orla, ..] = temporary();
    let vendor = NpcRecord {
        shop: orla.shop,
        ..giver()
    };
    let (test, mut ari) = ready(&vendor).await;
    ari.send(use_npc(&vendor)).await;
    assert!(ari.log().contains("UNUSABLE_EMOTES"), "{}", ari.log());
    assert_eq!(test.got().await, NOTHING);
}

#[tokio::test]
async fn a_player_gets_nothing_before_they_arrive() {
    let npc = NpcRecord {
        y: SPAWN[1] + 5.5,
        ..giver()
    };
    let (test, mut ari) = ready(&npc).await;
    let received = ari.send(use_npc(&npc)).await;
    assert_eq!(opcodes(&received), [MOTION]);
    assert_eq!(test.got().await, NOTHING);
    test.server.wait(1);
    let there = [SPAWN[0], npc.y - 3.0, SPAWN[2]];
    let received = ari.send(stand_at(1, there)).await;
    assert!(opcodes(&received).contains(&GAME_EVENT));
    assert_ne!(test.got().await, NOTHING);
}
