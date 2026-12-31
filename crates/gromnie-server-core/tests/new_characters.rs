//! Integration tests for what new characters have. Unless a test says otherwise, it's what
//! the 129 new characters in the captures of January 2017 had at their first login.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{EquipMask, HeritageGroup, SkillAdvancementClass, SkillId};
use common::items::{Told, drop_item, put, told, wear};
use common::looks::{
    BAGGY_PANTS, CHEST, CHOICE, COWL, Choice, DRESSED, HEAD, LEG, LOOSE_SHIRT, LOOSE_SHIRT_LOOK,
    NAKED, OBJ_DESC_EVENT, SHOES, changed, create, look, object, server, shown, tables,
};
use common::*;
use gromnie_server_core::items::ItemRecord;
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::store::Store;

const TRAINED: u32 = SkillAdvancementClass::Trained as u32;
const SPECIALIZED: u32 = SkillAdvancementClass::Specialized as u32;

/// The item is worn: `WORN` in the server.
const WORN: u32 = 2;

// Class IDs
const SACK: u32 = 166;
const APPLE: u32 = 258;
const BREAD: u32 = 259;
const PYREAL: u32 = 273;
const FAVOR: u32 = 31000;
const TOAST: u32 = 4745;
const UST: u32 = 20646;
const TOKEN: u32 = 33613;
const KIT: u32 = 628;
const WAND: u32 = 12748;
const SCARAB: u32 = 691;
const TAPER: u32 = 20631;
const SPADONE: u32 = 41512;
const ROUND_SHIELD: u32 = 93;
const BATTLE_AXE: u32 = 12740;

async fn items(choice: Choice) -> Vec<ItemRecord> {
    let (server, store) = server();
    let id = create(&server, "Novice", choice).await;
    store.inner.list_items(id).await.unwrap()
}

/// The class and amount of what a new character has, in the order of the classes.
async fn gear(heritage: HeritageGroup, skills: &'static [(u32, u32)]) -> Vec<(u32, u32)> {
    let heritage = heritage as u32;
    // Only that of undead men has a table here.
    let items = items(Choice {
        heritage,
        gender: 2,
        skills,
        ..CHOICE
    });
    let items = items.await.into_iter();
    let mut items: Vec<_> = items.map(|item| (item.class, item.amount)).collect();
    items.sort_unstable();
    items
}

/// What these skills add to what everyone of the heritage has.
async fn extra(heritage: HeritageGroup, skills: &'static [(u32, u32)]) -> Vec<(u32, u32)> {
    let mut gear = gear(heritage.clone(), skills).await;
    for item in self::gear(heritage, &[]).await {
        let index = gear.iter().position(|it| *it == item);
        gear.remove(index.unwrap_or_else(|| panic!("no {item:?}")));
    }
    gear
}

#[tokio::test]
async fn everyone_starts_with_money_and_what_their_people_have() {
    let everyone = [
        (SACK, 1),
        (PYREAL, 10_000),
        (UST, 1),
        (TOKEN, 1),
        (FAVOR, 1),
    ];
    for (heritage, own) in [
        (HeritageGroup::Aluvian, vec![(BREAD, 1), (30988, 1)]),
        (HeritageGroup::Gharundim, vec![(BREAD, 1), (30986, 1)]),
        (HeritageGroup::Sho, vec![(APPLE, 1), (30985, 1)]),
        (HeritageGroup::Viamontian, vec![(TOAST, 1), (30987, 1)]),
        (HeritageGroup::Penumbraen, vec![(BREAD, 1), (43019, 1)]),
        (
            HeritageGroup::Gearknight,
            vec![(BREAD, 1), (BREAD, 1), (43018, 1)],
        ),
        (HeritageGroup::Empyrean, vec![(BREAD, 1)]),
        (HeritageGroup::Lugian, vec![]),
        (HeritageGroup::Undead, vec![]),
        // Nobody in the captures was one of these, so this is as in ACE.
        (HeritageGroup::Shadowbound, vec![(BREAD, 1), (43019, 1)]),
        (HeritageGroup::Tumerok, vec![(BREAD, 1)]),
    ] {
        let mut expected = [&everyone[..], &own].concat();
        expected.sort_unstable();
        assert_eq!(gear(heritage.clone(), &[]).await, expected, "{heritage:?}");
    }
}

#[tokio::test]
async fn olthoi_start_with_what_they_heal_themselves_with() {
    let healing = [(43634, 10), (43701, 1)];
    assert_eq!(gear(HeritageGroup::Olthoi, &[]).await, healing);
    // The focus for war magic, but nothing else that casters get.
    let war: &[_] = &[(SkillId::WarMagic as u32, TRAINED)];
    let spitter = [(15271, 1), healing[0], healing[1]];
    assert_eq!(gear(HeritageGroup::OlthoiAcid, war).await, spitter);
}

/// However many schools they know, there's one wand, and components for one.
#[tokio::test]
async fn new_mages_start_with_what_their_spells_need() {
    let one = extra(
        HeritageGroup::Aluvian,
        &[(SkillId::LifeMagic as u32, TRAINED)],
    );
    assert_eq!(one.await, [(SCARAB, 5), (WAND, 1), (15270, 1), (TAPER, 25)]);
    let two = extra(
        HeritageGroup::Aluvian,
        &[
            (SkillId::LifeMagic as u32, TRAINED),
            (SkillId::WarMagic as u32, TRAINED),
        ],
    );
    let expected = [(SCARAB, 5), (WAND, 1), (15270, 1), (15271, 1), (TAPER, 25)];
    assert_eq!(two.await, expected);
    let void = extra(
        HeritageGroup::Aluvian,
        &[(SkillId::VoidMagic as u32, TRAINED)],
    );
    let expected = [(SCARAB, 5), (WAND, 1), (TAPER, 25), (43173, 1)];
    assert_eq!(void.await, expected);
}

#[tokio::test]
async fn new_healers_start_with_a_kit_or_two() {
    const HEALING: u32 = SkillId::Healing as u32;
    let kits = |skills| extra(HeritageGroup::Sho, skills);
    assert_eq!(kits(&[(HEALING, TRAINED)]).await, [(KIT, 1)]);
    assert_eq!(kits(&[(HEALING, SPECIALIZED)]).await, [(KIT, 1); 2]);
}

/// The captures had nine heritages with such a weapon. None was Umbraen (`Shadowbound`) or
/// Penumbraen, so theirs is only from ACE.
#[tokio::test]
async fn new_archers_start_with_the_weapon_of_their_heritage() {
    let bow = [(12741, 1), (31717, 250)];
    let crossbow = [(12749, 1), (31716, 250)];
    let atlatl = [(12746, 1), (31715, 250)];
    let archer: &[_] = &[(SkillId::MissleWeapons as u32, TRAINED)];
    for (heritage, gear) in [
        (HeritageGroup::Aluvian, bow),
        (HeritageGroup::Sho, bow),
        (HeritageGroup::Empyrean, bow),
        (HeritageGroup::Viamontian, crossbow),
        (HeritageGroup::Shadowbound, crossbow),
        (HeritageGroup::Gearknight, crossbow),
        (HeritageGroup::Penumbraen, crossbow),
        (HeritageGroup::Gharundim, atlatl),
        (HeritageGroup::Tumerok, atlatl),
        (HeritageGroup::Lugian, atlatl),
        (HeritageGroup::Undead, atlatl),
    ] {
        assert_eq!(extra(heritage, archer).await, gear);
    }
}

/// In the captures, someone started with 9 of these: see `starting`. The others are as in ACE.
#[tokio::test]
async fn new_fighters_start_with_the_weapon_of_their_heritage() {
    const HEAVY: &[(u32, u32)] = &[(SkillId::HeavyWeapons as u32, TRAINED)];
    const LIGHT: &[(u32, u32)] = &[(SkillId::LightWeapons as u32, TRAINED)];
    const FINESSE: &[(u32, u32)] = &[(SkillId::FinesseWeapons as u32, TRAINED)];
    // Dirk, Dagger and Knife, and so on
    for (heritage, weapons) in [
        (HeritageGroup::Aluvian, [12739, 45538, 45537]),
        (HeritageGroup::Gharundim, [12743, 45550, 45549]),
        (HeritageGroup::Sho, [12742, 45558, 45557]),
        (HeritageGroup::Viamontian, [12747, 45554, 45553]),
        (HeritageGroup::Shadowbound, [12742, 45558, 45557]),
        (HeritageGroup::Penumbraen, [12742, 45558, 45557]),
        (HeritageGroup::Gearknight, [12744, 45542, 45541]),
        (HeritageGroup::Tumerok, [12745, 45546, 45545]),
        (HeritageGroup::Lugian, [BATTLE_AXE, 45534, 45533]),
        (HeritageGroup::Undead, [BATTLE_AXE, 45534, 45533]),
        (HeritageGroup::Empyrean, [12747, 45554, 45553]),
    ] {
        for (skills, weapon) in [HEAVY, LIGHT, FINESSE].into_iter().zip(weapons) {
            let extra = extra(heritage.clone(), skills).await;
            assert_eq!(extra, [(weapon, 1)], "{heritage:?}");
        }
    }
    // One for each hand
    let both = extra(
        HeritageGroup::Lugian,
        &[
            (SkillId::HeavyWeapons as u32, TRAINED),
            (SkillId::DualWield as u32, TRAINED),
        ],
    );
    assert_eq!(both.await, [(BATTLE_AXE, 1); 2]);
}

#[tokio::test]
async fn some_other_skills_come_with_an_item_too() {
    for (skills, expected) in [
        // Whatever the heritage, and only one, also for those who fight with two weapons
        (
            &[
                (SkillId::TwoHandedCombat as u32, TRAINED),
                (SkillId::DualWield as u32, TRAINED),
            ][..],
            vec![(SPADONE, 1)],
        ),
        (
            &[(SkillId::Shield as u32, TRAINED)],
            vec![(ROUND_SHIELD, 1)],
        ),
        // Water and flour
        (
            &[(SkillId::Cooking as u32, TRAINED)],
            vec![(4746, 6), (4761, 6)],
        ),
        // The Mud Golem Essence: only two captures show someone with this skill
        (&[(SkillId::Summoning as u32, TRAINED)], vec![(48886, 1)]),
        (
            &[(SkillId::Summoning as u32, SPECIALIZED)],
            vec![(48886, 1)],
        ),
    ] {
        for heritage in [HeritageGroup::Aluvian, HeritageGroup::Undead] {
            assert_eq!(extra(heritage, skills).await, expected);
        }
    }
}

/// The slots of the hat, shirt, trousers and shoes in `DRESSED`
const SLOTS: [(u32, EquipMask); 4] = [
    (COWL, EquipMask::HEAD),
    (
        LOOSE_SHIRT,
        EquipMask::CHEST_UNDERWEAR
            .union(EquipMask::ABDOMEN_UNDERWEAR)
            .union(EquipMask::UPPER_ARMS_UNDERWEAR)
            .union(EquipMask::LOWER_ARMS_UNDERWEAR),
    ),
    (
        BAGGY_PANTS,
        EquipMask::ABDOMEN_UNDERWEAR
            .union(EquipMask::UPPER_LEGS_UNDERWEAR)
            .union(EquipMask::LOWER_LEGS_UNDERWEAR),
    ),
    (SHOES, EquipMask::FEET),
];

fn worn(items: &[ItemRecord]) -> Vec<(u32, u32)> {
    let worn = items.iter().filter(|item| item.container == WORN);
    worn.map(|item| (item.class, item.place)).collect()
}

#[tokio::test]
async fn new_characters_wear_the_clothes_that_they_chose() {
    let items = items(DRESSED).await;
    assert_eq!(
        worn(&items),
        SLOTS.map(|(class, slots)| (class, slots.bits()))
    );
}

/// The icon, too: it's the one that the client's file has for the color.
#[tokio::test]
async fn chosen_clothes_keep_their_color_when_someone_else_has_them() {
    let (server, store) = server();
    // As in the client's files, it also says what the shirt looks like by itself.
    let mut tables = tables();
    let look = tables.clothing.get_mut(&LOOSE_SHIRT_LOOK).unwrap();
    look.fits.insert(0x0200_00D4, Changes::default());
    store.inner.set_look_tables(tables).unwrap();
    let id = create(&server, "Bones", DRESSED).await;
    let watcher = server.add("watcher", "Watcher").await;
    let mut player = server.log_in("Bones").await;
    let received = player.enter(id).await;
    player.pushed();
    let before = store.inner.list_items(id).await.unwrap();
    let shirt = before.iter().find(|it| it.class == LOOSE_SHIRT).unwrap().id;
    // The second shade of color 93, see `garment`.
    let has_its_color = |received: &[Received]| {
        let shirt = object(received, shirt).expect("no shirt");
        assert_eq!(shirt.weenie_description.name, "Loose Shirt");
        assert_eq!(shirt.weenie_description.icon.0, 0x8028);
        let palettes = shown(&shirt.object_description).1;
        assert!(palettes.contains(&(0x8029, 40, 24)), "{palettes:x?}");
    };
    has_its_color(&received);

    let mut watcher = server.enter("watcher", watcher).await;
    watcher.pushed();
    // It has to be taken off first.
    player.send(put(shirt, id, 0)).await;
    player.send(drop_item(shirt)).await;
    has_its_color(&watcher.pushed());
}

#[tokio::test]
async fn chosen_clothes_can_be_taken_off_and_put_on_again() {
    let (server, store) = server();
    let id = create(&server, "Bones", DRESSED).await;
    let mut player = server.log_in("Bones").await;
    let (own, _) = look(&player.enter(id).await, id);
    let dressed = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
    assert_eq!(shown(&own).0, dressed);
    player.pushed();

    let items = store.inner.list_items(id).await.unwrap();
    let find = |class| items.iter().find(|it| it.class == class).unwrap().id;
    let bare = [
        (COWL, vec![dressed[0], (HEAD, 0x401), dressed[2]]),
        (LOOSE_SHIRT, vec![(HEAD, 0x401), dressed[2]]),
        // The shoes had covered the trousers here.
        (SHOES, vec![(HEAD, 0x401), (LEG, 0x803)]),
        (BAGGY_PANTS, vec![(HEAD, 0x401)]),
    ];
    for (class, parts) in bare {
        let (_, look, _) = changed(&player.send(put(find(class), id, 0)).await);
        let mut shown = shown(&look).0;
        shown.sort_unstable();
        let mut parts = parts;
        parts.sort_unstable();
        assert_eq!(shown, parts, "without {class}");
    }
    assert_eq!(worn(&store.inner.list_items(id).await.unwrap()), []);
    for (class, slots) in SLOTS {
        let mut received = player.send(wear(find(class), slots)).await;
        received.retain(|(opcode, _)| *opcode != OBJ_DESC_EVENT);
        let told = told(&received);
        assert!(
            told.contains(&Told::Wears(find(class), slots.bits())),
            "{told:?}"
        );
    }
}

/// The client lets nobody choose these.
#[tokio::test]
async fn new_characters_go_without_clothes_that_nobody_can_choose() {
    let shirt = |style, color, hue| Choice {
        clothes: [NAKED[0], [style, color], [0, 2], NAKED[3]],
        clothing_hues: [0.0, hue, 0.0, 0.0],
        ..CHOICE
    };
    // There's no such shirt or color, and no hue.
    for (index, choice) in [
        shirt(2, 2, 0.5),
        shirt(1, 3, 0.5),
        shirt(1, 2, f64::NAN),
        shirt(1, 2, -1.0),
    ]
    .into_iter()
    .enumerate()
    {
        let items = items(choice).await;
        assert_eq!(
            worn(&items)[..],
            [(BAGGY_PANTS, SLOTS[2].1.bits())],
            "{index}"
        );
    }
}

/// Without them, the server doesn't know what the choices are.
#[tokio::test]
async fn new_characters_have_no_clothes_if_no_looks_were_imported() {
    let (server, store) = server();
    store.inner.set_look_tables(Tables::default()).unwrap();
    let id = create(&server, "Bones", DRESSED).await;
    let items = store.inner.list_items(id).await.unwrap();
    assert_eq!(worn(&items), []);
    assert!(!items.is_empty());
    // Importing them later brings no clothes either.
    store.inner.set_look_tables(tables()).unwrap();
    let (own, _) = look(&server.log_in("Bones").await.enter(id).await, id);
    assert_eq!(shown(&own).0, [(HEAD, 0x401)]);
}

/// As with everything else that the server needs then.
#[tokio::test]
async fn nobody_is_created_while_the_store_fails() {
    use std::sync::atomic::Ordering;
    let (server, store) = server();
    for failing in [&store.failing_looks, &store.failing_clothing] {
        failing.store(true, Ordering::Relaxed);
        let mut player = server.log_in("Bones").await;
        let received = player.send(DRESSED.message("Bones", "Bones")).await;
        assert_eq!(opcodes(&received), [common::looks::CHAR_GEN_RESPONSE]);
        assert!(player.log().contains("STORE_ERROR"));
        failing.store(false, Ordering::Relaxed);
        assert_eq!(server.store.list_characters("Bones").await.unwrap(), []);
    }
}
