//! Integration tests for what cloaks do sometimes when their wearer is hit. The messages, their
//! order and all numbers are from retail captures of January 2017, unless a comment says otherwise.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, DamageType, EnchantmentTypeFlags, EquipmentSet, GameAction,
    GameEvent, PropertyInt64, S2CMessage,
};
use asheron_rs::gameevents::{
    CombatHandleDefenderNotificationEvent, MagicRemoveEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{CommunicationTextboxString, EffectsPlayScriptType};
use asheron_rs::types::{Enchantment, ObjectId};
use common::examining::appraise;
use common::items::*;
use common::vendors::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::npcs;
use gromnie_server_core::store::{MemoryStore, Store};

const CLOAKED_IN_SKILL: u16 = 5753;
/// `SkillUpYellow` in ACE's `PlayScript`
const SKILL_UP: i32 = 0x16;
/// `ShowYourCloak` in ACE's `CharacterOption`
const SHOW_CLOAK: u32 = 0x32;
const WEAVES: &str = "The cloak of Ari weaves the magic of Cloaked in Skill!";

#[derive(Debug, PartialEq)]
enum Heard {
    Magic(String),
    Spellcasting(String),
    /// How much damage a hit did
    Hurt(u32),
    Begins(Box<Enchantment>),
    Ends(u16),
    SkillUp(u32),
}

use Heard::*;

/// Who wears what, and how much health they have and can have at most.
#[derive(Clone, Copy)]
struct Scene {
    cloak: u32,
    health: [u32; 2],
    damage: f32,
    is_hidden: bool,
}

const TAKES: Scene = Scene {
    cloak: PLAIN_CLOAK,
    health: [2000, 2000],
    damage: 900.0,
    is_hidden: false,
};
const WEAVES_SKILL: Scene = Scene {
    cloak: CHEVRON_CLOAK,
    ..TAKES
};
const HIDDEN: Scene = Scene {
    is_hidden: true,
    ..TAKES
};
const DEADLY: Scene = Scene {
    health: [1, 100],
    damage: 150.0,
    ..TAKES
};

fn takes(it: &Heard) -> bool {
    matches!(it, Magic(text) if text.starts_with("Your cloak"))
}

fn weaves(it: &Heard) -> bool {
    *it == Spellcasting(WEAVES.into())
}

fn heard(received: &[Received]) -> Vec<Heard> {
    let one = |(opcode, payload): &Received| {
        if *opcode == S2CMessage::CommunicationTextboxString as u32 {
            let text: CommunicationTextboxString = read(payload);
            return match text.type_ {
                ChatFragmentType::Magic => Some(Magic(text.text)),
                ChatFragmentType::Spellcasting => Some(Spellcasting(text.text)),
                _ => None,
            };
        }
        if *opcode == S2CMessage::EffectsPlayScriptType as u32 {
            let effect: EffectsPlayScriptType = read(payload);
            let ObjectId(on) = effect.object_id;
            return (effect.script_type == SKILL_UP).then_some(SkillUp(on));
        }
        if *opcode != GAME_EVENT {
            return None;
        }
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let content = &payload[12..];
        if event == GameEvent::CombatHandleDefenderNotificationEvent as u32 {
            let hit: CombatHandleDefenderNotificationEvent = read(content);
            Some(Hurt(hit.damage))
        } else if event == GameEvent::MagicUpdateEnchantment as u32 {
            let begun = read::<MagicUpdateEnchantment>(content).enchantment;
            Some(Begins(Box::new(begun)))
        } else if event == GameEvent::MagicRemoveEnchantment as u32 {
            Some(Ends(read::<MagicRemoveEnchantment>(content).spell_id.id.0))
        } else {
            None
        }
    };
    received.iter().filter_map(one).collect()
}

/// A drudge that always hits for this much, or twice as much if that's critical.
fn fighter(damage: f32) -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    drudge.attacks.truncate(1);
    drudge.attacks[0].target_height = AttackHeight::Low as u32;
    drudge.attacks[0].damage = damage;
    drudge.attacks[0].variance = 0.0;
    drudge.attacks[0].kind = DamageType::SLASHING.bits();
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        z: SPAWN[2],
        home_radius: 0.0,
        melee_attack: 1_000_000,
        strength: 10,
        ..drudge
    }
}

struct Fight {
    test: Test,
    ari: Player,
    bo: Player,
}

impl Fight {
    /// Ari wears a cloak with this much experience, and Bo stands next to them.
    async fn new(scene: Scene, experience: u64) -> Self {
        let store = MemoryStore::new().with_monsters(vec![fighter(scene.damage)]);
        let test = Test::with_store(store).await;
        let mut stats = CharacterStats::new();
        stats.level = 200;
        let [now, most] = scene.health;
        stats.vitals[0].innate = most - 5;
        stats.vitals[0].current = now;
        let bo = test.server.add("bob", "Bo").await;
        for id in [test.ari, bo] {
            test.store.inner.save_stats(id, &stats).await.unwrap();
        }
        let values = Values {
            max_level: Some(5),
            item_experience: Some(experience),
            ..Values::default()
        };
        let cloak: NewItem = special(scene.cloak, values);
        let cloak = test.fill(&[cloak]).await[0];
        let mut ari = test.play().await;
        ari.send(wear(cloak, CLOAK_SLOT)).await;
        if scene.is_hidden {
            let option = GameAction::CharacterPlayerOptionChangedEvent;
            ari.send(action(option, &[SHOW_CLOAK, 0])).await;
        }
        let loaded = action(GameAction::CharacterLoginCompleteNotification, &[]);
        let mut bo = test.server.enter("bob", bo).await;
        bo.send(loaded.clone()).await;
        ari.send(loaded).await;
        ari.pushed();
        bo.pushed();
        Self { test, ari, bo }
    }

    async fn pass(&mut self, seconds: u64) -> Vec<Received> {
        let mut received = Vec::new();
        for _ in 0..seconds {
            self.test.server.wait(1);
            self.test.server.world.expire(self.test.server.now());
            received.extend(self.ari.pushed());
            while self.ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
                received.extend(self.ari.wake().await);
            }
        }
        received
    }

    /// Everything that Ari heard of the first hit, unless they died or the drudge hit Bo.
    async fn first_hit(&mut self) -> Option<Vec<Heard>> {
        for _ in 0..10 {
            let told = heard(&self.pass(1).await);
            if told.iter().any(|it| matches!(it, Hurt(_))) {
                return Some(told);
            }
        }
        None
    }
}

/// Start such fights until the cloak does this with the first hit, which isn't critical and not right
/// before another one. The
/// chance is 11.25% here, or 25% for `DEADLY`.
async fn until(scene: Scene, is_it: fn(&Heard) -> bool) -> (Fight, Vec<Heard>) {
    for _ in 0..300 {
        let mut fight = Fight::new(scene, 31_000_000_000).await;
        let hits = |told: &[Heard], min| {
            let hits = told
                .iter()
                .filter(|it| matches!(it, Hurt(points) if *points >= min));
            hits.count()
        };
        if let Some(told) = fight.first_hit().await
            && (hits(&told, 0), hits(&told, 1000)) == (1, 0)
            && told.iter().any(is_it)
        {
            return (fight, told);
        }
    }
    panic!("the cloak never did anything");
}

#[tokio::test]
async fn a_cloak_takes_damage_away() {
    let (_, told) = until(TAKES, takes).await;
    let text = "Your cloak reduced the damage from 900 down to 700!";
    assert_eq!(told, [Magic(text.into()), Hurt(700)]);
}

#[tokio::test]
async fn hidden_cloaks_work_too() {
    until(HIDDEN, takes).await;
}

/// It happened once in the captures, to someone with 1 health left.
#[tokio::test]
async fn a_cloak_can_save_someone_from_dying() {
    let (mut fight, told) = until(DEADLY, takes).await;
    let text = "Your cloak reduced the damage from 150 down to 0!";
    assert_eq!(told, [Magic(text.into()), Hurt(0)]);
    fight.ari.log_off().await;
    let stats = fight.test.store.inner.get_stats(fight.test.ari).await;
    assert!(stats.unwrap().unwrap().vitals[0].current > 0);
}

#[tokio::test]
async fn a_cloak_makes_all_skills_better_for_a_while() {
    let (mut fight, told) = until(WEAVES_SKILL, weaves).await;
    let [Hurt(900), Begins(begun), SkillUp(on), Spellcasting(_)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(*on, fight.test.ari);
    assert_eq!((begun.id.id.0, begun.id.layer), (CLOAKED_IN_SKILL, 1));
    assert_eq!(begun.spell_category.clone() as u32, 660);
    assert_eq!(begun.power_level, 1);
    assert_eq!((begun.start_time, begun.duration), (0.0, 20.0));
    let change = &begun.stat_mod;
    let all = EnchantmentTypeFlags::from_bits_retain(0x0200_A010);
    assert_eq!((change.type_, change.key, change.value), (all, 0, 20.0));
    assert!(matches!(
        begun.equipment_set,
        None | Some(EquipmentSet::None)
    ));
    // Everyone near sees and reads it.
    let mut seen = heard(&fight.bo.pushed());
    // The drudge may have hit or killed them too.
    seen.retain(|it| matches!(it, SkillUp(_) | Spellcasting(_)));
    let expected = [SkillUp(fight.test.ari), Spellcasting(WEAVES.into())];
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn a_spell_of_a_cloak_that_cannot_be_stored_comes_later() {
    for _ in 0..300 {
        let mut fight = Fight::new(WEAVES_SKILL, 31_000_000_000).await;
        let failing = &fight.test.store.clone().failing_stats;
        failing.store(true, Ordering::Relaxed);
        let told = fight.first_hit().await;
        failing.store(false, Ordering::Relaxed);
        // It waits only if the cloak did something.
        let waits = fight.ari.conn.wakes_in().filter(|it| !it.is_zero());
        if told.is_none() || waits.is_none() {
            continue;
        }
        for _ in 0..6 {
            let told = heard(&fight.pass(1).await);
            // Another hit would have its own.
            if told.iter().any(weaves) && !told.iter().any(|it| matches!(it, Hurt(_))) {
                return;
            }
        }
    }
    panic!("it never came");
}

/// In the captures, those that take damage away did nothing in 6,142 hits.
#[tokio::test]
async fn a_cloak_without_a_level_does_nothing() {
    for scene in [TAKES, WEAVES_SKILL] {
        for _ in 0..25 {
            let mut fight = Fight::new(scene, 999_999_999).await;
            if let Some(told) = fight.first_hit().await {
                assert!(!told.iter().any(|it| takes(it) || weaves(it)), "{told:?}");
            }
        }
    }
}

/// TEMPORARY, until monsters leave cloaks.
#[tokio::test]
async fn renald_the_elder_sells_both_cloaks() {
    let mut npcs = npcs::temporary().into_iter();
    let renald = npcs.find(|it| it.name == "Shopkeeper Renald the Elder");
    let mut renald = renald.unwrap();
    let orla = vendor();
    renald.cell = orla.cell;
    [renald.x, renald.y, renald.z] = [orla.x, orla.y, orla.z];
    let goods = &renald.shop.as_ref().unwrap().goods;
    let place = goods.iter().position(|it| *it == PLAIN_CLOAK).unwrap();
    assert_eq!(goods[place..], [PLAIN_CLOAK, CHEVRON_CLOAK]);
    let wanted = [0, 1].map(|next| (APPLES + place as u32 + next, 1));
    let message = buy_from(renald.id, &wanted);

    let test = customer(vec![renald]).await;
    let coins = test.give(PYREAL, 200).await;
    let mut ari = test.play().await;
    let told = traded(&mut ari, message).await;
    // 1.35 times 49 and 45 pyreals, rounded up
    assert!(told.contains(&Told::Coins(300 - 67 - 61)), "{told:?}");
    for cloak in [coins + 1, coins + 2] {
        let numbers = appraise(&mut ari, cloak).await.int64_properties.unwrap();
        assert_eq!(numbers.table[&PropertyInt64::ItemTotalXp], 750_000_000);
    }
}
