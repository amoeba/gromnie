//! Integration tests for spells of items that work on whoever wears these, such as the
//! Pathwarden armor. The messages, their order and all numbers are from retail captures of
//! January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    ChatFragmentType, CurVitalId, EnchantmentTypeFlags, EquipMask, GameAction, GameEvent,
    S2CMessage, SpellCategory,
};
use asheron_rs::gameevents::{
    LoginPlayerDescription, MagicDispelEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, EffectsSoundEvent,
    QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::types::{Enchantment, ObjectId};
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::store::Store;

const FOCUS: u16 = 1422;
const WILLPOWER: u16 = 1446;
const UNDERSTANDING: u16 = 5154;
/// `AttribUpRed`, `AttribUpBlue`, `AttribUpPurple`, `HealthUpYellow` and `EnchantUpWhite` in ACE's
/// `PlayScript`. The client's table of spells has them for these.
const STRENGTH_EFFECT: i32 = 0x06;
const WILLPOWER_EFFECT: i32 = 0x0E;
const FOCUS_EFFECT: i32 = 0x10;
const UNDERSTANDING_EFFECT: i32 = 0x23;
const IMPENETRABILITY_EFFECT: i32 = 0x8E;
/// `SkillUpBlue`
const MANA_CONVERSION_EFFECT: i32 = 0x1A;
/// Its place in `CharacterStats::attributes`
const FOCUS_INDEX: usize = 4;
/// The same in `CharacterStats::vitals`
const MANA: usize = 2;

#[derive(Debug, PartialEq)]
enum Heard {
    /// A spell and its layer
    Begins(u16, u16),
    Ends(u16, u16),
    Says(String),
    Sounds(String),
    /// An effect on this character or item, and how strong it is
    Shows(u32, i32, f32),
    Wears,
    Moves,
}

/// What the player hears of spells, items and mana, in that order.
fn heard(received: &[Received]) -> Vec<Heard> {
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            assert_eq!(text.type_, ChatFragmentType::Magic);
            return Some(Heard::Says(text.text));
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let sound: EffectsSoundEvent = read(payload);
            return Some(Heard::Sounds(format!("{:?}", sound.sound_type)));
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            let ObjectId(on) = effect.object_id;
            return Some(Heard::Shows(on, effect.script_type, effect.speed));
        }
        if *opcode != GAME_EVENT {
            return None;
        }
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let is = |other: GameEvent| event == other as u32;
        let content = &payload[12..];
        if is(GameEvent::MagicUpdateEnchantment) {
            let id = read::<MagicUpdateEnchantment>(content).enchantment.id;
            Some(Heard::Begins(id.id.0, id.layer))
        } else if is(GameEvent::MagicDispelEnchantment) {
            let id = read::<MagicDispelEnchantment>(content).spell_id;
            Some(Heard::Ends(id.id.0, id.layer))
        } else if is(GameEvent::ItemWearItem) {
            Some(Heard::Wears)
        } else if is(GameEvent::ItemServerSaysContainId) {
            Some(Heard::Moves)
        } else {
            None
        }
    };
    let heard = received.iter().filter_map(one);
    // What putting it on or away sounds like isn't about the spells.
    let is_wearing = |it: &Heard| matches!(it, Heard::Sounds(sound) if sound.contains("ield"));
    heard.filter(|it| !is_wearing(it)).collect()
}

fn says(text: &str) -> Heard {
    Heard::Says(text.into())
}

fn take_off(test: &Test, item: u32) -> Vec<u8> {
    let into_pack = [item, test.ari, 0];
    action(GameAction::InventoryPutItemInContainer, &into_pack)
}

fn check(enchantment: &Enchantment, item: u32) {
    let (category, key) = match enchantment.id.id.0 {
        FOCUS => (SpellCategory::FocusRaising, 5),
        WILLPOWER => (SpellCategory::SelfRaising, 6),
        other => panic!("{other}"),
    };
    assert_eq!(enchantment.spell_category, category);
    assert_eq!(enchantment.power_level, 50);
    assert_eq!((enchantment.start_time, enchantment.duration), (0.0, -1.0));
    assert_eq!(enchantment.caster_id, ObjectId(item));
    let kind = EnchantmentTypeFlags::from_bits_retain(0x0200_9001);
    let change = &enchantment.stat_mod;
    assert_eq!((change.type_, change.key, change.value), (kind, key, 15.0));
}

#[tokio::test]
async fn spells_of_an_item_work_on_whoever_wears_it() {
    let test = Test::new().await;
    let helm = test.fill(&[NewItem::new(HELM, 1)]).await[0];
    let mut ari = test.play().await;
    // Again, as if nothing had happened
    for _ in 0..2 {
        let received = ari.send(wear(helm, EquipMask::HEAD)).await;
        let expected = [
            Heard::Begins(FOCUS, 1),
            says("Pathwarden Helm cast Focus Self II on you"),
            Heard::Begins(WILLPOWER, 1),
            says("Pathwarden Helm cast Willpower Self II on you"),
            Heard::Wears,
            Heard::Shows(test.ari, FOCUS_EFFECT, 0.2),
            Heard::Shows(test.ari, WILLPOWER_EFFECT, 0.2),
            Heard::Shows(helm, IMPENETRABILITY_EFFECT, 0.2),
        ];
        assert_eq!(heard(&received), expected);
        for begins in events(&received, GameEvent::MagicUpdateEnchantment as u32) {
            check(&read::<MagicUpdateEnchantment>(&begins).enchantment, helm);
        }

        let received = ari.send(take_off(&test, helm)).await;
        let expected = [
            Heard::Ends(FOCUS, 1),
            Heard::Ends(WILLPOWER, 1),
            Heard::Moves,
        ];
        assert_eq!(heard(&received), expected);
    }
}

/// War Axe, Doublet and Staff
const AXE: u32 = 31769;
const DOUBLET: u32 = 2596;
const STAFF: u32 = 2547;
const HERMETIC_LINK: u16 = 1475;
const SPIRIT_DRINKER: u16 = 3253;
const BLOOD_DRINKER: u16 = 35;
const MANA_CONVERSION: u16 = 653;
const ARMOR: u16 = 24;
const FIRE_PROTECTION: u16 = 20;
const BLADE_BANE: u16 = 37;

/// Those of attributes are in other tests.
fn without_effects(received: &[Received]) -> Vec<Heard> {
    let mut heard = heard(received);
    heard.retain(|it| !matches!(it, Heard::Shows(..)));
    heard
}

/// With these spells, which everyone can use.
fn magical(class: u32, spells: &[u16]) -> NewItem {
    let values = Values {
        own_spells: Some(spells.to_vec()),
        spellcraft: Some(1),
        max_mana: Some(100),
        mana_time: Some(60),
        ..Values::default()
    };
    special(class, values)
}

/// Also those that change the weapon in the hand, and protect from damage. In the captures, the text about
/// an axe was the same.
#[tokio::test]
async fn auras_protections_and_masteries_of_items_work_too() {
    let test = Test::new().await;
    let hand = EquipMask::MELEE_WEAPON;
    let shirt = EquipMask::CHEST_UNDERWEAR | EquipMask::ABDOMEN_UNDERWEAR;
    for (class, name, slots, spells) in [
        (
            AXE,
            "War Axe",
            hand,
            vec![(BLOOD_DRINKER, "Aura of Blood Drinker Self I")],
        ),
        (
            DOUBLET,
            "Doublet",
            shirt,
            vec![
                (ARMOR, "Armor Self I"),
                (FIRE_PROTECTION, "Fire Protection Self I"),
            ],
        ),
        (
            STAFF,
            "Staff",
            EquipMask::WAND,
            vec![
                (HERMETIC_LINK, "Aura of Hermetic Link Self I"),
                (SPIRIT_DRINKER, "Aura of Spirit Drinker Self I"),
                (MANA_CONVERSION, "Mana Conversion Mastery Self I"),
            ],
        ),
    ] {
        let numbers: Vec<_> = spells.iter().map(|it| it.0).collect();
        let item = test.fill(&[magical(class, &numbers)]).await[0];
        let mut ari = test.play().await;
        let received = ari.send(wear(item, slots)).await;
        let begins = spells.iter().flat_map(|(spell, spell_name)| {
            let text = format!("{name} cast {spell_name} on you");
            [Heard::Begins(*spell, 1), Heard::Says(text)]
        });
        let expected: Vec<_> = begins.chain([Heard::Wears]).collect();
        assert_eq!(without_effects(&received), expected);
        if class == STAFF {
            let effect = Heard::Shows(test.ari, MANA_CONVERSION_EFFECT, 0.0);
            assert_eq!(heard(&received).last(), Some(&effect));
            let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
            let conversion = read::<MagicUpdateEnchantment>(&begun[2]).enchantment;
            // As in the captures, apart from its end, as that one was cast
            assert_eq!(conversion.spell_category as u16, 51);
            assert_eq!(conversion.power_level, 1);
            let kind = EnchantmentTypeFlags::from_bits_retain(0x0200_9010);
            let change = &conversion.stat_mod;
            assert_eq!((change.type_, change.key, change.value), (kind, 16, 10.0));
        }
        let received = ari.send(take_off(&test, item)).await;
        let ends = numbers.iter().map(|spell| Heard::Ends(*spell, 1));
        let expected: Vec<_> = ends.chain([Heard::Moves]).collect();
        assert_eq!(without_effects(&received), expected);
        ari.log_off().await;
    }
}

#[tokio::test]
async fn an_axe_does_more_damage_while_its_aura_works() {
    let test = Test::new().await;
    // One of these works on the axe's holder. The other is for armor, and does nothing here.
    let spells = [BLOOD_DRINKER, BLADE_BANE];
    let axe = test.fill(&[magical(AXE, &spells)]).await[0];
    let mut ari = test.play().await;
    let usual = appraise(&mut ari, axe).await.weapon_profile.unwrap().damage;
    ari.send(wear(axe, EquipMask::MELEE_WEAPON)).await;
    let better = appraise(&mut ari, axe).await.weapon_profile.unwrap().damage;
    assert_eq!(better, usual + 2);
    ari.send(take_off(&test, axe)).await;
    let again = appraise(&mut ari, axe).await.weapon_profile.unwrap().damage;
    assert_eq!(again, usual);
}

/// They see the effects on whoever wears it, but not the one on the item, which their clients
/// don't know. Taking it off shows nothing.
#[tokio::test]
async fn others_see_the_effects_on_the_wearer() {
    let test = Test::new().await;
    let hauberk = test.fill(&[NewItem::new(HAUBERK, 1)]).await[0];
    let bo = test.server.add("bob", "Bo").await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    for player in [&mut ari, &mut bob] {
        player.send(game_action(loaded, &[])).await;
    }
    ari.pushed();
    bob.pushed();
    let effects = |received: &[Received]| {
        let mut heard = heard(received);
        heard.retain(|it| matches!(it, Heard::Shows(..)));
        heard
    };
    let on_ari = || Heard::Shows(test.ari, STRENGTH_EFFECT, 0.2);
    let received = ari.send(wear(hauberk, HAUBERK_SLOTS)).await;
    let on_item = Heard::Shows(hauberk, IMPENETRABILITY_EFFECT, 0.2);
    assert_eq!(effects(&received), [on_ari(), on_item]);
    assert_eq!(effects(&bob.pushed()), [on_ari()]);

    let received = ari.send(take_off(&test, hauberk)).await;
    assert_eq!(effects(&received), []);
    assert_eq!(effects(&bob.pushed()), []);
}

#[tokio::test]
async fn the_trinket_has_a_spell_for_more_experience() {
    let test = Test::new().await;
    test.learn_lore().await;
    let trinket = test.fill(&[NewItem::new(TRINKET, 1)]).await[0];
    let mut ari = test.play().await;
    let received = ari.send(wear(trinket, TRINKET_SLOT)).await;
    let expected = [
        Heard::Begins(UNDERSTANDING, 1),
        says("Pathwarden Trinket cast Augmented Understanding II on you"),
        Heard::Wears,
        Heard::Shows(test.ari, UNDERSTANDING_EFFECT, 1.0),
    ];
    assert_eq!(heard(&received), expected);
    let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
    let enchantment = read::<MagicUpdateEnchantment>(&begun[0]).enchantment;
    assert_eq!(enchantment.spell_category, SpellCategory::TrinketXPRaising);
    assert_eq!(enchantment.power_level, 2);
    assert_eq!((enchantment.start_time, enchantment.duration), (0.0, -1.0));
    assert_eq!(enchantment.caster_id, ObjectId(trinket));
    let kind = EnchantmentTypeFlags::from_bits_retain(0x0200_9008);
    let change = &enchantment.stat_mod;
    assert_eq!((change.type_, change.key, change.value), (kind, 163, 0.04));
    let received = ari.send(take_off(&test, trinket)).await;
    assert_eq!(
        heard(&received),
        [Heard::Ends(UNDERSTANDING, 1), Heard::Moves]
    );
}

#[tokio::test]
async fn they_end_with_the_mana() {
    let test = Test::new().await;
    let values = Values {
        mana: Some(2),
        ..Values::default()
    };
    let helm = test.fill(&[special(HELM, values)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    test.server.wait(30);
    let expected = [
        Heard::Ends(FOCUS, 1),
        Heard::Ends(WILLPOWER, 1),
        says("Your Pathwarden Helm is out of Mana."),
        Heard::Sounds("ItemManaDepleted".into()),
    ];
    assert_eq!(heard(&ari.wake().await), expected);
    let received = ari.send(take_off(&test, helm)).await;
    assert_eq!(heard(&received), [Heard::Moves]);
    // Without mana, they don't begin.
    let received = ari.send(wear(helm, EquipMask::HEAD)).await;
    assert_eq!(heard(&received), [Heard::Wears]);
}

/// Retail sent them with everything else about the character, and nothing more.
#[tokio::test]
async fn they_still_work_after_coming_back() {
    let test = Test::new().await;
    let helm = test.fill(&[NewItem::new(HELM, 1)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    ari.log_off().await;
    let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
    assert_eq!(stats.enchantments, Default::default(), "nothing is stored");

    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let begun = events(&received, GameEvent::MagicUpdateEnchantment as u32);
    assert!(begun.is_empty());
    let described = events(&received, GameEvent::LoginPlayerDescription as u32);
    let described: LoginPlayerDescription = read(&described[0]);
    let registry = described.qualities.enchantments.unwrap();
    let list = registry.creature_spells.unwrap().list;
    list.iter().for_each(|it| check(it, helm));
    let spells: Vec<_> = list.iter().map(|it| (it.id.id.0, it.id.layer)).collect();
    assert_eq!(spells, [(FOCUS, 1), (WILLPOWER, 1)]);

    let received = ari.send(take_off(&test, helm)).await;
    let expected = [
        Heard::Ends(FOCUS, 1),
        Heard::Ends(WILLPOWER, 1),
        Heard::Moves,
    ];
    assert_eq!(heard(&received), expected);
}

/// The character is still in the world then.
#[tokio::test]
async fn another_client_that_takes_over_knows_each_spell_once() {
    let test = Test::new().await;
    let helm = test.fill(&[NewItem::new(HELM, 1)]).await[0];
    let mut first = test.play().await;
    first.send(wear(helm, EquipMask::HEAD)).await;
    let mut second = test.server.log_in("alice").await;
    let received = second.enter(test.ari).await;
    let described = events(&received, GameEvent::LoginPlayerDescription as u32);
    let described: LoginPlayerDescription = read(&described[0]);
    let registry = described.qualities.enchantments.unwrap();
    let list = registry.creature_spells.unwrap().list;
    let spells: Vec<_> = list.iter().map(|it| (it.id.id.0, it.id.layer)).collect();
    assert_eq!(spells, [(FOCUS, 1), (WILLPOWER, 1)]);
}

/// Arcane Lore is a third of the focus and 5 from training, and the trinket needs 15.
#[tokio::test]
async fn a_better_attribute_counts_for_skills() {
    let test = Test::new().await;
    let mut stats = CharacterStats::new();
    stats.attributes[FOCUS_INDEX].innate = 15;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let [helm, trinket] = test
        .fill(&[NewItem::new(HELM, 1), NewItem::new(TRINKET, 1)])
        .await[..]
    else {
        panic!("two items");
    };
    let mut ari = test.play().await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    assert_eq!(
        mana_of(&mut ari, trinket).await,
        6000,
        "its spell doesn't work"
    );
    ari.send(take_off(&test, trinket)).await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    assert_eq!(mana_of(&mut ari, trinket).await, 5999);
}

/// Self is worth a point of mana for each of its 15.
#[tokio::test]
async fn vitals_are_not_higher_than_they_can_be_afterwards() {
    let test = Test::new().await;
    let helm = test.fill(&[NewItem::new(HELM, 1)]).await[0];
    let highest = CharacterStats::new().max_vital(MANA);
    let mut ari = test.play().await;
    let mana = |received: &[Received]| {
        let opcode = S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
        let levels = received.iter().filter(|(other, _)| *other == opcode);
        let levels = levels.map(|(_, payload)| read(payload));
        let is_mana =
            |it: &QualitiesPrivateUpdateAttribute2ndLevel| it.key == CurVitalId::CurrentMana;
        levels.filter(is_mana).map(|it| it.value).next_back()
    };
    let received = ari.send(wear(helm, EquipMask::HEAD)).await;
    assert_eq!(mana(&received), None, "it has to come back first");
    let mut now = None;
    for _ in 0..600 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        now = mana(&ari.pushed()).or(now);
    }
    assert_eq!(now, Some(highest + 15));

    // It's still there after coming back.
    ari.log_off().await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let described = events(&received, GameEvent::LoginPlayerDescription as u32);
    let described: LoginPlayerDescription = read(&described[0]);
    let vitals = described.qualities.attributes.unwrap();
    assert_eq!(vitals.mana.unwrap().current, highest + 15);
    let received = ari.send(take_off(&test, helm)).await;
    assert_eq!(mana(&received).or(mana(&ari.pushed())), Some(highest));
}
