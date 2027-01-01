//! Integration tests for cloaks. What clients are told is from retail captures of January 2017.
//! How they look on whoever wears them, and how players hide them, is in `clothes.rs`.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{PropertyInt, WeenieError};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::ObjectId;
use common::examining::appraise;
use common::items::*;
use common::looks::object;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::{Own, Values};
use gromnie_server_core::looks::clothing::Clothing;
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::store::{MemoryStore, Store};

const CHEVRON_CLOAK: u32 = 44850;

/// What retail told clients about a Cloak of highest level 1 that someone had in a pack, without
/// the IDs of both, and when someone examined it. It had another set, so that number is the one of
/// Melee Defense here.
const PLAIN: [&str; 2] = [
    "0000000011000001000080BF48000000011802001404000065000000140000202B0000342A1B00020100000000000000000000000000000006000000984025C10500436C6F616B00008028AF00809070040000001200000031000000010000000100000000000000000000080000020000004040 4B000080346C080000000000",
    "000000008B200000010000000E0010006001000002000000A00000001E000000400100000200000013000000310000008300000008000000240000000F270000050000004B000000090100004700000069000000030000001C00000000000000AC000000010000009E000000070000009F000000010000003F0100000100000002000800040000008017B42C000000000500000000CA9A3B0000000001000800640000000000000001000800100000000500436C6F616B00CDCC4C3FCDCC4C3F0000803FCDCC4C3ECDCC4C3ECDCCCC3D0000803FCDCC4C3E",
];
/// The same for a Chevron Cloak of highest level 3, with Cloaked in Skill and Melee Defense.
const CHEVRON: [&str; 2] = [
    "00000000110001010021312331000080BF480000011802001404000065000000140000202B0000342A1B00020100000000000000000000000000000000000000984025C10D0043686576726F6E20436C6F616B00008032AF00809D7004000000120000009C1100000100000001000000000000000000000800000200000010414B000080366C050000000000",
    "000000009B300000010000000E0010006001000001000000A00000005A0000004001000002000000130000009C1100008300000005000000240000000F270000050000004B000000090100004700000069000000090000001C00000000000000AC000000010000009E000000070000009F000000010000003F01000003000000020008000400000000000000000000000500000000CA9A3B0000000001000800640000000000000001000800100000000D0043686576726F6E20436C6F616B000100080037000000791600000100000079160000CDCC4C3FCDCC4C3F0000803FCDCC4C3ECDCC4C3ECDCCCC3D0000803FCDCC4C3E",
];

fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex.bytes().filter(|it| *it != b' ').collect();
    let pairs = digits.chunks(2).map(|it| std::str::from_utf8(it).unwrap());
    pairs
        .map(|it| u8::from_str_radix(it, 16).unwrap())
        .collect()
}

/// What the client's data files have about how both look by themselves.
fn tables() -> Tables {
    let look = |textures| Clothing {
        fits: [(
            0x0200_1B2A,
            Changes {
                textures,
                parts: vec![(0, 0x0100_48BF)],
            },
        )]
        .into(),
        ..Clothing::default()
    };
    let chevron = vec![(0, 0x0500_3121, 0x0500_3123)];
    Tables {
        clothing: [
            (0x1000_07E7, look(Vec::new())),
            (0x1000_07EC, look(chevron)),
        ]
        .into(),
        ..Tables::default()
    }
}

/// Ari, whose character has this level.
async fn ari(level: u32) -> Test {
    let store = MemoryStore::new();
    store.set_look_tables(tables()).unwrap();
    let test = Test::with_store(store).await;
    let mut stats = CharacterStats::new();
    stats.level = level;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    test
}

fn parsed(text: &str) -> NewItem {
    NewItem {
        own: Some(Own::parse(&text.into()).expect("valid values")),
        ..NewItem::new(PLAIN_CLOAK, 1)
    }
}

#[tokio::test]
async fn cloaks_are_what_retail_said_they_are() {
    for (class, values, [created, examined]) in [
        (
            PLAIN_CLOAK,
            "value=49;material=8;workmanship=3;item_experience=750000000",
            PLAIN,
        ),
        (
            CHEVRON_CLOAK,
            "value=4508;material=5;workmanship=9;max_level=3",
            CHEVRON,
        ),
    ] {
        let test = ari(1).await;
        let item = NewItem {
            class,
            ..parsed(values)
        };
        let cloak = test.fill(&[item]).await[0];
        let mut player = test.server.log_in("alice").await;
        let received = player.enter(test.ari).await;
        let seen = object(&received, cloak).expect("it's in the pack");
        let mut expected: ItemCreateObject = read(&bytes(created));
        expected.object_id = ObjectId(cloak);
        expected.weenie_description.container_id = Some(ObjectId(test.ari));
        // How often it changed since it was there
        let (physics, seen_physics) =
            (&mut expected.physics_description, &seen.physics_description);
        physics.object_position_sequence = seen_physics.object_position_sequence;
        physics.object_instance_sequence = seen_physics.object_instance_sequence;
        assert_eq!(seen, expected, "{class}");

        player.pushed();
        let mut expected: ItemSetAppraiseInfo = read(&bytes(examined));
        expected.object_id = ObjectId(cloak);
        assert_eq!(appraise(&mut player, cloak).await, expected, "{class}");
    }
}

#[tokio::test]
async fn players_need_a_level_for_each_highest_level_of_a_cloak() {
    for (values, needed) in [
        ("value=49", 30),
        ("max_level=1", 30),
        ("max_level=2", 60),
        ("max_level=3", 90),
        ("max_level=4", 120),
        ("max_level=5", 150),
    ] {
        let test = ari(needed - 1).await;
        let cloak = test.fill(&[parsed(values)]).await[0];
        let mut player = test.play().await;
        let told = tell(&mut player, wear(cloak, CLOAK_SLOT)).await;
        assert_eq!(told[0], Told::Refused(cloak, WeenieError::SkillTooLow));
        player.log_off().await;

        let test = ari(needed).await;
        let cloak = test.fill(&[parsed(values)]).await[0];
        let mut player = test.play().await;
        let told = tell(&mut player, wear(cloak, CLOAK_SLOT)).await;
        let expected = worn(cloak, test.ari, CLOAK_SLOT, None);
        assert_eq!(told, expected, "{values}");
        let seen = appraise(&mut player, cloak).await;
        let ints = seen.int_properties.unwrap().table;
        assert_eq!(ints[&PropertyInt::WieldDifficulty], needed as i32);
    }
}

/// It goes over everything else, and only one fits.
#[tokio::test]
async fn a_cloak_goes_with_other_clothes_but_not_with_another() {
    let test = ari(30).await;
    let new = |class| NewItem::new(class, 1);
    let items = [new(PLAIN_CLOAK), new(CHEVRON_CLOAK), new(SHIRT)];
    let [plain, chevron, shirt_id] = test.fill(&items).await[..] else {
        panic!("three items");
    };
    let mut player = test.play().await;
    for (item, slots) in [(shirt_id, shirt()), (plain, CLOAK_SLOT)] {
        let told = tell(&mut player, wear(item, slots)).await;
        assert_eq!(told, worn(item, test.ari, slots, None));
    }
    let before = test.has().await;
    tell(&mut player, wear(chevron, CLOAK_SLOT)).await;
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let in_slot = items
        .iter()
        .filter(|it| it.place == CLOAK_SLOT.bits() && it.container != 0);
    assert_eq!(in_slot.map(|it| it.id).collect::<Vec<_>>(), [plain]);
    assert_eq!(test.has().await, before);
}

/// As the operator writes them.
#[test]
fn cloaks_cant_have_levels_that_retail_ones_couldnt() {
    let is_valid = |text: &str| Own::parse(&text.into()).is_some();
    for text in [
        "max_level=0",
        "max_level=6",
        "item_experience=-1",
        "item_experience=1000000001",
        "max_level=1;item_experience=1000000001",
        "max_level=5;item_experience=31000000001",
        "item_experience=5;item_experience=5",
    ] {
        assert!(!is_valid(text), "{text}");
    }
    for text in [
        "max_level=1;item_experience=1000000000",
        "max_level=2;item_experience=3000000000",
        "max_level=5;item_experience=31000000000",
    ] {
        assert!(is_valid(text), "{text}");
    }
    let values = Values {
        max_level: Some(5),
        item_experience: Some(31_000_000_000),
        ..Values::default()
    };
    let own = Own::parse(&"max_level=5;item_experience=31000000000".into());
    assert_eq!(Own::new(values), own);
}
