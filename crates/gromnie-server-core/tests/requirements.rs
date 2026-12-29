//! Integration tests for items that need a skill, an attribute or a level before someone can
//! wear or hold them. What clients are told, and the order, are from retail captures of
//! January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    CombatMode, EquipMask, GameAction, GameEvent, ParentLocation, PropertyFloat, PropertyInt,
    PropertyString, SkillId, WeaponType, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::MagicUpdateEnchantment;
use common::allegiance::{events, texts};
use common::examining::*;
use common::items::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::store::Store;

/// Lugian Axe
const AXE: u32 = 540;
/// Jaleh's Chain Shirt
const CHAIN_SHIRT: u32 = 24174;
/// Renegade Hauberk
const RENEGADE: u32 = 27453;
/// Greater Celdon Shadow Girth
const GIRTH: u32 = 14838;
/// Hieromancer's Orb
const ORB: u32 = 9064;
const STRENGTH: usize = 0;
const COORDINATION: usize = 3;
const LEADERSHIP: u32 = SkillId::Leadership as u32;

async fn save(test: &Test, stats: &CharacterStats) {
    test.store.inner.save_stats(test.ari, stats).await.unwrap();
}

/// Someone who can wield all of these.
fn strong() -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.level = 30;
    stats.attributes[STRENGTH].innate = 400;
    stats.attributes[COORDINATION].innate = 350;
    stats
}

/// What the client is told instead of anything about wearing it. Then it shows the item where
/// it was.
fn refused(item: u32, container: u32, place: u32) -> [Told; 3] {
    [
        Told::Refused(item, WeenieError::SkillTooLow),
        Told::Contains(item, container, place),
        Told::ContainerIs(item, container),
    ]
}

#[tokio::test]
async fn items_are_refused_until_someone_has_what_they_need() {
    let hand = Some(ParentLocation::RightHand);
    // A strength of 100 is enough for neither.
    let weak = |level| {
        let mut stats = strong();
        stats.level = level;
        stats.attributes[STRENGTH].innate = 100;
        stats
    };
    let nearly = |strength| {
        let mut stats = strong();
        stats.attributes[STRENGTH].innate = strength;
        stats
    };
    for (class, slots, hand, almost, enough) in [
        (AXE, HAND, hand, nearly(398), nearly(399)),
        (RENEGADE, HAUBERK_SLOTS, None, nearly(199), nearly(200)),
        (GIRTH, EquipMask::ABDOMEN, None, weak(29), weak(30)),
    ] {
        let test = Test::new().await;
        let me = test.ari;
        let [apple, item] = test
            .fill(&[NewItem::new(APPLE, 1), NewItem::new(class, 1)])
            .await[..]
        else {
            panic!("two items");
        };
        save(&test, &almost).await;
        let mut ari = test.play().await;
        let place = u32::from(test.has().await[0].0 != item);
        for _ in 0..2 {
            let told = tell(&mut ari, wear(item, slots)).await;
            assert_eq!(told, refused(item, me, place), "{class}");
        }
        assert!(test.has().await.contains(&(item, 1, 0)));
        assert!(test.has().await.contains(&(apple, 1, 0)));
        ari.log_off().await;

        save(&test, &enough).await;
        let mut ari = test.play().await;
        let told = tell(&mut ari, wear(item, slots)).await;
        assert_eq!(told, worn(item, me, slots, hand), "{class}");
    }
}

/// Retail did that for things in packs, too.
#[tokio::test]
async fn the_client_hears_in_which_pack_a_refused_item_is() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    tell(&mut ari, put(axe, sack, 0)).await;
    let told = tell(&mut ari, wear(axe, HAND)).await;
    assert_eq!(told, refused(axe, sack, 0));
}

/// The Pathwarden Plate Hauberk makes strength 15 better, and so the skill 5.
#[tokio::test]
async fn spells_do_not_help_with_what_has_to_be_there_without_them() {
    let test = Test::new().await;
    let [hauberk, axe] = test
        .fill(&[NewItem::new(HAUBERK, 1), NewItem::new(AXE, 1)])
        .await[..]
    else {
        panic!("two items");
    };
    let mut stats = strong();
    stats.attributes[STRENGTH].innate = 397;
    save(&test, &stats).await;
    let mut ari = test.play().await;
    ari.send(wear(hauberk, HAUBERK_SLOTS)).await;
    let told = tell(&mut ari, wear(axe, HAND)).await;
    assert_eq!(told[0], Told::Refused(axe, WeenieError::SkillTooLow));
}

/// It stays there. Retail told the client only that it isn't in a container.
#[tokio::test]
async fn what_lies_on_the_ground_can_be_refused() {
    let test = Test::new().await;
    let axe = test.give(AXE, 1).await;
    save(&test, &strong()).await;
    let mut ari = test.play().await;
    tell(&mut ari, drop_item(axe)).await;
    ari.log_off().await;
    save(&test, &CharacterStats::new()).await;
    let mut ari = test.play().await;
    let told = tell(&mut ari, wear(axe, HAND)).await;
    let refusal = Told::Refused(axe, WeenieError::SkillTooLow);
    assert_eq!(told, [refusal, Told::ContainerIs(axe, 0)]);
    assert_eq!(test.has().await, []);
    assert!(examine(&mut ari, axe).await.success);
}

/// In the captures, someone still wore an item after the spell ended without which they
/// couldn't have put it on. It's the same in ACE.
#[tokio::test]
async fn items_stay_on_when_someone_does_not_have_what_they_need_anymore() {
    let test = Test::new().await;
    let me = test.ari;
    let axe = test.give(AXE, 1).await;
    save(&test, &strong()).await;
    let mut ari = test.play().await;
    tell(&mut ari, wear(axe, HAND)).await;
    ari.log_off().await;

    save(&test, &CharacterStats::new()).await;
    let mut ari = test.play().await;
    let seen = tell(&mut ari, put(axe, me, 0)).await;
    assert!(
        seen.contains(&Told::WielderIs(axe, 0)),
        "it was in the hand"
    );
    let told = tell(&mut ari, wear(axe, HAND)).await;
    assert_eq!(told, refused(axe, me, 0));
}

/// All numbers are what retail sent. The client makes a text such as "Wield requires base
/// Heavy Weapons 250" of the three.
#[tokio::test]
async fn examining_shows_what_items_need() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    let needs = |kind, what, least| {
        [
            (PropertyInt::WieldRequirements, kind),
            (PropertyInt::WieldSkillType, what),
            (PropertyInt::WieldDifficulty, least),
        ]
    };
    let numbers = |of_all: [i32; 2], needs: [(PropertyInt, i32); 3]| {
        let [value, burden] = of_all;
        [vec![(VALUE, value), (BURDEN, burden)], needs.to_vec()].concat()
    };

    let axe = test.give(AXE, 1).await;
    let expected = Seen::new(&numbers([750, 5000], needs(2, 44, 250)), &[]);
    let expected = expected.weapon(WeaponType::Axe, 4); // Slash
    assert_eq!(examine(&mut ari, axe).await, expected);

    let shirt = test.give(CHAIN_SHIRT, 1).await;
    let mut ints = numbers([12500, 240], needs(1, LEADERSHIP as i32, 170));
    ints.extend([
        (PropertyInt::ArmorLevel, 210),
        (PropertyInt::ItemSpellcraft, 250),
        (PropertyInt::ItemCurMana, 1320),
        (PropertyInt::ItemMaxMana, 1320),
        (PropertyInt::ItemDifficulty, 120),
    ]);
    let text = "This chain mail shirt has been modified with a silken lining. It seems to breath better and offer better protection from heat and cold";
    let mut expected = Seen::new(&ints, &[(PropertyString::ShortDesc, text)]);
    expected.flags = 0x9D;
    expected.floats = [(PropertyFloat::ManaRate as u32, f64::from(-0.033_f32))].into();
    expected.spells = vec![1485, 2618, 2619];
    assert_eq!(examine(&mut ari, shirt).await, expected);

    let hauberk = test.give(RENEGADE, 1).await;
    let mut ints = numbers([6000, 1550], needs(4, 1, 200));
    ints.push((PropertyInt::ArmorLevel, 380));
    let text = "A chestplate worn by Lugian Renegades.  The armor is brutally simplistic, and sturdily crafted.";
    let mut expected = Seen::new(&ints, &[(PropertyString::LongDesc, text)]);
    expected.flags = 0x8B;
    assert_eq!(examine(&mut ari, hauberk).await, expected);

    let girth = test.give(GIRTH, 1).await;
    let mut ints = numbers([1610, 1375], needs(7, 1, 30));
    ints.extend([(PropertyInt::ArmorLevel, 210), (PropertyInt::Bonded, 1)]);
    let mut expected = Seen::new(&ints, &[]);
    expected.flags = 0x83;
    assert_eq!(examine(&mut ari, girth).await, expected);
}

/// Everyone can hold the orb, but its spells need a War Magic of 200. A quarter of
/// what focus and self add up to counts for it, without training. In the captures, players read that just
/// before the client heard that they hold it, as with Arcane Lore.
#[tokio::test]
async fn spells_of_an_item_can_need_another_skill() {
    for (attribute, works) in [(398, false), (400, true)] {
        let test = Test::new().await;
        let me = test.ari;
        let orb = test.give(ORB, 1).await;
        let mut stats = CharacterStats::new();
        for index in [4, 5] {
            stats.attributes[index].innate = attribute;
        }
        save(&test, &stats).await;
        let mut ari = test.play().await;
        let mut received = ari.send(wear(orb, EquipMask::WAND)).await;
        // Focus Self VI is the only one of its three spells that works so far.
        let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
        let begun = begun.iter().map(|it| {
            let it = read::<MagicUpdateEnchantment>(it).enchantment;
            let points = it.stat_mod.value;
            (
                it.id.id.0,
                it.caster_id.0,
                it.power_level,
                it.duration,
                points,
            )
        });
        let expected = works.then_some((1426, orb, 250, -1.0, 35.0));
        assert_eq!(begun.collect::<Vec<_>>(), Vec::from_iter(expected));
        let text = works.then_some("Hieromancer's Orb cast Focus Self VI on you");
        assert_eq!(texts(&received), Vec::from_iter(text));

        received.retain(|it| {
            let it = std::slice::from_ref(it);
            let begun = events(it, GameEvent::MagicUpdateEnchantment as u32);
            texts(it).is_empty() && begun.is_empty()
        });
        let told = told(&received);
        let mut expected = worn(orb, me, EquipMask::WAND, Some(ParentLocation::RightHand));
        if !works {
            let error = WeenieErrorWithString::YourIsTooLowToUseItemMagic;
            expected.insert(0, Told::Error(error, "War Magic".into()));
        } else {
            // `AttribUpPurple` in ACE's `PlayScript`
            expected.insert(1, Told::Effect(me, 0x10, 1.0));
        }
        assert_eq!(told, expected);
        let left = if works { 1499 } else { 1500 };
        assert_eq!(mana_of(&mut ari, orb).await, left);
    }
}

/// Without a reason to put the weapon away, the character goes on fighting.
#[tokio::test]
async fn nobody_changes_their_stance_for_what_is_refused() {
    let test = Test::new().await;
    let axe = test.give(AXE, 1).await;
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    let mode = [CombatMode::MELEE.bits()];
    ari.send(action(GameAction::CombatChangeCombatMode, &mode))
        .await;
    test.server.wait(5);
    ari.pushed();
    let told = tell(&mut ari, wear(axe, HAND)).await;
    assert_eq!(told, refused(axe, test.ari, 0));
    assert_eq!(ari.pushed(), []);
}
