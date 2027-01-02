//! Integration tests for how cloaks gain experience and levels, and for the spells of their sets.
//! The messages, their order and all numbers are from retail captures of January 2017, unless a
//! comment says otherwise.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, CombatMode, EnchantmentTypeFlags, EquipmentSet, GameAction,
    GameEvent, PropertyInt64, S2CMessage, SkillId,
};
use asheron_rs::gameevents::{
    LoginPlayerDescription, MagicDispelEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, QualitiesPrivateUpdateInt64,
};
use asheron_rs::types::{Enchantment, ObjectId};
use common::allegiance::events;
use common::examining::appraise;
use common::fellows::found_fellowship;
use common::items::*;
use common::trading::{accept, offer, open};
use common::*;
use gromnie_server_core::experience::{CharacterStats, MAX_LEVEL};
use gromnie_server_core::items::own::Values;
use gromnie_server_core::items::{ItemRecord, NewItem};
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{MemoryStore, Store};

const BILLION: u64 = 1_000_000_000;
/// Weave of Invulnerability I, II and III
const SPELLS: [u16; 3] = [5693, 5694, 5695];
/// `AetheriaLevelUp` and `SkillUpYellow` in ACE's `PlayScript`
const LEVEL_UP: i32 = 0xA1;
const SKILL_UP: i32 = 0x16;

#[derive(Debug, PartialEq)]
enum Heard {
    Text(String),
    /// The same as above, but about magic.
    Magic(String),
    Begins(u16),
    Ends(u16),
    /// All experience of the character, and what it can spend
    Total,
    Unspent,
    /// An effect on this character, and how strong it is
    Shows(u32, i32, f32),
}

use Heard::*;

fn heard(received: &[Received]) -> Vec<Heard> {
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            return match text.type_ {
                ChatFragmentType::Default => Some(Text(text.text)),
                ChatFragmentType::Magic => Some(Magic(text.text)),
                _ => None,
            };
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            let ObjectId(on) = effect.object_id;
            return Some(Shows(on, effect.script_type, effect.speed));
        }
        if is(S2CMessage::QualitiesPrivateUpdateInt64) {
            let update: QualitiesPrivateUpdateInt64 = read(payload);
            return match update.key {
                PropertyInt64::TotalExperience => Some(Total),
                PropertyInt64::AvailableExperience => Some(Unspent),
                other => panic!("{other:?}"),
            };
        }
        if *opcode != GAME_EVENT {
            return None;
        }
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let content = &payload[12..];
        if event == GameEvent::MagicUpdateEnchantment as u32 {
            let begun = read::<MagicUpdateEnchantment>(content).enchantment;
            Some(Begins(begun.id.id.0))
        } else if event == GameEvent::MagicDispelEnchantment as u32 {
            let ended = read::<MagicDispelEnchantment>(content).spell_id;
            assert_eq!(ended.layer, 1);
            Some(Ends(ended.id.0))
        } else {
            None
        }
    };
    received.iter().filter_map(one).collect()
}

fn cast(number: &str) -> Heard {
    Magic(format!(
        "Cloak cast Weave of Invulnerability {number} on you"
    ))
}

fn rises_to(level: u32) -> Heard {
    Text(format!(
        "Your Cloak has increased in power to level {level}!"
    ))
}

fn cloak(max_level: u32, experience: u64) -> NewItem {
    let values = Values {
        max_level: Some(max_level),
        item_experience: Some(experience),
        ..Values::default()
    };
    special(PLAIN_CLOAK, values)
}

/// A Small Fledgling Mukkir that stands 1 m north of where characters enter the world. It gives
/// this much experience, dies of a single hit, doesn't fight back, and comes back at once.
fn mukkir(experience: u32) -> MonsterRecord {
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
        experience,
        ..mukkir
    }
}

/// Someone at level 200 whose next levels are far away, so that only the cloak gains any.
fn veteran() -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.level = 200;
    stats
}

/// A world for Ari with an NPC who gives this much experience for an apple, and a monster that
/// gives as much.
async fn world_with(stats: CharacterStats, experience: u32) -> (Test, NpcRecord) {
    let npc = wanting(APPLE, experience);
    let store = MemoryStore::new()
        .with_npcs(vec![npc.clone()])
        .with_monsters(vec![mukkir(experience)]);
    let test = Test::with_store(store).await;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    (test, npc)
}

async fn world(experience: u32) -> (Test, NpcRecord) {
    world_with(veteran(), experience).await
}

async fn enter(player: &mut Player) {
    let loaded = GameAction::CharacterLoginCompleteNotification;
    player.send(action(loaded, &[])).await;
}

/// Another player at level 200, next to where characters enter the world.
async fn visitor(test: &Test) -> (Player, u32) {
    let id = test.server.add("bob", "Bo").await;
    test.store.inner.save_stats(id, &veteran()).await.unwrap();
    let mut player = test.server.enter("bob", id).await;
    enter(&mut player).await;
    (player, id)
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

/// Hit the Mukkir until it dies. Returns everything that the player got, as the connection
/// didn't store the experience yet if `is_sudden`.
async fn strike(test: &Test, player: &mut Player, is_sudden: bool) -> Vec<Received> {
    let id = mukkir(0).id;
    let mode = [CombatMode::MELEE.bits()];
    player
        .send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    let attack = [id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    let mut received = player.send(attack).await;
    let killed = GameEvent::CombatHandleVictimNotificationEventOther as u32;
    for _ in 0..60 {
        if is_sudden {
            test.server.wait(1);
            test.server.world.expire(test.server.now());
            received.extend(player.pushed());
        } else {
            received.extend(pass(test, player, 1).await);
        }
        if !events(&received, killed).is_empty() {
            return received;
        }
    }
    panic!("it lives");
}

async fn slay(test: &Test, player: &mut Player) -> Vec<Received> {
    let mut received = strike(test, player, false).await;
    // It falls, comes back, and the player can attack again.
    received.extend(pass(test, player, 5).await);
    received
}

/// Give the NPC an apple, and hear of the reward.
async fn earn(test: &Test, player: &mut Player, npc: &NpcRecord) -> Vec<Received> {
    let apple = test.give(APPLE, 1).await;
    player.pushed();
    let mut received = player.send(give(npc.id, apple, 1)).await;
    received.extend(pass(test, player, 3).await);
    received
}

/// How much experience the player sees on a cloak of theirs.
async fn experience(player: &mut Player, cloak: u32) -> u64 {
    let seen = appraise(player, cloak).await;
    let numbers = seen.int64_properties.unwrap().table;
    numbers[&PropertyInt64::ItemTotalXp] as u64
}

async fn stored(test: &Test, owner: u32, item: u32) -> ItemRecord {
    let items = test.store.inner.list_items(owner).await.unwrap();
    items.into_iter().find(|it| it.id == item).unwrap()
}

fn take_off(test: &Test, item: u32) -> Vec<u8> {
    put(item, test.ari, 0)
}

fn check(enchantment: &Enchantment, cloak: u32, level: u32) {
    assert_eq!(enchantment.id.id.0, SPELLS[level as usize - 1]);
    assert_eq!(enchantment.id.layer, 1);
    assert_eq!(enchantment.spell_category.clone() as u32, 659);
    assert_eq!(enchantment.power_level, 2 * level);
    assert_eq!((enchantment.start_time, enchantment.duration), (0.0, -1.0));
    assert_eq!(enchantment.caster_id, ObjectId(cloak));
    let kind = EnchantmentTypeFlags::from_bits_retain(0x0200_9010);
    let change = &enchantment.stat_mod;
    let skill = SkillId::MeleeDefense as u32;
    let expected = (kind, skill, 2.0 * level as f32);
    assert_eq!((change.type_, change.key, change.value), expected);
    let set = enchantment.equipment_set.clone();
    assert_eq!(set, Some(EquipmentSet::CloakMeleeDefense));
}

#[tokio::test]
async fn a_cloak_reaches_a_level_through_a_quest() {
    let (test, npc) = world(1000).await;
    let cloak = test.fill(&[cloak(2, 3 * BILLION - 1500)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let received = ari.send(wear(cloak, CLOAK_SLOT)).await;
    let expected = [Begins(SPELLS[0]), cast("I"), Shows(test.ari, SKILL_UP, 1.0)];
    assert_eq!(heard(&received), expected);
    let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
    let begun = read::<MagicUpdateEnchantment>(&begun[0]).enchantment;
    check(&begun, cloak, 1);

    let received = heard(&earn(&test, &mut ari, &npc).await);
    let gain = [
        Total,
        Unspent,
        Text("You've earned 1,000 experience.".into()),
    ];
    assert!(received.ends_with(&gain), "{received:?}");
    assert!(!received.contains(&rises_to(2)));
    assert_eq!(experience(&mut ari, cloak).await, 3 * BILLION - 500);

    let received = earn(&test, &mut ari, &npc).await;
    let expected = [
        rises_to(2),
        Ends(SPELLS[0]),
        Total,
        Unspent,
        Text("You've earned 1,000 experience.".into()),
        Begins(SPELLS[1]),
        cast("II"),
        Shows(test.ari, LEVEL_UP, 1.0),
        Shows(test.ari, SKILL_UP, 1.0),
    ];
    let told = heard(&received);
    assert!(told.ends_with(&expected), "{told:?}");
    let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
    let begun = read::<MagicUpdateEnchantment>(&begun[0]).enchantment;
    check(&begun, cloak, 2);
    // It can't get any further.
    assert_eq!(experience(&mut ari, cloak).await, 3 * BILLION);
    let told = heard(&earn(&test, &mut ari, &npc).await);
    assert!(told.ends_with(&gain), "{told:?}");
    assert!(!told.iter().any(|it| matches!(it, Begins(_) | Ends(_))));
    assert_eq!(experience(&mut ari, cloak).await, 3 * BILLION);

    let told = heard(&ari.send(take_off(&test, cloak)).await);
    assert_eq!(told, [Ends(SPELLS[1])]);
    assert_eq!(experience(&mut ari, cloak).await, 3 * BILLION);
}

/// The first level is the first with a spell. Everyone near sees it.
#[tokio::test]
async fn a_cloak_reaches_a_level_through_a_kill() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let (mut bo, _) = visitor(&test).await;
    let told = heard(&ari.send(wear(cloak, CLOAK_SLOT)).await);
    assert_eq!(told, [], "it has no level yet");
    bo.pushed();

    let mut told = heard(&slay(&test, &mut ari).await);
    told.retain(|it| !matches!(it, Shows(on, ..) if *on != test.ari));
    let on_ari = || {
        [
            Shows(test.ari, LEVEL_UP, 1.0),
            Shows(test.ari, SKILL_UP, 1.0),
        ]
    };
    let mut expected = vec![rises_to(1), Total, Unspent, Begins(SPELLS[0]), cast("I")];
    expected.extend(on_ari());
    assert_eq!(told, expected);
    let mut seen = heard(&bo.pushed());
    seen.retain(|it| matches!(it, Shows(on, LEVEL_UP | SKILL_UP, _) if *on == test.ari));
    assert_eq!(seen, on_ari());
}

/// As in ACE, clients are told once then.
#[tokio::test]
async fn a_cloak_can_reach_several_levels_at_once() {
    let (test, _) = world(3_500_000_000).await;
    let cloak = test.fill(&[cloak(5, 0)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    let told = heard(&slay(&test, &mut ari).await);
    let texts = told.iter().filter(|it| matches!(it, Text(_)));
    assert_eq!(texts.collect::<Vec<_>>(), [&rises_to(2)]);
    assert!(told.contains(&Begins(SPELLS[1])), "{told:?}");
    assert!(!told.contains(&Begins(SPELLS[0])), "{told:?}");
    assert_eq!(experience(&mut ari, cloak).await, 3_500_000_000);
}

/// What the character earned before or after that doesn't count.
#[tokio::test]
async fn a_cloak_gains_experience_only_while_someone_wears_it() {
    let (test, npc) = world(1000).await;
    let items = [cloak(1, 0), cloak(1, 5)];
    let [first, second] = test.fill(&items).await[..] else {
        panic!("two cloaks");
    };
    let mut ari = test.play().await;
    enter(&mut ari).await;
    slay(&test, &mut ari).await;
    earn(&test, &mut ari, &npc).await;
    ari.send(wear(first, CLOAK_SLOT)).await;
    assert_eq!(experience(&mut ari, first).await, 0);
    slay(&test, &mut ari).await;
    earn(&test, &mut ari, &npc).await;
    assert_eq!(experience(&mut ari, first).await, 2000);
    assert_eq!(experience(&mut ari, second).await, 5);

    ari.send(take_off(&test, first)).await;
    slay(&test, &mut ari).await;
    ari.send(wear(second, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    assert_eq!(experience(&mut ari, first).await, 2000);
    assert_eq!(experience(&mut ari, second).await, 1005);

    ari.send(take_off(&test, second)).await;
    ari.send(wear(first, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    assert_eq!(experience(&mut ari, first).await, 3000);
    // Once it's off, it only has its experience.
    ari.send(take_off(&test, first)).await;
    let own = stored(&test, test.ari, first).await.own.unwrap();
    assert_eq!(&*own, "max_level=1;item_experience=3000");
}

/// The kill isn't stored yet when the player changes their cloak.
#[tokio::test]
async fn a_kill_counts_for_the_cloak_that_was_worn_then() {
    let (test, _) = world(1000).await;
    let items = [cloak(1, 0), cloak(1, 0)];
    let [first, second] = test.fill(&items).await[..] else {
        panic!("two cloaks");
    };
    let mut ari = test.play().await;
    enter(&mut ari).await;
    strike(&test, &mut ari, true).await;
    ari.send(wear(first, CLOAK_SLOT)).await;
    pass(&test, &mut ari, 5).await;
    assert_eq!(experience(&mut ari, first).await, 0);

    strike(&test, &mut ari, true).await;
    ari.send(take_off(&test, first)).await;
    ari.send(wear(second, CLOAK_SLOT)).await;
    pass(&test, &mut ari, 5).await;
    assert_eq!(experience(&mut ari, first).await, 1000);
    assert_eq!(experience(&mut ari, second).await, 0);
}

#[tokio::test]
async fn a_cloak_keeps_its_experience_and_its_spell_when_someone_logs_off() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(3, BILLION - 1000)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    // The second one isn't stored yet.
    strike(&test, &mut ari, true).await;
    ari.log_off().await;
    for _ in 0..2 {
        let mut ari = test.server.log_in("alice").await;
        let received = ari.enter(test.ari).await;
        let description = events(&received, GameEvent::LoginPlayerDescription as u32);
        let description: LoginPlayerDescription = read(&description[0]);
        let registry = description.qualities.enchantments.unwrap();
        let begun = registry.creature_spells.unwrap().list;
        assert_eq!(begun.len(), 1);
        check(&begun[0], cloak, 1);
        let told = heard(&received);
        assert!(!told.contains(&rises_to(1)), "{told:?}");
        assert_eq!(experience(&mut ari, cloak).await, BILLION + 1000);
        ari.log_off().await;
    }
}

/// Everyone in a fellowship gets their share of what a fellow kills, and so does their cloak.
#[tokio::test]
async fn the_kills_of_fellows_count_too() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, 0)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let (mut bo, bo_id) = visitor(&test).await;
    found_fellowship(&mut ari, &mut bo, bo_id, true).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    let total = async || {
        let stats = test.store.inner.get_stats(test.ari).await.unwrap();
        stats.unwrap().total_experience
    };
    let before = total().await;
    slay(&test, &mut bo).await;
    pass(&test, &mut ari, 1).await;
    let gained = total().await - before;
    assert!((1..1000).contains(&gained), "{gained}");
    assert_eq!(experience(&mut ari, cloak).await, gained);
}

/// Then, the character gains nothing, but its cloak still does.
#[tokio::test]
async fn a_cloak_goes_on_at_the_highest_level_of_its_wearer() {
    let mut stats = CharacterStats::new();
    stats.total_experience = 191_226_310_247;
    stats.level = MAX_LEVEL;
    let (test, npc) = world_with(stats, 1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1500)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    earn(&test, &mut ari, &npc).await;
    assert_eq!(experience(&mut ari, cloak).await, BILLION - 500);
    let mut told = heard(&slay(&test, &mut ari).await);
    told.retain(|it| !matches!(it, Shows(..)));
    assert_eq!(told, [rises_to(1), Begins(SPELLS[0]), cast("I")]);
    assert_eq!(experience(&mut ari, cloak).await, BILLION);
}

/// As in ACE, which says so for what vassals earn and for what operators give.
#[tokio::test]
async fn no_other_experience_counts() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, 0)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    ari.log_off().await;
    let mut stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.give_experience(5000).unwrap();
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = test.play().await;
    assert_eq!(experience(&mut ari, cloak).await, 0);
}

/// Also what the character earned right before that.
#[tokio::test]
async fn a_cloak_keeps_its_experience_in_a_corpse() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, 5)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    strike(&test, &mut ari, true).await;
    ari.send(action(GameAction::CharacterSuicide, &[])).await;
    for _ in 0..60 {
        pass(&test, &mut ari, 1).await;
        if !test.store.inner.corpses().await.unwrap().is_empty() {
            break;
        }
    }
    let corpse = test.store.inner.corpses().await.unwrap()[0].id;
    let own = stored(&test, corpse, cloak).await.own.unwrap();
    assert_eq!(&*own, "max_level=1;item_experience=2005");
}

/// Nobody is told about a level that isn't stored.
#[tokio::test]
async fn a_level_comes_later_if_the_store_fails() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    let told = heard(&strike(&test, &mut ari, false).await);
    assert!(!told.contains(&rises_to(1)), "{told:?}");
    test.store.failing_stats.store(false, Ordering::Relaxed);
    let told = heard(&pass(&test, &mut ari, 6).await);
    assert!(told.contains(&rises_to(1)), "{told:?}");
    assert!(told.contains(&Begins(SPELLS[0])), "{told:?}");
    assert_eq!(experience(&mut ari, cloak).await, BILLION);
}

#[tokio::test]
async fn a_kill_counts_for_the_right_cloak_if_it_cannot_be_stored() {
    let (test, _) = world(1000).await;
    let items = [cloak(1, 0), cloak(1, 0)];
    let [first, second] = test.fill(&items).await[..] else {
        panic!("two cloaks");
    };
    let mut ari = test.play().await;
    enter(&mut ari).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    slay(&test, &mut ari).await;
    ari.send(wear(first, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    ari.send(take_off(&test, first)).await;
    ari.send(wear(second, CLOAK_SLOT)).await;
    test.store.failing_stats.store(false, Ordering::Relaxed);
    pass(&test, &mut ari, 6).await;
    let stats = test.store.inner.get_stats(test.ari).await.unwrap();
    assert_eq!(stats.unwrap().item_experience, 2000);
    assert_eq!(experience(&mut ari, first).await, 1000);
    assert_eq!(experience(&mut ari, second).await, 0);
    slay(&test, &mut ari).await;
    assert_eq!(experience(&mut ari, second).await, 1000);
}

/// An NPC gives something twice. The cloak reaches its level with the second one.
#[tokio::test]
async fn a_level_comes_with_the_experience_that_reaches_it() {
    let mut npc = wanting(APPLE, 1000);
    let mut second = npc.emotes[1].clone();
    second.step = 3;
    second.delay = 2.0;
    npc.emotes.push(second);
    for level in [200, MAX_LEVEL] {
        let store = MemoryStore::new().with_npcs(vec![npc.clone()]);
        let test = Test::with_store(store).await;
        let mut stats = veteran();
        stats.level = level;
        if level == MAX_LEVEL {
            stats.total_experience = 191_226_310_247;
        }
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let ids = test
            .fill(&[cloak(1, BILLION - 1500), NewItem::new(APPLE, 1)])
            .await;
        let mut ari = test.play().await;
        enter(&mut ari).await;
        ari.send(wear(ids[0], CLOAK_SLOT)).await;
        ari.send(give(npc.id, ids[1], 1)).await;
        // Something else changes meanwhile, which also reads the cloak again.
        let dagger = test.give(DAGGER, 1).await;
        ari.send(wear(dagger, HAND)).await;
        let told = heard(&pass(&test, &mut ari, 1).await);
        assert!(!told.contains(&rises_to(1)), "{level}: {told:?}");
        let told = heard(&pass(&test, &mut ari, 2).await);
        assert!(told.contains(&rises_to(1)), "{level}: {told:?}");
        assert!(told.contains(&Begins(SPELLS[0])), "{level}: {told:?}");
    }
}

#[tokio::test]
async fn a_level_comes_later_if_its_spell_cannot_be_read() {
    let (test, npc) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    test.store.failing_spells.store(true, Ordering::Relaxed);
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    let told = heard(&earn(&test, &mut ari, &npc).await);
    assert!(told.contains(&Total), "{told:?}");
    assert!(!told.contains(&rises_to(1)), "{told:?}");
    test.store.failing_spells.store(false, Ordering::Relaxed);
    let told = heard(&pass(&test, &mut ari, 6).await);
    let expected = [
        rises_to(1),
        Begins(SPELLS[0]),
        cast("I"),
        Shows(test.ari, LEVEL_UP, 1.0),
        Shows(test.ari, SKILL_UP, 1.0),
    ];
    assert_eq!(told, expected);
}

/// The cloak reaches level 1, but its spell can't be read until the store works again.
async fn wait_for_a_level(test: &Test, npc: &NpcRecord, cloak: u32) -> Player {
    test.store.failing_spells.store(true, Ordering::Relaxed);
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    let told = heard(&earn(test, &mut ari, npc).await);
    assert!(!told.contains(&rises_to(1)), "{told:?}");
    ari
}

/// It's still what was offered, and the other player gets it with all that it gained.
#[tokio::test]
async fn a_worn_cloak_can_be_traded_while_it_gains_experience() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, 5)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    slay(&test, &mut ari).await;
    let (mut bo, bo_id) = visitor(&test).await;
    let started = tell(&mut ari, open(bo_id)).await;
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    ari.send(offer(cloak)).await;
    slay(&test, &mut ari).await;
    ari.send(accept(*stamp, &[cloak], &[])).await;
    bo.send(accept(*stamp, &[], &[cloak])).await;
    let own = stored(&test, bo_id, cloak).await.own.unwrap();
    assert_eq!(&*own, "max_level=1;item_experience=2005");
}

/// Nobody knows what its wearer had earned when they put it on. Once they put it on again, it's as
/// in all other tests, where cloaks don't have that before either.
#[tokio::test]
async fn a_cloak_that_was_worn_before_cloaks_had_levels_gains_nothing() {
    let (test, _) = world(1000).await;
    let id = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(id, CLOAK_SLOT)).await;
    let mut old = stored(&test, test.ari, id).await;
    ari.send(take_off(&test, id)).await;
    ari.log_off().await;
    old.id = 0x8000_9999;
    let own = old.own.unwrap().replace(";since_experience=0", "");
    assert_eq!(own, "max_level=1;item_experience=999999000");
    old.own = Some(own.into());
    test.store.stray_items.lock().unwrap().push(old);
    let mut ari = test.play().await;
    enter(&mut ari).await;
    let told = heard(&slay(&test, &mut ari).await);
    assert!(!told.contains(&rises_to(1)), "{told:?}");
    assert_eq!(experience(&mut ari, 0x8000_9999).await, BILLION - 1000);
}

/// Another player gets the cloak just while its new spell is read.
#[tokio::test]
async fn a_cloak_that_was_traded_reaches_no_level() {
    let (test, npc) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    let mut ari = wait_for_a_level(&test, &npc, cloak).await;
    let (mut bo, bo_id) = visitor(&test).await;
    let started = tell(&mut ari, open(bo_id)).await;
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    ari.send(offer(cloak)).await;
    test.server.wait(5);
    ari.send(accept(*stamp, &[cloak], &[])).await;
    test.store.failing_spells.store(false, Ordering::Relaxed);
    let reading = test.store.start(ari.woken());
    let trade = bo.send(accept(*stamp, &[], &[cloak]));
    let (mut received, _, had_to_wait) = interrupt(reading, trade).await;
    assert!(!had_to_wait);
    stored(&test, bo_id, cloak).await;
    received.extend(pass(&test, &mut ari, 11).await);
    assert_eq!(heard(&received), []);
}

#[tokio::test]
async fn a_cloak_reaches_no_level_while_its_wearer_logs_off() {
    let (test, npc) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION - 1000)]).await[0];
    let mut ari = wait_for_a_level(&test, &npc, cloak).await;
    test.store.failing_spells.store(false, Ordering::Relaxed);
    let mut received = ari.start_log_off().await;
    test.server.wait(5);
    received.extend(ari.woken().await);
    assert_eq!(heard(&received), []);
}

/// What an NPC gave before doesn't count for the cloak, also if the player doesn't know about it
/// yet.
#[tokio::test]
async fn a_reward_from_before_does_not_delay_a_level() {
    let mut npc = wanting(APPLE, 1000);
    npc.emotes[1].delay = 30.0;
    let store = MemoryStore::new()
        .with_npcs(vec![npc.clone()])
        .with_monsters(vec![mukkir(1000)]);
    let test = Test::with_store(store).await;
    let stats = veteran();
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let items = [cloak(1, BILLION - 1000), NewItem::new(APPLE, 1)];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(give(npc.id, ids[1], 1)).await;
    ari.send(wear(ids[0], CLOAK_SLOT)).await;
    let told = heard(&strike(&test, &mut ari, false).await);
    assert!(!told.contains(&Text("You've earned 1,000 experience.".into())));
    assert!(told.contains(&rises_to(1)), "{told:?}");
    assert!(told.contains(&Begins(SPELLS[0])), "{told:?}");
}

/// The character dies before the store works again. The corpse has the cloak with all of it.
#[tokio::test]
async fn a_lost_cloak_has_what_is_not_stored_yet() {
    let (test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, 5)]).await[0];
    let mut ari = test.play().await;
    enter(&mut ari).await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    strike(&test, &mut ari, false).await;
    ari.send(action(GameAction::CharacterSuicide, &[])).await;
    for _ in 0..60 {
        pass(&test, &mut ari, 1).await;
        if !test.store.inner.corpses().await.unwrap().is_empty() {
            break;
        }
    }
    let corpse = test.store.inner.corpses().await.unwrap()[0].id;
    let own = stored(&test, corpse, cloak).await.own.unwrap();
    assert_eq!(&*own, "max_level=1;item_experience=1005");
}

/// Ari comes back with the cloak on after the server started again, and its spells can't be read.
async fn come_back_without_spells(test: &mut Test, cloak: u32) -> Player {
    let mut ari = test.play().await;
    ari.send(wear(cloak, CLOAK_SLOT)).await;
    ari.log_off().await;
    test.server.restart();
    test.store.failing_spells.store(true, Ordering::Relaxed);
    let mut ari = test.play().await;
    enter(&mut ari).await;
    assert_eq!(heard(&pass(test, &mut ari, 11).await), []);
    ari
}

/// Then it's as if it had worked when they came back: nothing says that it was cast just now.
#[tokio::test]
async fn a_cloak_works_later_if_its_spell_cannot_be_read_at_login() {
    let (mut test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION)]).await[0];
    let mut ari = come_back_without_spells(&mut test, cloak).await;
    test.store.failing_spells.store(false, Ordering::Relaxed);
    let received = pass(&test, &mut ari, 5).await;
    assert_eq!(heard(&received), [Begins(SPELLS[0])]);
    let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
    let begun = read::<MagicUpdateEnchantment>(&begun[0]).enchantment;
    check(&begun, cloak, 1);
    assert_eq!(heard(&pass(&test, &mut ari, 11).await), []);
    let told = heard(&ari.send(take_off(&test, cloak)).await);
    assert_eq!(told, [Ends(SPELLS[0])]);
}

#[tokio::test]
async fn a_cloak_that_was_taken_off_does_not_work_later() {
    let (mut test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION)]).await[0];
    let mut ari = come_back_without_spells(&mut test, cloak).await;
    assert_eq!(heard(&ari.send(take_off(&test, cloak)).await), []);
    test.store.failing_spells.store(false, Ordering::Relaxed);
    assert_eq!(heard(&pass(&test, &mut ari, 11).await), []);
    let worn = [Begins(SPELLS[0]), cast("I"), Shows(test.ari, SKILL_UP, 1.0)];
    assert_eq!(heard(&ari.send(wear(cloak, CLOAK_SLOT)).await), worn);
}

/// Once the player has put it on again, its spell works already.
#[tokio::test]
async fn a_cloak_that_was_put_on_again_does_not_work_twice() {
    let (mut test, _) = world(1000).await;
    let cloak = test.fill(&[cloak(1, BILLION)]).await[0];
    let mut ari = come_back_without_spells(&mut test, cloak).await;
    test.store.failing_spells.store(false, Ordering::Relaxed);
    ari.send(take_off(&test, cloak)).await;
    let told = heard(&ari.send(wear(cloak, CLOAK_SLOT)).await);
    assert!(told.contains(&Begins(SPELLS[0])), "{told:?}");
    assert_eq!(heard(&pass(&test, &mut ari, 11).await), []);
}

/// The player gets the spell of the level that they know about, and that of the next with its level.
#[tokio::test]
async fn a_cloak_that_works_later_still_reaches_levels() {
    for delay in [0.0, 20.0] {
        let mut npc = wanting(APPLE, 1000);
        npc.emotes[1].delay = delay;
        let store = MemoryStore::new().with_npcs(vec![npc.clone()]);
        let mut test = Test::with_store(store).await;
        let stats = veteran();
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let items = [cloak(2, 3 * BILLION - 1000), NewItem::new(APPLE, 1)];
        let ids = test.fill(&items).await;
        let mut ari = come_back_without_spells(&mut test, ids[0]).await;
        test.store.failing_spells.store(false, Ordering::Relaxed);
        let mut received = ari.send(give(npc.id, ids[1], 1)).await;
        received.extend(pass(&test, &mut ari, 30).await);
        let mut told = heard(&received);
        told.retain(|it| matches!(it, Begins(_) | Ends(_)) || *it == rises_to(2));
        let mut expected = vec![rises_to(2), Begins(SPELLS[1])];
        if delay > 0.0 {
            expected.insert(0, Begins(SPELLS[0]));
            expected.insert(2, Ends(SPELLS[0]));
        }
        assert_eq!(told, expected, "after {delay} seconds");
    }
}
