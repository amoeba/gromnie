//! Integration tests for NPCs who take several items at once. Players show them one, and the NPC
//! counts what they have, and can ask them first. Monty the Munificent is the example. The
//! messages and their order are those that retail servers sent in January 2017, apart from what
//! `npc_emotes::monty` says is only from ACE World.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use asheron_rs::enums::{
    ConfirmationType, EmoteCategory, EmoteType, GameAction, GameEvent, S2CMessage, Sound,
    WeenieError, WeenieErrorWithString,
};
use common::allegiance::events;
use common::items::*;
use common::scripts::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::store::{MemoryStore, Store};

const NOTE: u32 = 20630;
const TOKEN: u32 = 44717;
const TELEPORT: u32 = S2CMessage::EffectsPlayerTeleport as u32;
const QUESTION: &str = "Would you like to buy 10 High Stakes tokens?";

/// How long he takes to turn halfway around.
const TURN: f64 = std::f64::consts::PI / 1.5;

/// He looks to the north, away from new characters, who are to the south of him.
fn monty() -> NpcRecord {
    NpcRecord {
        qw: 1.0,
        qz: 0.0,
        ..near("Monty the Munificent")
    }
}

/// Ari with stacks of these many notes in the main pack, and the IDs of those.
async fn ready(stacks: &[u16]) -> (Test, Player, Vec<u32>) {
    let test = Test::with_npcs(vec![monty()]).await;
    let notes: Vec<_> = stacks.iter().map(|it| NewItem::new(NOTE, *it)).collect();
    let ids = test.fill(&notes).await;
    let player = test.play().await;
    (test, player, ids)
}

fn answer(number: u32, is_yes: bool) -> Vec<u8> {
    let answer = [ConfirmationType::YesNo as u32, number, is_yes.into()];
    action(GameAction::CharacterConfirmationResponse, &answer)
}

fn says(line: &str) -> Told {
    Told::Says(monty().id, line.into())
}

/// What the client is told first, whatever happens then.
fn shown(note: u32) -> [Told; 2] {
    [
        text("You allow Monty the Munificent to examine your Trade Note (250,000)."),
        Told::Refused(note, WeenieError::TradeAiRefuseEmote),
    ]
}

/// Show him this note. Returns the number of his question.
async fn ask(player: &mut Player, note: u32, amount: u32) -> u32 {
    let received = tell(player, give(monty().id, note, amount)).await;
    let Some((Told::Asks(number, question), first)) = received.split_last() else {
        panic!("{received:?}");
    };
    assert_eq!((first, question.as_str()), (&shown(note)[..], QUESTION));
    *number
}

impl Test {
    /// The classes and amounts of everything that Ari has.
    async fn owns(&self) -> Vec<(u32, u32)> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        let mut items: Vec<_> = items.iter().map(|it| (it.class, it.amount)).collect();
        items.sort();
        items
    }

    async fn token(&self) -> u32 {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        items.iter().find(|it| it.class == TOKEN).unwrap().id
    }
}

/// What he says and does when the player has the notes in his hand.
fn sold(test: &Test, token: u32, burden: i32, amount: u16) -> [Told; 5] {
    let label = match amount {
        1 => "High-Stakes Gambling Token".to_string(),
        _ => format!("{amount} High-Stakes Gambling Tokens"),
    };
    [
        Told::Burden(burden),
        text(&format!("Monty the Munificent gives you {label}.")),
        Told::Hears(test.ari, Sound::ReceiveItem),
        Told::New(token, test.ari, amount),
        says("Best of luck to you."),
    ]
}

#[test]
fn the_messages_have_the_numbers_of_the_captures() {
    assert_eq!(WeenieError::TradeAiRefuseEmote as u32, 0x4CD);
    assert_eq!(ConfirmationType::YesNo as u32, 7);
    assert_eq!(GameEvent::CharacterConfirmationRequest as u32, 0x274);
    assert_eq!(GameAction::CharacterConfirmationResponse as u32, 0x275);
}

/// Whatever amount the player shows him, he counts all stacks.
#[tokio::test]
async fn monty_takes_twenty_notes_out_of_several_stacks() {
    let (test, mut ari, notes) = ready(&[12, 5, 8]).await;
    let number = ask(&mut ari, notes[1], 3).await;
    assert_eq!(test.owns().await, [(NOTE, 5), (NOTE, 8), (NOTE, 12)]);
    let told = tell(&mut ari, answer(number, true)).await;
    assert_eq!(told[0], Told::Burden(5));
    let mut stacks = told[1..4].to_vec();
    stacks.sort_by_key(|told| format!("{told:?}"));
    let left = test.has().await;
    let (left, _, _) = *left.iter().find(|(_, amount, _)| *amount == 5).unwrap();
    let gone = notes
        .iter()
        .filter(|id| **id != left)
        .map(|id| Told::Gone(*id));
    let mut expected: Vec<_> = gone.chain([Told::Size(left, 5, 1_250_000)]).collect();
    expected.sort_by_key(|told| format!("{told:?}"));
    assert_eq!(stacks, expected);
    let handed_over = text("You hand over 20 of your Trade Notes (250,000).");
    assert_eq!(told[4..], [handed_over]);
    // It's stored at once, so nobody loses it by leaving.
    assert_eq!(test.owns().await, [(NOTE, 5), (TOKEN, 10)]);

    let (pause, told) = next(&mut ari).await;
    // He only turns when he has them, and gives the tokens as soon as he looks at the player.
    assert!((pause - TURN).abs() < 0.01, "{pause}");
    assert_eq!(told, sold(&test, test.token().await, 105, 10));
    assert_eq!(ari.conn.wakes_in(), None);
    // The answer counts once.
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    assert_eq!(test.owns().await, [(NOTE, 5), (TOKEN, 10)]);
}

/// Those in another pack count too. He takes the ones in the main pack first.
#[tokio::test]
async fn monty_also_takes_notes_out_of_a_side_pack() {
    let test = Test::with_npcs(vec![monty()]).await;
    let items = [(SACK, 1), (NOTE, 12), (NOTE, 13)];
    let items = items.map(|(class, amount)| NewItem::new(class, amount));
    let ids = test.fill(&items).await;
    let (sack, notes) = (ids[0], &ids[1..]);
    let mut ari = test.play().await;
    ari.send(put(notes[0], sack, 0)).await;
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let moved = items.iter().find(|it| it.id == notes[0]).unwrap();
    assert_eq!(moved.container, sack);

    let number = ask(&mut ari, notes[0], 1).await;
    let told = tell(&mut ari, answer(number, true)).await;
    assert!(told.contains(&Told::Gone(notes[1])), "{told:?}");
    let left = Told::Size(notes[0], 5, 1_250_000);
    assert!(told.contains(&left), "{told:?}");
    assert_eq!(test.owns().await, [(SACK, 1), (NOTE, 5), (TOKEN, 10)]);
}

/// This is only from ACE World.
#[tokio::test]
async fn monty_sells_one_token_to_those_who_do_not_want_ten() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    let handed_over = [
        Told::Burden(18),
        Told::Size(notes[0], 18, 4_500_000),
        text("You hand over 2 of your Trade Notes (250,000)."),
    ];
    assert_eq!(tell(&mut ari, answer(number, false)).await, handed_over);
    let (_, told) = next(&mut ari).await;
    assert_eq!(told, sold(&test, test.token().await, 28, 1));
    assert_eq!(test.owns().await, [(NOTE, 18), (TOKEN, 1)]);
}

/// So is this.
#[tokio::test]
async fn monty_does_not_ask_those_with_fewer_notes() {
    let (test, mut ari, notes) = ready(&[1, 1]).await;
    let told = tell(&mut ari, give(monty().id, notes[0], 1)).await;
    assert_eq!(told[..2], shown(notes[0]));
    let handed_over = text("You hand over 2 of your Trade Notes (250,000).");
    assert_eq!((told.len(), &told[5]), (6, &handed_over));
    assert_eq!(test.owns().await, [(TOKEN, 1)]);

    let (test, mut ari, notes) = ready(&[1]).await;
    let told = tell(&mut ari, give(monty().id, notes[0], 1)).await;
    assert_eq!(told, shown(notes[0]));
    let too_few = says("You do not have the required number of MMD notes");
    assert_eq!(next(&mut ari).await.1, [too_few]);
    assert_eq!(test.owns().await, [(NOTE, 1)]);
}

#[tokio::test]
async fn monty_counts_again_after_the_answer() {
    let (test, mut ari, notes) = ready(&[15, 6]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    ari.send(drop_item(notes[1])).await;
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    assert_eq!(ari.conn.wakes_in(), None);
    let left = test.has().await;
    assert!(left.contains(&(notes[0], 15, 0)), "{left:?}");
    assert!(
        left.iter()
            .all(|(id, ..)| [notes[0], notes[1]].contains(id))
    );
}

/// In 26 captured cases, the items were gone and the reward was lost.
#[tokio::test]
async fn the_reward_is_lost_if_the_pack_is_full() {
    let test = Test::with_npcs(vec![monty()]).await;
    let mut items = vec![NewItem::new(NOTE, 21)];
    items.resize(102, NewItem::new(APPLE, 100));
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, ids[0], 1).await;
    let told = tell(&mut ari, answer(number, true)).await;
    assert_eq!(told[1], Told::Size(ids[0], 1, 250_000));
    let (_, told) = next(&mut ari).await;
    let lost = "Monty the Munificent tries to give you 10 High-Stakes Gambling Tokens.";
    assert_eq!(told, [text(lost), says("Best of luck to you.")]);
    let owned = test.owns().await;
    assert!(owned.contains(&(NOTE, 1)));
    assert!(!owned.iter().any(|(class, _)| *class == TOKEN));
}

/// What the client is told when nobody answered for 10 seconds.
fn too_late(number: u32) -> [Told; 2] {
    [
        text("You waited too long to answer the question!"),
        Told::AsksNoMore(number),
    ]
}

/// What it's told when Monty takes two of 20 notes, as after a no.
fn two_of_twenty(note: u32) -> [Told; 3] {
    [
        Told::Burden(18),
        Told::Size(note, 18, 4_500_000),
        text("You hand over 2 of your Trade Notes (250,000)."),
    ]
}

/// Whether Monty has time for this player, who uses him.
async fn has_time_for(player: &mut Player) -> bool {
    player.send(use_npc(&monty())).await;
    player.conn.wakes_in().is_some()
}

/// In the captures, that happened 344 times.
#[tokio::test]
async fn monty_is_busy_while_he_waits_for_an_answer() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let number = ask(&mut ari, notes[0], 1).await;
    let error = WeenieErrorWithString::AiRefuseItemDuringEmote;
    let refused = [
        Told::Error(error, monty().name),
        Told::Refused(notes[0], WeenieError::AiRefuseItemDuringEmote),
    ];
    let again = tell(&mut ari, give(monty().id, notes[0], 1)).await;
    assert_eq!(again, refused);
    test.server.wait_millis(9_900);
    assert!(!has_time_for(&mut bob).await);
    // The first question still counts.
    assert_eq!(tell(&mut ari, answer(number, true)).await.len(), 3);
    assert_eq!(test.owns().await, [(TOKEN, 10)]);
    assert!(!has_time_for(&mut bob).await);
    next(&mut ari).await;
    assert!(has_time_for(&mut bob).await);
}

/// All 5 captured questions that nobody answered ended after 10.0 seconds. Then it went on as
/// after a no.
#[tokio::test]
async fn no_answer_is_a_no_after_ten_seconds() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    let (pause, told) = next(&mut ari).await;
    assert!((pause - 10.0).abs() < 0.01, "{pause}");
    assert_eq!(told[..2], too_late(number));
    assert_eq!(told[2..], two_of_twenty(notes[0]));
    // The client says no by itself when the question ends.
    for is_yes in [false, true] {
        assert_eq!(tell(&mut ari, answer(number, is_yes)).await, []);
    }
    let (_, told) = next(&mut ari).await;
    assert_eq!(told, sold(&test, test.token().await, 28, 1));
    assert_eq!(test.owns().await, [(NOTE, 18), (TOKEN, 1)]);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Also if the server gets to the answer before it has ended the question.
#[tokio::test]
async fn an_answer_at_the_end_is_too_late() {
    for late in [10_000, 25_000] {
        let (test, mut ari, notes) = ready(&[20]).await;
        let number = ask(&mut ari, notes[0], 1).await;
        test.server.wait_millis(late);
        let told = tell(&mut ari, answer(number, true)).await;
        assert_eq!(told[..2], too_late(number));
        assert_eq!(told[2..], two_of_twenty(notes[0]));
        next(&mut ari).await;
        assert_eq!(ari.conn.wakes_in(), None);
        assert_eq!(test.owns().await, [(NOTE, 18), (TOKEN, 1)]);
    }
    let (test, mut ari, notes) = ready(&[20]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    test.server.wait_millis(9_990);
    assert_eq!(tell(&mut ari, answer(number, true)).await.len(), 3);
    next(&mut ari).await;
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(test.owns().await, [(TOKEN, 10)]);
}

/// As in ACE, the player only has to see him.
#[tokio::test]
async fn those_who_step_back_can_still_answer() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    let [x, y, z] = SPAWN;
    test.server.wait(5);
    ari.send(stand_at(1, [x + 30.0, y, z])).await;
    assert_eq!(tell(&mut ari, answer(number, true)).await.len(), 3);
    assert_eq!(test.owns().await, [(TOKEN, 10)]);
}

/// Nothing happens to those who are out of sight, whether they answer or not.
#[tokio::test]
async fn whoever_went_away_keeps_the_notes() {
    for is_answered in [true, false] {
        let [cave, ..] = portals::temporary();
        let portal = PortalRecord {
            cell: SPAWN_CELL,
            x: SPAWN[0] + 4.0,
            y: SPAWN[1],
            z: SPAWN[2],
            ..cave
        };
        let store = MemoryStore::new()
            .with_npcs(vec![monty()])
            .with_portals(vec![portal.clone()]);
        let test = Test::with_store(store).await;
        let notes = test.fill(&[NewItem::new(NOTE, 20)]).await;
        let mut ari = test.play().await;
        let number = ask(&mut ari, notes[0], 1).await;
        let bo = test.server.add("bob", "Bo").await;
        let mut bob = test.server.enter("bob", bo).await;
        let mut received = ari
            .send(action(GameAction::InventoryUseEvent, &[portal.id]))
            .await;
        if !opcodes(&received).contains(&TELEPORT) {
            received = ari.wake().await;
        }
        assert!(opcodes(&received).contains(&TELEPORT));
        if is_answered {
            assert_eq!(tell(&mut ari, answer(number, true)).await, []);
        } else {
            assert!(!has_time_for(&mut bob).await);
            test.server.wait(10);
            assert_eq!(told(&ari.woken().await), too_late(number));
        }
        assert_eq!(test.owns().await, [(NOTE, 20)]);
        assert!(has_time_for(&mut bob).await);
    }
}

#[tokio::test]
async fn monty_is_free_ten_seconds_after_the_player_left() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let number = ask(&mut ari, notes[0], 1).await;
    ari.log_off().await;
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    test.server.wait(5);
    assert_eq!(told(&ari.woken().await), []);
    assert!(has_time_for(&mut bob).await);
    assert_eq!(test.owns().await, [(NOTE, 20)]);
}

/// If the server only gets to the end of a question after he began to talk to someone else, nothing
/// is taken.
#[tokio::test]
async fn a_late_no_does_not_interrupt_monty() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let number = ask(&mut ari, notes[0], 1).await;
    test.server.wait(10);
    assert!(has_time_for(&mut bob).await);
    ari.pushed();
    let told = told(&ari.woken().await);
    assert_eq!(told[..2], too_late(number));
    let error = WeenieErrorWithString::AiRefuseItemDuringEmote;
    assert_eq!(told[2..], [Told::Error(error, monty().name)]);
    assert_eq!(test.owns().await, [(NOTE, 20)]);
    // He still talks to Bo.
    assert_eq!(tell(&mut ari, give(monty().id, notes[0], 1)).await.len(), 2);
    assert_eq!(next(&mut bob).await.1.len(), 2);
}

/// As in ACE, there's only one such question at a time, and an NPC that can't ask goes on as
/// after a no.
#[tokio::test]
async fn a_second_npc_does_not_ask() {
    let other = NpcRecord {
        id: monty().id + 1000,
        ..monty()
    };
    let test = Test::with_npcs(vec![monty(), other.clone()]).await;
    let notes = test.fill(&[NewItem::new(NOTE, 40)]).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, notes[0], 1).await;
    let mut told = tell(&mut ari, give(other.id, notes[0], 1)).await;
    assert_eq!(told[..2], shown(notes[0]));
    while ari.conn.wakes_in() == Some(Duration::ZERO) {
        told.extend(common::items::told(&ari.woken().await));
    }
    let handed_over = text("You hand over 2 of your Trade Notes (250,000).");
    assert_eq!((told.len(), &told[4]), (5, &handed_over));
    // The first question is still open.
    assert_eq!(tell(&mut ari, answer(number, true)).await.len(), 3);
    assert_eq!(test.owns().await, [(NOTE, 18), (TOKEN, 1), (TOKEN, 10)]);
}

/// A drudge beside Ari that kills with one hit.
fn killer() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    MonsterRecord {
        cell: 0xA9B4_0019,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        z: SPAWN[2],
        home_radius: 0.0,
        melee_attack: 1_000_000,
        ..drudge
    }
}

/// Wait until the drudge has killed Ari, for 9 seconds at most.
async fn dies(test: &Test, ari: &mut Player) -> bool {
    ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    let died = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
    (0..9).any(|_| {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        !events(&ari.pushed(), died).is_empty()
    })
}

#[tokio::test]
async fn the_dead_keep_their_notes() {
    let store = MemoryStore::new()
        .with_npcs(vec![monty()])
        .with_monsters(vec![killer()]);
    let test = Test::with_store(store).await;
    let notes = test.fill(&[NewItem::new(NOTE, 20)]).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, notes[0], 1).await;
    assert!(dies(&test, &mut ari).await, "nobody died");
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    assert_eq!(test.owns().await, [(NOTE, 20)]);
}

#[tokio::test]
async fn no_answer_from_the_dead_is_nothing() {
    let store = MemoryStore::new()
        .with_npcs(vec![monty()])
        .with_monsters(vec![killer()]);
    let test = Test::with_store(store).await;
    let notes = test.fill(&[NewItem::new(NOTE, 20)]).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, notes[0], 1).await;
    assert!(dies(&test, &mut ari).await, "nobody died");
    test.server.wait(10);
    let mut received = Vec::new();
    while ari.conn.wakes_in() == Some(Duration::ZERO) {
        received.extend(ari.woken().await);
    }
    // Those about dying aren't in `told`.
    let ended = GameEvent::CharacterConfirmationDone as u32;
    assert_eq!(events(&received, ended).len(), 1);
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    let owned = test.owns().await;
    assert!(!owned.iter().any(|(class, _)| *class == TOKEN), "{owned:?}");
}

/// An NPC that keeps the apple that it's given, and takes three more if the player has them.
fn taking_four_apples() -> NpcRecord {
    let step = |category, item, action, text: &str| EmoteRecord {
        category: category as u32,
        item,
        step: 1,
        action: action as u32,
        text: text.into(),
        ..Default::default()
    };
    let about_apples = |emote| EmoteRecord {
        gift: APPLE,
        amount: 3,
        ..emote
    };
    let about_more = |emote| EmoteRecord {
        quest: "More".into(),
        ..emote
    };
    let count = EmoteType::InqOwnsItemsEmoteType;
    let (yes, no) = (
        EmoteCategory::TestSuccessEmoteCategory,
        EmoteCategory::TestFailureEmoteCategory,
    );
    NpcRecord {
        emotes: vec![
            about_apples(step(EmoteCategory::GiveEmoteCategory, APPLE, count, "More")),
            about_more(about_apples(step(
                yes,
                0,
                EmoteType::TakeItemsEmoteType,
                "",
            ))),
            about_more(step(no, 0, EmoteType::TellEmoteType, "Just one?")),
        ],
        ..flinrala()
    }
}

/// As in ACE, an NPC that has both for an item only looks at it.
#[tokio::test]
async fn an_npc_that_looks_at_an_item_does_not_take_it() {
    let mut npc = taking_four_apples();
    npc.emotes.push(EmoteRecord {
        category: EmoteCategory::RefuseEmoteCategory as u32,
        item: APPLE,
        step: 1,
        action: EmoteType::TellEmoteType as u32,
        text: "Nice.".into(),
        ..Default::default()
    });
    let test = Test::with_npcs(vec![npc.clone()]).await;
    let apples = test.fill(&[NewItem::new(APPLE, 5)]).await;
    let mut ari = test.play().await;
    let told = tell(&mut ari, give(npc.id, apples[0], 1)).await;
    let looks = format!("You allow {} to examine your Apple.", npc.name);
    let expected = [
        text(&looks),
        Told::Refused(apples[0], WeenieError::TradeAiRefuseEmote),
        Told::Says(npc.id, "Nice.".into()),
    ];
    assert_eq!(told, expected);
    assert_eq!(test.owns().await, [(APPLE, 5)]);
}

/// The one that the NPC gets doesn't count among those that it takes then.
#[tokio::test]
async fn an_npc_can_take_more_of_what_it_is_given() {
    let handed_over = text("You hand over 3 of your Apples.");
    let given = text(&format!("You give {} Apple.", flinrala().name));
    for (stacks, left) in [
        (&[4][..], vec![]),
        (&[6], vec![(APPLE, 2)]),
        (&[1, 3], vec![]),
        (&[1, 1, 3], vec![(APPLE, 1)]),
        (&[2, 3], vec![(APPLE, 1)]),
        // Too few
        (&[3], vec![(APPLE, 2)]),
        (&[1, 2], vec![(APPLE, 2)]),
    ] {
        let test = Test::with_npcs(vec![taking_four_apples()]).await;
        let apples = stacks.iter().map(|it| NewItem::new(APPLE, *it));
        let ids = test.fill(&apples.collect::<Vec<_>>()).await;
        let mut ari = test.play().await;
        let told = tell(&mut ari, give(flinrala().id, ids[0], 1)).await;
        assert!(told.contains(&given), "{stacks:?}: {told:?}");
        assert_eq!(test.owns().await, left, "{stacks:?}");
        let is_enough = stacks.iter().sum::<u16>() >= 4;
        assert_eq!(told.contains(&handed_over), is_enough, "{stacks:?}");
        let says = Told::Says(flinrala().id, "Just one?".into());
        assert_eq!(told.contains(&says), !is_enough, "{stacks:?}");
        // The client hears once about each stack.
        for id in ids {
            let about = |told: &&Told| match told {
                Told::Gone(item) | Told::Size(item, ..) => *item == id,
                _ => false,
            };
            assert!(told.iter().filter(about).count() <= 1, "{told:?}");
        }
    }
}

/// What someone is about to trade away doesn't count.
#[tokio::test]
async fn monty_does_not_take_offered_notes() {
    let (test, mut ari, notes) = ready(&[19, 1]).await;
    let bo = test.server.add("bob", "Bo").await;
    let _bob = test.server.enter("bob", bo).await;
    ari.pushed();
    tell(&mut ari, open(bo)).await;
    tell(&mut ari, offer(notes[1])).await;
    let told = tell(&mut ari, give(monty().id, notes[0], 1)).await;
    let handed_over = text("You hand over 2 of your Trade Notes (250,000).");
    assert_eq!(told.last(), Some(&handed_over));
    assert_eq!(
        test.has()
            .await
            .iter()
            .filter(|it| it.0 == notes[1])
            .count(),
        1
    );
}

#[tokio::test]
async fn nothing_is_taken_if_the_store_fails() {
    let (test, mut ari, notes) = ready(&[20]).await;
    let number = ask(&mut ari, notes[0], 1).await;
    test.store.failing.store(true, Ordering::Relaxed);
    let told = tell(&mut ari, answer(number, true)).await;
    assert_eq!(told, [Told::Mistake(WeenieError::ActionCancelled)]);
    test.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(test.owns().await, [(NOTE, 20)]);
    // The answer counted, and he's free again.
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    assert_eq!(ari.conn.wakes_in(), None);
    assert!(has_time_for(&mut ari).await);
}

/// He says both at once: 5 of 5 times in the captures.
#[tokio::test]
async fn monty_explains_his_prices() {
    let monty = near("Monty the Munificent");
    let test = Test::with_npcs(vec![monty.clone()]).await;
    let mut ari = test.play().await;
    let lines = [
        (
            1.0,
            says(
                "Hello, and welcome to my new house! Isn't this nicer than that terrible outdoor location? Boddry there sells a little pamphlet that will tell you our rules and sell you gambling tokens. Look it over, and if you think you have the favor of Dame Fortune, gamble with my Gamesmasters.",
            ),
        ),
        (
            0.0,
            says(
                "A Low Stakes token will cost you an M note. Medium stakes an MM note. High stakes 2 MMD notes. Simply hand me the trade note for the level of token you desire.",
            ),
        ),
    ];
    test.hears(&mut ari, &monty, &lines).await;
}
