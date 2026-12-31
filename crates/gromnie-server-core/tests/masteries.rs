//! Integration tests for the three statues in Arwic, which make players Primalists, Necromancers
//! or Naturalists.
//!
//! The question, both answers, their order and the looks are from retail captures of January 2017,
//! where players used the statues 5 times and examined them 1,273 times. What the statues say to
//! those who have a mastery already is only from ACE World.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, ConfirmationType, GameAction, GameEvent, ItemType, PropertyInt,
    RadarBehavior, RadarColor, S2CMessage, SummoningMastery, Usable, WeenieError,
};
use asheron_rs::gameevents::LoginPlayerDescription;
use asheron_rs::messages::s2c::{CommunicationTextboxString, ItemCreateObject};
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::object;
use common::scripts::*;
use common::*;
use gromnie_server_core::items::Position;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::store::{MemoryStore, Played, Store};

const DAY: u64 = 24 * 60 * 60;
const RECENTLY: &str = "You have changed your summoning mastery too recently";

/// A statue, where new characters arrive.
fn statue(name: &str) -> NpcRecord {
    near(name)
}

fn question(name: &str) -> String {
    format!("Would you like to become a {name}? Future changes will be costly.")
}

/// Retail's had no full stop.
fn after_a_no(name: &str) -> Told {
    text(&format!("Use the statue again if wish to become a {name}"))
}

fn after_a_yes(name: &str, mastery: SummoningMastery) -> [Told; 2] {
    [
        Told::Mastery(mastery as i32),
        text(&format!("You are now a {name}.")),
    ]
}

fn answer(number: u32, is_yes: bool) -> Vec<u8> {
    let answer = [ConfirmationType::YesNo as u32, number, is_yes.into()];
    action(GameAction::CharacterConfirmationResponse, &answer)
}

async fn with_statues() -> Test {
    let statues = ["Primalist", "Necromancer", "Naturalist"].map(statue);
    Test::with_npcs(statues.into()).await
}

/// Use the statue, which has to ask. Returns the number of the question.
async fn ask(player: &mut Player, name: &str) -> u32 {
    let told = tell(player, use_npc(&statue(name))).await;
    let [Told::Used(WeenieError::None), Told::Asks(number, asked)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(*asked, question(name));
    *number
}

/// Use the statue, which has nothing to ask. Returns what it says.
async fn hear(player: &mut Player, name: &str) -> Vec<Told> {
    let mut told = tell(player, use_npc(&statue(name))).await;
    assert_eq!(told.remove(0), Told::Used(WeenieError::None));
    told
}

/// The mastery that the client hears of when the character enters the world.
fn mastery(received: &[Received]) -> Option<i32> {
    let described = events(received, GameEvent::LoginPlayerDescription as u32);
    let described: LoginPlayerDescription = read(&described[0]);
    let ints = described.base_qualities.int_properties.unwrap().table;
    ints.get(&PropertyInt::SummoningMastery).copied()
}

impl Test {
    async fn set_level(&self, level: u32) {
        let store = &self.store.inner;
        let mut stats = store.get_stats(self.ari).await.unwrap().unwrap();
        stats.level = level;
        store.save_stats(self.ari, &stats).await.unwrap();
    }
}

#[test]
fn the_messages_have_the_numbers_of_the_captures() {
    assert_eq!(PropertyInt::SummoningMastery as u32, 362);
    assert_eq!(SummoningMastery::Primalist as u32, 1);
    assert_eq!(SummoningMastery::Necromancer as u32, 2);
    assert_eq!(SummoningMastery::Naturalist as u32, 3);
    assert_eq!(ConfirmationType::YesNo as u32, 7);
}

/// New characters are at level 1. In the captures, somebody became a Necromancer at level 16,
/// though ACE World asks for level 50.
#[tokio::test]
async fn a_yes_gives_the_mastery_for_good() {
    use SummoningMastery::*;
    for (name, expected) in [
        ("Primalist", Primalist),
        ("Necromancer", Necromancer),
        ("Naturalist", Naturalist),
    ] {
        let test = with_statues().await;
        let mut ari = test.server.log_in("alice").await;
        assert_eq!(mastery(&ari.enter(test.ari).await), None);
        let number = ask(&mut ari, name).await;
        let received = ari.send(answer(number, true)).await;
        assert_eq!(told(&received), after_a_yes(name, expected.clone()));
        let said: CommunicationTextboxString = read(only(
            &received,
            S2CMessage::CommunicationTextboxString as u32,
        ));
        assert_eq!(said.type_, ChatFragmentType::Default);
        // Another yes to the same question is nothing.
        assert_eq!(tell(&mut ari, answer(number, true)).await, []);

        ari.log_off().await;
        let received = test.server.log_in("alice").await.enter(test.ari).await;
        assert_eq!(mastery(&received), Some(expected as i32));
    }
}

#[tokio::test]
async fn a_no_changes_nothing_and_all_statues_ask_again() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    for name in ["Necromancer", "Primalist", "Naturalist", "Naturalist"] {
        let number = ask(&mut ari, name).await;
        let told = tell(&mut ari, answer(number, false)).await;
        assert_eq!(told, [after_a_no(name)]);
    }
    ari.log_off().await;
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    assert_eq!(mastery(&received), None);
}

/// As for the questions of other NPCs. No capture shows it for a statue.
#[tokio::test]
async fn no_answer_is_a_no_after_ten_seconds() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, "Primalist").await;
    let (pause, told) = next(&mut ari).await;
    assert!((pause - 10.0).abs() < 0.01, "{pause}");
    let expected = [
        text("You waited too long to answer the question!"),
        Told::AsksNoMore(number),
        after_a_no("Primalist"),
    ];
    assert_eq!(told, expected);
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    ask(&mut ari, "Primalist").await;
}

/// The player only has to see the statue when they answer.
#[tokio::test]
async fn whoever_goes_out_of_sight_stays_without_a_mastery() {
    for is_near in [true, false] {
        let [x, y, z] = SPAWN;
        let [cave, ..] = portals::temporary();
        let portal = PortalRecord {
            cell: SPAWN_CELL,
            x: x + 4.0,
            y,
            z,
            ..cave
        };
        let store = MemoryStore::new()
            .with_npcs(vec![statue("Naturalist")])
            .with_portals(vec![portal.clone()]);
        let test = Test::with_store(store).await;
        let mut ari = test.play().await;
        let number = ask(&mut ari, "Naturalist").await;
        if is_near {
            test.server.wait(5);
            // Not through the portal
            ari.send(stand_at(1, [x - 30.0, y, z])).await;
        } else {
            let using = action(GameAction::InventoryUseEvent, &[portal.id]);
            let mut received = ari.send(using).await;
            let teleports = |received: &[Received]| {
                opcodes(received).contains(&(S2CMessage::EffectsPlayerTeleport as u32))
            };
            if !teleports(&received) {
                received = ari.wake().await;
            }
            assert!(teleports(&received));
        }
        let told = tell(&mut ari, answer(number, true)).await;
        let expected = after_a_yes("Naturalist", SummoningMastery::Naturalist);
        assert_eq!(told, if is_near { &expected[..] } else { &[] });
        let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
        assert_eq!(stats.summoning_mastery, if is_near { 3 } else { 0 });
    }
}

#[tokio::test]
async fn whoever_logs_off_during_the_question_can_choose_later() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, "Necromancer").await;
    ari.log_off().await;
    assert_eq!(tell(&mut ari, answer(number, true)).await, []);
    let mut ari = test.server.log_in("alice").await;
    assert_eq!(mastery(&ari.enter(test.ari).await), None);
    test.server.wait(10);
    ask(&mut ari, "Necromancer").await;
}

/// All of this is from ACE World.
#[tokio::test]
async fn a_mastery_can_not_be_changed() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, "Necromancer").await;
    ari.send(answer(number, true)).await;

    let same = [text("You are already a Necromancer.")];
    for (days, level, other) in [
        (0, 1, RECENTLY),
        (26, 275, RECENTLY),
        (
            1,
            199,
            "You must be at least level 200 to change your mastery again.",
        ),
        (
            0,
            200,
            "You must walk the Path of Light to change your mastery again.",
        ),
    ] {
        test.server.wait(days * DAY);
        test.set_level(level).await;
        let mut ari = test.play().await;
        assert_eq!(hear(&mut ari, "Necromancer").await, same);
        for name in ["Primalist", "Naturalist"] {
            test.server.wait(1);
            assert_eq!(hear(&mut ari, name).await, [text(other)], "{level}");
        }
    }
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    assert_eq!(mastery(&received), Some(2));
}

/// A statue waits for an answer, as other NPCs do, but the others have time.
#[tokio::test]
async fn two_players_can_choose_at_once_at_two_statues() {
    let test = with_statues().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    let to_ari = ask(&mut ari, "Primalist").await;
    assert_eq!(hear(&mut bob, "Primalist").await, []);
    let to_bob = ask(&mut bob, "Naturalist").await;
    ari.pushed();
    let expected = after_a_yes("Naturalist", SummoningMastery::Naturalist);
    assert_eq!(tell(&mut bob, answer(to_bob, true)).await, expected);
    // Others hear nothing about it.
    assert_eq!(told(&ari.pushed()), []);
    let expected = after_a_yes("Primalist", SummoningMastery::Primalist);
    assert_eq!(tell(&mut ari, answer(to_ari, true)).await, expected);
}

/// The mastery, and that it was chosen, are saved together or not at all.
#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, "Primalist").await;
    test.store.failing.store(true, Ordering::Relaxed);
    let told = tell(&mut ari, answer(number, true)).await;
    assert_eq!(told, [Told::Mistake(WeenieError::ActionCancelled)]);
    test.store.failing.store(false, Ordering::Relaxed);
    ask(&mut ari, "Primalist").await;
}

/// All of it is from the captures, where about 1,460 messages described each, in 591 files.
#[tokio::test]
async fn the_statues_look_as_retail_showed_them() {
    let statues = temporary().into_iter();
    let statues = statues.filter(|npc| (49514..=49516).contains(&npc.class));
    let test = Test::with_store(MemoryStore::new().with_npcs(statues.collect())).await;
    // Where a player stood who used two of them.
    let there = Played {
        place: Position::from_text(&format!("{} 79.98 24.15 42.005 1 0", 0xC6A9_001A_u32)),
        ..Played::default()
    };
    test.store.inner.save_played(test.ari, there).await.unwrap();
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    for (id, class, name, files, icon, scale, translucency, place) in [
        (
            0x7C6A_9057,
            49514,
            "Naturalist",
            [0x0200_1121, 0x0900_0167, 0x2000_000E],
            0x103A,
            Some(0.9),
            None,
            [77.1954, 22.9199, 43.0315],
        ),
        (
            0x7C6A_9056,
            49515,
            "Necromancer",
            [0x0200_1A96, 0x0900_0001, 0x2000_0016],
            0x1226,
            Some(0.9),
            None,
            [82.3692, 22.9877, 43.027],
        ),
        (
            0x7C6A_9052,
            49516,
            "Primalist",
            [0x0200_04AB, 0x0900_0032, 0x2000_0048],
            0x141B,
            None,
            Some(0.4),
            [79.7583, 22.9318, 43.0405],
        ),
    ] {
        let ItemCreateObject {
            physics_description: body,
            weenie_description: about,
            ..
        } = object(&received, id).unwrap();
        let ours = [body.setup_id, body.motion_id, body.sound_id].map(|it| it.unwrap().0);
        assert_eq!(ours, files, "{name}");
        assert_eq!((body.scale, body.translucency), (scale, translucency));
        // With `SCALE` and `TRANSLUCENCY`
        assert_eq!(body.flags & 0x80 != 0, scale.is_some());
        assert_eq!(body.flags & 0x4_0000 != 0, translucency.is_some());
        assert_eq!(body.state.bits(), 0x60_0418);
        let position = body.position.unwrap();
        let at = position.frame.origin;
        assert_eq!(position.landcell.0, 0xC6A9_0019);
        assert_eq!([at.x, at.y, at.z], place);

        assert_eq!(
            (about.name.as_str(), about.weenie_class_id.0),
            (name, class)
        );
        assert_eq!((about.header, about.icon.0), (0x90_0036, icon));
        assert_eq!(
            (about.type_, about.behavior.bits()),
            (ItemType::CREATURE, 4)
        );
        assert_eq!(about.useability, Some(Usable::SOURCE_REMOTE));
        assert_eq!(about.use_radius, Some(3.0));
        assert_eq!(about.blip_color, Some(RadarColor::Yellow));
        assert_eq!(about.radar_enum, Some(RadarBehavior::ShowAlways));
    }
}

/// In the captures, it showed nothing but ratings of 0, which our server leaves out for everyone.
#[tokio::test]
async fn examining_a_statue_shows_no_level_and_no_health() {
    let test = with_statues().await;
    let mut ari = test.play().await;
    for name in ["Primalist", "Necromancer", "Naturalist"] {
        let info = appraise(&mut ari, statue(name).id).await;
        assert!(info.success);
        assert_eq!(info.int_properties.unwrap().table.len(), 0);
        assert!(info.creature_profile.is_none());
        assert!(info.string_properties.is_none());
    }
}

/// Whoever examines somebody else doesn't see their mastery, as in the captures.
#[tokio::test]
async fn others_do_not_see_the_mastery() {
    let test = with_statues().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, "Primalist").await;
    ari.send(answer(number, true)).await;
    let mut bob = test.server.enter("bob", bo).await;
    let info = appraise(&mut bob, test.ari).await;
    let ints = info.int_properties.unwrap().table;
    assert!(!ints.contains_key(&PropertyInt::SummoningMastery));
}
