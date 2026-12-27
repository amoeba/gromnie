//! Integration tests for what protects players in a fight. The numbers of the armor are
//! those of retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    AttackHeight, CombatMode, DamageLocation, DamageType, EquipMask, GameAction, GameEvent,
    PropertyInt,
};
use asheron_rs::gameevents::{CombatHandleDefenderNotificationEvent, ItemSetAppraiseInfo};
use common::allegiance::events;
use common::examining::event;
use common::items::{BUCKLER, HAND, SHIELD, SPAWN, Test, Told, action, read, special, told, wear};
use common::trading::{accept, offer, open};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::store::MemoryStore;

/// Pathwarden Plate Leggings and Sollerets
const LEGGINGS: u32 = 33601;
const SOLLERETS: u32 = 33605;
/// Brogord's Axe
const AXE: u32 = 5027;

/// A drudge that always hits for 40, or 80 if that's critical, and always low: on the
/// legs or the feet. It stands this far north.
fn fighter(north: f32) -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    drudge.attacks.truncate(1);
    drudge.attacks[0].target_height = AttackHeight::Low as u32;
    drudge.attacks[0].damage = 40.0;
    drudge.attacks[0].variance = 0.0;
    drudge.attacks[0].kind = DamageType::SLASHING.bits();
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        home_radius: 0.0,
        x: SPAWN[0],
        y: SPAWN[1] + north,
        melee_attack: 1_000_000,
        strength: 10,
        ..drudge
    }
}

/// Someone who fights with this monster.
struct Fight {
    test: Test,
    ari: Player,
}

impl Fight {
    /// Ari has a lot of health, these attributes, and wears these.
    async fn new(north: f32, attributes: [u32; 4], worn: &[(u32, EquipMask)]) -> Self {
        let worn = worn.iter();
        let worn = worn.map(|(class, slots)| (NewItem::new(*class, 1), *slots));
        Self::with(north, attributes, worn.collect()).await
    }

    async fn with(north: f32, attributes: [u32; 4], worn: Vec<(NewItem, EquipMask)>) -> Self {
        let store = MemoryStore::new().with_monsters(vec![fighter(north)]);
        let test = Test::with_store(store).await;
        let mut stats = CharacterStats::new();
        for (stat, innate) in stats.attributes.iter_mut().zip(attributes) {
            stat.innate = innate;
        }
        stats.vitals[0].innate = 1_000_000;
        stats.vitals[0].current = 1_000_000;
        test.server
            .store
            .save_stats(test.ari, &stats)
            .await
            .unwrap();
        let (items, slots): (Vec<_>, Vec<_>) = worn.into_iter().unzip();
        let items = test.fill(&items).await.into_iter().zip(slots);
        let mut ari = test.play().await;
        let loaded = GameAction::CharacterLoginCompleteNotification;
        ari.send(action(loaded, &[])).await;
        for (item, slots) in items {
            ari.send(wear(item, slots)).await;
        }
        Self { test, ari }
    }

    async fn change_mode(&mut self, mode: CombatMode) {
        let change = action(GameAction::CombatChangeCombatMode, &[mode.bits()]);
        self.ari.send(change).await;
    }

    /// Where the hits of the next while landed, and what those did that weren't
    /// critical. Critical ones do twice as much.
    fn hits(&mut self) -> Vec<(DamageLocation, u32)> {
        let mut hits = Vec::new();
        for _ in 0..200 {
            self.test.server.wait(1);
            self.test.server.world.expire(self.test.server.now());
            let kind = GameEvent::CombatHandleDefenderNotificationEvent as u32;
            for hit in events(&self.ari.pushed(), kind) {
                let hit: CombatHandleDefenderNotificationEvent = read(&hit);
                if !hit.critical {
                    hits.push((hit.location, hit.damage));
                }
            }
        }
        assert!(hits.len() > 20, "{}", hits.len());
        hits
    }

    /// The damage of all of them, if it was the same.
    fn damage(&mut self) -> u32 {
        let hits = self.hits();
        assert!(hits.iter().all(|hit| hit.1 == hits[0].1), "{hits:?}");
        hits[0].1
    }
}

const WEAK: [u32; 4] = [10, 10, 10, 10];

#[tokio::test]
async fn armor_protects_what_it_covers() {
    let legs = EquipMask::UPPER_LEGS | EquipMask::LOWER_LEGS;
    let mut fight = Fight::new(1.0, WEAK, &[(LEGGINGS, legs)]).await;
    let hits = fight.hits();
    let feet = |hit: &&(DamageLocation, u32)| hit.0 == DamageLocation::Foot;
    assert!(hits.iter().any(|hit| feet(&hit)));
    for hit in &hits {
        // 120, times 1.3 against slashing
        let expected = if feet(&hit) { 40 } else { 12 };
        assert_eq!(hit.1, expected, "{hit:?}");
    }

    let both = [(LEGGINGS, legs), (SOLLERETS, EquipMask::FEET)];
    assert_eq!(Fight::new(1.0, WEAK, &both).await.damage(), 12);
    assert_eq!(Fight::new(1.0, WEAK, &[]).await.damage(), 40);
}

#[tokio::test]
async fn armor_protects_as_well_as_its_own_level_says() {
    let sollerets = |armor| {
        let values = Values {
            armor: Some(armor),
            ..Values::default()
        };
        special(SOLLERETS, values)
    };
    for (armor, expected) in [(0, 40), (120, 12), (240, 7)] {
        let worn = vec![(sollerets(armor), EquipMask::FEET)];
        let hits = Fight::with(1.0, WEAK, worn).await.hits();
        let feet = hits.iter().filter(|hit| hit.0 == DamageLocation::Foot);
        let feet: Vec<u32> = feet.map(|hit| hit.1).collect();
        assert!(
            !feet.is_empty() && feet.iter().all(|damage| *damage == expected),
            "{armor}: {feet:?}"
        );
    }
}

#[tokio::test]
async fn armor_only_protects_while_it_is_worn() {
    let mut fight = Fight::new(1.0, WEAK, &[(SOLLERETS, EquipMask::FEET)]).await;
    let on_feet = |hits: Vec<(DamageLocation, u32)>| -> Vec<u32> {
        let feet = hits.into_iter().filter(|hit| hit.0 == DamageLocation::Foot);
        feet.map(|hit| hit.1).collect()
    };
    assert!(on_feet(fight.hits()).iter().all(|damage| *damage == 12));
    let (sollerets, ..) = fight.test.has().await[0];
    let into_pack = [sollerets, fight.test.ari, 0];
    let put = action(GameAction::InventoryPutItemInContainer, &into_pack);
    fight.ari.send(put).await;
    assert!(on_feet(fight.hits()).iter().all(|damage| *damage == 40));
}

#[tokio::test]
async fn the_strong_and_enduring_resist_damage() {
    let damage = async |strength, endurance| {
        let attributes = [strength, endurance, 10, 10];
        Fight::new(1.0, attributes, &[]).await.damage()
    };
    assert_eq!(damage(100, 100).await, 40);
    assert_eq!(damage(200, 200).await, 27);
    assert_eq!(damage(290, 290).await, 20);
}

#[tokio::test]
async fn shields_protect_fighters_from_what_is_in_front() {
    // Nobody fights with only a shield yet. Characters face north when they enter.
    let shield = [(AXE, HAND), (BUCKLER, SHIELD)];
    // Without training, half of the skill counts: 5 with weak arms, and more than the
    // buckler's 10 with strong ones.
    let strong = [100, 10, 10, 100];
    for (attributes, expected) in [(WEAK, 37), (strong, 35)] {
        let mut fight = Fight::new(1.0, attributes, &shield).await;
        assert_eq!(fight.damage(), 40, "at peace");
        fight.change_mode(CombatMode::MELEE).await;
        assert_eq!(fight.damage(), expected);
    }
    let mut fight = Fight::new(-1.0, strong, &shield).await;
    fight.change_mode(CombatMode::MELEE).await;
    assert_eq!(fight.damage(), 40, "from behind");
}

/// Retail sent this about the leggings and the buckler.
#[tokio::test]
async fn examining_armor_shows_how_it_protects() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    for (class, level, protects) in [
        (LEGGINGS, 120, [1.3, 1.0, 1.0, 0.4, 0.4, 0.6, 1.0, 0.4]),
        (BUCKLER, 10, [1.0, 0.8, 1.2, 0.6, 0.6, 1.0, 1.0, 0.6]),
    ] {
        let item = test.give(class, 1).await;
        let received = ari.send(action(GameAction::ItemAppraise, &[item])).await;
        let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
        assert_eq!(info.flags & 0x80, 0x80);
        let ints = info.int_properties.unwrap().table;
        assert_eq!(ints[&PropertyInt::ArmorLevel], level);
        let armor = info.armor_profile.unwrap();
        let sent = [
            armor.prot_slashing,
            armor.prot_piercing,
            armor.prot_bludgeoning,
            armor.prot_cold,
            armor.prot_fire,
            armor.prot_acid,
            armor.prot_nether,
            armor.prot_lightning,
        ];
        assert_eq!(sent, protects);
    }
}

#[tokio::test]
async fn armor_that_is_traded_away_protects_no_longer() {
    let worn = [(BUCKLER, SHIELD), (AXE, HAND), (SOLLERETS, EquipMask::FEET)];
    let mut fight = Fight::new(1.0, [100, 10, 10, 100], &worn).await;
    let buckler = fight.test.has().await[0].0;
    let bo_id = fight.test.server.add("bob", "Bo").await;
    let mut bo = fight.test.server.enter("bob", bo_id).await;
    fight.ari.pushed();
    let started = told(&fight.ari.send(open(bo_id)).await);
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    fight.ari.send(offer(buckler)).await;
    bo.pushed();
    fight.test.server.wait(2);
    fight.ari.send(accept(*stamp, &[buckler], &[])).await;
    bo.send(accept(*stamp, &[], &[buckler])).await;
    fight.ari.pushed();
    let left = fight.test.has().await;
    assert!(left.iter().all(|item| item.0 != buckler));

    fight.change_mode(CombatMode::MELEE).await;
    let hits = fight.hits();
    assert!(hits.iter().any(|hit| hit.0 == DamageLocation::Foot));
    for hit in hits {
        let expected = if hit.0 == DamageLocation::Foot {
            12
        } else {
            40
        };
        assert_eq!(hit.1, expected, "{hit:?}");
    }
}
