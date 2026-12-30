//! Integration tests for examining items that a player sees, but doesn't carry.
//! In the captures, retail servers told every player who asked about these.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    DamageType, GameAction, GameEvent, MaterialType, PropertyFloat, PropertyInt, PropertyString,
    SkillId,
};
use asheron_rs::gameactions::WritingSetInscription;
use asheron_rs::gameevents::ItemQueryItemManaResponse;
use asheron_rs::types::{ObjectId, WeaponProfile};
use common::examining::*;
use common::items::*;
use common::vendors::{customer, vendor};
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::books::PageChange;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::Store;

/// The class ID of Guide to Chat.
const GUIDE: u32 = 29328;
/// The class ID of a Book, which players can write in.
const BOOK: u32 = 364;

const TRAINING_WAND: u32 = 12748;
/// The class IDs of the Training Cestus and the Training Handwraps.
const CESTUS: u32 = 12742;
const HANDWRAPS: u32 = 45557;
/// The class ID of Hieromancer's Orb.
const ORB: u32 = 9064;
const SEARING_ORB: u32 = 27881;
const STAFF: u32 = 2547;

/// The first of the IDs that the vendors' goods get, in the order of the
/// vendors.
const GOODS: u32 = 0x7F00_0000;

fn seen(value: i32, burden: i32) -> Seen {
    Seen::new(&[(VALUE, value), (BURDEN, burden)], &[])
}

/// A Book in which players wrote this many pages.
fn book(pages: i32) -> Seen {
    let known = [
        (VALUE, 450),
        (BURDEN, 460),
        (PropertyInt::AppraisalPages, pages),
        (PropertyInt::AppraisalMaxPages, 50),
    ];
    Seen::new(&known, &[])
}

/// What clients are told about an ID that nothing has.
fn nothing() -> Seen {
    Seen::default()
}

fn inscribe(item: u32, text: &str) -> Vec<u8> {
    let set = WritingSetInscription {
        object_id: ObjectId(item),
        inscription: text.into(),
    };
    game_action(
        GameAction::WritingSetInscription as u32,
        &encode_message(&set),
    )
}

/// Go this far east of the spawn point, in steps that the server allows.
/// `number` counts the steps.
async fn walk(
    test: &Test,
    player: &mut Player,
    number: &mut u32,
    to: impl IntoIterator<Item = f32>,
) {
    let [_, y, z] = SPAWN;
    for x in to {
        *number += 1;
        test.server.wait(10);
        player.send(stand_at(*number, [x, y, z])).await;
        player.pushed();
    }
}

const AWAY: [f32; 4] = [24.0, -36.0, -96.0, -133.0];
const BACK: [f32; 1] = [-107.0];

#[tokio::test]
async fn everyone_in_sight_examines_what_lies_on_the_ground() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let sack = test.give(SACK, 1).await;
    let guide = test.give(GUIDE, 1).await;
    let mut alice = test.play().await;
    alice.send(inscribe(sack, "Ari's")).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    for item in [apples, sack, guide] {
        assert_eq!(examine(&mut bob, item).await, nothing(), "Ari has it");
        tell(&mut alice, drop_item(item)).await;
    }
    bob.pushed();

    let pages = [
        (VALUE, 0),
        (BURDEN, 5),
        (PropertyInt::AppraisalPages, 3),
        (PropertyInt::AppraisalMaxPages, 3),
    ];
    let inscription = [
        (PropertyString::Inscription, "Ari's"),
        (PropertyString::ScribeName, "Ari"),
    ];
    let inscribed = Seen::new(&[(VALUE, 65), (BURDEN, 15)], &inscription);
    // Seeing it doesn't make it anyone's to write on.
    bob.send(inscribe(sack, "Bo's")).await;
    for player in [&mut alice, &mut bob] {
        assert_eq!(examine(player, apples).await, seen(35, 250));
        assert_eq!(examine(player, sack).await, inscribed);
        assert_eq!(examine(player, guide).await, Seen::new(&pages, &[]));
    }

    // Whoever takes it is the only one who can still examine it.
    tell(&mut bob, put(apples, bo, 0)).await;
    assert_eq!(examine(&mut bob, apples).await, seen(35, 250));
    assert_eq!(examine(&mut alice, apples).await, nothing());
    alice.pushed();
    assert_eq!(examine(&mut alice, apples).await, nothing());
}

#[tokio::test]
async fn everyone_in_sight_sees_how_many_pages_a_book_has() {
    let test = Test::new().await;
    let item = test.give(BOOK, 1).await;
    let page = PageChange::Add { author: "Ari" };
    let added = test.store.inner.change_page(test.ari, item, 0, page).await;
    assert!(added.unwrap());
    let mut alice = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    tell(&mut alice, drop_item(item)).await;
    bob.pushed();
    assert_eq!(examine(&mut bob, item).await, book(1));
}

/// What vendors sell isn't an item yet, so nobody wrote in it.
#[tokio::test]
async fn books_for_sale_are_empty() {
    let test = customer(vec![sells(vendor(), &[BOOK])]).await;
    let mut ari = test.play().await;
    ari.pushed();
    test.store.failing_item_pages.store(true, Ordering::Relaxed);
    assert_eq!(examine(&mut ari, GOODS).await, book(0));
}

#[tokio::test]
async fn items_that_lie_out_of_sight_stay_unknown() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 5).await;
    let bread = test.give(BREAD, 4).await;
    let mut alice = test.play().await;
    tell(&mut alice, drop_item(apples)).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let mut steps = 0;
    walk(&test, &mut bob, &mut steps, AWAY).await;
    // He never saw this one.
    tell(&mut alice, drop_item(bread)).await;
    for item in [apples, bread, bread + 1] {
        assert_eq!(examine(&mut bob, item).await, nothing());
    }
    walk(&test, &mut bob, &mut steps, BACK).await;
    assert_eq!(examine(&mut bob, apples).await, seen(35, 250));
}

fn sells(vendor: NpcRecord, goods: &[u32]) -> NpcRecord {
    let mut vendor = vendor;
    vendor.shop.as_mut().unwrap().goods = goods.to_vec();
    vendor
}

#[tokio::test]
async fn players_examine_what_vendors_in_sight_sell() {
    let near = sells(vendor(), &[APPLE, SACK, GUIDE]);
    let far = NpcRecord {
        id: near.id + 1,
        cell: 0x0101_0001,
        ..sells(vendor(), &[BREAD])
    };
    let test = customer(vec![near, far]).await;
    let mut ari = test.play().await;
    ari.pushed();
    // One of each, as the window shows it
    assert_eq!(examine(&mut ari, GOODS).await, seen(7, 50));
    assert_eq!(examine(&mut ari, GOODS + 1).await, seen(65, 15));
    let guide = examine(&mut ari, GOODS + 2).await;
    assert_eq!(
        guide.ints.get(&(PropertyInt::AppraisalPages as u32)),
        Some(&3)
    );
    // The other vendor's, and one that nobody has
    for id in [GOODS + 3, GOODS + 4, 0x7FFF_FFFF] {
        assert_eq!(examine(&mut ari, id).await, nothing(), "{id:#x}");
    }

    let mut steps = 0;
    walk(&test, &mut ari, &mut steps, AWAY).await;
    walk(&test, &mut ari, &mut steps, [-160.0]).await;
    assert_eq!(examine(&mut ari, GOODS).await, nothing());
}

/// Retail sent this about Brogord's Axe, a Dagger of the same value and the Training
/// Shortbow, apart from what the bow is for.
#[tokio::test]
async fn examining_a_weapon_shows_how_it_hurts() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let axe = WeaponProfile {
        damage_type: DamageType::SLASHING,
        speed: 60,
        skill: SkillId::LightWeapons,
        damage: 13,
        variance: 0.5,
        modifier: 1.0,
        length: 0.0,
        max_velocity: 0.0,
        offsense: 1.0,
        max_velocity_estimated: 0,
    };
    let dagger = WeaponProfile {
        damage_type: DamageType::SLASHING | DamageType::PIERCING,
        speed: 20,
        damage: 4,
        variance: 0.75,
        ..axe.clone()
    };
    let bow = WeaponProfile {
        damage_type: DamageType::empty(),
        speed: 40,
        skill: SkillId::MissleWeapons,
        damage: 0,
        variance: 0.0,
        modifier: 0.8_f32.into(),
        max_velocity: 22.5,
        ..axe.clone()
    };
    let crossbow = WeaponProfile {
        speed: 70,
        ..bow.clone()
    };
    let atlatl = WeaponProfile {
        speed: 20,
        ..bow.clone()
    };
    let throwing_dagger = WeaponProfile {
        damage_type: DamageType::PIERCING,
        speed: 10,
        damage: 8,
        variance: 0.25,
        modifier: 1.0,
        max_velocity: 20.0,
        ..bow.clone()
    };
    let spadone = WeaponProfile {
        speed: 50,
        skill: SkillId::TwoHandedCombat,
        damage: 8,
        variance: 0.6_f32.into(),
        ..axe.clone()
    };
    // As someone saw them in the captures
    let cestus = WeaponProfile {
        damage_type: DamageType::BLUDGEONING,
        speed: 25,
        skill: SkillId::HeavyWeapons,
        damage: 8,
        ..axe.clone()
    };
    let handwraps = WeaponProfile {
        skill: SkillId::FinesseWeapons,
        damage: 7,
        ..cestus.clone()
    };
    let ken = WeaponProfile {
        damage_type: DamageType::SLASHING | DamageType::PIERCING,
        speed: 35,
        damage: 10,
        ..cestus.clone()
    };
    // Only from ACE World
    let trident = WeaponProfile {
        damage_type: DamageType::PIERCING,
        ..ken.clone()
    };
    // The axe has a description too. The other parts are numbers and the weapon.
    // 160 is `DoubleSlash` and `DoubleThrust`.
    for (class, flags, kind, attacks, weapon) in [
        (5027, 0x2D, 3, Some(4), axe),
        (DAGGER, 0x25, 6, Some(160), dagger),
        (SPADONE, 0x2D, 11, Some(4), spadone),
        (CESTUS, 0x2D, 1, Some(1), cestus),
        (HANDWRAPS, 0x2D, 1, Some(1), handwraps),
        (12747, 0x2D, 2, Some(6), ken),
        (12745, 0x2D, 5, Some(2), trident),
        (12741, 0x25, 8, None, bow),
        (12749, 0x25, 9, None, crossbow),
        (12746, 0x25, 10, None, atlatl),
        (315, 0x25, 10, None, throwing_dagger),
    ] {
        let item = test.give(class, 1).await;
        let info = appraise(&mut ari, item).await;
        assert_eq!(info.flags, flags);
        assert_eq!(info.weapon_profile, Some(weapon));
        let ints = info.int_properties.unwrap().table;
        assert_eq!(ints[&PropertyInt::WeaponType], kind);
        assert_eq!(ints.get(&PropertyInt::AttackType).copied(), attacks);
        let cleaves = (class == SPADONE).then_some(2);
        assert_eq!(ints.get(&PropertyInt::Cleaving).copied(), cleaves);
        let floats = info.float_properties.unwrap().table;
        assert_eq!(floats.len(), 1);
        let is_for_fists = [CESTUS, HANDWRAPS].contains(&class);
        let defense = if is_for_fists { 1.05 } else { 1.0 };
        assert_eq!(floats[&PropertyFloat::WeaponDefense], defense);
    }
}

/// Retail sent this about both.
#[tokio::test]
async fn examining_a_wand_shows_what_it_adds_to_skills() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let wand = test.give(TRAINING_WAND, 1).await;
    let texts = [
        (
            PropertyString::Use,
            "Use Oil of Rendering on this weapon to create an Academy Wand.",
        ),
        (
            PropertyString::ShortDesc,
            "A basic wand forged in the Strathelar Training Academy. This item can be used on an item hook.",
        ),
    ];
    let mut expected = Seen::new(&[(VALUE, 25), (BURDEN, 50)], &texts);
    expected.flags |= 0x4;
    expected.floats = [
        (PropertyFloat::WeaponDefense as u32, 1.0),
        (PropertyFloat::ManaConversionMod as u32, 0.0),
    ]
    .into();
    assert_eq!(examine(&mut ari, wand).await, expected);

    let orb = test.give(ORB, 1).await;
    let numbers = [
        (VALUE, 1000),
        (BURDEN, 50),
        (PropertyInt::ItemSpellcraft, 225),
        (PropertyInt::ItemCurMana, 1500),
        (PropertyInt::ItemMaxMana, 1500),
        (PropertyInt::AppraisalItemSkill, 34), // War Magic
        (PropertyInt::ItemSkillLevelLimit, 200),
    ];
    let text = "An orb of the type carried by the Yalaini Order of Hieromancers, as an emblem of their station.";
    let mut expected = Seen::new(&numbers, &[(PropertyString::LongDesc, text)]);
    expected.flags |= 0x14;
    expected.floats = [
        (PropertyFloat::ManaRate as u32, f64::from(-0.05_f32)),
        (PropertyFloat::WeaponDefense as u32, 1.0),
        (PropertyFloat::ManaConversionMod as u32, f64::from(0.05_f32)),
    ]
    .into();
    // Willpower Self VI, Focus Self VI and War Magic Mastery Self VI
    expected.spells = vec![1450, 1426, 634];
    assert_eq!(examine(&mut ari, orb).await, expected);
}

/// As in the captures, where someone's staff also had a material and a workmanship. The spell that
/// it casts when it's used comes before those for whoever holds it.
#[tokio::test]
async fn examining_a_staff_shows_the_spell_that_it_casts() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let staff = test.fill(&[special(STAFF, staff_of_frost())]).await[0];
    let numbers = [
        (VALUE, 1398),
        (BURDEN, 50),
        (PropertyInt::ItemSpellcraft, 103),
        (PropertyInt::ItemCurMana, 521),
        (PropertyInt::ItemMaxMana, 521),
        (PropertyInt::ItemDifficulty, 103),
    ];
    let mut expected = Seen::new(&numbers, &[(PropertyString::LongDesc, "Staff of Frost")]);
    expected.flags |= 0x14;
    expected.floats = [
        (PropertyFloat::ManaRate as u32, f64::from(-0.025_f32)),
        (PropertyFloat::WeaponDefense as u32, 1.04),
        (PropertyFloat::ManaConversionMod as u32, f64::from(0.01_f32)),
    ]
    .into();
    expected.spells = vec![28, 1477, 558, 3254];
    assert_eq!(examine(&mut ari, staff).await, expected);
}

/// Of the 48 that were examined in the captures, 10 had no spells.
#[tokio::test]
async fn examining_a_plain_staff_shows_no_magic() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let staff = Values {
        value: Some(323),
        material: Some(MaterialType::Silver as u32),
        workmanship: Some(4),
        melee_defense: Some(3),
        mana_conversion: Some(1),
        ..Values::default()
    };
    let staff = test.fill(&[special(STAFF, staff)]).await[0];
    let numbers = [
        (VALUE, 323),
        (BURDEN, 50),
        (PropertyInt::ItemWorkmanship, 4),
        (PropertyInt::MaterialType, MaterialType::Silver as i32),
        (PropertyInt::AppraisalLongDescDecoration, 1),
    ];
    let mut expected = Seen::new(&numbers, &[(PropertyString::LongDesc, "Staff")]);
    expected.flags |= 0x4;
    expected.floats = [
        (PropertyFloat::WeaponDefense as u32, 1.03),
        (PropertyFloat::ManaConversionMod as u32, f64::from(0.01_f32)),
    ]
    .into();
    assert_eq!(examine(&mut ari, staff).await, expected);
}

/// Retail sent the same two properties about other wands. The client makes a text of them,
/// also with what it does to players.
#[tokio::test]
async fn examining_a_wand_shows_what_it_adds_to_war_spells() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let orb = test.give(SEARING_ORB, 1).await;
    let numbers = [
        (VALUE, 200),
        (BURDEN, 50),
        (PropertyInt::DamageType, 0x20), // Acid
    ];
    let mut expected = Seen::new(&numbers, &[]);
    expected.flags |= 0x4;
    expected.floats = [
        (PropertyFloat::WeaponDefense as u32, 1.0),
        (PropertyFloat::ManaConversionMod as u32, 0.0),
        (
            PropertyFloat::ElementalDamageMod as u32,
            f64::from(1.02_f32),
        ),
    ]
    .into();
    assert_eq!(examine(&mut ari, orb).await, expected);
}

/// Pathwarden Gauntlets and Robe
const GAUNTLETS: u32 = 33606;
const ROBE: u32 = 40439;

/// All numbers and the order of the spells are what retail sent about these.
#[tokio::test]
async fn examining_an_item_with_spells_shows_them_and_its_mana() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    for (class, flags, spells, [spellcraft, mana, difficulty], rate) in [
        // Impenetrability II, Focus Self II and Willpower Self II
        (
            HELM,
            0x9D,
            vec![1482, 1422, 1446],
            [100, 1000, 0],
            ARMOR_RATE,
        ),
        // Impenetrability II and Coordination Self II
        (
            GAUNTLETS,
            0x9D,
            vec![1482, 1374],
            [100, 1000, 0],
            ARMOR_RATE,
        ),
        // Also Endurance Self II and Strength Self II
        (
            ROBE,
            0x95,
            vec![1350, 1482, 1422, 1446, 1328],
            [100, 1000, 0],
            ARMOR_RATE,
        ),
        // Augmented Understanding II
        (TRINKET, 0x1D, vec![5154], [50, 6000, 15], -0.049_f32),
    ] {
        let item = test.give(class, 1).await;
        let seen = examine(&mut ari, item).await;
        assert_eq!(seen.flags, flags, "{class}");
        assert_eq!(seen.spells, spells);
        for (key, expected) in [
            (PropertyInt::ItemSpellcraft, spellcraft),
            (PropertyInt::ItemCurMana, mana),
            (PropertyInt::ItemMaxMana, mana),
            (PropertyInt::ItemDifficulty, difficulty),
        ] {
            assert_eq!(seen.ints.get(&(key as u32)), Some(&expected), "{class}");
        }
        let rates = [(PropertyFloat::ManaRate as u32, f64::from(rate))];
        assert_eq!(seen.floats, rates.into());
    }
}

const ARMOR_RATE: f32 = -0.033_333_3;

/// Retail told clients which part of its mana an item still had. About items without
/// mana, and about what isn't there, it said that it couldn't.
#[tokio::test]
async fn a_client_learns_how_much_mana_an_item_has_left() {
    let test = Test::new().await;
    let used = |mana| {
        let values = Values {
            mana: Some(mana),
            ..Values::default()
        };
        special(HELM, values)
    };
    let new = |class| NewItem::new(class, 1);
    let items = [new(HELM), used(250), used(0), new(APPLE)];
    let items = test.fill(&items).await;
    let mut ari = test.play().await;
    for (item, mana, success) in [
        (items[0], 1.0, true),
        (items[1], 0.25, true),
        (items[2], 0.0, true),
        (items[3], 0.0, false),
        (0x9000_0000, 0.0, false),
    ] {
        let received = ari.send(query_mana(item)).await;
        let answer = event(&received, GameEvent::ItemQueryItemManaResponse);
        let answer: ItemQueryItemManaResponse = read(answer);
        assert_eq!(answer.object_id, ObjectId(item));
        assert_eq!((answer.mana, answer.success), (mana, success));
    }
    // That's what clients ask when nothing is selected anymore.
    assert_eq!(ari.send(query_mana(0)).await, []);

    let left = |seen: Seen| seen.ints[&(PropertyInt::ItemCurMana as u32)];
    assert_eq!(left(examine(&mut ari, items[1]).await), 250);
    assert_eq!(left(examine(&mut ari, items[2]).await), 0);
}

fn query_mana(item: u32) -> Vec<u8> {
    action(GameAction::ItemQueryItemMana, &[item])
}

/// Each account has a limit, as asking reads what the character has.
#[tokio::test]
async fn nobody_can_ask_about_mana_all_the_time() {
    let test = Test::new().await;
    let helm = test.give(HELM, 1).await;
    let mut ari = test.play().await;
    let mut answers = 0;
    for _ in 0..30 {
        answers += ari.send(query_mana(helm)).await.len();
    }
    assert_eq!(answers, 20);
    test.server.wait(1);
    assert_eq!(ari.send(query_mana(helm)).await.len(), 1);
}

/// What only examining shows about the items that came with random treasure, from the captures.
#[tokio::test]
async fn treasure_says_what_it_is_for() {
    let drains = "Use on a magic item to destroy that item and drain its Mana.";
    let picks = "Use this item on a locked door or chest to pick the lock.";
    let test = Test::new().await;
    let mut ari = test.play().await;
    for (class, bonus, text) in [
        (629, Some(75), None),                              // Adept Healing Kit
        (545, None, Some((PropertyString::Use, picks))),    // Reliable Lockpick
        (27331, None, Some((PropertyString::Use, drains))), // Minor Mana Stone
        (2434, None, Some((PropertyString::Use, drains))),  // Lesser Mana Stone
        (
            8329, // Lead Pea
            None,
            Some((PropertyString::ShortDesc, "A concentrated lead pea.")),
        ),
    ] {
        let id = test.give(class, 1).await;
        let seen = examine(&mut ari, id).await;
        let boost = seen.ints.get(&(PropertyInt::BoostValue as u32));
        assert_eq!(boost.copied(), bonus, "{class}");
        let expected = text.map(|(key, text)| (key as u32, text.to_string()));
        assert_eq!(seen.strings, expected.into_iter().collect(), "{class}");
    }
}
