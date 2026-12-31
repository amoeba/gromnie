//! Integration tests for Summoning, with the Mud Golem as the example.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    ChatFragmentType, CreatureType, GameAction, IconHighlight, ItemType, PropertyBool,
    PropertyFloat, PropertyInt, PropertyString, SkillId, Usable,
};
use asheron_rs::gameevents::{CommunicationHearDirectSpeech, VendorVendorInfo};
use asheron_rs::types::ItemProfile;
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::{CHOICE, create, object, tables};
use common::vendors::*;
use common::*;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};

const ESSENCE: u32 = 48886;
const ESSENCE_LOOK: u32 = 0x1000_0178;
const ESSENCE_SETUP: u32 = 0x0200_0181;
/// The first thing that the only vendor sells
const FOR_SALE: u32 = 0x7F00_0000;
const GREETING: &str = "Wish to learn the ways of the geomancer do you?";

/// Asenala, where players arrive, and looking at them. She greets everyone.
fn asenala() -> NpcRecord {
    let there = vendor();
    let asenala = temporary().into_iter().find(|it| it.class == 49518);
    greets_everyone(NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        qw: there.qw,
        qz: there.qz,
        ..asenala.unwrap()
    })
}

/// What the client's files have for the essence, with one of its colors.
fn looks() -> Tables {
    let changes = Changes {
        textures: vec![(0, 0x0500_0F90, 0x0500_0F95)],
        parts: vec![(0, 0x0100_029A)],
    };
    let dye = Dye {
        palettes: vec![0x0400_0BF7],
        ranges: vec![(0, 0)],
    };
    let color = Color {
        icon: 0,
        dyes: vec![dye],
    };
    let look = Clothing {
        fits: [(ESSENCE_SETUP, changes)].into(),
        colors: [(20, color)].into(),
    };
    let mut tables = tables();
    tables.clothing.insert(ESSENCE_LOOK, look);
    tables
}

/// Take this many charges out of one of Ari's essences.
async fn take_charges(test: &Test, essence: u32, charges: usize) {
    let store = &test.store.inner;
    let known = by_class(store.item_definitions(&[ESSENCE]).await.unwrap());
    for _ in 0..charges {
        let items = store.list_items(test.ari).await.unwrap();
        let used = Inventory::new(items, &known).0.use_once(essence).unwrap();
        let stored = store.make_deal(test.ari, &used.deal).await.unwrap();
        assert!(stored.is_some());
    }
}

/// All of it is from the captures, where it was the same in all 68 messages about such essences.
#[tokio::test]
async fn an_essence_looks_as_in_the_captures() {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let essence = test.give(ESSENCE, 1).await;
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    let object = object(&received, essence).unwrap();

    let weenie = &object.weenie_description;
    assert_eq!(weenie.name, "Mud Golem Essence");
    assert_eq!(weenie.type_, ItemType::MISC);
    assert_eq!(weenie.behavior.bits(), 0x0400_0012);
    // With 0x4000 for the pack that it's in
    assert_eq!(weenie.header, 0x4028_4C98);
    assert_eq!(weenie.header2, Some(7));
    let icons = [
        Some(weenie.icon.0),
        weenie.icon_overlay.map(|it| it.0),
        weenie.icon_underlay.map(|it| it.0),
    ];
    assert_eq!(icons, [0x741F, 0x742D, 0x7420].map(Some));
    assert_eq!((weenie.value, weenie.burden), (Some(5), Some(50)));
    assert_eq!(weenie.useability, Some(Usable::SOURCE_CONTAINED));
    assert_eq!(weenie.target_type, Some(ItemType::CREATURE));
    assert_eq!(weenie.effects, Some(IconHighlight::MAGICAL));
    assert_eq!(
        (weenie.structure, weenie.max_structure),
        (Some(50), Some(50))
    );
    let cooldown = (weenie.cooldown_id, weenie.cooldown_duration);
    assert_eq!(cooldown, (Some(213), Some(45.0_f64.to_bits())));

    let physics = &object.physics_description;
    assert_eq!((physics.flags, physics.state.bits()), (0x2_1881, 0x414));
    assert_eq!(physics.setup_id.as_ref().unwrap().0, ESSENCE_SETUP);
    assert_eq!(physics.scale, Some(0.4));
    assert_eq!(physics.sound_id.as_ref().unwrap().0, 0x2000_0014);
    assert_eq!(physics.physics_script_id.as_ref().unwrap().0, 0x3400_002B);

    let look = &object.object_description;
    assert_eq!(look.palette.as_ref().unwrap().0, 0x0BEF);
    let [dye] = &look.subpalettes[..] else {
        panic!("{look:?}");
    };
    assert_eq!((dye.palette.0, dye.offset, dye.num_colors), (0x0BF7, 0, 0));
    let [texture] = &look.tm_changes[..] else {
        panic!("{look:?}");
    };
    let texture = (
        texture.part_index,
        texture.old_tex_id.0,
        texture.new_tex_id.0,
    );
    assert_eq!(texture, (0, 0x0F90, 0x0F95));
    let [part] = &look.ap_changes[..] else {
        panic!("{look:?}");
    };
    assert_eq!((part.part_index, part.part_id.0), (0, 0x029A));
}

/// All 35 examinations of one in the captures had these, and nothing about a mastery or a level.
#[tokio::test]
async fn examining_an_essence_shows_its_charges_and_the_skill() {
    let test = Test::new().await;
    let essence = test.give(ESSENCE, 1).await;
    let mut ari = test.play().await;
    let info = appraise(&mut ari, essence).await;
    let bools = info.bool_properties.unwrap().table;
    assert_eq!(
        bools,
        [(PropertyBool::IsSellable, true)].into_iter().collect()
    );

    let text = "Use this essence to summon or dismiss your Mud Golem.";
    let mut expected = Seen::new(
        &[
            (BURDEN, 50),
            (VALUE, 5),
            (PropertyInt::Bonded, 1),
            (PropertyInt::Attuned, 0),
            (PropertyInt::MaxStructure, 50),
            (PropertyInt::Structure, 50),
            (PropertyInt::SharedCooldown, 213),
            (PropertyInt::UseRequiresSkill, SkillId::Summoning as i32),
            (PropertyInt::UseRequiresSkillLevel, 50),
        ],
        &[(PropertyString::Use, text)],
    );
    let cooldown = PropertyFloat::CooldownDuration as u32;
    expected.floats.insert(cooldown, 45.0);
    let seen = examine(&mut ari, essence).await;
    // Bools and floats
    expected.flags |= 0x2 | 0x4;
    assert_eq!(seen, expected);
}

/// So it was all 3,258 times that the captures show a used one, of 540 essences.
#[tokio::test]
async fn a_used_essence_is_worth_as_much_as_a_new_one() {
    let test = customer(vec![asenala()]).await;
    let essence = test.give(ESSENCE, 1).await;
    take_charges(&test, essence, 45).await;
    let mut ari = test.play().await;
    let seen = examine(&mut ari, essence).await;
    assert_eq!(seen.ints[&(PropertyInt::Structure as u32)], 5);
    assert_eq!(seen.ints[&(VALUE as u32)], 5);

    // 0.9 times 5, rounded down
    let received = ari.send(sell_to(asenala().id, &[(essence, 1)])).await;
    assert!(
        about_items(&received).contains(&Told::Coins(104)),
        "{received:?}"
    );
    let resold = &window(&received)[1];
    let weenie = &resold.weenie_description;
    assert_eq!((resold.object_id.0, weenie.value), (essence, Some(5)));
    assert_eq!(weenie.structure, Some(5));

    let received = ari.send(buy_from(asenala().id, &[(essence, 1)])).await;
    assert!(
        about_items(&received).contains(&Told::Coins(4)),
        "{received:?}"
    );
    let seen = examine(&mut ari, essence).await;
    assert_eq!(seen.ints[&(PropertyInt::Structure as u32)], 5);
}

/// What the client is told about items, apart from the vendor's window.
fn about_items(received: &[Received]) -> Vec<Told> {
    let other = [USED, SHOP, REASON, SOUND];
    let messages = received
        .iter()
        .filter(|it| !other.contains(&common::vendors::event(it)));
    told(&messages.cloned().collect::<Vec<_>>())
}

/// What the vendor's window has.
fn window(received: &[Received]) -> Vec<asheron_rs::types::ItemProfileTypeNeg1> {
    let windows = events(received, SHOP);
    assert_eq!(windows.len(), 1, "one window");
    let window: VendorVendorInfo = read(&windows[0]);
    let items = window.items.list.into_iter().map(|item| match item {
        ItemProfile::TypeNeg1(item) => item,
        other => panic!("not what retail sent: {other:?}"),
    });
    items.collect()
}

/// On the terms of all 59 captured windows. She had six more essences there.
#[tokio::test]
async fn asenala_sells_the_essence_for_100_pyreals() {
    let test = customer(vec![asenala()]).await;
    let mut ari = test.play().await;
    let using = action(GameAction::InventoryUseEvent, &[asenala().id]);
    let received = ari.send(using).await;
    let terms: VendorVendorInfo = read(&events(&received, SHOP)[0]);
    let terms = terms.profile;
    assert_eq!(terms.categories.bits(), 2_656_384);
    assert_eq!((terms.min_value, terms.max_value), (0, 1_000_000));
    assert_eq!((terms.buy_price, terms.sell_price), (0.9, 20.0));
    assert!(terms.deals_magic);
    let [essence] = &window(&received)[..] else {
        panic!("{received:?}");
    };
    assert_eq!((essence.packed_amount, essence.object_id.0), (-1, FOR_SALE));
    let weenie = &essence.weenie_description;
    assert_eq!((weenie.weenie_class_id.0, weenie.value), (ESSENCE, Some(5)));
    assert_eq!(
        (weenie.structure, weenie.max_structure),
        (Some(50), Some(50))
    );

    let speech = asheron_rs::enums::GameEvent::CommunicationHearDirectSpeech as u32;
    let said: CommunicationHearDirectSpeech = read(&events(&received, speech)[0]);
    assert_eq!((&*said.message, &*said.sender_name), (GREETING, "Asenala"));
    assert_eq!(said.type_, ChatFragmentType::Tell);

    let news = traded(&mut ari, buy_from(asenala().id, &[(FOR_SALE, 1)])).await;
    let is_all = |it: &Told| *it == Told::Coins(0);
    assert!(news.iter().any(is_all), "{news:?}");
    let has = test.store.inner.list_items(test.ari).await.unwrap();
    assert!(has.iter().any(|item| item.class == ESSENCE));
}

/// Her own place, and what clients were told about her all 1,349 times in the captures. Her looks are
/// tested with the other NPCs'.
#[tokio::test]
async fn players_see_asenala_as_retail_showed_her() {
    let asenala = temporary().into_iter().find(|it| it.class == 49518);
    let asenala = asenala.unwrap();
    let place = (asenala.cell, asenala.x, asenala.y, asenala.z);
    assert_eq!(place, (0xA9B4_011B, 155.743, 129.897, 69.00575));
    let store = MemoryStore::new().with_npcs(vec![asenala]);
    let test = Test::with_store(store).await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let seen = object(&received, 0x7A9B_4086).unwrap();
    let body = seen.physics_description;
    let ids = [body.setup_id, body.motion_id, body.sound_id].map(|id| id.unwrap().0);
    assert_eq!(ids, [0x0200_1A10, 0x0900_0207, 0x2000_0002]);
    assert_eq!(body.scale, Some(1.15));
    assert_eq!(seen.weenie_description.icon.0, 0x6E2E);
    let info = appraise(&mut ari, 0x7A9B_4086).await;
    let ints = info.int_properties.unwrap().table;
    let kind = CreatureType::Empyrean as i32;
    assert_eq!(ints[&PropertyInt::CreatureType], kind);
}

/// All of this is from the captures.
#[tokio::test]
async fn asenala_is_a_geomancer() {
    let test = customer(vec![asenala()]).await;
    let mut ari = test.play().await;
    let info = appraise(&mut ari, asenala().id).await;
    let ints = info.int_properties.unwrap().table;
    let expected = [
        (PropertyInt::CreatureType, CreatureType::Empyrean as i32),
        (PropertyInt::PlayerKillerStatus, 16),
        (PropertyInt::Level, 7),
    ];
    assert_eq!(ints, expected.into_iter().collect());
    let strings = info.string_properties.unwrap().table;
    assert_eq!(strings[&PropertyString::Template], "Geomancer");
    let creature = info.creature_profile.unwrap();
    assert_eq!((creature.health, creature.health_max), (80, 80));
}

/// Both new characters with the skill in the captures had one, and so it is in ACE's
/// `starterGear.json`.
#[tokio::test]
async fn an_essence_from_character_creation_is_full() {
    let (server, store) = common::looks::server();
    let choice = common::looks::Choice {
        skills: &[(SkillId::Summoning as u32, 2)],
        ..CHOICE
    };
    let id = create(&server, "Novice", choice).await;
    let received = server.log_in("Novice").await.enter(id).await;
    let items = store.inner.list_items(id).await.unwrap();
    let essence = items.iter().find(|it| it.class == ESSENCE).unwrap();
    let object = object(&received, essence.id).unwrap();
    assert_eq!(object.weenie_description.structure, Some(50));
}
