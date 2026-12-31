//! Integration tests for salvaging items with an Ust. Messages and numbers are from retail
//! captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    GameAction, MaterialType, PropertyInt, PropertyString, S2CMessage, SkillId, WeenieError,
};
use asheron_rs::messages::s2c::ItemCreateObject;
use common::examining::*;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::skills;
use gromnie_server_core::store::Store;

const UST: u32 = 20646;
const GIRTH: u32 = 415;
const WAR_AXE: u32 = 31769;
const STEEL: MaterialType = MaterialType::Steel;
const SALVAGING: u32 = SkillId::Salvaging as u32;

// What someone got for one item, in "1_Making initial bag of Q6 steel.pcap.zst" (Frostfell),
// and an Ust from pkt_2017-1-21_1484985821_log.pcap.zst (Harvestgain). Without headers.
const RETAIL_RESULT: &str = "2800000000000000010000004000000000000000000018400500000000000000";
const RETAIL_BAG: &str = "bd2a0ddd11010101ef0bf30b000000900f891f009a020000011802001404000065000000140000202b000034810100020100000000000000000000000000000001000000187c28d10b0053616c76616765202835290000000152c3260000004012000000910600000800080006000000050064000100010043b013500000c04064000900d526400000000000";
const RETAIL_UST: &str = "8720c0c011000000011802001404000065000000140000202b0000345c0d00020000000000000000000000000000000046000000187020100300557374000000a650ba2600000020120000000a00000008000000010001007b20c0c00a000200";

fn bytes(hex: &str) -> Vec<u8> {
    let digits = hex.as_bytes().chunks(2);
    let digits = digits.map(|two| std::str::from_utf8(two).unwrap());
    let numbers = digits.map(|two| u8::from_str_radix(two, 16).unwrap());
    numbers.collect()
}

/// Only what the client gets for this item is different, not how it looks: retail also sent
/// palettes, and that there's one in the stack.
fn is_as_in_retail(ours: &ItemCreateObject, retail: &str) {
    let mut ours = ours.weenie_description.clone();
    let retail = read::<ItemCreateObject>(&bytes(retail)).weenie_description;
    ours.container_id = retail.container_id;
    ours.header = retail.header;
    ours.stack_size = retail.stack_size;
    ours.max_stack_size = retail.max_stack_size;
    assert_eq!(ours, retail);
}

fn salvage(tool: u32, items: &[u32]) -> Vec<u8> {
    let count = u32::try_from(items.len()).unwrap();
    let numbers = [&[tool, count], items].concat();
    action(GameAction::InventoryCreateTinkeringTool, &numbers)
}

fn made_of(class: u32, material: MaterialType, value: u32, workmanship: u32) -> NewItem {
    let values = Values {
        value: Some(value),
        material: Some(material as u32),
        workmanship: Some(workmanship),
        ..Values::default()
    };
    special(class, values)
}

fn girth(value: u32, workmanship: u32) -> NewItem {
    made_of(GIRTH, STEEL, value, workmanship)
}

/// Ari has these, and this much skill, which nothing else adds to.
async fn workshop(level: u32, items: &[NewItem]) -> (Test, Player, Vec<u32>) {
    let test = Test::new().await;
    let mut stats = CharacterStats::new();
    let salvaging = skills::info(SALVAGING).unwrap();
    stats.available_experience = u64::from(u32::MAX);
    while stats.skill_level(salvaging).unwrap() < level {
        stats.raise_skill(salvaging, 100).unwrap();
    }
    assert_eq!(stats.skill_level(salvaging), Some(level));
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test.fill(items).await;
    let ari = test.play().await;
    (test, ari, ids)
}

/// What the client is told about the last new item.
fn created(received: &[Received]) -> ItemCreateObject {
    let opcode = S2CMessage::ItemCreateObject as u32;
    let mut created = received.iter().filter(|(other, _)| *other == opcode);
    read(&created.next_back().unwrap().1)
}

#[tokio::test]
async fn steel_armor_becomes_a_bag_of_steel() {
    let items = [NewItem::new(UST, 1), girth(11_618, 6)];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let [ust, girth] = ids[..] else { panic!() };
    let received = ari.send(salvage(ust, &[girth])).await;
    let bag = girth + 1;
    assert_eq!(
        told(&received),
        [
            Told::Burden(10 + 100),
            Told::Gone(girth),
            Told::Salvaged(SALVAGING, vec![], vec![(STEEL, 6.0, 5)]),
            Told::New(bag, test.ari, 1),
        ]
    );
    let retail = bytes(RETAIL_RESULT);
    let mut events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    assert_eq!(events.next().unwrap().1[12..], retail);
    let created = created(&received);
    is_as_in_retail(&created, RETAIL_BAG);
    let created = created.weenie_description;
    assert_eq!(created.name, "Salvage (5)");
    assert_eq!(created.value, Some(1681));
    assert_eq!(
        (created.structure, created.max_structure),
        (Some(5), Some(100))
    );
    assert_eq!(created.workmanship, Some(6.0));
    assert_eq!(created.material, Some(STEEL));
    assert_eq!(created.burden, Some(100));
    assert_eq!(test.has().await, [(ust, 1, 0), (bag, 1, 0)]);

    // As one with 75 workmanship from 10 items was in the captures
    let info = examine(&mut ari, bag).await;
    let use_text = "Apply this material to treasure-generated armor to increase the armor's armor level by 20. This material cannot be used on Covenant Armor.";
    let expected = Seen::new(
        &[
            (PropertyInt::Bonded, 1),
            (PropertyInt::MaterialType, STEEL as i32),
            (VALUE, 1681),
            (BURDEN, 100),
            (PropertyInt::ItemWorkmanship, 6),
            (PropertyInt::NumItemsInMaterial, 1),
        ],
        &[
            (PropertyString::Use, use_text),
            (
                PropertyString::ShortDesc,
                "A bar of steel material salvaged from old items.",
            ),
        ],
    );
    assert_eq!(info, expected);
}

/// In the captures, what goes over 100 units is lost, but all of the value counts.
#[tokio::test]
async fn bags_are_combined_and_hold_at_most_100_units() {
    let mut items = vec![NewItem::new(UST, 1)];
    items.extend((0..19).map(|_| girth(20_000, 7))); // 6 units each
    items.push(girth(3_000, 4));
    let (test, mut ari, ids) = workshop(140, &items).await;
    let (ust, last) = (ids[0], ids[20]);
    let first = last + 1;
    let received = ari.send(salvage(ust, &ids[1..20])).await;
    let results = vec![(STEEL, 7.0, 100)];
    assert_eq!(
        told(&received)[20],
        Told::Salvaged(SALVAGING, vec![], results)
    );
    let bag = created(&received).weenie_description;
    assert_eq!((&*bag.name, bag.value), ("Salvage (100)", Some(54_974)));

    ari.send(salvage(ust, &[last])).await;
    let second = first + 1;
    let received = ari.send(salvage(ust, &[first, second])).await;
    let both = first + 2;
    let average = f64::from(19 * 7 + 4) / 20.0;
    assert_eq!(
        told(&received),
        [
            Told::Burden(10 + 100),
            // Retail always started with the last one.
            Told::Gone(second),
            Told::Gone(first),
            Told::Salvaged(SALVAGING, vec![], vec![(STEEL, average, 100)]),
            Told::New(both, test.ari, 1),
        ]
    );
    let bag = created(&received).weenie_description;
    let value = 54_974 + 435;
    assert_eq!((&*bag.name, bag.value), ("Salvage (100)", Some(value)));
    assert_eq!(bag.workmanship, Some(average as f32));
    let info = examine(&mut ari, both).await;
    assert_eq!(info.ints[&(PropertyInt::ItemWorkmanship as u32)], 137);
    assert_eq!(info.ints[&(PropertyInt::NumItemsInMaterial as u32)], 20);

    // Asked twice, as in the captures
    let again = ari.send(salvage(ust, &[first, second])).await;
    let refused = Told::Salvaged(SALVAGING, vec![first, second], vec![]);
    assert_eq!(told(&again), [refused]);
    assert_eq!(test.has().await, [(ust, 1, 0), (both, 1, 0)]);
}

#[tokio::test]
async fn a_bag_is_worth_at_most_75_000() {
    let items = [NewItem::new(UST, 1), girth(400_000, 1), girth(400_000, 1)];
    let (_test, mut ari, ids) = workshop(140, &items).await;
    let received = ari.send(salvage(ids[0], &ids[1..])).await;
    let bag = created(&received).weenie_description;
    assert_eq!(bag.value, Some(75_000));
}

/// The best tinkering skill counts if it gives as much, even without training.
#[tokio::test]
async fn tinkering_skills_help() {
    let items = [NewItem::new(UST, 1), girth(1_000, 4)];
    let (test, _, ids) = workshop(10, &items).await;
    let mut stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    stats.attributes[4].innate = 1_000; // Focus
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = test.play().await;
    let told = tell(&mut ari, salvage(ids[0], &ids[1..])).await;
    // No more units than its workmanship
    let skill = SkillId::MagicItemTinkering as u32;
    let expected = Told::Salvaged(skill, vec![], vec![(STEEL, 4.0, 4)]);
    assert_eq!(told[2], expected);
}

#[tokio::test]
async fn only_what_has_a_known_material_is_salvaged() {
    let items = [
        NewItem::new(UST, 1),
        NewItem::new(GIRTH, 1),
        made_of(WAR_AXE, MaterialType::Iron, 1_000, 4),
        girth(1_000, 4),
        NewItem::new(APPLE, 5),
    ];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let [ust, plain, axe, steel, apples] = ids[..] else {
        panic!()
    };
    let nothing = 0x8FFF_FFFF;
    let all = [plain, axe, steel, steel, apples, nothing, ust, test.ari];
    let told = tell(&mut ari, salvage(ust, &all)).await;
    // One is only salvaged once.
    let refused = vec![plain, axe, apples, nothing, ust, test.ari];
    let results = vec![(STEEL, 4.0, 3)];
    assert_eq!(told[1], Told::Gone(steel));
    assert_eq!(told[2], Told::Salvaged(SALVAGING, refused, results));
    let has: Vec<_> = test.has().await.iter().map(|item| item.0).collect();
    assert_eq!(has, [ust, plain, axe, apples, apples + 1]);
}

/// The bag is as in a capture from Harvestgain, apart from its number of units, its value and
/// its workmanship.
#[tokio::test]
async fn pine_items_become_a_bag_of_pine() {
    const RETAIL_PINE: &str = "f1dc41c811010101ef0bf20b000000900f891f009a020000011802001404000065000000140000202b000034810100020000000000000000000000000000000001000000187c28d10c0053616c7661676520283637290000fe51c1260000004012000000640c0000080008008f8900004300640001000100a30012506666864064000900d3264c0000000000";
    let axe = made_of(WAR_AXE, MaterialType::Pine, 1_000, 4);
    let items = [NewItem::new(UST, 1), axe, girth(1_000, 4)];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let [ust, axe, girth] = ids[..] else { panic!() };
    // Only one material at a time
    let received = ari.send(salvage(ust, &[axe, girth])).await;
    let results = vec![(MaterialType::Pine, 4.0, 3)];
    let told = told(&received);
    assert_eq!(told[2], Told::Salvaged(SALVAGING, vec![girth], results));
    let mut created = created(&received);
    let bag = girth + 1;
    assert_eq!(test.has().await, [(ust, 1, 0), (girth, 1, 0), (bag, 1, 0)]);
    let about = &mut created.weenie_description;
    assert_eq!(about.name, "Salvage (3)");
    about.name = "Salvage (67)".into();
    about.value = Some(3172);
    about.structure = Some(67);
    about.workmanship = Some(4.2);
    is_as_in_retail(&created, RETAIL_PINE);
    let strings = examine(&mut ari, bag).await.strings;
    let strings: Vec<_> = strings.values().map(|text| &**text).collect();
    assert_eq!(
        strings,
        [
            "Apply this material to a treasure-generated item to reduce the item's value by 25%.",
            "A bundle of pine material salvaged from old items.",
        ]
    );
}

#[tokio::test]
async fn it_takes_an_ust_that_one_has() {
    let items = [girth(1_000, 4), NewItem::new(DAGGER, 1)];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let [girth, dagger] = ids[..] else { panic!() };
    let before = test.has().await;
    let not_mine = WeenieError::YouDoNotOwnThatSalvageTool;
    for (tool, error) in [
        (dagger, WeenieError::NotASalvageTool),
        (0, not_mine.clone()),
        (0x8FFF_FFFF, not_mine),
    ] {
        let told = tell(&mut ari, salvage(tool, &[girth])).await;
        assert_eq!(told, [Told::Mistake(error)]);
    }
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn worn_and_offered_items_stay() {
    let items = [NewItem::new(UST, 1), girth(1_000, 4), girth(1_000, 4)];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let [ust, worn, offered] = ids[..] else {
        panic!()
    };
    let bo = test.server.add("bob", "Bo").await;
    let _bob = test.server.enter("bob", bo).await;
    ari.pushed();
    tell(&mut ari, wear(worn, asheron_rs::enums::EquipMask::ABDOMEN)).await;
    let open = action(GameAction::TradeOpenTradeNegotiations, &[bo]);
    tell(&mut ari, open).await;
    let offer = action(GameAction::TradeAddToTrade, &[offered, 0]);
    assert_eq!(tell(&mut ari, offer).await, [Told::Offers(offered)]);
    let before = test.has().await;
    let told = tell(&mut ari, salvage(ust, &[worn, offered])).await;
    assert_eq!(
        told,
        [
            Told::Mistake(WeenieError::YouCannotSalvageItemsInTrading),
            Told::Salvaged(SALVAGING, vec![worn, offered], vec![]),
        ]
    );
    assert_eq!(test.has().await, before);
}

/// Only an operator could make several of one. They would only count as one, and all be gone.
#[tokio::test]
async fn nobody_loses_several_of_one() {
    let several = NewItem {
        amount: 3,
        ..girth(1_000, 4)
    };
    let items = [NewItem::new(UST, 1), several];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let before = test.has().await;
    let told = tell(&mut ari, salvage(ids[0], &ids[1..])).await;
    assert_eq!(told, [Told::Salvaged(SALVAGING, vec![ids[1]], vec![])]);
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn nothing_is_lost_if_it_cannot_be_stored() {
    let items = [NewItem::new(UST, 1), girth(1_000, 4)];
    let (test, mut ari, ids) = workshop(140, &items).await;
    let before = test.has().await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let told = tell(&mut ari, salvage(ids[0], &ids[1..])).await;
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(told, [Told::Salvaged(SALVAGING, vec![ids[1]], vec![])]);
    assert_eq!(test.has().await, before);
    // Nor by a message that makes no sense
    let mut broken = salvage(ids[0], &ids[1..]);
    broken.truncate(broken.len() - 2);
    ari.send(broken).await;
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn an_ust_is_as_in_retail() {
    let test = Test::new().await;
    let ust = test.fill(&[NewItem::new(UST, 1)]).await[0];
    let mut ari = test.server.log_in("alice").await;
    let created = created(&ari.enter(test.ari).await);
    assert_eq!(created.object_id.0, ust);
    is_as_in_retail(&created, RETAIL_UST);
    let expected = Seen::new(
        &[(VALUE, 10), (BURDEN, 10)],
        &[
            (
                PropertyString::Use,
                "Use to salvage materials from treasure items.",
            ),
            (
                PropertyString::ShortDesc,
                "A tool used to extract materials from treasure items.",
            ),
        ],
    );
    assert_eq!(examine(&mut ari, ust).await, expected);
}
