//! Integration tests for gems that cast a spell on whoever uses them. The messages, their
//! order, the texts and all numbers are from retail captures of January 2017, where
//! Blackmoor's Favor was used 1,187 times.

#[path = "common/afflicted.rs"]
mod afflicted;
#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use afflicted::afflicted;
use asheron_rs::enums::{
    AttackHeight, ChatFragmentType, CombatMode, EnchantmentRegistryFlags, EnchantmentTypeFlags,
    EquipmentSet, GameAction, GameEvent, HeritageGroup, ItemType, PropertyBool, PropertyFloat,
    PropertyInt, PropertyString, S2CMessage, Sound, SpellCategory, StanceMode, WeenieError,
};
use asheron_rs::gameevents::{
    CommunicationHearDirectSpeech, CommunicationTransientString, ItemUseDone,
    LoginPlayerDescription, MagicDispelMultipleEnchantments, MagicRemoveEnchantment,
    MagicUpdateEnchantment, VendorVendorInfo,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, EffectsSoundEvent, ItemCreateObject,
    MovementPositionEvent, MovementSetObjectMovement,
};
use asheron_rs::types::{Enchantment, ItemProfile, MovementData, ObjectId};
use common::allegiance::{events, words};
use common::examining::{appraise, examine};
use common::items::*;
use common::looks;
use common::vendors::buy_from;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::{npcs, portals};

const BLACKMOORS_FAVOR: u32 = 31000;
/// The spell of the same name
const FAVOR: u16 = 3811;
/// What clients call a cooldown: 0x8000, and the number that such items share.
const COOLDOWN: u16 = 0x8003;
/// `ShieldUpGrey` in ACE's `PlayScript`
const FAVOR_EFFECT: i32 = 0x37;
const APPLE: u32 = 258;
const PYREAL: u32 = 273;
const ARMOR_DIAMOND: u32 = 9426;
const SHARP_TOPAZ: u32 = 9432;
const FORCE_ARMOR: u16 = 2393;
const SLASHING_SHIELD: u16 = 2400;
/// `ShieldUpYellow` in ACE's `PlayScript`
const SLASHING_EFFECT: i32 = 0x2F;
/// How strong the effect of a spell with a Copper Scarab looks
const COPPER: f32 = 0.4;
const GEM_OF_STILLNESS: u32 = 9193;
/// In the captures, all that this gem ended had an effect of this kind and strength.
const DISPEL_ALL: i32 = 0x94;
const ERADICATE_ALL: u16 = 3180;
const WEAKNESS: u16 = 3;
const FIRE_VULNERABILITY: u16 = 21;
const ARMOR: u16 = 24;
const FESTER: u16 = 171;
const MAGIC_YIELD: u16 = 280;
const IMPERIL_VIII: u16 = 4312;
const NOVEDION: u32 = 0x7A9B_404E;

#[derive(Clone, Debug, PartialEq)]
enum Heard {
    /// A spell or a cooldown, its layer, and how many seconds it lasts and has lasted
    Begins(u16, u16, f64, f64),
    Ends(u16),
    Says(ChatFragmentType, String),
    Status(String),
    Sounds(u32, Sound),
    Shows(u32, i32, f32),
    Done(WeenieError),
    Burden(i32),
    Gone(u32),
    /// A stack, how many are left, and what they're worth
    Left(u32, u32, u32),
    /// The character stands still, in this stance.
    Stands(StanceMode),
    /// A gateway, how far from where players arrive it is, and how much higher
    Opens(f32, f32),
    /// These spells were dispelled.
    Dispelled(Vec<u16>),
}
use Heard::*;

const PORTAL_GEM: u32 = 8976;
/// The cooldown of gems that open portals
const PORTAL_COOLDOWN: u16 = 0x83E8;

fn check(enchantment: &Enchantment, me: u32) {
    let good = EnchantmentTypeFlags::BENEFICIAL;
    let (category, power, kind, points) = match enchantment.id.id.0 {
        FORCE_ARMOR => (
            SpellCategory::ArmorRaising,
            100,
            EnchantmentTypeFlags::from_bits_retain(0x0200_A080),
            75.0,
        ),
        SLASHING_SHIELD => (
            SpellCategory::SlashProtection,
            100,
            EnchantmentTypeFlags::from_bits_retain(0x5008) | good,
            0.67,
        ),
        FAVOR => (
            SpellCategory::ACTDPurchaseRewardSpell,
            100,
            EnchantmentTypeFlags::from_bits_retain(0x0200_A080),
            50.0,
        ),
        COOLDOWN | PORTAL_COOLDOWN => (
            SpellCategory::Cooldown,
            0,
            EnchantmentTypeFlags::COOLDOWN,
            0.0,
        ),
        other => panic!("{other}"),
    };
    assert_eq!(enchantment.spell_category, category);
    assert_eq!(enchantment.power_level, power);
    assert_eq!(enchantment.caster_id, ObjectId(me));
    let degrades = (enchantment.degrade_modifier, enchantment.degrade_limit);
    assert_eq!(degrades, (0.0, -666.0));
    assert_eq!(enchantment.equipment_set, Some(EquipmentSet::None));
    let change = &enchantment.stat_mod;
    // For the slashing damage that someone takes, it's `PropertyFloat::ResistSlash`.
    let key = if points == 0.67 { 64 } else { 0 };
    assert_eq!(
        (change.type_, change.key, change.value),
        (kind, key, points)
    );
}

/// What the player is told about using something. Everything else is left out.
fn told(received: &[Received], me: u32) -> Vec<Heard> {
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            return Some(Says(text.type_, text.text));
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let sound: EffectsSoundEvent = read(payload);
            return Some(Sounds(sound.object_id.0, sound.sound_type));
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let effect: EffectsPlayScriptType = read(payload);
            return Some(Shows(effect.object_id.0, effect.script_type, effect.speed));
        }
        if is(S2CMessage::QualitiesPrivateUpdateInt)
            || is(S2CMessage::ItemServerSaysRemove)
            || is(S2CMessage::ItemUpdateStackSize)
        {
            let message = (*opcode, payload.clone());
            return match common::items::told(&[message])[..] {
                [Told::Burden(burden)] => Some(Burden(burden)),
                [Told::Gone(item)] => Some(Gone(item)),
                [Told::Size(item, amount, value)] => Some(Left(item, amount, value)),
                _ => None,
            };
        }
        if is(S2CMessage::MovementSetObjectMovement) {
            let movement: MovementSetObjectMovement = read(payload);
            assert_eq!(movement.object_id.0, me);
            let MovementData::Type0(motion) = movement.movement_data else {
                panic!("{:?}", movement.movement_data);
            };
            assert_eq!(motion.autonomous, 0);
            assert!(motion.state.commands.is_empty());
            assert!(motion.state.forward_command.is_none());
            return Some(Stands(motion.stance));
        }
        if is(S2CMessage::ItemCreateObject) {
            let object: ItemCreateObject = read(payload);
            assert_eq!(object.weenie_description.name, "Gateway");
            let place = object.physics_description.position.unwrap().frame.origin;
            let ahead = (place.x - SPAWN[0]).hypot(place.y - SPAWN[1]);
            return Some(Opens((ahead * 100.0).round() / 100.0, place.z - SPAWN[2]));
        }
        if *opcode != GAME_EVENT {
            return None;
        }
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let is = |other: GameEvent| event == other as u32;
        let content = &payload[12..];
        if is(GameEvent::MagicUpdateEnchantment) {
            let it = read::<MagicUpdateEnchantment>(content).enchantment;
            check(&it, me);
            Some(Begins(it.id.id.0, it.id.layer, it.duration, -it.start_time))
        } else if is(GameEvent::MagicRemoveEnchantment) {
            let id = read::<MagicRemoveEnchantment>(content).spell_id;
            assert_eq!(id.layer, 1);
            Some(Ends(id.id.0))
        } else if is(GameEvent::MagicDispelMultipleEnchantments) {
            let ended = read::<MagicDispelMultipleEnchantments>(content).enchantments;
            assert!(ended.list.iter().all(|id| id.layer == 1));
            Some(Dispelled(ended.list.iter().map(|id| id.id.0).collect()))
        } else if is(GameEvent::CommunicationTransientString) {
            let status = read::<CommunicationTransientString>(content);
            Some(Status(status.message))
        } else if is(GameEvent::ItemUseDone) {
            Some(Done(read::<ItemUseDone>(content).failure_type))
        } else {
            None
        }
    };
    received.iter().filter_map(one).collect()
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

fn loaded() -> Vec<u8> {
    let loaded = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(loaded, &[])
}

async fn play(test: &Test) -> Player {
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.pushed();
    ari
}

/// The cooldown always has the first layer.
fn casts(me: u32, layer: u16, suffix: &str) -> Vec<Heard> {
    let text = format!("You cast Blackmoor’s Favor on yourself{suffix}");
    vec![
        Begins(COOLDOWN, 1, 30.0, 0.0),
        Begins(FAVOR, layer, 86_400.0, 0.0),
        Says(ChatFragmentType::Magic, text),
        Done(WeenieError::None),
        Shows(me, FAVOR_EFFECT, 0.0),
    ]
}

fn wait_for(seconds: u32) -> Vec<Heard> {
    let text = format!("You cannot use that item again for {seconds} seconds!");
    vec![Status(text), Done(WeenieError::None)]
}

#[tokio::test]
async fn a_gem_casts_its_spell_on_whoever_uses_it_and_stays() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let before = test.has().await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let mut ari = play(&test).await;
    bo.pushed();

    let received = ari.send(use_it(gem)).await;
    assert_eq!(told(&received, me), casts(me, 1, ""));
    assert_eq!(test.has().await, before);
    let stats = test.store.inner.get_stats(me).await.unwrap().unwrap();
    assert_ne!(stats.enchantments, Default::default());
    // Others only see the effect.
    assert_eq!(told(&bo.pushed(), me), [Shows(me, FAVOR_EFFECT, 0.0)]);
}

#[tokio::test]
async fn a_gem_has_to_wait_until_its_cooldown_is_over() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let mut ari = play(&test).await;
    ari.send(use_it(gem)).await;
    assert_eq!(told(&ari.send(use_it(gem)).await, me), wait_for(30));
    test.server.wait_millis(9_500);
    // 20.5 seconds are left.
    assert_eq!(told(&ari.send(use_it(gem)).await, me), wait_for(21));
    test.server.wait_millis(20_000);
    assert_eq!(told(&ari.send(use_it(gem)).await, me), wait_for(1));

    test.server.wait(1);
    let ends = [Ends(COOLDOWN), Sounds(me, Sound::SpellExpire)];
    assert_eq!(told(&ari.woken().await, me), ends);
    let again = casts(me, 2, ", refreshing Blackmoor’s Favor");
    assert_eq!(told(&ari.send(use_it(gem)).await, me), again);
}

/// The new spell replaces the old one. The cooldowns have nothing to do with that.
#[tokio::test]
async fn whoever_uses_a_gem_again_has_its_spell_once() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let mut ari = play(&test).await;
    for layer in 1..=3 {
        let told = told(&ari.send(use_it(gem)).await, me);
        let begins = [
            Begins(COOLDOWN, 1, 30.0, 0.0),
            Begins(FAVOR, layer, 86_400.0, 0.0),
        ];
        assert_eq!(told[..2], begins);
        if layer < 3 {
            test.server.wait(31);
            ari.woken().await;
        }
    }
    ari.log_off().await;
    let received = ari.enter(me).await;
    let login = events(&received, GameEvent::LoginPlayerDescription as u32);
    let description: LoginPlayerDescription = read(&login[0]);
    let registry = description.qualities.enchantments.unwrap();
    let listed = |list: Vec<Enchantment>| -> Vec<_> {
        let ids = list.iter().map(|it| (it.id.id.0, it.id.layer));
        ids.collect()
    };
    assert_eq!(listed(registry.creature_spells.unwrap().list), [(FAVOR, 3)]);
    assert_eq!(listed(registry.cooldowns.unwrap().list), [(COOLDOWN, 1)]);
}

/// In the captures, that was so all three times. ACE does the same.
#[tokio::test]
async fn using_a_gem_while_busy_only_starts_the_cooldown() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = play(&test).await;
    ari.send(use_it(apple)).await;
    let received = ari.send(use_it(gem)).await;
    let expected = [
        Begins(COOLDOWN, 1, 30.0, 0.0),
        Done(WeenieError::YoureTooBusy),
    ];
    assert_eq!(told(&received, me), expected);
}

#[tokio::test]
async fn a_cooldown_goes_on_after_the_player_comes_back() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let mut ari = play(&test).await;
    ari.send(use_it(gem)).await;
    test.server.wait(10);
    ari.log_off().await;
    test.server.wait(1_000);
    let received = ari.enter(me).await;
    let login = events(&received, GameEvent::LoginPlayerDescription as u32);
    let description: LoginPlayerDescription = read(&login[0]);
    let registry = description.qualities.enchantments.unwrap();
    assert!(registry.flags.contains(EnchantmentRegistryFlags::COOLDOWNS));
    let cooldowns = registry.cooldowns.unwrap().list;
    let [cooldown] = &cooldowns[..] else {
        panic!("{cooldowns:?}");
    };
    check(cooldown, me);
    assert_eq!((cooldown.id.layer, cooldown.duration), (1, 30.0));
    // It doesn't go on while the character isn't in the world, like all spells here, but until
    // the animation for logging off is over.
    assert!(
        (-16.0..=-14.0).contains(&cooldown.start_time),
        "{cooldown:?}"
    );
    let spells = registry.creature_spells.unwrap().list;
    assert_eq!(spells.len(), 1);
    check(&spells[0], me);
    assert_eq!(spells[0].id.layer, 1);
}

/// All 60 examinations in the captures showed this.
#[tokio::test]
async fn examining_the_gem_shows_its_spell_and_its_cooldown() {
    let test = Test::new().await;
    let gem = test.give(BLACKMOORS_FAVOR, 1).await;
    let mut ari = play(&test).await;
    let seen = examine(&mut ari, gem).await;
    let ints = [
        (PropertyInt::Bonded, 1),
        (PropertyInt::Attuned, 1),
        (PropertyInt::Value, 0),
        (PropertyInt::EncumbranceVal, 0),
        (PropertyInt::SharedCooldown, 3),
    ];
    assert_eq!(
        seen.ints,
        ints.map(|(key, value)| (key as u32, value)).into()
    );
    let floats = [(PropertyFloat::CooldownDuration as u32, 30.0)];
    assert_eq!(seen.floats, floats.into());
    let text = "A gift from the late Antius Blackmoor and his Page in Arwic. This gem is eternal. You can use it as often as you like.";
    let strings = [(PropertyString::LongDesc as u32, text.to_string())];
    assert_eq!(seen.strings, strings.into());
    assert_eq!(seen.spells, [FAVOR]);
    let bools = appraise(&mut ari, gem).await.bool_properties.unwrap().table;
    let bools: Vec<_> = bools.into_iter().collect();
    assert_eq!(bools, [(PropertyBool::UnlimitedUse, true)]);
}

/// The messages of all seven Armor Diamonds that were used in the captures, and of the Sharp
/// Topaz.
#[tokio::test]
async fn some_gems_are_used_up() {
    for (class, spell, name, effect) in [
        (ARMOR_DIAMOND, FORCE_ARMOR, "Force Armor", FAVOR_EFFECT),
        (
            SHARP_TOPAZ,
            SLASHING_SHIELD,
            "Slashing Shield",
            SLASHING_EFFECT,
        ),
    ] {
        let test = Test::new().await;
        let me = test.ari;
        let [first, second] = test
            .fill(&[NewItem::new(class, 1), NewItem::new(class, 1)])
            .await[..]
        else {
            panic!("not two");
        };
        let mut ari = play(&test).await;
        for (gem, layer, burden, suffix) in [
            (first, 1, 10, String::new()),
            // Without a cooldown, the next one works at once.
            (second, 2, 0, format!(", refreshing {name}")),
        ] {
            let received = ari.send(use_it(gem)).await;
            let expected = [
                Begins(spell, layer, 1800.0, 0.0),
                Says(
                    ChatFragmentType::Magic,
                    format!("You cast {name} on yourself{suffix}"),
                ),
                Burden(burden),
                Done(WeenieError::None),
                Shows(me, effect, COPPER),
                Gone(gem),
            ];
            assert_eq!(told(&received, me), expected);
        }
        assert_eq!(test.has().await, []);
        let stats = test.store.inner.get_stats(me).await.unwrap().unwrap();
        assert_ne!(stats.enchantments, Default::default());
        assert_eq!(
            told(&ari.send(use_it(second)).await, me),
            [Done(WeenieError::None)]
        );
    }
}

/// The order, the texts and the effect are those of 70 gems that were used in the captures.
#[tokio::test]
async fn a_gem_of_stillness_ends_all_harmful_spells() {
    let test = Test::new().await;
    let me = test.ari;
    let gem = test.fill(&[NewItem::new(GEM_OF_STILLNESS, 2)]).await[0];
    // Fester Other I and Fire Vulnerability Other I multiply something, so they come first. Armor
    // Self I does good, and Incantation of Imperil Other is too strong.
    let afflictions = [
        FESTER,
        WEAKNESS,
        ARMOR,
        IMPERIL_VIII,
        MAGIC_YIELD,
        FIRE_VULNERABILITY,
    ];
    let stats = afflicted(CharacterStats::new(), &afflictions.map(u32::from));
    test.store.inner.save_stats(me, &stats).await.unwrap();
    let mut ari = play(&test).await;

    let received = ari.send(use_it(gem)).await;
    let text = "You cast Eradicate All Magic Self on yourself and dispel: Fire Vulnerability Other I, Fester Other I, Magic Yield Other I, and Weakness Other I.";
    let expected = [
        Dispelled(vec![FIRE_VULNERABILITY, FESTER, MAGIC_YIELD, WEAKNESS]),
        Says(ChatFragmentType::Magic, text.into()),
        Burden(10),
        Done(WeenieError::None),
        Shows(me, DISPEL_ALL, 1.0),
        Left(gem, 1, 1000),
    ];
    assert_eq!(told(&received, me), expected);
    let stats = test.store.inner.get_stats(me).await.unwrap().unwrap();
    let stored = serde_json::to_value(&stats.enchantments).unwrap();
    let left = stored["spells"].as_array().unwrap().iter();
    let left: Vec<_> = left.map(|it| it["spell"].as_u64().unwrap()).collect();
    assert_eq!(left, [ARMOR, IMPERIL_VIII].map(u64::from));

    // It's also used up if there's nothing left to end.
    let received = ari.send(use_it(gem)).await;
    let text = "You cast Eradicate All Magic Self on yourself, but the dispel fails.";
    let expected = [
        Says(ChatFragmentType::Magic, text.into()),
        Burden(0),
        Done(WeenieError::None),
        Shows(me, DISPEL_ALL, 1.0),
        Gone(gem),
    ];
    assert_eq!(told(&received, me), expected);
    assert_eq!(test.has().await, []);
}

/// These are the numbers of 36 examinations of two of them in the captures, for one.
#[tokio::test]
async fn examining_a_gem_of_stillness_shows_its_mana() {
    let test = Test::new().await;
    let gem = test.give(GEM_OF_STILLNESS, 1).await;
    let mut ari = play(&test).await;
    let seen = examine(&mut ari, gem).await;
    let ints = [
        (PropertyInt::Value, 1000),
        (PropertyInt::EncumbranceVal, 10),
        (PropertyInt::ItemSpellcraft, 210),
        (PropertyInt::ItemCurMana, 150),
        (PropertyInt::ItemMaxMana, 250),
        (PropertyInt::ItemDifficulty, 0),
    ];
    let ints = ints.map(|(key, value)| (key as u32, value));
    assert_eq!(seen.ints, ints.into());
    let text = "A small glowing gem, that seems to radiate light from an internal source.";
    let strings = [(PropertyString::LongDesc as u32, text.to_string())];
    assert_eq!(seen.strings, strings.into());
    assert_eq!(seen.spells, [ERADICATE_ALL]);
}

/// What the captures don't show.
#[tokio::test]
async fn someone_busy_keeps_a_gem_that_would_be_used_up() {
    let test = Test::new().await;
    let gem = test.give(ARMOR_DIAMOND, 1).await;
    let apple = test.give(APPLE, 1).await;
    let before = test.has().await;
    let mut ari = play(&test).await;
    ari.send(use_it(apple)).await;
    let received = ari.send(use_it(gem)).await;
    assert_eq!(told(&received, test.ari), [Done(WeenieError::YoureTooBusy)]);
    assert_eq!(test.has().await, before);
}

#[tokio::test]
async fn nothing_happens_if_the_gem_cannot_be_used_up() {
    let test = Test::new().await;
    let gem = test.give(ARMOR_DIAMOND, 1).await;
    let mut ari = play(&test).await;
    let stats = test.store.inner.get_stats(test.ari).await.unwrap();
    test.store.failing_hand_ins.store(true, Ordering::Relaxed);
    let received = ari.send(use_it(gem)).await;
    assert_eq!(
        told(&received, test.ari),
        [Done(WeenieError::ActionCancelled)]
    );
    assert_eq!(test.store.inner.get_stats(test.ari).await.unwrap(), stats);
}

/// The client showed half of its mana in the captures. The rest is as in ACE World, as nobody
/// examined one there. Others like it, such as the Rage of Grael Gem, showed the same numbers.
#[tokio::test]
async fn examining_a_gem_that_is_used_up_shows_its_mana() {
    let test = Test::new().await;
    let gem = test.give(ARMOR_DIAMOND, 1).await;
    let mut ari = play(&test).await;
    let asked = ari.send(common::examining::query(gem)).await;
    assert_eq!(common::examining::share(&asked), [(gem, 0.5)]);
    let seen = examine(&mut ari, gem).await;
    let ints = [
        (PropertyInt::Value, 200),
        (PropertyInt::EncumbranceVal, 10),
        (PropertyInt::ItemSpellcraft, 210),
        (PropertyInt::ItemCurMana, 100),
        (PropertyInt::ItemMaxMana, 200),
        (PropertyInt::ItemDifficulty, 0),
    ];
    assert_eq!(
        seen.ints,
        ints.map(|(key, value)| (key as u32, value)).into()
    );
    assert_eq!(seen.floats, [].into());
    let text = "A gem of armor.".to_string();
    assert_eq!(
        seen.strings,
        [(PropertyString::ShortDesc as u32, text)].into()
    );
    assert_eq!(seen.spells, [FORCE_ARMOR]);
}

/// The text is from the captures.
#[tokio::test]
async fn olthoi_cannot_use_gems() {
    let (server, store) = looks::server();
    let olthoi = looks::Choice {
        heritage: HeritageGroup::Olthoi as u32,
        ..looks::CHOICE
    };
    let me = looks::create(&server, "Novice", olthoi).await;
    let gem = store.give("Novice", ARMOR_DIAMOND, 1).await;
    let before = store.inner.list_items(me).await.unwrap();
    let mut novice = server.enter("Novice", me).await;
    novice.send(loaded()).await;
    let expected = [
        Status("Olthoi can't interact with that!".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(told(&novice.send(use_it(gem)).await, me), expected);
    assert_eq!(store.inner.list_items(me).await.unwrap(), before);
}

/// Where he stands, his terms, his greeting and the order of his wares are from the captures.
/// He had seven more gems and an orb.
#[tokio::test]
async fn novedion_sells_two_gems() {
    let [orla, ..] = npcs::temporary();
    let novedion = npcs::temporary().into_iter().find(|it| it.id == NOVEDION);
    // Here he stands where players arrive.
    let novedion = npcs::NpcRecord {
        cell: orla.cell,
        x: orla.x,
        y: orla.y,
        z: orla.z,
        qw: orla.qw,
        qz: orla.qz,
        ..novedion.unwrap()
    };
    let test = Test::with_npcs(vec![novedion]).await;
    test.fill(&[NewItem::new(PYREAL, 270)]).await;
    let mut ari = play(&test).await;
    let received = ari.send(use_it(NOVEDION)).await;
    let shop: VendorVendorInfo = read(&events(&received, GameEvent::VendorVendorInfo as u32)[0]);
    let profile = &shop.profile;
    assert_eq!(profile.categories, ItemType::GEM | ItemType::JEWELRY);
    assert_eq!((profile.min_value, profile.max_value), (0, 25_000));
    assert_eq!((profile.buy_price, profile.sell_price), (0.9, 1.35));
    let goods = shop.items.list.iter().map(|item| match item {
        ItemProfile::TypeNeg1(item) => {
            let weenie = &item.weenie_description;
            (weenie.weenie_class_id.0, weenie.value)
        }
        other => panic!("{other:?}"),
    });
    let expected = [(ARMOR_DIAMOND, Some(200)), (SHARP_TOPAZ, Some(200))];
    assert_eq!(goods.collect::<Vec<_>>(), expected);
    let greeting = events(&received, GameEvent::CommunicationHearDirectSpeech as u32);
    let greeting: CommunicationHearDirectSpeech = read(&greeting[0]);
    assert!(
        greeting
            .message
            .starts_with("Greetings.  I and my two brothers")
    );

    // 200 pyreals, and 35% more
    ari.send(buy_from(NOVEDION, &[(0x7F00_0000, 1)])).await;
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let items: Vec<_> = items.iter().map(|item| (item.class, item.amount)).collect();
    assert_eq!(items, [(ARMOR_DIAMOND, 1)]);
}

/// A test in which gems can open portals.
async fn with_portals() -> Test {
    let portals = portals::unplaced().to_vec();
    Test::with_store(MemoryStore::new().with_portals(portals)).await
}

fn all_done(told: &[Heard]) -> Vec<Heard> {
    let done = told.iter().filter(|it| matches!(it, Done(_)));
    done.cloned().collect()
}

/// The gateway that someone was told about
fn gateway(received: &[Received]) -> u32 {
    let created = S2CMessage::ItemCreateObject as u32;
    let mut objects = received.iter().filter(|it| it.0 == created);
    read::<ItemCreateObject>(&objects.next().unwrap().1)
        .object_id
        .0
}

/// The order is that of most of the 38 captured uses.
#[tokio::test]
async fn a_portal_gem_opens_a_gateway_and_is_used_up() {
    let test = with_portals().await;
    let me = test.ari;
    let gem = test.give(PORTAL_GEM, 2).await;
    let id = test.server.add("bo", "Bo").await;
    let mut bo = test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let mut ari = play(&test).await;
    bo.pushed();

    let opens = |left| {
        [
            Begins(PORTAL_COOLDOWN, 1, 15.0, 0.0),
            Done(WeenieError::None),
            Burden(left as i32 * 10),
            Stands(StanceMode::NonCombat),
            if left == 0 {
                Gone(gem)
            } else {
                Left(gem, left, left * 500)
            },
            Opens(5.0, 0.0),
        ]
    };
    let received = ari.send(use_it(gem)).await;
    assert_eq!(told(&received, me), opens(1));
    assert_eq!(gateway(&bo.pushed()), gateway(&received));
    assert_eq!(told(&ari.send(use_it(gem)).await, me), wait_for(15));

    test.server.wait(15);
    ari.woken().await;
    let received = ari.send(use_it(gem)).await;
    assert_eq!(told(&received, me), opens(0));
    assert_eq!(test.has().await, []);
}

/// In the captures, that's where all of them led that someone went through, and what one showed that was examined.
#[tokio::test]
async fn the_gateway_of_a_portal_gem_leads_to_holtburg() {
    let test = with_portals().await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let mut ari = play(&test).await;
    let gateway = gateway(&ari.send(use_it(gem)).await);
    let seen = examine(&mut ari, gateway).await;
    let ints = [
        (PropertyInt::MinLevel, -1),
        (PropertyInt::MaxLevel, -1),
        (PropertyInt::AccountRequirements, 0),
        (PropertyInt::PortalBitmask, 49),
    ];
    let ints = ints.map(|(key, value)| (key as u32, value));
    assert_eq!(seen.ints, ints.into());
    let strings = [
        (
            PropertyString::Use,
            "You must use this portal to activate it. Walking through the portal will not activate it.",
        ),
        (
            PropertyString::LongDesc,
            "This portal goes to Holtburg, an Aluvian town where many new adventurers enter Dereth. This is a good town for characters of all levels.",
        ),
        (
            PropertyString::AppraisalPortalDestination,
            "Gateway (42.1N, 33.6E).",
        ),
    ];
    let strings = strings.map(|(key, text)| (key as u32, text.to_string()));
    assert_eq!(seen.strings, strings.into());

    let mut received = ari.send(use_it(gateway)).await;
    while ari.conn.wakes_in().is_some_and(|it| it.as_secs() < 5) {
        received.extend(ari.wake().await);
    }
    let there = received.iter().any(|(opcode, payload)| {
        *opcode == S2CMessage::MovementPositionEvent as u32 && {
            let place = read::<MovementPositionEvent>(payload).position;
            let at = &place.origin.location;
            (place.origin.landcell.0, at.x, at.y, at.z) == (0xA9B4_0019, 84.0, 7.1, 94.0)
        }
    });
    assert!(there);
}

/// The captures don't show this for these gems, but for others with a cooldown: see
/// `using_a_gem_while_busy_only_starts_the_cooldown`.
#[tokio::test]
async fn someone_busy_opens_no_portal() {
    let test = with_portals().await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let apple = test.give(APPLE, 1).await;
    let before = test.has().await;
    let mut ari = play(&test).await;
    ari.send(use_it(apple)).await;
    let received = ari.send(use_it(gem)).await;
    let expected = [
        Begins(PORTAL_COOLDOWN, 1, 15.0, 0.0),
        Done(WeenieError::YoureTooBusy),
    ];
    assert_eq!(told(&received, test.ari), expected);
    assert_eq!(test.has().await, before);
}

/// In the captures, a gem that opens a portal worked 0.31 seconds after a jump, and the gateway
/// was on the ground, in front of where the jump began. They don't show other gems then.
#[tokio::test]
async fn gems_work_in_the_middle_of_a_jump() {
    let test = with_portals().await;
    let me = test.ari;
    let eternal = test.give(BLACKMOORS_FAVOR, 1).await;
    let diamond = test.give(ARMOR_DIAMOND, 1).await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let mut ari = play(&test).await;
    // Up and ahead from where characters enter the world
    let jump = [1.0, 0.0, 4.0, 5.0].into_iter().map(f32::to_le_bytes);
    let mut data = jump.collect::<Vec<_>>().concat();
    data.extend(SPAWN_CELL.to_le_bytes());
    for value in SPAWN.into_iter().chain([1.0, 0.0, 0.0, 0.0]) {
        data.extend(value.to_le_bytes());
    }
    data.extend([1u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    ari.send(game_action(GameAction::MovementJump as u32, &data))
        .await;
    test.server.wait_millis(310);
    let [x, y, z] = SPAWN;
    let mut in_the_air = stand_at(1, [x, y + 1.2, z + 1.0]);
    let end = in_the_air.len();
    in_the_air[end - 4] = 0;
    ari.send(in_the_air).await;

    let received = ari.send(use_it(eternal)).await;
    assert_eq!(told(&received, me), casts(me, 1, ""));
    let received = told(&ari.send(use_it(diamond)).await, me);
    assert!(received.contains(&Gone(diamond)), "{received:?}");
    let received = told(&ari.send(use_it(gem)).await, me);
    assert!(received.contains(&Gone(gem)), "{received:?}");
    assert_eq!(received.last(), Some(&Opens(5.0, 0.0)));
}

/// Otherwise, they'd still get there later, or read then that they can't. In ACE, using any item
/// ends the walk. The captures don't show it.
#[tokio::test]
async fn a_portal_gem_ends_the_walk_to_something() {
    let [greeter, ..] = npcs::temporary();
    let npc = NpcRecord {
        x: SPAWN[0],
        y: SPAWN[1] + 12.0,
        ..greeter
    };
    let store = MemoryStore::new()
        .with_npcs(vec![npc.clone()])
        .with_portals(portals::unplaced().to_vec());
    let test = Test::with_store(store).await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let mut ari = play(&test).await;
    ari.send(use_it(npc.id)).await;
    let received = ari.send(use_it(gem)).await;
    let errors = events(&received, GameEvent::CommunicationWeenieError as u32);
    let reason = (WeenieError::ActionCancelled as u32).to_le_bytes();
    assert_eq!(errors, [reason]);
    // The gem, and then the walk
    let done = [Done(WeenieError::None), Done(WeenieError::None)];
    let told = told(&received, test.ari);
    assert_eq!(all_done(&told), done);
    assert!(told.contains(&Opens(5.0, 0.0)), "{told:?}");
    // Only the end of the cooldown comes later.
    let left = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!(left > 14.0, "{left}");
}

/// The same for someone who runs to a monster to hit it
#[tokio::test]
async fn a_portal_gem_ends_the_run_to_a_monster() {
    let [mut drudge, ..] = monsters::temporary();
    drudge.idles.clear();
    let monster = MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 9.0,
        z: SPAWN[2],
        home_radius: 0.0,
        attacks: Vec::new(),
        ..drudge
    };
    let store = MemoryStore::new()
        .with_monsters(vec![monster.clone()])
        .with_portals(portals::unplaced().to_vec());
    let test = Test::with_store(store).await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let mut ari = play(&test).await;
    let mode = GameAction::CombatChangeCombatMode as u32;
    ari.send(game_action(mode, &words(&[CombatMode::MELEE.bits()])))
        .await;
    let height = AttackHeight::Medium as u32;
    let attack = GameAction::CombatTargetedMeleeAttack;
    ari.send(action(attack, &[monster.id, height, 0])).await;
    let received = ari.send(use_it(gem)).await;
    let ends = events(&received, GameEvent::CombatHandleAttackDoneEvent as u32);
    let reason = (WeenieError::ActionCancelled as u32).to_le_bytes();
    assert_eq!(ends, [reason]);
    let told = told(&received, test.ari);
    assert!(told.contains(&Stands(StanceMode::HandCombat)), "{told:?}");
}

/// The operator can remove the portal that a gem opens.
#[tokio::test]
async fn a_gem_whose_portal_is_missing_stays() {
    let test = Test::new().await;
    let gem = test.give(PORTAL_GEM, 1).await;
    let before = test.has().await;
    let mut ari = play(&test).await;
    let received = ari.send(use_it(gem)).await;
    assert_eq!(
        told(&received, test.ari),
        [Done(WeenieError::ActionCancelled)]
    );
    assert_eq!(test.has().await, before);
}

/// The examinations in the captures showed this.
#[tokio::test]
async fn examining_a_portal_gem() {
    let test = Test::new().await;
    let gem = test.give(PORTAL_GEM, 15).await;
    let mut ari = play(&test).await;
    let seen = examine(&mut ari, gem).await;
    let ints = [
        (PropertyInt::Value, 7_500),
        (PropertyInt::EncumbranceVal, 150),
        (PropertyInt::SharedCooldown, 1_000),
        (PropertyInt::ItemSpellcraft, 210),
        (PropertyInt::ItemCurMana, 50),
        (PropertyInt::ItemMaxMana, 50),
    ];
    let ints = ints.map(|(key, value)| (key as u32, value));
    assert_eq!(seen.ints, ints.into());
    let floats = [(PropertyFloat::CooldownDuration as u32, 15.0)];
    assert_eq!(seen.floats, floats.into());
    let text = "Use this gem to summon a short-lived portal to Holtburg. This gem works best if used outside in a relatively flat area.";
    let strings = [(PropertyString::LongDesc as u32, text.to_string())];
    assert_eq!(seen.strings, strings.into());
    assert_eq!(seen.spells, [157]);
}
