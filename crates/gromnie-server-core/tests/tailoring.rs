//! Integration tests for tailoring: putting the look of a piece of armor on another one.
//!
//! The messages and their texts are those of the captures from January 2017, in which a kit was used
//! on 18 pieces of armor, and what that made on 15.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    EquipMask, GameAction, ItemType, PropertyBool, PropertyDataId, PropertyInt, PropertyString,
    S2CMessage, SkillId, WeenieError,
};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemUpdateObject};
use asheron_rs::types::PackedDWORD;
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::{CHOICE, UNDEAD_SETUP, changed, create, object, shown, tables};
use common::trading;
use common::vendors::{self, buy, sell};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const KIT: u32 = 41956;
/// What it makes of a girth
const APPEARANCE: u32 = 42409;
const LAPYAN: u32 = 8650;
const HENNACIN: u32 = 8044;
const CHAINMAIL: u32 = 415;
const LEATHER: u32 = 63;
const LEATHER_LOOK: u32 = 0x1000_0048;
const GIRTH_SETUP: u32 = 0x0200_00D7;
const OFF: &str = "You tailor the appearance off an existing piece of armor.";
const ONTO: &str = "You tailor the appearance onto a different piece of armor.";

/// What the client's files have for both girths, but only a palette for each of these colors.
fn looks() -> Tables {
    let file = |colors: &[(u32, u32, u32)]| Clothing {
        fits: [GIRTH_SETUP, UNDEAD_SETUP]
            .map(|setup| (setup, Changes::default()))
            .into(),
        colors: colors
            .iter()
            .map(|(template, icon, palette)| {
                let dye = Dye {
                    palettes: vec![0x0400_0000 | palette],
                    ranges: vec![(100, 8)],
                };
                let icon = 0x0600_0000 | icon;
                let dyes = vec![dye];
                (*template, Color { icon, dyes })
            })
            .collect(),
    };
    let mut tables = tables();
    let chainmail = [
        (39, 0x12EE, 0x0BC0),
        (85, 0x178A, 0x0FCC),
        (87, 0x1787, 0x0FD3),
        (88, 0x1786, 0x1078),
    ];
    let leather = [
        (4, 0x12F1, 0x0111),
        (85, 0x2001, 0x0222),
        (87, 0x2002, 0x0333),
        (88, 0x2003, 0x0444),
    ];
    tables.clothing.insert(0x1000_0041, file(&chainmail));
    tables.clothing.insert(LEATHER_LOOK, file(&leather));
    tables
}

/// A Studded Leather Girth that someone dyed.
fn blue_leather() -> NewItem {
    let values = Values {
        value: Some(300),
        armor: Some(95),
        workmanship: Some(2),
        palette: Some(88),
        shade: Some(0.25),
        icon: Some(0x2003),
        ..Values::default()
    };
    special(LEATHER, values)
}

/// A Chainmail Girth as a monster leaves it, which was tinkered.
fn fine_chainmail() -> NewItem {
    let values = Values {
        value: Some(2030),
        burden: Some(400),
        armor: Some(130),
        material: Some(60),
        workmanship: Some(3),
        tinkers: Some(2),
        tinkerer: Some("Bo".into()),
        description: Some("Chainmail Girth of Something".into()),
        ..Values::default()
    };
    special(CHAINMAIL, values)
}

/// Ari has these.
async fn tailor(items: &[NewItem]) -> (Test, Player, Vec<u32>) {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let ids = test.fill(items).await;
    let ari = test.play().await;
    (test, ari, ids)
}

fn use_on(source: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[source, target])
}

/// Use one on the other, and wait until the clap is over. Returns what comes after it.
async fn sew(player: &mut Player, source: u32, target: u32) -> Vec<Received> {
    let started = player.send(use_on(source, target)).await;
    let clap = S2CMessage::MovementSetObjectMovement as u32;
    assert_eq!(opcodes(&started), [clap]);
    player.wake().await
}

/// What's stored about an item of its own
async fn own(test: &Test, item: u32) -> String {
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let item = items.iter().find(|it| it.id == item).unwrap();
    item.own.as_deref().unwrap_or_default().into()
}

#[tokio::test]
async fn armor_gets_the_look_of_another_piece() {
    let items = [NewItem::new(KIT, 2), blue_leather(), fine_chainmail()];
    let (test, mut ari, ids) = tailor(&items).await;
    let [kit, leather, chainmail] = ids[..] else {
        panic!()
    };

    let received = sew(&mut ari, kit, leather).await;
    let appearance = chainmail + 1;
    let expected = [
        // Two kits, both girths, and then one kit, the other girth, and this
        Told::Burden(10 + 400 + 919),
        Told::Size(kit, 1, 1),
        Told::Text(OFF.into()),
        Told::Gone(leather),
        Told::Used(WeenieError::None),
        Told::New(appearance, test.ari, 1),
    ];
    assert_eq!(told(&received), expected);
    let made: ItemCreateObject = object(&received, appearance).unwrap();
    let about = &made.weenie_description;
    assert_eq!(about.name, "Studded Leather Girth");
    assert_eq!(about.type_, ItemType::GEM);
    assert_eq!(about.icon, PackedDWORD(0x2003));
    assert_eq!(about.value, Some(653));
    assert_eq!(shown(&made.object_description).1, [(0x0444, 100, 8)]);

    let before = own(&test, chainmail).await;
    let received = sew(&mut ari, appearance, chainmail).await;
    let file = |key, value| Told::File(chainmail, key, value);
    let expected = [
        Told::Burden(10 + 400),
        Told::ColorIs(chainmail, 88),
        Told::Flag(chainmail, PropertyBool::Dyable, true),
        Told::Flag(chainmail, PropertyBool::IgnoreCloIcons, false),
        Told::Icon(chainmail, 0x0600_2003),
        file(PropertyDataId::Setup, GIRTH_SETUP),
        file(PropertyDataId::ClothingBase, LEATHER_LOOK),
        file(PropertyDataId::PaletteBase, 0x0400_007E),
        Told::Shade(chainmail, 0.25),
        Told::Text(ONTO.into()),
        Told::Gone(appearance),
        Told::Used(WeenieError::None),
        Told::Label(
            chainmail,
            PropertyString::Name,
            "Studded Leather Girth".into(),
        ),
        Told::Label(chainmail, PropertyString::LongDesc, String::new()),
        Told::Changed(chainmail, "Studded Leather Girth".into(), 2030),
    ];
    assert_eq!(told(&received), expected);
    let (_, now) = received.last().unwrap();
    let now: ItemUpdateObject = read(now);
    assert_eq!(now.weenie_desc.icon, PackedDWORD(0x2003));
    assert_eq!(shown(&now.object_desc).1, [(0x0444, 100, 8)]);

    // Everything else is as before.
    let kept = before
        .split(';')
        .filter(|it| !it.starts_with("description="));
    let kept: Vec<_> = kept.collect();
    assert_eq!(kept.len(), 7, "{before}");
    let after = own(&test, chainmail).await;
    for part in kept.into_iter().chain(["name=Studded Leather Girth"]) {
        assert!(after.split(';').any(|it| it == part), "{part}: {after}");
    }
    assert!(!after.contains("description"), "{after}");
    assert_eq!(test.has().await.len(), 2);
}

/// What a kit makes of the blue girth.
fn blue_values() -> Values {
    Values {
        name: Some("Studded Leather Girth".into()),
        setup: Some(GIRTH_SETUP),
        clothing: Some(LEATHER_LOOK),
        palette: Some(88),
        shade: Some(0.25),
        icon: Some(0x2003),
        ..Values::default()
    }
}

fn blue_look() -> NewItem {
    special(APPEARANCE, blue_values())
}

/// The same for a new Chainmail Girth.
fn chainmail_look() -> NewItem {
    let values = Values {
        name: Some("Chainmail Girth".into()),
        setup: Some(GIRTH_SETUP),
        clothing: Some(0x1000_0041),
        palette: Some(39),
        shade: Some(1.0),
        icon: Some(0x12EE),
        ..Values::default()
    };
    special(APPEARANCE, values)
}

const REFUSED: [Told; 1] = [Told::Used(WeenieError::YouDoNotPassCraftingRequirements)];

fn failed() -> [Told; 2] {
    let reason = WeenieError::CraftGeneralErrorUiMsg;
    [Told::Mistake(reason.clone()), Told::Used(reason)]
}

/// The name, icon and colors of something new that the player sees.
fn seen(received: &[Received], id: u32) -> (String, PackedDWORD, Vec<(u32, u32, u32)>) {
    let item = object(received, id);
    let item = item.unwrap_or_else(|| panic!("{id}: {:?}", opcodes(received)));
    let about = item.weenie_description;
    let colors = shown(&item.object_description).1;
    let colors = colors.iter().map(|it| (it.0, it.1.into(), it.2.into()));
    (about.name, about.icon, colors.collect())
}

fn blue() -> (String, PackedDWORD, Vec<(u32, u32, u32)>) {
    let colors = vec![(0x0444, 100, 8)];
    ("Studded Leather Girth".into(), PackedDWORD(0x2003), colors)
}

/// The last kit goes away. It works both ways, and again on the same armor.
#[tokio::test]
async fn armor_can_be_tailored_again() {
    let items = [
        NewItem::new(KIT, 1),
        NewItem::new(CHAINMAIL, 1),
        blue_leather(),
        blue_look(),
    ];
    let (test, mut ari, ids) = tailor(&items).await;
    let [kit, chainmail, leather, blue] = ids[..] else {
        panic!()
    };
    let received = sew(&mut ari, kit, chainmail).await;
    let look = blue + 1;
    let expected = [
        Told::Burden(350 + 2 * 919),
        Told::Text(OFF.into()),
        Told::Gone(kit),
        Told::Gone(chainmail),
        Told::Used(WeenieError::None),
        Told::New(look, test.ari, 1),
    ];
    assert_eq!(told(&received), expected);

    for (look, name, icon) in [
        (look, "Chainmail Girth", 0x12EE),
        (blue, "Studded Leather Girth", 0x2003),
    ] {
        let told = told(&sew(&mut ari, look, leather).await);
        assert_eq!(told.last(), Some(&Told::Changed(leather, name.into(), 300)));
        assert!(told.contains(&Told::Icon(leather, 0x0600_0000 | icon)));
        assert!(told.contains(&Told::Gone(look)));
    }
    assert_eq!(test.has().await, [(leather, 1, 0)]);
    let own = own(&test, leather).await;
    let expected = "value=300;armor=95;workmanship=2;palette=88;icon=8195;setup=33554647;clothing=268435528;shade=0.25;name=Studded Leather Girth";
    assert_eq!(own, expected);
}

/// Also after a break. A look that's taken off has nothing of either.
#[tokio::test]
async fn spells_and_what_someone_wrote_stay_on_the_armor() {
    let values = Values {
        spellcraft: Some(100),
        difficulty: Some(5),
        max_mana: Some(500),
        mana_time: Some(20),
        own_spells: Some(vec![1477, 558]),
        ..Values::default()
    };
    let items = [
        special(CHAINMAIL, values),
        blue_look(),
        NewItem::new(KIT, 1),
    ];
    let (test, mut ari, ids) = tailor(&items).await;
    let [armor, look, kit] = ids[..] else {
        panic!()
    };
    ari.send(inscribe(armor, "Bo's")).await;
    let mut expected = examine(&mut ari, armor).await;
    assert_eq!(expected.spells, [1477, 558]);
    let written = PropertyString::Inscription as u32;
    assert_eq!(expected.strings[&written], "Bo's");
    assert_eq!(expected.ints[&(PropertyInt::ItemCurMana as u32)], 500);

    let changed = told(&sew(&mut ari, look, armor).await);
    assert!(changed.contains(&Told::Text(ONTO.into())), "{changed:?}");
    // Tailored armor says that it has no description.
    let description = PropertyString::LongDesc as u32;
    expected.strings.insert(description, String::new());
    assert_eq!(examine(&mut ari, armor).await, expected);
    ari.log_off().await;
    test.server.wait(60);
    let mut ari = test.server.log_in("alice").await;
    ari.enter(test.ari).await;
    assert_eq!(examine(&mut ari, armor).await, expected);

    sew(&mut ari, kit, armor).await;
    let has = test.has().await;
    let [(look, 1, 0)] = has[..] else {
        panic!("{has:?}")
    };
    let seen = examine(&mut ari, look).await;
    assert!(seen.spells.is_empty(), "{seen:?}");
    assert!(!seen.strings.contains_key(&written), "{seen:?}");
}

/// A kit only takes looks of girths, which only go on girths. The kit and all else stay.
#[tokio::test]
async fn nothing_is_used_up_if_things_do_not_fit() {
    let items = [
        NewItem::new(KIT, 2),
        blue_look(),
        // Like one that an operator made
        NewItem::new(APPEARANCE, 1),
        NewItem::new(CHAINMAIL, 1),
        NewItem::new(414, 1),
        NewItem::new(SHIRT, 1),
        NewItem::new(APPLE, 1),
        blue_leather(),
    ];
    let (test, mut ari, ids) = tailor(&items).await;
    let [kit, look, empty, chainmail, breastplate, shirt, apple, worn] = ids[..] else {
        panic!()
    };
    ari.send(wear(worn, EquipMask::ABDOMEN)).await;
    let before = test.has().await;
    for source in [kit, look] {
        for target in [kit, look, empty, breastplate, shirt, apple, worn] {
            let received = sew(&mut ari, source, target).await;
            assert_eq!(told(&received), REFUSED, "{source} on {target}");
        }
    }
    assert_eq!(told(&sew(&mut ari, empty, chainmail).await), REFUSED);
    assert_eq!(test.has().await, before);
}

/// Only an operator could make several of one. A kit takes one of them.
#[tokio::test]
async fn nobody_loses_several_of_one() {
    let several = |item: NewItem| NewItem { amount: 3, ..item };
    for (look, armor) in [
        (several(blue_look()), fine_chainmail()),
        (blue_look(), several(fine_chainmail())),
    ] {
        let (test, mut ari, ids) = tailor(&[look, armor]).await;
        let before = (test.has().await, own(&test, ids[1]).await);
        assert_eq!(told(&sew(&mut ari, ids[0], ids[1]).await), REFUSED);
        assert_eq!((test.has().await, own(&test, ids[1]).await), before);
    }
    let items = [NewItem::new(KIT, 1), several(fine_chainmail())];
    let (test, mut ari, ids) = tailor(&items).await;
    sew(&mut ari, ids[0], ids[1]).await;
    let look = ids[1] + 1;
    assert_eq!(test.has().await, [(ids[1], 2, 0), (look, 1, 0)]);
}

/// Someone can do a lot during the clap.
#[tokio::test]
async fn a_girth_that_is_worn_or_dropped_in_the_middle_stays_as_it_is() {
    for wears in [true, false] {
        let items = [NewItem::new(KIT, 1), blue_leather()];
        let (test, mut ari, ids) = tailor(&items).await;
        ari.send(use_on(ids[0], ids[1])).await;
        let (request, answer) = match wears {
            true => (
                wear(ids[1], EquipMask::ABDOMEN),
                WeenieError::YouDoNotPassCraftingRequirements,
            ),
            false => (drop_item(ids[1]), WeenieError::None),
        };
        ari.send(request).await;
        assert_eq!(told(&ari.wake().await), [Told::Used(answer)]);
        let kits = test.has().await;
        assert!(kits.contains(&(ids[0], 1, 0)), "{kits:?}");
    }
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    for items in [
        [NewItem::new(KIT, 1), blue_leather()],
        [blue_look(), fine_chainmail()],
    ] {
        let (test, mut ari, ids) = tailor(&items).await;
        let before = (test.has().await, own(&test, ids[1]).await);
        for failing in [&test.store.failing_moves, &test.store.failing_items] {
            ari.send(use_on(ids[0], ids[1])).await;
            failing.store(true, Ordering::Relaxed);
            ari.wake().await;
            failing.store(false, Ordering::Relaxed);
            assert_eq!((test.has().await, own(&test, ids[1]).await), before);
        }
        ari.send(use_on(ids[0], ids[1])).await;
        test.store.failing_moves.store(true, Ordering::Relaxed);
        assert_eq!(told(&ari.wake().await), failed());
    }
}

/// It was stored, so doing it again can't make a second one.
#[tokio::test]
async fn nothing_is_doubled_if_an_answer_is_lost() {
    for items in [
        [NewItem::new(KIT, 1), blue_leather()],
        [blue_look(), fine_chainmail()],
    ] {
        let (test, mut ari, ids) = tailor(&items).await;
        test.store.lost_deals.store(true, Ordering::Relaxed);
        assert_eq!(told(&sew(&mut ari, ids[0], ids[1]).await), failed());
        test.store.lost_deals.store(false, Ordering::Relaxed);
        assert_eq!(test.has().await.len(), 1);
        ari.send(use_on(ids[0], ids[1])).await;
        assert_eq!(test.has().await.len(), 1);
    }
}

/// The girth makes room for what comes from it, but that's heavier.
#[tokio::test]
async fn a_full_pack_is_no_problem_but_the_weight_is() {
    let mut items = vec![NewItem::new(KIT, 2), blue_leather()];
    items.extend((0..100).map(|_| NewItem::new(PYREAL, 1)));
    let (_test, mut ari, ids) = tailor(&items).await;
    let received = told(&sew(&mut ari, ids[0], ids[1]).await);
    assert!(received.contains(&Told::Text(OFF.into())), "{received:?}");

    // 150 for each point of Strength is ten times what someone with 10 carries: 3 times that is
    // the most.
    let heavy = Values {
        burden: Some(4300),
        ..Values::default()
    };
    let items = [
        NewItem::new(KIT, 2),
        blue_leather(),
        special(CHAINMAIL, heavy),
    ];
    let (test, mut ari, ids) = tailor(&items).await;
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = 10;
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    ari.log_off().await;
    ari.enter(test.ari).await;
    let before = test.has().await;
    let reason = WeenieError::CraftGeneralErrorUiMsg;
    let too_heavy = [
        Told::Mistake(WeenieError::YouAreTooEncumbered),
        Told::Mistake(reason.clone()),
        Told::Used(reason),
    ];
    assert_eq!(told(&sew(&mut ari, ids[0], ids[1]).await), too_heavy);
    assert_eq!(test.has().await, before);
}

/// Dye works on armor by its class, but its colors and icons are those of the look.
#[tokio::test]
async fn tailored_armor_is_dyed_in_the_colors_of_its_new_look() {
    // Someone who can't cook botches it.
    for (dye, attributes, icon, palette) in [
        (LAPYAN, 1000, 0x2003, 0x0444),
        (HENNACIN, 1000, 0x2001, 0x0222),
        (HENNACIN, 1, 0x2002, 0x0333),
    ] {
        let gray = Values {
            palette: Some(4),
            icon: Some(0x12F1),
            ..blue_values()
        };
        let items = [
            NewItem::new(dye, 1),
            special(APPEARANCE, gray),
            fine_chainmail(),
        ];
        let (test, mut ari, ids) = tailor(&items).await;
        let mut stats = CharacterStats::new();
        for attribute in &mut stats.attributes {
            attribute.innate = attributes;
        }
        let cooking = skills::info(SkillId::Cooking as u32).unwrap();
        let trained = stats.train_skill(cooking, cooking.training_cost, 1);
        trained.unwrap();
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        ari.log_off().await;
        ari.enter(test.ari).await;

        // What isn't armor yet doesn't take dye.
        sew(&mut ari, ids[0], ids[1]).await;
        assert_eq!(test.has().await.len(), 3);
        sew(&mut ari, ids[1], ids[2]).await;
        let received = sew(&mut ari, ids[0], ids[2]).await;
        let is_changed = |it: &&Received| it.0 == S2CMessage::ItemUpdateObject as u32;
        let (_, now) = received.iter().find(is_changed).unwrap();
        let now: ItemUpdateObject = read(now);
        assert_eq!(now.weenie_desc.name, "Studded Leather Girth");
        assert_eq!(now.weenie_desc.icon, PackedDWORD(icon));
        assert_eq!(shown(&now.object_desc).1, [(palette, 100, 8)]);
    }
}

/// Others see the new look of whoever wears it.
#[tokio::test]
async fn others_see_the_new_look() {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let ids = test.fill(&[blue_look(), NewItem::new(CHAINMAIL, 1)]).await;
    let bones = create(&test.server, "Bones", CHOICE).await;
    let mut ari = test.play().await;
    let mut bones = test.server.enter("Bones", bones).await;
    ari.pushed();
    ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    sew(&mut ari, ids[0], ids[1]).await;
    let bo = test.store.find("Bones").await;
    ari.send(give(bo, ids[1], 1)).await;
    let given = bones.pushed();
    assert_eq!(seen(&given, ids[1]), blue());
    bones.send(wear(ids[1], EquipMask::ABDOMEN)).await;
    let watched: Vec<_> = ari
        .pushed()
        .into_iter()
        .filter(|(opcode, _)| *opcode == common::looks::OBJ_DESC_EVENT)
        .collect();
    let look = changed(&watched);
    assert!(shown(&look.1).1.contains(&(0x0444, 100, 8)), "{look:?}");
}

/// The look that a kit took off, and armor with one: on the ground, given, and after a break.
#[tokio::test]
async fn a_look_stays_wherever_it_goes() {
    let items = [blue_look(), chainmail_look(), NewItem::new(CHAINMAIL, 1)];
    let (test, mut ari, ids) = tailor(&items).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bo_plays = test.server.enter("bob", bo).await;
    ari.pushed();
    let [blue_one, gray_one, armor] = ids[..] else {
        panic!()
    };
    // The armor is blue then, and there's another one with that look.
    sew(&mut ari, blue_one, armor).await;
    ari.send(drop_item(armor)).await;
    assert_eq!(seen(&bo_plays.pushed(), armor), blue());
    ari.send(put(armor, test.ari, 0)).await;
    ari.send(give(bo, gray_one, 1)).await;
    ari.send(give(bo, armor, 1)).await;
    let given = bo_plays.pushed();
    let gray = (
        "Chainmail Girth".to_string(),
        PackedDWORD(0x12EE),
        vec![(0x0BC0, 100, 8)],
    );
    assert_eq!(seen(&given, armor), blue());
    assert_eq!(seen(&given, gray_one), gray);
    bo_plays.log_off().await;
    test.server.wait(60);
    let mut bo_plays = test.server.log_in("bob").await;
    let entered = bo_plays.enter(bo).await;
    assert_eq!(seen(&entered, armor), blue());
    assert_eq!(seen(&entered, gray_one), gray);
}

/// Bo sees what Ari offers, and gets it.
#[tokio::test]
async fn a_look_stays_in_a_trade() {
    let items = [blue_look(), blue_look(), NewItem::new(CHAINMAIL, 1)];
    let (test, mut ari, ids) = tailor(&items).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bo_plays = test.server.enter("bob", bo).await;
    let [used, look, armor] = ids[..] else {
        panic!()
    };
    sew(&mut ari, used, armor).await;
    ari.pushed();
    bo_plays.pushed();
    let started = told(&ari.send(trading::open(bo)).await);
    let [Told::TradeStarts(_, _, stamp)] = started[..] else {
        panic!("{started:?}");
    };
    for item in [look, armor] {
        ari.send(trading::offer(item)).await;
        let window = bo_plays.pushed();
        assert!(told(&window).contains(&Told::Shows(item)));
        assert_eq!(seen(&window, item), blue());
    }
    test.server.wait(2);
    let both = [look, armor];
    ari.send(trading::accept(stamp, &both, &[])).await;
    let received = bo_plays.send(trading::accept(stamp, &[], &both)).await;
    assert!(told(&received).contains(&Told::TradeIsDone));
    assert_eq!(test.has().await, []);

    // Bo knows them already. They're described again after the next login.
    bo_plays.log_off().await;
    test.server.wait(60);
    let mut bo_plays = test.server.log_in("bob").await;
    let entered = bo_plays.enter(bo).await;
    for item in both {
        assert_eq!(seen(&entered, item), blue());
    }
}

fn dealer() -> NpcRecord {
    let mut dealer = vendors::vendor();
    let shop = dealer.shop.as_mut().unwrap();
    shop.kinds = u32::MAX;
    shop.max_value = 1_000_000;
    dealer
}

/// Each look is a thing of its own at a vendor, also next to armor of the same class.
#[tokio::test]
async fn vendors_keep_looks_apart() {
    let store = MemoryStore::new().with_npcs(vec![dealer()]);
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let items = [
        blue_look(),
        blue_look(),
        chainmail_look(),
        blue_look(),
        NewItem::new(CHAINMAIL, 1),
        NewItem::new(CHAINMAIL, 1),
        NewItem::new(PYREAL, 10_000),
    ];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    sew(&mut ari, ids[0], ids[4]).await;
    let sold = &ids[1..6];
    let received = ari
        .send(sell(&sold.iter().map(|id| (*id, 1)).collect::<Vec<_>>()))
        .await;
    let wares = events(&received, common::vendors::SHOP);
    let window: asheron_rs::gameevents::VendorVendorInfo = read(wares.last().unwrap());
    let shown: Vec<_> = window
        .items
        .list
        .iter()
        .filter_map(|item| match item {
            asheron_rs::types::ItemProfile::TypeNeg1(item) => Some((
                item.object_id.0,
                item.weenie_description.name.clone(),
                item.weenie_description.icon,
            )),
            _ => None,
        })
        .filter(|(id, ..)| sold.contains(id))
        .collect();
    let leather = |id| (id, "Studded Leather Girth".to_string(), PackedDWORD(0x2003));
    let chainmail = |id| (id, "Chainmail Girth".to_string(), PackedDWORD(0x12EE));
    // The last one comes first.
    let expected = [
        chainmail(ids[5]),
        leather(ids[4]),
        leather(ids[3]),
        chainmail(ids[2]),
        leather(ids[1]),
    ];
    assert_eq!(shown, expected);
    for id in [ids[4], ids[1]] {
        let received = ari.send(buy(&[(id, 1)])).await;
        assert_eq!(seen(&received, id), blue());
    }
}

/// As in the captures. Its armor level is that of its class.
#[tokio::test]
async fn players_examine_a_look() {
    let items = [blue_look(), fine_chainmail(), chainmail_look()];
    let (_test, mut ari, ids) = tailor(&items).await;
    let info = appraise(&mut ari, ids[0]).await;
    let ints = info.int_properties.unwrap().table;
    let number = |key| ints.get(&key).copied();
    assert_eq!(number(PropertyInt::Value), Some(653));
    assert_eq!(number(PropertyInt::EncumbranceVal), Some(919));
    assert_eq!(number(PropertyInt::ArmorLevel), Some(0));
    let flags = info.bool_properties.unwrap().table;
    assert_eq!(flags.get(&PropertyBool::Dyable), Some(&true));
    let armor = info.armor_profile.unwrap();
    assert_eq!(armor.prot_slashing, 1.3);

    // Retail also said nothing about these, but sent that. Other armor with workmanship has its name
    // there.
    let description = |info: asheron_rs::gameevents::ItemSetAppraiseInfo| {
        let texts = info.string_properties.unwrap().table;
        texts.get(&PropertyString::LongDesc).cloned()
    };
    let look = appraise(&mut ari, ids[2]).await;
    assert_eq!(description(look).as_deref(), Some(""));
    sew(&mut ari, ids[0], ids[1]).await;
    let armor = appraise(&mut ari, ids[1]).await;
    assert_eq!(description(armor).as_deref(), Some(""));
}
