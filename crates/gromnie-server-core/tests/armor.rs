//! Integration tests for what protects players in a fight. The numbers of the armor are
//! those of retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    ArmorHighlightMask, AttackHeight, CombatMode, DamageLocation, DamageType, EquipMask,
    GameAction, GameEvent, PropertyInt, S2CMessage, Sound, WeenieError,
};
use asheron_rs::gameevents::{
    CombatHandleDefenderNotificationEvent, CommunicationWeenieError, ItemSetAppraiseInfo,
};
use asheron_rs::messages::s2c::{EffectsPlayScriptType, EffectsSoundEvent};
use common::allegiance::events;
use common::examining::{appraise, event, mana_of};
use common::items::{
    BUCKLER, HAND, HELM, SHIELD, SPAWN, TRINKET, TRINKET_SLOT, Test, Told, action, read, special,
    told, wear,
};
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
        Self::against(store, attributes, worn).await
    }

    /// The same against the monsters in this store.
    async fn against(
        store: MemoryStore,
        attributes: [u32; 4],
        worn: Vec<(NewItem, EquipMask)>,
    ) -> Self {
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

/// What everyone hears and sees at a hit.
struct Look {
    /// How loud they are, too
    sounds: Vec<(Sound, f32)>,
    script: i32,
    speed: f32,
}

/// That for each hit that lands on `location`.
fn looks(fight: &mut Fight, location: &DamageLocation) -> Vec<Look> {
    let mut looks = Vec::new();
    for _ in 0..200 {
        fight.test.server.wait(1);
        fight.test.server.world.expire(fight.test.server.now());
        let received = fight.ari.pushed();
        let hits = events(
            &received,
            GameEvent::CombatHandleDefenderNotificationEvent as u32,
        );
        let [hit] = &hits[..] else {
            continue;
        };
        let hit: CombatHandleDefenderNotificationEvent = read(hit);
        if hit.location != *location {
            continue;
        }
        let of = |kind: S2CMessage| {
            let kind = kind as u32;
            received.iter().filter(move |it| it.0 == kind)
        };
        let sounds = of(S2CMessage::EffectsSoundEvent).map(|(_, payload)| {
            let sound: EffectsSoundEvent = read(payload);
            (sound.sound_type, sound.volume)
        });
        let effects = of(S2CMessage::EffectsPlayScriptType);
        let effects: Vec<EffectsPlayScriptType> = effects.map(|it| read(&it.1)).collect();
        assert_eq!(effects.len(), 1);
        looks.push(Look {
            sounds: sounds.collect(),
            script: effects[0].script_type,
            speed: effects[0].speed,
        });
    }
    assert!(!looks.is_empty());
    looks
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
        // 120 and 50 from Impenetrability II, times 1.3 against slashing
        let expected = if feet(&hit) { 40 } else { 9 };
        assert_eq!(hit.1, expected, "{hit:?}");
    }

    let both = [(LEGGINGS, legs), (SOLLERETS, EquipMask::FEET)];
    assert_eq!(Fight::new(1.0, WEAK, &both).await.damage(), 9);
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
    for (armor, expected) in [(0, 20), (120, 9), (240, 6)] {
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

/// In the captures, all the Pathwarden armor sounded like that.
#[tokio::test]
async fn hits_sound_like_the_armor_that_they_land_on() {
    let legs = EquipMask::UPPER_LEGS | EquipMask::LOWER_LEGS;
    let mut fight = Fight::new(1.0, WEAK, &[(LEGGINGS, legs)]).await;
    for (location, expected) in [
        (DamageLocation::LowerLeg, Sound::HitPlate1),
        (DamageLocation::Foot, Sound::HitFlesh1),
    ] {
        for Look { sounds, .. } in looks(&mut fight, &location) {
            assert_eq!(sounds, [(expected.clone(), 0.5)], "{location:?}");
        }
    }
}

/// In the captures, that was so for 20,468 of 20,626 hits on players that did nothing.
#[tokio::test]
async fn hits_that_do_nothing_give_sparks_instead_of_blood() {
    let mut weak = fighter(1.0);
    weak.attacks[0].damage = 0.1;
    let store = MemoryStore::new().with_monsters(vec![weak]);
    let mut fight = Fight::against(store, WEAK, Vec::new()).await;
    for look in looks(&mut fight, &DamageLocation::Foot) {
        assert_eq!(look.sounds, [(Sound::HitFlesh1, 0.5)]);
        // SparkLowLeftFront in ACE
        assert_eq!((look.script, look.speed), (0x68, 0.5));
    }
}

/// Impenetrability II only adds its 50 while the item has mana. Putting it on uses one.
#[tokio::test]
async fn impenetrability_needs_mana() {
    for (mana, expected, left) in [(0, 12, 0), (1, 12, 0), (50, 9, 49)] {
        let values = Values {
            mana: Some(mana),
            ..Values::default()
        };
        let worn = vec![(special(SOLLERETS, values), EquipMask::FEET)];
        let mut fight = Fight::with(1.0, WEAK, worn).await;
        let (sollerets, ..) = fight.test.has().await[0];
        assert_eq!(mana_of(&mut fight.ari, sollerets).await, left);
        let hits = fight.hits();
        let feet = hits.iter().filter(|hit| hit.0 == DamageLocation::Foot);
        let feet: Vec<u32> = feet.map(|hit| hit.1).collect();
        assert!(
            !feet.is_empty() && feet.iter().all(|damage| *damage == expected),
            "{mana}: {feet:?}"
        );
    }
}

/// All of this is what retail sent about the helm.
#[tokio::test]
async fn examining_armor_shows_what_its_spell_does_to_it() {
    let test = Test::new().await;
    let helm = test.give(HELM, 1).await;
    let mut ari = test.play().await;
    let spells = [1482, 1422, 1446].map(|spell| (spell, 0));
    let in_pack = (120, spells.to_vec(), None, 0);
    assert_eq!(protection(&mut ari, helm).await, in_pack);

    ari.send(wear(helm, EquipMask::HEAD)).await;
    // The highest bit of a spell that works on the item itself is set.
    let works = [spells.to_vec(), vec![(1482, 0x8000)]].concat();
    let level = Some(ArmorHighlightMask::ARMOR_LEVEL);
    let worn = (170, works, level, 0x200);
    assert_eq!(protection(&mut ari, helm).await, worn);
    assert_eq!(mana_of(&mut ari, helm).await, 999);

    // It still works for a character that comes back, and that costs nothing.
    drop(ari);
    let mut ari = test.play().await;
    assert_eq!(protection(&mut ari, helm).await, worn);
    assert_eq!(mana_of(&mut ari, helm).await, 999);

    let into_pack = [helm, test.ari, 0];
    let put = action(GameAction::InventoryPutItemInContainer, &into_pack);
    ari.send(put).await;
    assert_eq!(protection(&mut ari, helm).await, in_pack);
}

/// The level of its armor, its spells with their layers, which numbers are better because of
/// spells, and the flag for these.
async fn protection(
    player: &mut Player,
    item: u32,
) -> (i32, Vec<(u16, u16)>, Option<ArmorHighlightMask>, u32) {
    let info = appraise(player, item).await;
    assert_eq!(info.armor_highlight, info.armor_color);
    let spells = info.spell_book.unwrap().list.into_iter();
    (
        info.int_properties.unwrap().table[&PropertyInt::ArmorLevel],
        spells.map(|spell| (spell.id.0, spell.layer)).collect(),
        info.armor_highlight,
        info.flags & 0x200,
    )
}

/// Retail put these items on too, and said why their spells don't work.
#[tokio::test]
async fn spells_of_items_need_arcane_lore_and_mana() {
    let empty = Values {
        mana: Some(0),
        ..Values::default()
    };
    let too_low = WeenieError::YourArcaneLoreIsTooLowToUseMagic;
    let no_mana = WeenieError::ItemDoesntHaveEnoughMana;
    // The skill is a third of the focus and 5 from training, and the trinket needs 15.
    for (item, slots, focus, error, left) in [
        (
            NewItem::new(TRINKET, 1),
            TRINKET_SLOT,
            28,
            Some(too_low),
            6000,
        ),
        (NewItem::new(TRINKET, 1), TRINKET_SLOT, 29, None, 5999),
        (
            special(TRINKET, empty.clone()),
            TRINKET_SLOT,
            29,
            Some(no_mana.clone()),
            0,
        ),
        (special(HELM, empty), EquipMask::HEAD, 10, Some(no_mana), 0),
        (NewItem::new(HELM, 1), EquipMask::HEAD, 10, None, 999),
    ] {
        let test = Test::new().await;
        let mut stats = CharacterStats::new();
        stats.attributes[4].innate = focus;
        let store = &test.server.store;
        store.save_stats(test.ari, &stats).await.unwrap();
        let item = test.fill(&[item]).await[0];
        let mut ari = test.play().await;
        let received = ari.send(wear(item, slots)).await;
        let kinds = [
            GameEvent::CommunicationWeenieError as u32,
            GameEvent::ItemWearItem as u32,
        ];
        let [errors, worn] = kinds.map(|kind| events(&received, kind));
        assert_eq!(worn.len(), 1);
        let errors: Vec<_> = errors
            .iter()
            .map(|it| read::<CommunicationWeenieError>(it).type_)
            .collect();
        assert_eq!(errors, Vec::from_iter(error));
        assert_eq!(mana_of(&mut ari, item).await, left);
    }
}

#[tokio::test]
async fn armor_only_protects_while_it_is_worn() {
    let mut fight = Fight::new(1.0, WEAK, &[(SOLLERETS, EquipMask::FEET)]).await;
    let on_feet = |hits: Vec<(DamageLocation, u32)>| -> Vec<u32> {
        let feet = hits.into_iter().filter(|hit| hit.0 == DamageLocation::Foot);
        feet.map(|hit| hit.1).collect()
    };
    assert!(on_feet(fight.hits()).iter().all(|damage| *damage == 9));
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
    // Characters face north when they enter.
    let shield = [(BUCKLER, SHIELD)];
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
        let expected = if hit.0 == DamageLocation::Foot { 9 } else { 40 };
        assert_eq!(hit.1, expected, "{hit:?}");
    }
}
