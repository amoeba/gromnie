//! Integration tests for tinkering: using a full bag of salvage on an item.
//!
//! The messages and their texts are those of four successes and a failure in a retail capture from
//! Frostfell, and of three refusals in others, all from January 2017. Their order is that of 270
//! successes and 21 failures in the captures.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ConfirmationType, EquipMask, GameAction, GameEvent, ItemType, MaterialType, PropertyInt,
    PropertyString, S2CMessage, SkillId, WeenieError,
};
use asheron_rs::gameevents::CharacterConfirmationRequest;
use asheron_rs::messages::s2c::{ItemCreateObject, ItemUpdateObject};
use asheron_rs::types::PackedDWORD;
use common::examining::*;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::own::{Own, Values};
use gromnie_server_core::items::{Definition, NewItem};
use gromnie_server_core::skills;
use gromnie_server_core::store::Store;

const STEEL_BAG: u32 = 20993;
const PINE_BAG: u32 = 20990;
/// The full bag of granite that the Pathwardens gave.
const GRANITE_BAG: u32 = 33620;
/// The same with steel.
const FULL_STEEL_BAG: u32 = 33621;
/// One of fire opal, which only the operator gives.
const FIRE_OPAL_BAG: u32 = 29575;
const GIRTH: u32 = 415;
const WAR_AXE: u32 = 31769;
const LIGHT_CROSSBOW: u32 = 312;
const STAFF: u32 = 2547;
const UST: u32 = 20646;
/// `UseCraftingChanceOfSuccessDialog` in ACE's `CharacterOption`
const SHOW_CHANCE: u32 = 0x1A;

/// A full one, from this many items, whose workmanship is this much together
fn bag(workmanship: u32, items: u32) -> NewItem {
    bag_of(STEEL_BAG, MaterialType::Steel, workmanship, items)
}

fn bag_of(class: u32, material: MaterialType, workmanship: u32, items: u32) -> NewItem {
    let values = Values {
        value: Some(5000),
        material: Some(material as u32),
        workmanship: Some(workmanship),
        items: Some(items),
        ..Values::default()
    };
    special(class, values)
}

fn girth(tinkers: Option<u32>) -> NewItem {
    let values = Values {
        value: Some(2030),
        armor: Some(130),
        material: Some(MaterialType::Gold as u32),
        workmanship: Some(3),
        tinkers,
        ..Values::default()
    };
    special(GIRTH, values)
}

/// With armor, which clothes don't have here yet
fn clothes(class: u32) -> NewItem {
    let values = Values {
        armor: Some(10),
        workmanship: Some(3),
        ..Values::default()
    };
    special(class, values)
}

/// As the Pathwardens gave it
fn granite() -> NewItem {
    full_bag(GRANITE_BAG, MaterialType::Granite)
}

fn full_steel() -> NewItem {
    full_bag(FULL_STEEL_BAG, MaterialType::Steel)
}

fn full_bag(class: u32, material: MaterialType) -> NewItem {
    let values = Values {
        material: Some(material as u32),
        workmanship: Some(50),
        items: Some(10),
        ..Values::default()
    };
    special(class, values)
}

fn fire_opal() -> NewItem {
    let values = Values {
        material: Some(MaterialType::FireOpal as u32),
        workmanship: Some(100),
        items: Some(10),
        ..Values::default()
    };
    special(FIRE_OPAL_BAG, values)
}

/// As a Drudge Skulker leaves it, whose damage variance is that of all War Axes
fn axe(tinkers: Option<u32>) -> NewItem {
    let values = Values {
        value: Some(583),
        damage: Some(16),
        material: Some(MaterialType::Silver as u32),
        workmanship: Some(5),
        tinkers,
        ..Values::default()
    };
    special(WAR_AXE, values)
}

/// Ari has these, and has trained Armor and Item Tinkering, with this in all attributes.
async fn workshop(attributes: u32, items: &[NewItem]) -> (Test, Player, Vec<u32>) {
    let both = [SkillId::ArmorTinkering, SkillId::ItemTinkering];
    workshop_with(&both, attributes, items).await
}

/// The same, with only these skills trained
async fn workshop_with(
    trained: &[SkillId],
    attributes: u32,
    items: &[NewItem],
) -> (Test, Player, Vec<u32>) {
    let test = Test::new().await;
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = attributes;
    }
    for skill in trained {
        let skill = skills::info(skill.clone() as u32).unwrap();
        let price = skill.training_cost;
        stats.train_skill(skill, price, 1).unwrap();
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test.fill(items).await;
    let ari = test.play().await;
    (test, ari, ids)
}

/// Use an item on another, and wait until the clap is over. Returns what comes after it.
async fn tinker(player: &mut Player, source: u32, target: u32) -> Vec<Received> {
    let request = action(GameAction::InventoryUseWithTargetEvent, &[source, target]);
    let started = player.send(request).await;
    let clap = S2CMessage::MovementSetObjectMovement as u32;
    assert_eq!(opcodes(&started), [clap]);
    player.wake().await
}

/// The same, with the dialog. Returns its number and text.
async fn ask(player: &mut Player, source: u32, target: u32) -> (u32, String) {
    let option = action(
        GameAction::CharacterPlayerOptionChangedEvent,
        &[SHOW_CHANCE, 1],
    );
    assert!(player.send(option).await.is_empty());
    let received = tinker(player, source, target).await;
    let asked = event(&received, GameEvent::CharacterConfirmationRequest);
    let asked: CharacterConfirmationRequest = read(asked);
    assert_eq!(asked.confirmation_type, ConfirmationType::Craft);
    (asked.context_id, asked.text)
}

async fn say_yes(player: &mut Player, number: u32) -> Vec<Told> {
    let answer = [ConfirmationType::Craft as u32, number, 1];
    tell(
        player,
        action(GameAction::CharacterConfirmationResponse, &answer),
    )
    .await
}

#[tokio::test]
async fn steel_makes_armor_stronger() {
    let items = [bag(43, 6), girth(None)];
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let [bag, girth] = ids[..] else { panic!() };
    let before = examine(&mut ari, girth).await;
    let definitions = test.store.inner.item_definitions(&[GIRTH]).await;
    let Definition { icon, burden, .. } = definitions.unwrap().remove(0);
    let text = "Ari successfully applies the Steel Salvage (100) (workmanship 7.17) to the Gold Chainmail Girth.";
    assert_eq!(
        told(&without_practice(&tinker(&mut ari, bag, girth).await)),
        [
            Told::Burden(burden as i32),
            Told::TinkeredBy(girth, "Ari".into()),
            Told::Icon(girth, 0x0600_0000 | icon),
            Told::Crafted(text.into()),
            Told::Changed(girth, "Chainmail Girth".into(), 2030),
            Told::Gone(bag),
            Told::Used(WeenieError::None),
        ]
    );
    assert_eq!(test.has().await, [(girth, 1, 0)]);
    let mut expected = before;
    let ints = &mut expected.ints;
    ints.insert(PropertyInt::ArmorLevel as u32, 150);
    ints.insert(PropertyInt::NumTimesTinkered as u32, 1);
    let by = PropertyString::TinkerName as u32;
    expected.strings.insert(by, "Ari".into());
    assert_eq!(examine(&mut ari, girth).await, expected);
}

/// In the capture, that was after a dialog with 96 percent.
#[tokio::test]
async fn failing_destroys_both() {
    let items = [bag(10, 1), girth(Some(9))];
    let (test, mut ari, ids) = workshop(10, &items).await;
    let [bag, girth] = ids[..] else { panic!() };
    let (number, text) = ask(&mut ari, bag, girth).await;
    assert_eq!(
        text,
        "You determine that you have a 0 percent chance to succeed."
    );
    assert_eq!(test.has().await, [(bag, 1, 0), (girth, 1, 0)]);
    let text = "Ari fails to apply the Steel Salvage (100) (workmanship 10.00) to the Gold Chainmail Girth. The target is destroyed.";
    assert_eq!(
        say_yes(&mut ari, number).await,
        [
            Told::Burden(0),
            Told::Crafted(text.into()),
            Told::Gone(bag),
            Told::Gone(girth),
            Told::Used(WeenieError::None),
        ]
    );
    assert_eq!(test.has().await, []);
}

/// The first is in the captures, the other text is from the ACE-World database.
#[tokio::test]
async fn it_takes_a_full_bag_and_an_item_with_less_than_10_tinkers() {
    let steel = Values {
        material: Some(MaterialType::Steel as u32),
        workmanship: Some(3),
        ..Values::default()
    };
    let items = [
        bag(8, 1),
        girth(Some(10)),
        NewItem::new(UST, 1),
        special(GIRTH, steel),
        girth(Some(9)),
    ];
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let salvage = action(
        GameAction::InventoryCreateTinkeringTool,
        &[ids[2], 1, ids[3]],
    );
    tell(&mut ari, salvage).await;
    let not_full = ids[4] + 1;
    let before = test.has().await;
    for (bag, girth, text) in [
        (
            ids[0],
            ids[1],
            "The target item has been tinkered too many times already!",
        ),
        (not_full, ids[4], "The material is not complete!"),
    ] {
        let refused = WeenieError::YouDoNotPassCraftingRequirements;
        assert_eq!(
            told(&tinker(&mut ari, bag, girth).await),
            [
                Told::Text(text.into()),
                Told::Mistake(refused.clone()),
                Told::Used(refused),
            ]
        );
    }
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn steel_is_only_for_armor_with_workmanship() {
    let axe = Values {
        workmanship: Some(5),
        ..Values::default()
    };
    let items = [
        bag(8, 1),
        NewItem::new(GIRTH, 1),
        special(WAR_AXE, axe),
        bag(8, 1),
        clothes(SHIRT),
    ];
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let before = test.has().await;
    for (target, name) in [
        (ids[1], "Chainmail Girth"),
        (ids[2], "War Axe"),
        (ids[3], "Salvage (100)"),
        (ids[4], "Shirt"),
    ] {
        let refused = WeenieError::CraftGeneralErrorNoUiMsg;
        let text = format!("You cannot use Salvage (100) on {name}.");
        assert_eq!(
            told(&tinker(&mut ari, ids[0], target).await),
            [
                Told::Status(text),
                Told::Mistake(refused.clone()),
                Told::Used(refused),
            ]
        );
    }
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn each_material_needs_its_own_trained_skill() {
    for (bag, target, skill) in [
        (bag(8, 1), girth(None), SkillId::ArmorTinkering),
        (
            bag_of(PINE_BAG, MaterialType::Pine, 8, 1),
            girth(None),
            SkillId::ItemTinkering,
        ),
        (granite(), axe(None), SkillId::WeaponTinkering),
    ] {
        for trained in [
            SkillId::ArmorTinkering,
            SkillId::ItemTinkering,
            SkillId::WeaponTinkering,
        ] {
            let items = [bag.clone(), target.clone()];
            let trained = std::slice::from_ref(&trained);
            let (test, mut ari, ids) = workshop_with(trained, 1000, &items).await;
            let before = test.has().await;
            let told = told(&tinker(&mut ari, ids[0], ids[1]).await);
            if trained[0] == skill {
                assert!(told.contains(&Told::Used(WeenieError::None)), "{told:?}");
                assert_eq!(test.has().await, [(ids[1], 1, 0)]);
            } else {
                let refused = WeenieError::YouAreNotTrainedInThatTradeSkill;
                let expected = [Told::Mistake(refused.clone()), Told::Used(refused)];
                assert_eq!(told, expected, "{skill:?}");
                assert_eq!(test.has().await, before);
            }
        }
    }
}

#[tokio::test]
async fn everyone_near_reads_about_it() {
    let (test, mut ari, ids) = workshop(1000, &[bag(8, 1), girth(None)]).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    test.server.wait(5);
    bob.pushed();
    let own = told(&tinker(&mut ari, ids[0], ids[1]).await);
    let is_text = |it: &&Told| matches!(it, Told::Crafted(_));
    let text = own.iter().find(is_text).unwrap();
    let others = bob.pushed();
    let clap = S2CMessage::MovementSetObjectMovement as u32;
    let others: Vec<_> = others.into_iter().filter(|it| it.0 != clap).collect();
    assert_eq!(told(&others), std::slice::from_ref(text));
    let again = ari.pushed();
    assert!(!told(&again).iter().any(|it| is_text(&it)), "{again:?}");
}

#[tokio::test]
async fn worn_armor_can_be_tinkered_or_destroyed() {
    for (attributes, tinkers) in [(1000, None), (10, Some(9))] {
        let items = [bag(8, 1), girth(tinkers)];
        let (test, mut ari, ids) = workshop(attributes, &items).await;
        let [bag, girth] = ids[..] else { panic!() };
        tell(&mut ari, wear(girth, EquipMask::ABDOMEN)).await;
        let told = told(&tinker(&mut ari, bag, girth).await);
        let items = test.store.inner.list_items(test.ari).await.unwrap();
        if tinkers.is_none() {
            // It still counts as what the player wears.
            assert_eq!(told[0], Told::Burden(466));
            let [item] = &items[..] else {
                panic!("{items:?}")
            };
            let own = item.own.as_deref().unwrap();
            assert!(own.contains("armor=150"), "{own}");
            assert_eq!(item.place, EquipMask::ABDOMEN.bits());
            assert_eq!(examine(&mut ari, girth).await.ints[&28], 150);
        } else {
            assert!(told.contains(&Told::Gone(girth)), "{told:?}");
            assert_eq!(items, []);
        }
    }
}

/// Or it could be another item than the one that the other player agreed to.
#[tokio::test]
async fn offered_items_cannot_be_tinkered() {
    let (test, mut ari, ids) = workshop(1000, &[bag(8, 1), girth(None)]).await;
    let bo = test.server.add("bob", "Bo").await;
    let _bob = test.server.enter("bob", bo).await;
    ari.pushed();
    let (number, _) = ask(&mut ari, ids[0], ids[1]).await;
    let open = action(GameAction::TradeOpenTradeNegotiations, &[bo]);
    tell(&mut ari, open).await;
    let offer = action(GameAction::TradeAddToTrade, &[ids[1], 0]);
    assert_eq!(tell(&mut ari, offer).await, [Told::Offers(ids[1])]);
    let before = test.has().await;
    assert_eq!(
        say_yes(&mut ari, number).await,
        [Told::Used(WeenieError::TradeItemBeingTraded)]
    );
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn nothing_changes_if_it_cannot_be_stored() {
    let (test, mut ari, ids) = workshop(1000, &[bag(8, 1), girth(None)]).await;
    let list = || async { test.store.inner.list_items(test.ari).await.unwrap() };
    let before = list().await;
    let request = action(GameAction::InventoryUseWithTargetEvent, &[ids[0], ids[1]]);
    ari.send(request).await;
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let refused = WeenieError::CraftGeneralErrorUiMsg;
    assert_eq!(
        told(&ari.wake().await),
        [Told::Mistake(refused.clone()), Told::Used(refused)]
    );
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(list().await, before);
}

/// Retail's text also had that, for "Gold Chainmail Pauldrons inscribed by" someone.
#[tokio::test]
async fn the_text_says_who_inscribed_the_item() {
    let (_test, mut ari, ids) = workshop(1000, &[bag(8, 1), girth(None)]).await;
    ari.send(inscribe(ids[1], "Mine")).await;
    let told = told(&tinker(&mut ari, ids[0], ids[1]).await);
    let text = "Ari successfully applies the Steel Salvage (100) (workmanship 8.00) to the Gold Chainmail Girth inscribed by Ari.";
    assert!(told.contains(&Told::Crafted(text.into())), "{told:?}");
}

/// Only an operator could make several of one, and the others would be lost.
#[tokio::test]
async fn nobody_loses_several_of_one() {
    let several = |item: NewItem| NewItem { amount: 3, ..item };
    for items in [
        [bag(43, 6), several(girth(None))],
        [several(bag(43, 6)), girth(None)],
    ] {
        let (test, mut ari, ids) = workshop(1000, &items).await;
        let before = test.has().await;
        let refused = Told::Used(WeenieError::YouDoNotPassCraftingRequirements);
        assert_eq!(told(&tinker(&mut ari, ids[0], ids[1]).await), [refused]);
        assert_eq!(test.has().await, before);
    }
}

#[tokio::test]
async fn players_can_say_no() {
    let (test, mut ari, ids) = workshop(1000, &[bag(8, 1), girth(None)]).await;
    let before = test.has().await;
    let (number, _) = ask(&mut ari, ids[0], ids[1]).await;
    let answer = [ConfirmationType::Craft as u32, number, 0];
    let answer = action(GameAction::CharacterConfirmationResponse, &answer);
    let refused = WeenieError::YouChickenOut;
    assert_eq!(
        tell(&mut ari, answer).await,
        [Told::Mistake(refused.clone()), Told::Used(refused)]
    );
    assert_eq!(test.has().await, before);
}

/// As in ACE, steel also works on clothes that only cover the head, the hands or the feet.
#[tokio::test]
async fn steel_makes_caps_stronger() {
    let (test, mut ari, ids) = workshop(1000, &[bag(8, 1), clothes(CAP)]).await;
    tinker(&mut ari, ids[0], ids[1]).await;
    assert_eq!(test.has().await, [(ids[1], 1, 0)]);
    let armor = PropertyInt::ArmorLevel as u32;
    assert_eq!(examine(&mut ari, ids[1]).await.ints[&armor], 30);
}

/// ACE rounds the new value down. No capture shows it.
#[tokio::test]
async fn pine_makes_items_cheaper() {
    let axe = Values {
        value: Some(583),
        damage: Some(16),
        workmanship: Some(5),
        ..Values::default()
    };
    let pine = bag_of(PINE_BAG, MaterialType::Pine, 8, 1);
    let items = [pine.clone(), special(WAR_AXE, axe), pine, girth(None)];
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let received = tinker(&mut ari, ids[0], ids[1]).await;
    let text = "Ari successfully applies the Pine Salvage (100) (workmanship 8.00) to the War Axe.";
    let told = told(&received);
    assert!(told.contains(&Told::Crafted(text.into())), "{told:?}");
    assert!(
        told.contains(&Told::Changed(ids[1], "War Axe".into(), 437)),
        "{told:?}"
    );
    // Armor too, and it stays as strong
    tinker(&mut ari, ids[2], ids[3]).await;
    let ints = examine(&mut ari, ids[3]).await.ints;
    let int = |property: PropertyInt| ints[&(property as u32)];
    assert_eq!(int(PropertyInt::Value), 1522);
    assert_eq!(int(PropertyInt::ArmorLevel), 130);
    assert_eq!(int(PropertyInt::NumTimesTinkered), 1);
    assert_eq!(test.has().await, [(ids[1], 1, 0), (ids[3], 1, 0)]);
}

#[tokio::test]
async fn pine_is_only_for_items_with_workmanship_and_a_value() {
    let worthless = Values {
        value: Some(0),
        workmanship: Some(3),
        ..Values::default()
    };
    let pine = bag_of(PINE_BAG, MaterialType::Pine, 8, 1);
    let items = [
        pine.clone(),
        special(WAR_AXE, worthless),
        NewItem::new(WAR_AXE, 1),
        pine,
    ];
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let before = test.has().await;
    for target in &ids[1..] {
        let told = told(&tinker(&mut ari, ids[0], *target).await);
        let refused = WeenieError::CraftGeneralErrorNoUiMsg;
        assert_eq!(
            told[1..],
            [Told::Mistake(refused.clone()), Told::Used(refused)]
        );
    }
    assert_eq!(test.has().await, before);
}

// What the client was told about such bags that a Pathwarden gave someone. The IDs of the bags
// and of their owners are replaced.
const RETAIL_GRANITE: &str = "0100008011010101ef0bf00b000000900f891f009a020000011802001404000065000000140000202b000034810100020200000000000000000000000000000002000000187c2891070053616c76616765000000008054831e36000000401200000000000a00000008000800010100006400640001000100010000500000a0406400090043000000";

const RETAIL_STEEL: &str = "0100008011010101ef0bf30b000000900f891f009a020000011802001404000065000000140000202b00003481010002020000000000000000000000000000000d000000187c2891070053616c76616765000000008055831936000000401200000000000a00000008000800060000006400640001000100010000500000a0406400090040000000";

#[tokio::test]
async fn full_bags_are_as_in_retail() {
    is_as_in_retail(
        granite(),
        RETAIL_GRANITE,
        MaterialType::Granite,
        "Apply this material to a treasure-generated weapon to improve the weapon's variance by 20%.",
        "A bag of granite material salvaged from old items.",
    )
    .await;
    is_as_in_retail(
        full_steel(),
        RETAIL_STEEL,
        MaterialType::Steel,
        "Apply this material to treasure-generated armor to increase the armor's armor level by 20. This material cannot be used on Covenant Armor.",
        "A bag of steel material salvaged from old items.",
    )
    .await;
}

async fn is_as_in_retail(
    bag: NewItem,
    retail: &str,
    material: MaterialType,
    use_text: &str,
    description: &str,
) {
    let test = Test::new().await;
    let bag = test.fill(&[bag]).await[0];
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let opcode = S2CMessage::ItemCreateObject as u32;
    let created = received.iter().filter(|(other, _)| *other == opcode);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let created = created.find(|item| item.object_id.0 == bag).unwrap();
    let mut ours = created.weenie_description;
    let retail = read::<ItemCreateObject>(&bytes(retail)).weenie_description;
    assert_eq!(retail.name, "Salvage");
    // Retail also said that there's one in the stack.
    ours.container_id = retail.container_id;
    ours.header = retail.header;
    ours.stack_size = retail.stack_size;
    ours.max_stack_size = retail.max_stack_size;
    assert_eq!(ours, retail);

    let expected = Seen::new(
        &[
            (PropertyInt::EncumbranceVal, 100),
            (PropertyInt::Value, 10),
            (PropertyInt::ItemWorkmanship, 50),
            (PropertyInt::MaterialType, material as i32),
            (PropertyInt::NumItemsInMaterial, 10),
        ],
        &[
            (PropertyString::Use, use_text),
            (PropertyString::LongDesc, description),
        ],
    );
    assert_eq!(examine(&mut ari, bag).await, expected);
}

fn bytes(hex: &str) -> Vec<u8> {
    let digits = hex.as_bytes().chunks(2);
    let digits = digits.map(|two| std::str::from_utf8(two).unwrap());
    let numbers = digits.map(|two| u8::from_str_radix(two, 16).unwrap());
    numbers.collect()
}

/// The damage that a player sees, and its variance
async fn damage(player: &mut Player, weapon: u32) -> (u32, f64) {
    let profile = appraise(player, weapon).await.weapon_profile.unwrap();
    (profile.damage, profile.variance)
}

/// The text had no number of units for the bags of the Pathwardens, 25 of 25 times.
#[tokio::test]
async fn granite_raises_the_lowest_damage() {
    let items = [granite(), granite(), axe(None)];
    let (test, mut ari, ids) = workshop_with(&[SkillId::WeaponTinkering], 1000, &items).await;
    let axe = ids[2];
    assert_eq!(damage(&mut ari, axe).await.0, 16);
    for (bag, variance, tinkers) in [(ids[0], 0.744, 1), (ids[1], 0.5952, 2)] {
        let told = told(&without_practice(&tinker(&mut ari, bag, axe).await));
        let text = "Ari successfully applies the Granite Salvage (workmanship 5.00) to the Silver War Axe.";
        assert_eq!(
            told[1..],
            [
                Told::TinkeredBy(axe, "Ari".into()),
                Told::Icon(axe, 0x0600_254F),
                Told::Crafted(text.into()),
                Told::Changed(axe, "War Axe".into(), 583),
                Told::Gone(bag),
                Told::Used(WeenieError::None),
            ]
        );
        let (most, now) = damage(&mut ari, axe).await;
        assert_eq!(most, 16);
        assert!((now - variance).abs() < 1e-6, "{now}");
        let seen = examine(&mut ari, axe).await;
        assert_eq!(seen.ints[&(PropertyInt::NumTimesTinkered as u32)], tinkers);
        assert_eq!(seen.strings[&(PropertyString::TinkerName as u32)], "Ari");
    }
    assert_eq!(test.has().await, [(axe, 1, 0)]);
}

/// A failure of that skill in the captures was with iron, and went like any other.
#[tokio::test]
async fn failing_with_granite_destroys_the_weapon() {
    let items = [granite(), axe(Some(9))];
    let (test, mut ari, ids) = workshop_with(&[SkillId::WeaponTinkering], 10, &items).await;
    let told = told(&tinker(&mut ari, ids[0], ids[1]).await);
    let text = "Ari fails to apply the Granite Salvage (workmanship 5.00) to the Silver War Axe. The target is destroyed.";
    assert_eq!(
        told,
        [
            Told::Burden(0),
            Told::Crafted(text.into()),
            Told::Gone(ids[0]),
            Told::Gone(ids[1]),
            Told::Used(WeenieError::None),
        ]
    );
    assert_eq!(test.has().await, []);
}

/// That it's not for weapons that shoot is from ACE. No capture shows that someone tried.
#[tokio::test]
async fn granite_is_only_for_melee_weapons_with_workmanship() {
    let good = Values {
        workmanship: Some(5),
        ..Values::default()
    };
    let items = [
        granite(),
        special(LIGHT_CROSSBOW, good),
        NewItem::new(WAR_AXE, 1),
        girth(None),
        granite(),
    ];
    let (test, mut ari, ids) = workshop_with(&[SkillId::WeaponTinkering], 1000, &items).await;
    let before = test.has().await;
    for (target, name) in [
        (ids[1], "Light Crossbow"),
        (ids[2], "War Axe"),
        (ids[3], "Chainmail Girth"),
        (ids[4], "Salvage"),
    ] {
        let refused = WeenieError::CraftGeneralErrorNoUiMsg;
        let text = format!("You cannot use Salvage on {name}.");
        assert_eq!(
            told(&tinker(&mut ari, ids[0], target).await),
            [
                Told::Status(text),
                Told::Mistake(refused.clone()),
                Told::Used(refused),
            ]
        );
    }
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn the_pathwardens_steel_makes_armor_stronger() {
    let (test, mut ari, ids) = workshop(1000, &[full_steel(), girth(None)]).await;
    let told = told(&tinker(&mut ari, ids[0], ids[1]).await);
    let text = "Ari successfully applies the Steel Salvage (workmanship 5.00) to the Gold Chainmail Girth.";
    assert!(told.contains(&Told::Crafted(text.into())), "{told:?}");
    let armor = PropertyInt::ArmorLevel as u32;
    assert_eq!(examine(&mut ari, ids[1]).await.ints[&armor], 150);
    assert_eq!(test.has().await, [(ids[1], 1, 0)]);
}

/// Its own values are applied again each time that its mana changes, on top of what they made of
/// it before.
#[tokio::test]
async fn a_tinkered_weapon_with_spells_stays_as_it_is_while_its_mana_changes() {
    let axe = Values {
        damage: Some(16),
        damage_variance: Some(90),
        workmanship: Some(5),
        spellcraft: Some(100),
        difficulty: Some(0),
        max_mana: Some(500),
        mana_time: Some(20),
        own_spells: Some(vec![1477, 558]),
        ..Values::default()
    };
    let items = [granite(), special(WAR_AXE, axe), granite()];
    let (test, mut ari, ids) = workshop_with(&[SkillId::WeaponTinkering], 1000, &items).await;
    let axe = ids[1];
    let mut before = examine(&mut ari, axe).await;
    let mana = PropertyInt::ItemCurMana as u32;
    let mut left = before.ints.remove(&mana).unwrap();
    assert_eq!(left, 500);
    before.ints.insert(PropertyInt::NumTimesTinkered as u32, 1);
    let by = PropertyString::TinkerName as u32;
    before.strings.insert(by, "Ari".into());
    tinker(&mut ari, ids[0], axe).await;

    for (number, variance) in [(1, 0.72), (2, 0.576)] {
        for _ in 0..3 {
            ari.send(wear(axe, EquipMask::MELEE_WEAPON)).await;
            test.server.wait(100);
            ari.send(put(axe, test.ari, 0)).await;
            let now = damage(&mut ari, axe).await;
            assert_eq!(now.0, 16);
            assert!((now.1 - variance).abs() < 1e-6, "{now:?}");
            let mut seen = examine(&mut ari, axe).await;
            let mana = seen.ints.remove(&mana).unwrap();
            assert!(mana < left, "{mana}");
            left = mana;
            assert_eq!(seen, before);
        }
        if number == 1 {
            // While holding it, so its spells use mana
            ari.send(wear(axe, EquipMask::MELEE_WEAPON)).await;
            tinker(&mut ari, ids[2], axe).await;
            before.ints.insert(PropertyInt::NumTimesTinkered as u32, 2);
        }
    }
}

/// The client moves it to the front of its pack when it hears about the change, but only until the
/// next login. That's as in retail: boots in a side pack that were tinkered seven times
/// (pkt_2017-1-27_1485541031_log.pcap.zst, Darktide) were in their old place after it.
#[tokio::test]
async fn a_tinkered_item_keeps_its_place_in_the_pack() {
    let things = [APPLE, BREAD, SACK, APPLE].map(|class| NewItem::new(class, 1));
    let bags = [bag(100, 10), bag(100, 10), bag(100, 10)];
    let items = [&things[..], &[girth(None), girth(None)], &bags].concat();
    let (test, mut ari, ids) = workshop(1000, &items).await;
    let [apple, bread, sack, other, main, side, bags @ ..] = &ids[..] else {
        panic!()
    };
    ari.send(put(*other, *sack, 0)).await;
    ari.send(put(*side, *sack, 1)).await;
    for (bag, girth) in bags.iter().zip([main, side, side]) {
        let changed = told(&tinker(&mut ari, *bag, *girth).await);
        let changed = changed
            .iter()
            .any(|it| matches!(it, Told::Changed(id, ..) if id == girth));
        assert!(changed);
    }
    ari.log_off().await;
    let received = ari.enter(test.ari).await;
    let expected = (
        vec![*apple, *bread, *main],
        vec![(*sack, vec![*other, *side])],
    );
    assert_eq!(packs(&received), expected);
}

/// How many bags someone has to try, as an imbue works a third of the time at best. That none of
/// them works comes once in 10 million times.
const TRIES: usize = 40;

/// Ari, who's as good as it gets, tries to imbue such items until it worked for one. Returns the
/// bag, the item, and what came after the clap.
async fn imbue(item: &NewItem) -> (Test, Player, [u32; 2], Vec<Received>) {
    let items: Vec<_> = (0..TRIES)
        .flat_map(|_| [fire_opal(), item.clone()])
        .collect();
    let (test, mut ari, ids) = workshop_with(&[SkillId::MagicItemTinkering], 1000, &items).await;
    for pair in ids.chunks(2) {
        let received = tinker(&mut ari, pair[0], pair[1]).await;
        let items = test.has().await;
        assert!(items.iter().all(|it| it.0 != pair[0]), "the bag is gone");
        if items.iter().any(|it| it.0 == pair[1]) {
            return (test, ari, [pair[0], pair[1]], received);
        }
    }
    panic!("none of {TRIES} worked");
}

/// The messages are those of 24 captured successes with other gems. None of the three captured tries
/// with Fire Opal worked.
#[tokio::test]
async fn fire_opal_gives_weapons_crippling_blow() {
    let (_test, mut ari, [bag, axe], received) = imbue(&axe(Some(2))).await;
    let told = told(&without_practice(&received));
    let text =
        "Ari successfully applies the Fire Opal Salvage (workmanship 10.00) to the Silver War Axe.";
    assert!(matches!(told[0], Told::Burden(_)), "{told:?}");
    assert_eq!(
        told[1..],
        [
            Told::Underlay(axe, 0x0600_3357),
            Told::ImbuedBy(axe, "Ari".into()),
            Told::Icon(axe, 0x0600_254F),
            Told::Crafted(text.into()),
            Told::Changed(axe, "War Axe".into(), 583),
            Told::Gone(bag),
            Told::Used(WeenieError::None),
        ]
    );
    let is_changed = |it: &&Received| it.0 == S2CMessage::ItemUpdateObject as u32;
    let (_, changed) = received.iter().find(is_changed).unwrap();
    let changed: ItemUpdateObject = read(changed);
    assert_eq!(changed.weenie_desc.icon_underlay, Some(PackedDWORD(0x3357)));
    is_imbued(&mut ari, axe, 3).await;
}

/// `ImbuedEffect` is a set of bits, and clients write "Properties: Crippling Blow" for this one.
async fn is_imbued(player: &mut Player, item: u32, tinkers: i32) {
    let seen = examine(player, item).await;
    assert_eq!(seen.ints[&(PropertyInt::ImbuedEffect as u32)], 2);
    assert_eq!(seen.ints[&(PropertyInt::NumTimesTinkered as u32)], tinkers);
    assert_eq!(seen.strings[&(PropertyString::ImbuerName as u32)], "Ari");
    let tinkerer = PropertyString::TinkerName as u32;
    assert!(!seen.strings.contains_key(&tinkerer), "{seen:?}");
}

#[tokio::test]
async fn failing_to_imbue_destroys_both() {
    let items = [fire_opal(), axe(Some(9))];
    let (test, mut ari, ids) = workshop_with(&[SkillId::MagicItemTinkering], 10, &items).await;
    let told = told(&tinker(&mut ari, ids[0], ids[1]).await);
    let text = "Ari fails to apply the Fire Opal Salvage (workmanship 10.00) to the Silver War Axe. The target is destroyed.";
    assert_eq!(
        told,
        [
            Told::Burden(0),
            Told::Crafted(text.into()),
            Told::Gone(ids[0]),
            Told::Gone(ids[1]),
            Told::Used(WeenieError::None),
        ]
    );
    assert_eq!(test.has().await, []);
}

/// All captured dialogs for imbues said that, unless an augmentation helped.
#[tokio::test]
async fn an_imbue_works_a_third_of_the_time_at_best() {
    let items = [fire_opal(), axe(None)];
    let (_test, mut ari, ids) = workshop_with(&[SkillId::MagicItemTinkering], 1000, &items).await;
    let (_, text) = ask(&mut ari, ids[0], ids[1]).await;
    assert_eq!(
        text,
        "You determine that you have a 33 percent chance to succeed."
    );
}

/// Other tinkers can come after it, and count together with it.
#[tokio::test]
async fn an_item_is_only_imbued_once() {
    let imbued = |tinkers, more: &str| NewItem {
        own: Own::parse(&format!("workmanship=5;tinkers={tinkers};imbue=2{more};imbuer=Bo").into()),
        ..NewItem::new(WAR_AXE, 1)
    };
    let items = [
        fire_opal(),
        granite(),
        imbued(9, ""),
        imbued(10, ""),
        NewItem::new(WAR_AXE, 1),
        axe(Some(10)),
    ];
    let trained = [SkillId::MagicItemTinkering, SkillId::WeaponTinkering];
    let (test, mut ari, ids) = workshop_with(&trained, 5000, &items).await;
    let too_many = "The target item has been tinkered too many times already!";
    let before = test.has().await;
    for (bag, target, text) in [
        (ids[0], ids[2], "The target item has been imbued already!"),
        (ids[0], ids[3], too_many),
        (ids[1], ids[3], too_many),
        (ids[0], ids[4], "The target item cannot be tinkered!"),
        (ids[0], ids[5], too_many),
    ] {
        let refused = WeenieError::YouDoNotPassCraftingRequirements;
        assert_eq!(
            told(&tinker(&mut ari, bag, target).await),
            [
                Told::Text(text.into()),
                Told::Mistake(refused.clone()),
                Told::Used(refused),
            ]
        );
    }
    assert_eq!(test.has().await, before);
    tinker(&mut ari, ids[1], ids[2]).await;
    let seen = examine(&mut ari, ids[2]).await;
    assert_eq!(seen.ints[&(PropertyInt::NumTimesTinkered as u32)], 10);
    assert_eq!(seen.ints[&(PropertyInt::ImbuedEffect as u32)], 2);
    assert_eq!(seen.strings[&(PropertyString::ImbuerName as u32)], "Bo");
    assert_eq!(seen.strings[&(PropertyString::TinkerName as u32)], "Ari");
}

#[tokio::test]
async fn bows_and_wands_can_be_imbued_but_not_armor() {
    let good = |class| {
        let values = Values {
            workmanship: Some(5),
            ..Values::default()
        };
        special(class, values)
    };
    for class in [LIGHT_CROSSBOW, STAFF] {
        let (_test, mut ari, [_, item], _) = imbue(&good(class)).await;
        is_imbued(&mut ari, item, 1).await;
    }
    let items = [fire_opal(), girth(None), fire_opal(), good(CAP)];
    let (test, mut ari, ids) = workshop_with(&[SkillId::MagicItemTinkering], 1000, &items).await;
    let before = test.has().await;
    for (target, name) in [
        (ids[1], "Chainmail Girth"),
        (ids[2], "Salvage"),
        (ids[3], "Cloth Cap"),
    ] {
        let refused = WeenieError::CraftGeneralErrorNoUiMsg;
        assert_eq!(
            told(&tinker(&mut ari, ids[0], target).await),
            [
                Told::Status(format!("You cannot use Salvage on {name}.")),
                Told::Mistake(refused.clone()),
                Told::Used(refused),
            ]
        );
    }
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn an_imbue_outlasts_a_restart_and_a_trade() {
    let (mut test, ari, [_, axe], _) = imbue(&axe(None)).await;
    drop(ari);
    test.server = Server::with_store(test.store.clone());
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    is_imbued(&mut ari, axe, 1).await;
    ari.send(trading::open(bo)).await;
    let open = bob.send(trading::open(test.ari)).await;
    let stamp = told(&open).into_iter().chain(told(&ari.pushed()));
    let stamp = stamp.into_iter().find_map(|it| match it {
        Told::TradeStarts(_, _, stamp) => Some(stamp),
        _ => None,
    });
    let stamp = stamp.unwrap();
    ari.send(trading::offer(axe)).await;
    test.server.wait(2);
    ari.send(trading::accept(stamp, &[axe], &[])).await;
    bob.pushed();
    bob.send(trading::accept(stamp, &[], &[axe])).await;
    assert!(test.has().await.iter().all(|it| it.0 != axe));
    is_imbued(&mut bob, axe, 1).await;
}

/// The texts, the numbers and that it's bonded are from the captures.
#[tokio::test]
async fn the_bag_of_fire_opal_is_as_in_retail() {
    let test = Test::new().await;
    let bag = test.fill(&[fire_opal()]).await[0];
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let opcode = S2CMessage::ItemCreateObject as u32;
    let created = received.iter().filter(|(other, _)| *other == opcode);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let created = created.find(|item| item.object_id.0 == bag).unwrap();
    let ours = created.weenie_description;
    assert_eq!(ours.name, "Salvage");
    assert_eq!(ours.icon, PackedDWORD(0x361F));
    assert_eq!((ours.icon_overlay, ours.icon_underlay), (None, None));
    assert_eq!(ours.type_, ItemType::TINKERING_MATERIAL);
    assert_eq!(ours.target_type.map(|it| it.bits()), Some(0x8101));
    assert_eq!(ours.useability.map(|it| it.bits()), Some(0x80008));
    assert_eq!((ours.structure, ours.max_structure), (Some(100), Some(100)));
    assert_eq!(ours.workmanship, Some(10.0));
    let expected = Seen::new(
        &[
            (PropertyInt::EncumbranceVal, 100),
            (PropertyInt::Value, 10),
            (PropertyInt::Bonded, 1),
            (PropertyInt::ItemWorkmanship, 100),
            (PropertyInt::MaterialType, 22),
            (PropertyInt::NumItemsInMaterial, 10),
        ],
        &[
            (
                PropertyString::Use,
                "Apply this material to a treasure-generated weapon or magic-casting implement to imbue the target with Crippling Blow. Crippling Blow increases the amount of damage that the item does when it critically hits its opponent. The amount of extra damage depends on the attack skill of the wielder.",
            ),
            (
                PropertyString::ShortDesc,
                "Chips of fire opal material salvaged from old items.",
            ),
        ],
    );
    assert_eq!(examine(&mut ari, bag).await, expected);
}
