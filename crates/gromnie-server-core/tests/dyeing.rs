//! Integration tests for dyes: using a pot of dye on armor.
//!
//! The messages and their texts are those of retail captures from January 2017, in which 95 of 97
//! tries worked.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ConfirmationType, EquipMask, GameAction, GameEvent, PropertyBool, PropertyInt, PropertyString,
    S2CMessage, SkillId, WeenieError,
};
use asheron_rs::gameevents::CharacterConfirmationRequest;
use asheron_rs::messages::s2c::{ItemCreateObject, ItemUpdateObject};
use asheron_rs::types::PackedDWORD;
use common::examining::*;
use common::items::*;
use common::looks::{CHOICE, UNDEAD_SETUP, changed, create, shown, tables};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

const LAPYAN: u32 = 8650;
const HENNACIN: u32 = 8044;
const COOKING_POT: u32 = 4759;
const GIRTH: u32 = 415;
const LEATHER_BOOTS: u32 = 115;
/// The colors of the dyes, and that of armor whose dyeing failed
const BLUE: i32 = 88;
const RED: i32 = 85;
const BOTCHED: i32 = 87;
/// `UseCraftingChanceOfSuccessDialog` in ACE's `CharacterOption`
const SHOW_CHANCE: u32 = 0x1A;

/// What the client's file has for the girth, but only a palette for each of these colors: the one
/// for metal.
fn looks() -> Tables {
    let color = |template: u32, icon: u32, palette: u32| {
        let dye = Dye {
            palettes: vec![0x0400_0000 | palette],
            ranges: vec![(100, 8)],
        };
        let icon = 0x0600_0000 | icon;
        let dyes = vec![dye];
        (template, Color { icon, dyes })
    };
    let girth = Clothing {
        fits: [
            (0x0200_00D7, Changes::default()),
            (UNDEAD_SETUP, Changes::default()),
        ]
        .into(),
        colors: [
            color(19, 0x1013, 0x0BC0),
            color(85, 0x178A, 0x0FCC),
            color(87, 0x1787, 0x0FD3),
            color(88, 0x1786, 0x1078),
        ]
        .into(),
    };
    let mut tables = tables();
    tables.clothing.insert(0x1000_0041, girth);
    tables
}

/// As a monster leaves it
fn girth() -> Values {
    Values {
        value: Some(2030),
        armor: Some(130),
        workmanship: Some(3),
        tinkers: Some(2),
        palette: Some(19),
        shade: Some(0.25),
        icon: Some(0x1013),
        ..Values::default()
    }
}

fn pots(class: u32, amount: u16) -> NewItem {
    NewItem::new(class, amount)
}

/// Someone who's this good at everything, and trained Cooking.
async fn cook(attributes: u32) -> CharacterStats {
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = attributes;
    }
    let cooking = skills::info(SkillId::Cooking as u32).unwrap();
    stats
        .train_skill(cooking, cooking.training_cost, 1)
        .unwrap();
    stats
}

/// Ari cooks like that, and has these.
async fn dyer(attributes: u32, items: &[NewItem]) -> (Test, Player, Vec<u32>) {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    dyer_with(store, attributes, items).await
}

async fn dyer_with(
    store: MemoryStore,
    attributes: u32,
    items: &[NewItem],
) -> (Test, Player, Vec<u32>) {
    let test = Test::with_store(store).await;
    let stats = cook(attributes).await;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test.fill(items).await;
    let ari = test.play().await;
    (test, ari, ids)
}

fn use_on(source: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[source, target])
}

/// Use a pot on an item, and wait until the clap is over. Returns what comes after it.
async fn dye(player: &mut Player, pot: u32, target: u32) -> Vec<Received> {
    let started = player.send(use_on(pot, target)).await;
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

/// How many Cooking Pots Ari has
async fn empty_pots(test: &Test) -> usize {
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let pots = items.iter().filter(|it| it.class == COOKING_POT);
    pots.count()
}

#[tokio::test]
async fn a_dye_changes_the_color_of_armor() {
    for (class, color, icon) in [(LAPYAN, BLUE, 0x1786), (HENNACIN, RED, 0x178A)] {
        let items = [pots(class, 2), special(GIRTH, girth())];
        let (test, mut ari, ids) = dyer(1000, &items).await;
        let [pot, girth] = ids[..] else { panic!() };
        let before = own(&test, girth).await;

        let received = dye(&mut ari, pot, girth).await;
        let skill = S2CMessage::QualitiesPrivateUpdateSkill as u32;
        assert!(opcodes(&received).contains(&skill), "no experience");
        let empty = girth + 1;
        let same = [
            Told::ColorIs(girth, color),
            Told::Icon(girth, 0x0600_0000 | icon),
            Told::Text("You apply the dye.".into()),
            Told::Changed(girth, "Chainmail Girth".into(), 2030),
        ];
        let done = Told::Used(WeenieError::None);
        let mut expected = same.to_vec();
        expected.extend([Told::Size(pot, 1, 100), done.clone()]);
        expected.push(Told::New(empty, test.ari, 1));
        assert_eq!(told(&without_practice(&received)), expected);
        let is_changed = |it: &&Received| it.0 == S2CMessage::ItemUpdateObject as u32;
        let (_, now) = received.iter().find(is_changed).unwrap();
        let now: ItemUpdateObject = read(now);
        assert_eq!(now.weenie_desc.icon, PackedDWORD(icon));

        // Nothing else about it changes, also not how often it was tinkered.
        let expected = before
            .replace("palette=19", &format!("palette={color}"))
            .replace(&format!("icon={}", 0x1013), &format!("icon={icon}"));
        assert_eq!(own(&test, girth).await, expected);

        // The same again, with the last of the dye
        let mut expected = same.to_vec();
        expected.extend([Told::Gone(pot), done]);
        expected.push(Told::New(empty + 1, test.ari, 1));
        let received = dye(&mut ari, pot, girth).await;
        assert_eq!(told(&without_practice(&received)), expected);
        assert_eq!(empty_pots(&test).await, 2);
    }
}

#[tokio::test]
async fn failing_botches_the_color_and_damages_the_armor() {
    // Even someone this bad gets it right once in 800 tries.
    for _ in 0..5 {
        let items = [pots(LAPYAN, 2), special(GIRTH, girth())];
        let (test, mut ari, ids) = dyer(1, &items).await;
        let [pot, girth] = ids[..] else { panic!() };
        let first = told(&dye(&mut ari, pot, girth).await);
        let ints = examine(&mut ari, girth).await.ints;
        let second = told(&dye(&mut ari, pot, girth).await);
        if [&first, &second]
            .iter()
            .any(|it| it.contains(&Told::ColorIs(girth, BLUE)))
        {
            continue;
        }
        let text = "You apply the dye, but in the process, you damage the target.";
        let expected = [
            Told::ColorIs(girth, BOTCHED),
            Told::ArmorIs(girth, 110),
            Told::Icon(girth, 0x0600_1787),
            Told::Text(text.into()),
            Told::Changed(girth, "Chainmail Girth".into(), 2030),
            Told::Size(pot, 1, 100),
            Told::Used(WeenieError::None),
            Told::New(girth + 1, test.ari, 1),
        ];
        assert_eq!(first, expected);
        assert_eq!(ints[&(PropertyInt::ArmorLevel as u32)], 110);
        assert_eq!(ints[&(PropertyInt::NumTimesTinkered as u32)], 2);
        // It went wrong again.
        assert_eq!(second[1], Told::ArmorIs(girth, 90));
        let own = own(&test, girth).await;
        assert!(
            own.contains("armor=90") && own.contains("shade=0.25"),
            "{own}"
        );
        assert_eq!(empty_pots(&test).await, 2);
        return;
    }
    panic!("it always worked");
}

/// Armor without anything of its own takes dye too, and needs no workmanship.
#[tokio::test]
async fn a_color_outlasts_a_restart() {
    let items = [pots(HENNACIN, 1), NewItem::new(GIRTH, 1)];
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let [pot, girth] = ids[..] else { panic!() };
    dye(&mut ari, pot, girth).await;
    ari.log_off().await;
    test.server.wait(60);
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let created = received
        .iter()
        .filter(|(opcode, _)| *opcode == S2CMessage::ItemCreateObject as u32);
    let mut created = created.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let created = created.find(|item| item.object_id.0 == girth).unwrap();
    assert_eq!(created.weenie_description.icon, PackedDWORD(0x178A));
    assert_eq!(shown(&created.object_description).1, [(0x0FCC, 100, 8)]);
}

/// As with tinkering, only the client moves it to the front. The empty pot is new, so it goes there.
#[tokio::test]
async fn dyed_armor_keeps_its_place_in_the_pack() {
    let items = [
        NewItem::new(APPLE, 1),
        NewItem::new(GIRTH, 1),
        pots(LAPYAN, 2),
    ];
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let [apple, girth, pot] = ids[..] else {
        panic!()
    };
    dye(&mut ari, pot, girth).await;
    ari.log_off().await;
    let received = ari.enter(test.ari).await;
    let empty = pot + 1;
    assert_eq!(packs(&received), (vec![empty, apple, girth, pot], vec![]));
}

#[tokio::test]
async fn only_some_armor_takes_dye() {
    let items = [
        pots(LAPYAN, 1),
        NewItem::new(LEATHER_BOOTS, 1),
        NewItem::new(SHIRT, 1),
        NewItem::new(APPLE, 1),
    ];
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let before = test.has().await;
    for item in &ids[1..3] {
        let reason = WeenieError::YouDoNotPassCraftingRequirements;
        assert_eq!(
            told(&dye(&mut ari, ids[0], *item).await),
            [
                Told::Text("The target is not dyeable!".into()),
                Told::Mistake(reason.clone()),
                Told::Used(reason),
            ]
        );
    }
    let reason = WeenieError::CraftGeneralErrorNoUiMsg;
    assert_eq!(
        told(&dye(&mut ari, ids[0], ids[3]).await),
        [
            Told::Status("You cannot use Lapyan Dye Pot on Apple.".into()),
            Told::Mistake(reason.clone()),
            Told::Used(reason),
        ]
    );
    assert_eq!(test.has().await, before);
}

/// Only an operator could make several of one, and the others would be lost.
#[tokio::test]
async fn nobody_loses_several_of_one() {
    let several = NewItem {
        amount: 3,
        ..special(GIRTH, girth())
    };
    let (test, mut ari, ids) = dyer(400, &[pots(LAPYAN, 1), several]).await;
    let before = (test.has().await, own(&test, ids[1]).await);
    let refused = Told::Used(WeenieError::YouDoNotPassCraftingRequirements);
    assert_eq!(told(&dye(&mut ari, ids[0], ids[1]).await), [refused]);
    assert_eq!((test.has().await, own(&test, ids[1]).await), before);
}

#[tokio::test]
async fn it_takes_cooking() {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let ids = test.fill(&[pots(LAPYAN, 1), special(GIRTH, girth())]).await;
    let before = test.has().await;
    let mut ari = test.play().await;
    let reason = WeenieError::YouAreNotTrainedInThatTradeSkill;
    assert_eq!(
        told(&dye(&mut ari, ids[0], ids[1]).await),
        [Told::Mistake(reason.clone()), Told::Used(reason)]
    );
    assert_eq!(test.has().await, before);
}

/// Without the client's data, nobody knows what the dyed armor would look like.
#[tokio::test]
async fn nothing_is_used_up_without_looks() {
    let items = [pots(LAPYAN, 1), special(GIRTH, girth())];
    let (test, mut ari, ids) = dyer_with(MemoryStore::new(), 1000, &items).await;
    let before = test.has().await;
    let reason = WeenieError::CraftGeneralErrorUiMsg;
    assert_eq!(
        told(&dye(&mut ari, ids[0], ids[1]).await),
        [Told::Mistake(reason.clone()), Told::Used(reason)]
    );
    assert_eq!(test.has().await, before);
    assert!(ari.log().contains("No dye for 415"), "{}", ari.log());
}

/// Say yes or no to the only thing that the server just asked. Returns what comes after that.
async fn answer(player: &mut Player, asked: &[Received], yes: bool) -> Vec<Received> {
    let asked = event(asked, GameEvent::CharacterConfirmationRequest);
    let asked: CharacterConfirmationRequest = read(asked);
    assert_eq!(asked.confirmation_type, ConfirmationType::Craft);
    let text = "You determine that you have a 100 percent chance to succeed.";
    assert_eq!(asked.text, text);
    let answer = [ConfirmationType::Craft as u32, asked.context_id, yes.into()];
    let answer = action(GameAction::CharacterConfirmationResponse, &answer);
    player.send(answer).await
}

#[tokio::test]
async fn players_can_see_the_chance_first_and_say_no() {
    let mut items = vec![pots(LAPYAN, 2), special(GIRTH, girth())];
    items.extend((0..100).map(|_| NewItem::new(DAGGER, 1)));
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let show = action(
        GameAction::CharacterPlayerOptionChangedEvent,
        &[SHOW_CHANCE, 1],
    );
    assert!(ari.send(show).await.is_empty());
    // Without room for the empty pot, there's nothing to ask.
    let full = [
        Told::Text("Unable to create result!".into()),
        Told::Used(WeenieError::None),
    ];
    assert_eq!(told(&dye(&mut ari, ids[0], ids[1]).await), full);
    ari.send(drop_item(ids[2])).await;

    let before = (test.has().await, own(&test, ids[1]).await);
    let asked = dye(&mut ari, ids[0], ids[1]).await;
    assert_eq!((test.has().await, own(&test, ids[1]).await), before);
    let reason = WeenieError::YouChickenOut;
    assert_eq!(
        told(&answer(&mut ari, &asked, false).await),
        [Told::Mistake(reason.clone()), Told::Used(reason)]
    );
    assert_eq!((test.has().await, own(&test, ids[1]).await), before);

    let asked = dye(&mut ari, ids[0], ids[1]).await;
    let done = told(&without_practice(&answer(&mut ari, &asked, true).await));
    assert_eq!(done[0], Told::ColorIs(ids[1], BLUE));
    assert!(done.contains(&Told::Size(ids[0], 1, 100)), "{done:?}");
    assert_eq!(empty_pots(&test).await, 1);
}

#[tokio::test]
async fn the_empty_pot_needs_room() {
    let mut items = vec![pots(LAPYAN, 2), special(GIRTH, girth())];
    items.extend((0..100).map(|_| NewItem::new(DAGGER, 1)));
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let before = test.has().await;
    let full = [
        Told::Text("Unable to create result!".into()),
        Told::Used(WeenieError::None),
    ];
    assert_eq!(told(&dye(&mut ari, ids[0], ids[1]).await), full);
    assert_eq!(test.has().await, before);
    ari.send(drop_item(ids[2])).await;
    dye(&mut ari, ids[0], ids[1]).await;
    // It's full again, but the last pot of dye makes room.
    dye(&mut ari, ids[0], ids[1]).await;
    assert_eq!(empty_pots(&test).await, 2);
}

#[tokio::test]
async fn nothing_changes_if_it_cannot_be_stored() {
    let items = [pots(LAPYAN, 1), special(GIRTH, girth())];
    let (test, mut ari, ids) = dyer(1000, &items).await;
    let before = (test.has().await, own(&test, ids[1]).await);
    let started = ari.send(use_on(ids[0], ids[1])).await;
    assert_eq!(started.len(), 1);
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let reason = WeenieError::CraftGeneralErrorUiMsg;
    assert_eq!(
        told(&ari.wake().await),
        [Told::Mistake(reason.clone()), Told::Used(reason)]
    );
    assert_eq!((test.has().await, own(&test, ids[1]).await), before);
}

#[tokio::test]
async fn others_see_the_new_color_of_worn_armor() {
    let store = MemoryStore::new();
    store.set_look_tables(looks()).unwrap();
    let test = Test::with_store(store).await;
    let bones = create(&test.server, "Bones", CHOICE).await;
    let mut stats = test.store.inner.get_stats(bones).await.unwrap().unwrap();
    let looks = stats.looks.take();
    stats = CharacterStats {
        looks,
        ..cook(1000).await
    };
    test.store.inner.save_stats(bones, &stats).await.unwrap();
    let girth = test.give_to("Bones", GIRTH, 1).await;
    let pot = test.give_to("Bones", LAPYAN, 1).await;
    let mut watcher = test.play().await;
    let mut player = test.server.enter("Bones", bones).await;
    player.send(wear(girth, EquipMask::ABDOMEN)).await;
    watcher.pushed();

    let received = dye(&mut player, pot, girth).await;
    let look = changed(&received);
    assert!(shown(&look.1).1.contains(&(0x1078, 100, 8)), "{look:?}");
    let seen = watcher.pushed();
    let new_look: Vec<_> = seen
        .iter()
        .filter(|(opcode, _)| *opcode == common::looks::OBJ_DESC_EVENT)
        .cloned()
        .collect();
    assert_eq!(changed(&new_look), look);
}

#[tokio::test]
async fn players_see_whether_armor_can_be_dyed() {
    let items = [
        pots(LAPYAN, 1),
        special(GIRTH, girth()),
        NewItem::new(LEATHER_BOOTS, 1),
        NewItem::new(SHIRT, 1),
    ];
    let (_test, mut ari, ids) = dyer(1000, &items).await;
    let dyeable = |info: asheron_rs::gameevents::ItemSetAppraiseInfo| {
        let table = info.bool_properties?;
        table.table.get(&PropertyBool::Dyable).copied()
    };
    assert_eq!(dyeable(appraise(&mut ari, ids[1]).await), Some(true));
    dye(&mut ari, ids[0], ids[1]).await;
    assert_eq!(dyeable(appraise(&mut ari, ids[1]).await), Some(true));
    for item in &ids[2..] {
        assert_eq!(dyeable(appraise(&mut ari, *item).await), None);
    }
}

#[tokio::test]
async fn pots_are_as_in_retail() {
    let items = [pots(LAPYAN, 3), pots(HENNACIN, 1), pots(COOKING_POT, 1)];
    let test = Test::new().await;
    let ids = test.fill(&items).await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let created = received
        .iter()
        .filter(|(opcode, _)| *opcode == S2CMessage::ItemCreateObject as u32);
    let created: Vec<ItemCreateObject> = created.map(|(_, payload)| read(payload)).collect();
    let smell = |plant: &str| {
        format!(
            "A pot with dye made from the crushed leaves of a {plant} plant. The stench it gives off is overwhelmingly noxious. If applied improperly, the dye could harm the target's color and armor value permanently. "
        )
    };
    for (id, name, icon, targets, one, amount, text) in [
        (
            ids[0],
            "Lapyan Dye Pot",
            0x2352,
            0x86,
            100,
            3,
            Some(smell("fair blue lapyan")),
        ),
        (
            ids[1],
            "Hennacin Dye Pot",
            0x2351,
            0x86,
            100,
            1,
            Some(smell("dark red hennacin")),
        ),
        (ids[2], "Cooking Pot", 0x1A2A, 0x40_00A0, 50, 1, None),
    ] {
        let item = created.iter().find(|item| item.object_id.0 == id).unwrap();
        let item = &item.weenie_description;
        assert_eq!((item.name.as_str(), item.icon.0), (name, icon));
        assert_eq!(item.type_.bits(), 0x40_0000);
        assert_eq!(item.useability.map(|it| it.bits()), Some(0x80008));
        assert_eq!(item.target_type.map(|it| it.bits()), Some(targets));
        // In the captures, 62 of 62 dye pots and 47 of 47 Cooking Pots had only these numbers, and
        // that no vendor buys them.
        let bools = appraise(&mut ari, id).await.bool_properties.unwrap().table;
        assert_eq!(bools, [(PropertyBool::IsSellable, false)].into());
        let seen = examine(&mut ari, id).await;
        assert_eq!(seen.ints.len(), 2, "{seen:?}");
        assert_eq!(seen.ints[&(BURDEN as u32)], 150 * amount);
        assert_eq!(seen.ints[&(VALUE as u32)], one * amount);
        let string = |key| seen.strings.get(&(key as u32)).cloned();
        let how = "This item is used in cooking.";
        assert_eq!(string(PropertyString::Use).as_deref(), Some(how));
        assert_eq!(string(PropertyString::LongDesc), text);
    }
}
