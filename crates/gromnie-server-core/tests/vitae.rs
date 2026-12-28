//! Integration tests for vitae: dying makes players weaker, until they've earned enough
//! experience. The messages, their order and the numbers are those that retail servers
//! sent in January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, EmoteCategory, EmoteType, GameAction, GameEvent, PropertyInt, PropertyInt64,
    S2CMessage, Sound,
};
use asheron_rs::gameevents::{
    LoginPlayerDescription, MagicRemoveEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsSoundEvent, QualitiesPrivateUpdateInt,
    QualitiesPrivateUpdateInt64,
};
use asheron_rs::types::{Enchantment, LayeredSpellId};
use common::examining::appraise;
use common::items::{SPAWN, Test, action, read, stand_at};
use common::scripts::{near, use_npc};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{MemoryStore, Store};

const REDUCED: &str = "Your experience has reduced your Vitae penalty!";

/// What the client is told about vitae and experience.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    Deaths(i32),
    DeathLevel(i32),
    Pool(i32),
    /// How many percent are lost.
    Vitae(i32),
    VitaeEnds,
    Expires(u32),
    /// The text about that
    Reduced,
    Experience(i64),
}
use Told::*;

fn is_vitae(id: &LayeredSpellId) -> bool {
    (id.id.0, id.layer) == (666, 0)
}

fn percent(enchantment: &Enchantment) -> i32 {
    assert!(is_vitae(&enchantment.id));
    100 - (enchantment.stat_mod.value * 100.0).round() as i32
}

fn told(received: &[Received]) -> Vec<Told> {
    received.iter().filter_map(one).collect()
}

fn one((opcode, payload): &Received) -> Option<Told> {
    let is = |message: S2CMessage| *opcode == message as u32;
    if is(S2CMessage::QualitiesPrivateUpdateInt) {
        let int: QualitiesPrivateUpdateInt = read(payload);
        return Some(match int.key {
            PropertyInt::NumDeaths => Deaths(int.value),
            PropertyInt::DeathLevel => DeathLevel(int.value),
            PropertyInt::VitaeCpPool => Pool(int.value),
            _ => return None,
        });
    }
    if is(S2CMessage::QualitiesPrivateUpdateInt64) {
        let int: QualitiesPrivateUpdateInt64 = read(payload);
        let is_total = int.key == PropertyInt64::TotalExperience;
        return is_total.then_some(Experience(int.value));
    }
    if is(S2CMessage::CommunicationTextboxString) {
        let text: CommunicationTextboxString = read(payload);
        let is_ours = text.text == REDUCED;
        assert!(!is_ours || text.type_ == ChatFragmentType::Magic);
        return is_ours.then_some(Reduced);
    }
    if is(S2CMessage::EffectsSoundEvent) {
        let sound: EffectsSoundEvent = read(payload);
        let is_end = sound.sound_type == Sound::SpellExpire;
        return is_end.then_some(Expires(sound.object_id.0));
    }
    if *opcode != GAME_EVENT {
        return None;
    }
    let (event, content) = payload[8..].split_at(4);
    let is = |kind: GameEvent| event == (kind as u32).to_le_bytes();
    if is(GameEvent::MagicUpdateEnchantment) {
        let update: MagicUpdateEnchantment = read(content);
        return Some(Vitae(percent(&update.enchantment)));
    }
    if is(GameEvent::MagicRemoveEnchantment) {
        let removal: MagicRemoveEnchantment = read(content);
        assert!(is_vitae(&removal.spell_id));
        return Some(VitaeEnds);
    }
    None
}

/// A drudge that stands 1 m north of where characters enter the world, always hits and
/// kills whoever it hits.
fn killer() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        melee_attack: 1_000_000,
        ..drudge
    }
}

/// Someone who gives this much experience to everyone who uses them.
fn teacher(id: u32, experience: u32) -> NpcRecord {
    NpcRecord {
        id,
        emotes: vec![EmoteRecord {
            category: EmoteCategory::UseEmoteCategory as u32,
            action: EmoteType::AwardNoShareXPEmoteType as u32,
            amount: experience,
            step: 1,
            ..Default::default()
        }],
        ..near("Alcott")
    }
}

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

/// Ari, at this level, next to the drudge and two teachers for 300 and 100 experience.
async fn ari(level: u32) -> (Test, Player, [NpcRecord; 2]) {
    let first = near("Alcott").id;
    let teachers = [teacher(first, 300), teacher(first + 1, 100)];
    let store = MemoryStore::new()
        .with_monsters(vec![killer()])
        .with_npcs(teachers.to_vec());
    let test = Test::with_store(store).await;
    let mut stats = CharacterStats::new();
    stats.level = level;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut player = test.play().await;
    player.send(loaded()).await;
    player.send(stand_at(1, SPAWN)).await;
    (test, player, teachers)
}

/// Let some time pass, as a host does.
async fn pass(test: &Test, player: &mut Player, seconds: u64) -> Vec<Received> {
    let mut received = Vec::new();
    for _ in 0..seconds {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        received.extend(player.pushed());
        if player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.woken().await);
        }
    }
    received
}

/// Wait for the drudge to kill Ari, and until they're back. Returns what the client was
/// told until they fell, and after that.
async fn die(test: &Test, player: &mut Player) -> [Vec<Told>; 2] {
    let mut before = Vec::new();
    for _ in 0..100 {
        before.extend(told(&pass(test, player, 1).await));
        if before.iter().any(|it| matches!(it, Deaths(_))) {
            let mut after = pass(test, player, 2).await;
            player.send(loaded()).await;
            after.extend(pass(test, player, 1).await);
            return [before, told(&after)];
        }
    }
    panic!("nobody died");
}

async fn stats(test: &Test) -> CharacterStats {
    let stats = test.store.inner.get_stats(test.ari).await.unwrap();
    stats.unwrap()
}

#[tokio::test]
async fn experience_makes_up_for_a_death() {
    let (test, mut ari, [much, little]) = ari(5).await;
    let healthy = stats(&test).await.max_vital(1);
    let [fallen, back] = die(&test, &mut ari).await;
    assert_eq!(fallen, [Deaths(1), DeathLevel(5), Pool(0), Vitae(5)]);
    assert_eq!(back, []);
    let weak = stats(&test).await;
    assert_eq!(weak.enchantments.vitae(), 5);
    assert!(weak.max_vital(1) < healthy);

    // At level 5, the first percent takes 124 experience, and so does the second.
    let earned = told(&ari.send(use_npc(&much)).await);
    let expected = [Pool(52), Vitae(3), Reduced, Experience(1300)];
    assert_eq!(earned, expected);
    let earned = told(&ari.send(use_npc(&little)).await);
    let expected = [Pool(15), Vitae(2), Reduced, Experience(1400)];
    assert_eq!(earned, expected);

    // What's left over is still counted.
    let earned = told(&ari.send(use_npc(&much)).await);
    assert_eq!(earned, [Pool(27), Vitae(0), Reduced, Experience(1700)]);
    let gone = told(&pass(&test, &mut ari, 4).await);
    assert_eq!(gone, [VitaeEnds, Expires(test.ari)]);
    assert_eq!(stats(&test).await.max_vital(1), healthy);
    let earned = told(&ari.send(use_npc(&little)).await);
    assert_eq!(earned, [Experience(1800)]);
}

/// The deaths, level and pool in the description that a client gets when it enters the
/// world, and the percents that the character lost.
fn known(entered: &[Received]) -> ([Option<i32>; 3], Option<i32>) {
    let is_it =
        |payload: &[u8]| payload[8..12] == (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
    let mut events = entered.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let (_, payload) = events.find(|(_, payload)| is_it(payload)).unwrap();
    let description: LoginPlayerDescription = read(&payload[12..]);
    let ints = description.base_qualities.int_properties.unwrap().table;
    let int = |key: PropertyInt| ints.iter().find(|(it, _)| **it == key).map(|(_, it)| *it);
    let keys = [
        PropertyInt::NumDeaths,
        PropertyInt::DeathLevel,
        PropertyInt::VitaeCpPool,
    ];
    let enchantments = description.qualities.enchantments;
    let vitae = enchantments.and_then(|it| it.vitae);
    (keys.map(int), vitae.as_ref().map(percent))
}

#[tokio::test]
async fn clients_know_about_it_when_they_come_back() {
    let (test, mut ari, [_, little]) = ari(5).await;
    ari.log_off().await;
    assert_eq!(known(&ari.enter(test.ari).await), ([None; 3], None));
    ari.send(loaded()).await;
    die(&test, &mut ari).await;
    ari.send(use_npc(&little)).await;
    ari.log_off().await;
    let expected = ([Some(1), Some(5), Some(100)], Some(5));
    assert_eq!(known(&ari.enter(test.ari).await), expected);
    // Only what changes is told.
    let earned = told(&ari.send(use_npc(&little)).await);
    assert_eq!(earned, [Pool(76), Vitae(4), Reduced, Experience(1200)]);
}

/// If the first one is made up for, its end doesn't end the vitae of the second.
#[tokio::test]
async fn deaths_add_up() {
    let (test, mut ari, [much, _]) = ari(20).await;
    die(&test, &mut ari).await;
    ari.send(stand_at(2, SPAWN)).await;
    let [fallen, _] = die(&test, &mut ari).await;
    assert_eq!(fallen, [Deaths(2), DeathLevel(20), Pool(0), Vitae(10)]);
    // The number is from ACE's CharacterOption (`AllowOthersToSeeYourNumberOfDeaths`).
    let show_deaths = action(GameAction::CharacterPlayerOptionChangedEvent, &[0x20, 1]);
    ari.send(show_deaths).await;
    let ints = appraise(&mut ari, test.ari).await.int_properties.unwrap();
    assert_eq!(ints.table[&PropertyInt::NumDeaths], 2);
    let mut stats = stats(&test).await;
    assert_eq!(stats.enchantments.vitae(), 10);

    // The lifestone still protects them when they come back, so they die after that.
    stats.enchantments.set_vitae(1);
    stats.deaths.level = 1;
    ari.log_off().await;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    ari.enter(test.ari).await;
    ari.send(loaded()).await;
    let earned = told(&ari.send(use_npc(&much)).await);
    assert!(earned.contains(&Vitae(0)), "{earned:?}");
    let [fallen, back] = die(&test, &mut ari).await;
    assert!(fallen.ends_with(&[Pool(0), Vitae(5)]), "{fallen:?}");
    assert_eq!(back, []);
}

/// Leaving at once doesn't help.
#[tokio::test]
async fn whoever_logs_off_while_dead_is_weaker_too() {
    let (test, mut ari, _) = ari(5).await;
    let mut seen = Vec::new();
    while !seen.contains(&Deaths(1)) {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        seen.extend(told(&ari.pushed()));
        assert!(seen.len() < 100);
    }
    ari.log_off().await;
    let expected = ([Some(1), Some(5), Some(0)], Some(5));
    assert_eq!(known(&ari.enter(test.ari).await), expected);
}

/// The client hears about each death once, even if it takes long to store it.
#[tokio::test]
async fn deaths_count_once_while_the_store_fails() {
    let (test, mut ari, [_, little]) = ari(5).await;
    test.store.failing_saves.store(true, Ordering::Relaxed);
    let [fallen, back] = die(&test, &mut ari).await;
    assert_eq!(fallen, [Deaths(1), DeathLevel(5), Pool(0), Vitae(5)]);
    assert_eq!(back, []);
    // Something else made them reach another level in the meantime.
    let mut stored = stats(&test).await;
    assert_eq!(stored.deaths.count, 0);
    stored.level = 6;
    test.store
        .inner
        .save_stats(test.ari, &stored)
        .await
        .unwrap();
    test.store.failing_saves.store(false, Ordering::Relaxed);
    assert_eq!(told(&pass(&test, &mut ari, 10).await), [DeathLevel(6)]);
    let stored = stats(&test).await;
    assert_eq!((stored.deaths.count, stored.enchantments.vitae()), (1, 5));
    let earned = told(&ari.send(use_npc(&little)).await);
    assert_eq!(earned, [Pool(100), Experience(1100)]);
}
