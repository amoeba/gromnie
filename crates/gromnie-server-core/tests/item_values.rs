//! Integration tests for items with values of their own, such as those that monsters left
//! in retail. The messages are as in retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    IconHighlight, ItemType, MaterialType, PropertyInt, PropertyString, S2CMessage, Usable,
};
use asheron_rs::messages::s2c::ItemCreateObject;
use common::examining::*;
use common::items::*;
use common::*;
use gromnie_server_core::items::own::Values;

/// Brogord's Axe
const AXE: u32 = 5027;

/// Have Ari enter. Returns what the client is told about the item then, too.
async fn play(test: &Test, id: u32) -> (Player, ItemCreateObject) {
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let opcode = S2CMessage::ItemCreateObject as u32;
    let created = received.iter().filter(|(other, _)| *other == opcode);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let item = created.find(|item| item.object_id.0 == id).unwrap();
    (ari, item)
}

#[tokio::test]
async fn players_see_an_items_own_values() {
    let test = Test::new().await;
    let shield = Values {
        value: Some(697),
        armor: Some(87),
        material: Some(MaterialType::Brass as u32),
        workmanship: Some(4),
        ..Values::default()
    };
    let shield = test.fill(&[special(BUCKLER, shield)]).await[0];
    let (mut ari, item) = play(&test, shield).await;
    let item = item.weenie_description;
    assert_eq!(item.name, "Buckler", "The client adds the material.");
    assert_eq!(item.value, Some(697));
    assert_eq!(item.workmanship, Some(4.0));
    assert_eq!(item.material, Some(MaterialType::Brass));

    let info = appraise(&mut ari, shield).await;
    let ints = info.int_properties.unwrap().table;
    let expected = [
        (PropertyInt::Value, 697),
        (PropertyInt::ArmorLevel, 87),
        (PropertyInt::ItemWorkmanship, 4),
        (PropertyInt::MaterialType, MaterialType::Brass as i32),
        // The client describes the workmanship.
        (PropertyInt::AppraisalLongDescDecoration, 1),
    ];
    for (property, value) in expected {
        assert_eq!(ints.get(&property), Some(&value), "{property:?}");
    }
    let strings = info.string_properties.unwrap().table;
    assert_eq!(strings[&PropertyString::LongDesc], "Buckler");
}

#[tokio::test]
async fn players_see_a_weapons_own_damage() {
    let test = Test::new().await;
    let axe = Values {
        damage: Some(31),
        ..Values::default()
    };
    let axe = test.fill(&[special(AXE, axe)]).await[0];
    let (mut ari, item) = play(&test, axe).await;
    let item = item.weenie_description;
    assert_eq!((item.workmanship, item.material), (None, None));
    let info = appraise(&mut ari, axe).await;
    assert_eq!(info.weapon_profile.unwrap().damage, 31);
    let ints = info.int_properties.unwrap().table;
    assert_eq!(ints.get(&PropertyInt::AppraisalLongDescDecoration), None);
}

/// Only the single item says whether a Staff has spells. All of this is as in the captures.
#[tokio::test]
async fn a_staff_only_glows_if_it_has_spells() {
    let test = Test::new().await;
    let plain = Values {
        value: Some(323),
        ..Values::default()
    };
    let usable = Usable::from_bits_retain(0x60_0005);
    for (values, usable, spell, effects) in [
        (plain, Usable::SOURCE_UNUSABLE, None, None),
        (
            staff_of_frost(),
            usable,
            Some(28),
            Some(IconHighlight::MAGICAL),
        ),
    ] {
        let staff = test.fill(&[special(2547, values)]).await[0];
        let (_, item) = play(&test, staff).await;
        let item = item.weenie_description;
        assert_eq!(item.name, "Staff");
        assert_eq!(item.useability, Some(usable));
        assert_eq!(item.target_type, Some(ItemType::CREATURE));
        assert_eq!(item.spell_id.map(|it| it.0), spell);
        assert_eq!(item.effects, effects);
    }
}
