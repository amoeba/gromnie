//! Integration tests for augmentations: gems that take experience for something that the
//! character keeps for good.
//!
//! The looks, the question, the order of the messages, and what happens at death are from retail
//! captures of January 2017, where players bought 57 of them, unless a test says otherwise.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use asheron_rs::enums::{
    ChatFragmentType, ConfirmationType, EnchantmentTypeFlags, GameAction, GameEvent, ItemType,
    PropertyInt, PropertyInt64, PropertyString, S2CMessage, SkillId, SpellCategory, Usable,
    WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{
    LoginPlayerDescription, MagicPurgeBadEnchantments, MagicPurgeEnchantments,
};
use asheron_rs::messages::s2c::CommunicationTextboxString;
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::object;
use common::*;
use gromnie_server_core::augmentations::Augmentation;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::store::{MemoryStore, Store};
use serde_json::json;

const MULE: u32 = 29268;
const ENDURING: u32 = 29271;
const APPLE: u32 = 258;
const BILLION: u64 = 1_000_000_000;

const ASKS_MULE: &str = "This action will augment your character with Might of the Seventh Mule and will cost 1,000,000,000 available experience.";
const ASKS_ENDURING: &str = "This action will augment your character with Enduring Enchantment and will cost 4,000,000,000 available experience.";

/// ACE's `PlayScript.AugmentationUseOther`, as in the captures.
const EFFECT: i32 = 0x9F;

/// Someone with this much experience, who spent 1,000 more.
fn with_experience(available: u64) -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.welcome();
    stats.give_experience(available.max(1)).unwrap();
    stats.available_experience = available;
    stats
}

/// Someone who has this many of these already, and no experience left.
fn with_augmentations(which: Augmentation, count: u32) -> CharacterStats {
    let mut stats = with_experience(0);
    for _ in 0..count {
        assert!(stats.augmentations.add(which));
    }
    stats
}

impl Test {
    async fn is(&self, stats: &CharacterStats) {
        let store = &self.store.inner;
        store.save_stats(self.ari, stats).await.unwrap();
    }

    async fn stats(&self) -> CharacterStats {
        let stats = self.store.inner.get_stats(self.ari).await;
        stats.unwrap().unwrap()
    }

    /// Mules, Enduring Enchantments, and the experience that's left.
    async fn bought(&self) -> (u32, u32, u64) {
        let stats = self.stats().await;
        let [mules, enduring] = Augmentation::ALL.map(|it| stats.augmentations.count(it));
        (mules, enduring, stats.available_experience)
    }
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

fn answer(kind: ConfirmationType, number: u32, is_yes: bool) -> Vec<u8> {
    let answer = [kind as u32, number, is_yes.into()];
    action(GameAction::CharacterConfirmationResponse, &answer)
}

/// Use a gem, which has to ask this and nothing else. Returns the yes.
async fn ask(player: &mut Player, gem: u32, question: &str) -> Vec<u8> {
    let told = tell(player, use_it(gem)).await;
    let [Told::AsksAbout(ConfirmationType::Augmentation, number, asked)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(asked, question);
    answer(ConfirmationType::Augmentation, *number, true)
}

/// Ari, who has this much experience and was asked about using this gem.
async fn asked(available: u64, class: u32, question: &str) -> (Test, Player, u32, Vec<u8>) {
    let test = Test::new().await;
    test.is(&with_experience(available)).await;
    let gem = test.give(class, 1).await;
    let mut ari = test.play().await;
    let yes = ask(&mut ari, gem, question).await;
    (test, ari, gem, yes)
}

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

const WHICH: [(u32, &str); 2] = [
    (MULE, "Might of the Seventh Mule"),
    (ENDURING, "Enduring Enchantment"),
];

/// 11 messages about them had all of this in common.
#[tokio::test]
async fn the_gems_look_as_in_the_captures() {
    let test = Test::new().await;
    for (class, name) in WHICH {
        let gem = test.give(class, 1).await;
        let received = test.server.log_in("alice").await.enter(test.ari).await;
        let object = object(&received, gem).unwrap();
        let weenie = &object.weenie_description;
        assert_eq!((&weenie.name[..], &weenie.type_), (name, &ItemType::MISC));
        assert_eq!((weenie.behavior.bits(), weenie.header), (0x12, 0x20_4010));
        assert_eq!((weenie.icon.0, weenie.burden), (0x5A8A, Some(50)));
        assert_eq!(weenie.useability, Some(Usable::SOURCE_CONTAINED));
        let physics = &object.physics_description;
        assert_eq!((physics.flags, physics.state.bits()), (0x2_1801, 0x414));
        assert_eq!(physics.setup_id.as_ref().unwrap().0, 0x0200_0179);
    }
}

/// 44 answers were like this. Nobody is told how often the gem can be used, only by its text.
#[tokio::test]
async fn examining_the_gems_tells_what_they_cost() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    for (class, cost, text) in [
        (
            MULE,
            1_000_000_000,
            "Using this gem will give you 20% more burden-carrying capacity for each gem used.  You can augment yourself five times in this way, but you will need a new gem for each augmentation.",
        ),
        (
            ENDURING,
            4_000_000_000,
            "After using this gem, spells that were cast on you prior to death will remain in effect when you resurrect at your Lifestone. Spells will still expire on death if you are killed in a PK battle. Spells will remain if you are killed in PKLite. This augmentation cannot be repeated.",
        ),
    ] {
        let gem = test.give(class, 1).await;
        let ints = [
            (VALUE, 0),
            (BURDEN, 50),
            (PropertyInt::Bonded, 1),
            (PropertyInt::Attuned, 1),
        ];
        let mut expected = Seen::new(&ints, &[(PropertyString::Use, text)]);
        expected.flags = 0x2009;
        assert_eq!(examine(&mut ari, gem).await, expected);
        let costs = appraise(&mut ari, gem).await.int64_properties.unwrap();
        assert_eq!(costs.max_size, 8);
        let expected = [(PropertyInt64::AugmentationCost, cost)];
        assert_eq!(costs.table, expected.into_iter().collect());
    }
}

/// The order was the same for 56 of 57.
#[tokio::test]
async fn a_gem_takes_experience_and_gives_an_augmentation() {
    let mule = PropertyInt::AugmentationIncreasedCarryingCapacity;
    let enduring = PropertyInt::AugmentationSpellsRemainPastDeath;
    for ((class, name), question, property, left, bought) in [
        (WHICH[0], ASKS_MULE, mule, 4 * BILLION, (1, 0, 4 * BILLION)),
        (WHICH[1], ASKS_ENDURING, enduring, BILLION, (0, 1, BILLION)),
    ] {
        let (test, mut ari, gem, yes) = asked(5 * BILLION, class, question).await;
        let before = test.stats().await;
        assert_eq!(
            tell(&mut ari, yes.clone()).await,
            [
                Told::Augmented(property.clone(), 1),
                Told::Unspent(left as i64),
                Told::Error(
                    WeenieErrorWithString::YouSuccededAcquiringAugmentation,
                    name.into()
                ),
                Told::Used(WeenieError::None),
                Told::Burden(0),
                Told::Effect(test.ari, EFFECT, 1.0),
                Told::Text(format!("Ari has acquired the {name} augmentation!")),
                Told::Gone(gem),
            ]
        );
        assert_eq!(test.bought().await, bought);
        assert_eq!(test.has().await, []);
        // Nothing else changed.
        let mut after = test.stats().await;
        assert_eq!(after.total_experience, before.total_experience);
        after.augmentations = before.augmentations.clone();
        after.available_experience = before.available_experience;
        assert_eq!(after, before);
        // The answer counts once.
        assert_eq!(tell(&mut ari, yes).await, []);
        assert_eq!(test.bought().await, bought);
    }
}

/// What the client is told about them when a character with these stats enters the world.
async fn at_login(stats: &CharacterStats) -> Vec<(PropertyInt, i32)> {
    let test = Test::new().await;
    test.is(stats).await;
    let received = test.server.log_in("alice").await.enter(test.ari).await;
    let described = events(&received, GameEvent::LoginPlayerDescription as u32);
    let described: LoginPlayerDescription = read(&described[0]);
    let ints = described.base_qualities.int_properties.unwrap().table;
    let all = [
        PropertyInt::AugmentationIncreasedCarryingCapacity,
        PropertyInt::AugmentationSpellsRemainPastDeath,
    ];
    let all = all.into_iter();
    all.filter_map(|it| Some((it.clone(), *ints.get(&it)?)))
        .collect()
}

/// The client works out from this how much someone can carry.
#[tokio::test]
async fn the_client_hears_of_them_at_login() {
    assert_eq!(at_login(&with_experience(0)).await, []);
    let mut stats = with_augmentations(Augmentation::Carrying, 5);
    let mules = (PropertyInt::AugmentationIncreasedCarryingCapacity, 5);
    assert_eq!(at_login(&stats).await, std::slice::from_ref(&mules));
    stats.augmentations.add(Augmentation::LastingSpells);
    let enduring = (PropertyInt::AugmentationSpellsRemainPastDeath, 1);
    assert_eq!(at_login(&stats).await, [mules, enduring]);
}

/// The captures had up to 5 and 1. What the client is told is ACE's.
#[tokio::test]
async fn nobody_can_have_more_than_five_and_one() {
    let used_up = [
        Told::Mistake(WeenieError::AugmentationUsedTooManyTimes),
        Told::Used(WeenieError::None),
    ];
    let test = Test::new().await;
    test.is(&with_experience(20 * BILLION)).await;
    for (class, question, limit) in [(MULE, ASKS_MULE, 5), (ENDURING, ASKS_ENDURING, 1)] {
        let mut ari = test.play().await;
        for count in 1..=limit {
            let gem = test.give(class, 1).await;
            let yes = ask(&mut ari, gem, question).await;
            let told = tell(&mut ari, yes).await;
            assert!(matches!(told[0], Told::Augmented(_, it) if it == count));
            // Nobody can use things faster than this all the time.
            test.server.wait(5);
        }
        let before = test.stats().await;
        let gem = test.give(class, 1).await;
        assert_eq!(tell(&mut ari, use_it(gem)).await, used_up);
        assert_eq!(test.stats().await, before);
        assert!(test.has().await.contains(&(gem, 1, 0)));
        ari.log_off().await;
    }
    assert_eq!(test.bought().await, (5, 1, 11 * BILLION));
}

/// From ACE: nobody in the captures tried.
#[tokio::test]
async fn it_takes_enough_experience() {
    let too_little = [
        Told::Mistake(WeenieError::AugmentationNotEnoughExperience),
        Told::Used(WeenieError::None),
    ];
    for (class, question, cost) in [
        (MULE, ASKS_MULE, BILLION),
        (ENDURING, ASKS_ENDURING, 4 * BILLION),
    ] {
        let test = Test::new().await;
        // What was spent already doesn't count.
        let mut stats = with_experience(cost);
        stats.available_experience -= 1;
        test.is(&stats).await;
        let gem = test.give(class, 1).await;
        let mut ari = test.play().await;
        assert_eq!(tell(&mut ari, use_it(gem)).await, too_little);
        assert_eq!(test.bought().await, (0, 0, cost - 1));
        assert_eq!(test.has().await, [(gem, 1, 0)]);
        ari.log_off().await;

        test.is(&with_experience(cost)).await;
        let mut ari = test.play().await;
        let yes = ask(&mut ari, gem, question).await;
        assert_eq!(tell(&mut ari, yes).await[1], Told::Unspent(0));
        assert_eq!(test.has().await, []);
    }
}

/// The time is ACE's.
#[tokio::test]
async fn nothing_happens_without_a_yes() {
    let (test, mut ari, gem, yes) = asked(BILLION, MULE, ASKS_MULE).await;
    let number = u32::from_le_bytes(yes[yes.len() - 8..][..4].try_into().unwrap());
    // Those are for other questions.
    for kind in [ConfirmationType::AlterSkill, ConfirmationType::YesNo] {
        assert_eq!(tell(&mut ari, answer(kind, number, true)).await, []);
    }
    let no = answer(ConfirmationType::Augmentation, number, false);
    let done = Told::Used(WeenieError::None);
    assert_eq!(tell(&mut ari, no).await, std::slice::from_ref(&done));
    assert_eq!(tell(&mut ari, yes).await, []);

    ask(&mut ari, gem, ASKS_MULE).await;
    let left = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((left - 30.0).abs() < 0.01, "{left}");
    let told = told(&ari.wake().await);
    let text = Told::Text("You waited too long to answer the question!".into());
    let closed = Told::AsksAboutNoMore(ConfirmationType::Augmentation, number + 1);
    assert_eq!(told, [text, closed, done]);
    assert_eq!(test.bought().await, (0, 0, BILLION));
    assert_eq!(test.has().await, [(gem, 1, 0)]);
}

/// They can spend it on something else, or use up what they can have, as an operator could.
#[tokio::test]
async fn everything_is_checked_again_after_the_answer() {
    let mut poorer = with_experience(BILLION);
    poorer.available_experience -= 1;
    let mut full = with_augmentations(Augmentation::Carrying, 5);
    full.available_experience = BILLION;
    for (stats, error) in [
        (poorer, WeenieError::AugmentationNotEnoughExperience),
        (full, WeenieError::AugmentationUsedTooManyTimes),
    ] {
        let (test, mut ari, gem, yes) = asked(BILLION, MULE, ASKS_MULE).await;
        test.is(&stats).await;
        let refused = [Told::Mistake(error), Told::Used(WeenieError::None)];
        assert_eq!(tell(&mut ari, yes).await, refused);
        assert_eq!(test.stats().await, stats);
        assert_eq!(test.has().await, [(gem, 1, 0)]);
    }
}

/// No capture shows what players were told then.
#[tokio::test]
async fn a_change_that_can_not_be_stored_did_not_happen() {
    type Failing = fn(&FlakyStore) -> &AtomicBool;
    let all: [Failing; 3] = [
        |store| &store.failing_hand_ins,
        |store| &store.failing_items,
        |store| &store.failing_reads,
    ];
    for failing in all {
        let (test, mut ari, gem, yes) = asked(BILLION, MULE, ASKS_MULE).await;
        failing(&test.store).store(true, Ordering::Relaxed);
        let failed = [Told::Used(WeenieError::YouFailedToCompleteAugmentation)];
        assert_eq!(tell(&mut ari, yes).await, failed);
        failing(&test.store).store(false, Ordering::Relaxed);
        assert_eq!(test.bought().await, (0, 0, BILLION));
        assert_eq!(test.has().await, [(gem, 1, 0)]);
    }
}

/// An operator takes the augmentations away at any point of buying another one. The old ones don't
/// come back, and nobody pays for something that they don't get.
#[tokio::test]
async fn a_reset_meanwhile_is_not_lost() {
    let mut outcomes = [0, 0];
    for uses in 0..20 {
        let test = Test::new().await;
        let mut stats = with_augmentations(Augmentation::Carrying, 3);
        stats.available_experience = 2 * BILLION;
        test.is(&stats).await;
        let gem = test.give(MULE, 1).await;
        let mut ari = test.play().await;
        let yes = ask(&mut ari, gem, ASKS_MULE).await;
        let Ok(rest) = test.store.pause_after(uses, ari.send(yes)) else {
            break;
        };
        // As the operator's command does it: only if nothing changed since it read them.
        let old = test.stats().await;
        let mut reset = old.clone();
        let had = reset.reset_augmentations();
        let store = &test.store.inner;
        let is_reset = store.replace_stats(test.ari, Some(&old), &reset);
        assert!(is_reset.await.unwrap());
        let told = told(&rest.await);
        let failed = [Told::Used(WeenieError::YouFailedToCompleteAugmentation)];
        if told == failed {
            // The reset came in between.
            outcomes[0] += 1;
            assert_eq!(test.bought().await, (0, 0, 2 * BILLION));
            assert_eq!(test.has().await, [(gem, 1, 0)]);
        } else if had == [(Augmentation::Carrying, 4)] {
            // It came after, and took the new one too.
            assert_eq!(test.bought().await, (0, 0, BILLION));
            assert_eq!(test.has().await, []);
        } else {
            // It came before.
            outcomes[1] += 1;
            assert_eq!(
                told[0],
                Told::Augmented(PropertyInt::AugmentationIncreasedCarryingCapacity, 1)
            );
            assert_eq!(test.bought().await, (1, 0, BILLION));
            assert_eq!(test.has().await, []);
        }
    }
    let [failed, before] = outcomes;
    assert!(failed > 0 && before > 0, "{outcomes:?}");
}

/// They get the effect and the text, 18 of 18 times, and nothing else.
#[tokio::test]
async fn others_near_see_it() {
    let (test, mut ari, _, yes) = asked(BILLION, MULE, ASKS_MULE).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let cy = test.server.add("cyd", "Cy").await;
    let mut cyd = test.server.enter("cyd", cy).await;
    common::running::run(&mut cyd, &test.server, 0.0, 120.0).await;
    bob.pushed();
    cyd.pushed();
    tell(&mut ari, yes).await;
    let mut seen = told(&bob.pushed());
    // They can come in any order.
    seen.sort_by_key(|it| matches!(it, Told::Text(_)));
    let text = "Ari has acquired the Might of the Seventh Mule augmentation!";
    let expected = [Told::Effect(test.ari, EFFECT, 1.0), Told::Text(text.into())];
    assert_eq!(seen, expected);
    // From 120 m away, people see things, but they don't hear them.
    assert_eq!(told(&cyd.pushed()), expected[..1]);
}

/// How many apples someone with this many Mules can carry: 50 burden units each.
fn apples(mules: u32) -> u32 {
    let strength = CharacterStats::new().attributes[0].innate;
    strength * (150 + 30 * mules) * 3 / 50
}

/// Drop one more apple than they can carry in front of Ari, who has none. Returns the test, Ari and
/// the stack.
async fn before_apples(mules: u32) -> (Test, Player, u32) {
    let test = Test::new().await;
    test.is(&with_augmentations(Augmentation::Carrying, mules))
        .await;
    let mut all = apples(mules);
    while all > 50 {
        test.give(APPLE, 50).await;
        all -= 50;
    }
    test.give(APPLE, all).await;
    let bo = test.server.add("bob", "Bo").await;
    let more = test.give_to("Bo", APPLE, 1).await;
    let mut bob = test.server.enter("bob", bo).await;
    tell(&mut bob, drop_item(more)).await;
    let ari = test.play().await;
    (test, ari, more)
}

#[tokio::test]
async fn each_mule_lets_someone_carry_more() {
    assert_eq!([0, 1, 5].map(apples), [90, 108, 180]);
    for mules in [0, 1, 5] {
        let (test, mut ari, more) = before_apples(mules).await;
        let heavy = [Told::Refused(more, WeenieError::YouAreTooEncumbered)];
        let pick_up = put(more, test.ari, 0);
        assert_eq!(tell(&mut ari, pick_up.clone()).await, heavy, "{mules}");
        // One less, and it fits.
        let (first, ..) = test.has().await[0];
        tell(&mut ari, split_to_ground(first, 1)).await;
        let told = tell(&mut ari, pick_up).await;
        assert!(!told.contains(&heavy[0]), "{told:?}");
        assert!(test.has().await.iter().any(|it| it.0 == more));
    }
}

/// It works at once, also for what others give.
#[tokio::test]
async fn a_mule_works_as_soon_as_it_is_bought() {
    let test = Test::new().await;
    test.is(&with_experience(BILLION)).await;
    // The gem weighs as much as an apple.
    let gem = test.give(MULE, 1).await;
    test.give(APPLE, apples(0)).await;
    let bo = test.server.add("bob", "Bo").await;
    let gift = test.give_to("Bo", APPLE, 5).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    let count = async || test.has().await.iter().map(|it| it.1).sum::<u32>();
    bob.send(give(test.ari, gift, 5)).await;
    assert_eq!(count().await, apples(0) + 1);
    let yes = ask(&mut ari, gem, ASKS_MULE).await;
    tell(&mut ari, yes).await;
    bob.send(give(test.ari, gift, 5)).await;
    assert_eq!(count().await, apples(0) + 5);
}

/// After a reset, someone can have more than they can carry now.
#[tokio::test]
async fn whoever_carries_too_much_can_still_get_rid_of_it() {
    let (test, mut ari, more) = before_apples(5).await;
    ari.log_off().await;
    let mut stats = test.stats().await;
    assert_eq!(stats.reset_augmentations(), [(Augmentation::Carrying, 5)]);
    assert_eq!(stats.reset_augmentations(), []);
    test.is(&stats).await;
    let mut ari = test.play().await;
    let heavy = [Told::Refused(more, WeenieError::YouAreTooEncumbered)];
    let pick_up = put(more, test.ari, 0);
    assert_eq!(tell(&mut ari, pick_up.clone()).await, heavy);
    let all = test.has().await;
    assert_eq!(all.iter().map(|it| it.1).sum::<u32>(), apples(5));
    // What they have can move around and be dropped.
    let around = tell(&mut ari, put(all[0].0, test.ari, 1)).await;
    assert!(!around.iter().any(|it| matches!(it, Told::Refused(..))));
    for (id, ..) in &all[..2] {
        assert_eq!(tell(&mut ari, pick_up.clone()).await, heavy);
        let dropped = tell(&mut ari, drop_item(*id)).await;
        assert!(!dropped.iter().any(|it| matches!(it, Told::Refused(..))));
    }
    // 80 are left, of the 90 that they can carry.
    tell(&mut ari, pick_up).await;
    assert!(test.has().await.iter().any(|it| it.0 == more));
}

const KEPT: &str =
    "Your augmentation prevents the tides of death from ripping away your current enchantments!";

/// What someone is told about their spells when they die.
#[derive(Debug, PartialEq)]
enum Loses {
    All,
    Bad,
    Nothing,
}

fn losses(received: &[Received]) -> Vec<Loses> {
    let one = |it: &Received| {
        if it.0 == S2CMessage::CommunicationTextboxString as u32 {
            let text: CommunicationTextboxString = read(&it.1);
            return (text.text == KEPT).then(|| {
                assert_eq!(text.type_, ChatFragmentType::Default);
                Loses::Nothing
            });
        }
        let it = std::slice::from_ref(it);
        if let [bad] = &events(it, GameEvent::MagicPurgeBadEnchantments as u32)[..] {
            read::<MagicPurgeBadEnchantments>(bad);
            return Some(Loses::Bad);
        }
        let all = events(it, GameEvent::MagicPurgeEnchantments as u32);
        read::<MagicPurgeEnchantments>(all.first()?);
        Some(Loses::All)
    };
    received.iter().filter_map(one).collect()
}

const GOOD: u16 = 18; // Invulnerability Self I
const BAD: u16 = 25; // Imperil Other I

/// Someone with these spells, who lost 5% before and has a cooldown.
fn with_spells(is_enduring: bool, spells: &[u16]) -> CharacterStats {
    let mut stats = with_augmentations(Augmentation::LastingSpells, is_enduring.into());
    let spells = spells.iter().map(|spell| {
        let (category, kind, key, points) = match *spell {
            GOOD => (
                SpellCategory::MeleeDefenseRaising,
                EnchantmentTypeFlags::SKILL
                    | EnchantmentTypeFlags::SINGLE_STAT
                    | EnchantmentTypeFlags::ADDITIVE
                    | EnchantmentTypeFlags::BENEFICIAL,
                SkillId::MeleeDefense as u32,
                10.0,
            ),
            _ => (
                SpellCategory::ArmorValueLowering,
                EnchantmentTypeFlags::BODY_ARMOR_VALUE | EnchantmentTypeFlags::ADDITIVE,
                0,
                -20.0,
            ),
        };
        let change = json!({ "kind": kind.bits(), "key": key, "points": points });
        json!({
            "spell": spell, "category": category as u16, "power": 1, "caster": 1,
            "duration": 1800, "until": 1800, "change": change,
        })
    });
    let change = json!({ "kind": EnchantmentTypeFlags::COOLDOWN.bits(), "key": 0, "points": 0.0 });
    let cooldown = json!({
        "spell": 0x8000 + 7, "category": SpellCategory::Cooldown as u16, "power": 0, "caster": 1,
        "duration": 1800, "until": 1800, "change": change,
    });
    let all = json!({
        "vitae": 5, "spells": spells.collect::<Vec<_>>(), "cooldowns": [cooldown],
    });
    stats.enchantments = serde_json::from_value(all).unwrap();
    stats
}

/// The numbers of the spells and cooldowns that are stored.
fn spells(stats: &CharacterStats) -> Vec<u64> {
    let all = serde_json::to_value(&stats.enchantments).unwrap();
    let all = ["spells", "cooldowns"].map(|key| all[key].as_array().unwrap().clone());
    let all = all.concat();
    all.iter().map(|it| it["spell"].as_u64().unwrap()).collect()
}

const COOLDOWN: u64 = 0x8007;

/// A drudge that stands 1 m north of where characters enter the world, and kills whoever it hits.
fn killer() -> MonsterRecord {
    let [mut drudge, ..] = monsters::temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    MonsterRecord {
        cell: SPAWN_CELL,
        x: SPAWN[0],
        y: SPAWN[1] + 1.0,
        z: SPAWN[2],
        home_radius: 0.0,
        melee_attack: 1_000_000,
        ..drudge
    }
}

/// Someone like this is next to the drudge until it hits.
async fn killed(stats: &CharacterStats) -> (Test, Player) {
    let test = Test::with_store(MemoryStore::new().with_monsters(vec![killer()])).await;
    test.is(stats).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(stand_at(1, SPAWN)).await;
    for _ in 0..100 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        let received = ari.pushed();
        let died = S2CMessage::CombatHandlePlayerDeathEvent as u32;
        if received.iter().any(|(opcode, _)| *opcode == died) {
            assert_eq!(losses(&received), []);
            return (test, ari);
        }
    }
    panic!("nobody died");
}

/// Clients heard that bad spells end if they had any, in 161 of 162 deaths, and the text each time.
#[tokio::test]
async fn enduring_enchantment_keeps_good_spells_at_death() {
    use Loses::*;
    for (is_enduring, has, told, left) in [
        (
            true,
            &[GOOD, BAD][..],
            &[Bad, Nothing][..],
            &[18, COOLDOWN][..],
        ),
        (true, &[GOOD], &[Nothing], &[18, COOLDOWN]),
        (true, &[BAD], &[Bad, Nothing], &[COOLDOWN]),
        (true, &[], &[Nothing], &[COOLDOWN]),
        (false, &[GOOD, BAD], &[All], &[COOLDOWN]),
        (false, &[GOOD], &[All], &[COOLDOWN]),
        (false, &[], &[], &[COOLDOWN]),
    ] {
        let (test, mut ari) = killed(&with_spells(is_enduring, has)).await;
        test.server.wait(2);
        test.server.world.expire(test.server.now());
        let mut received = ari.pushed();
        received.extend(ari.woken().await);
        assert_eq!(losses(&received), told, "{is_enduring} {has:?}");
        let stats = test.stats().await;
        assert_eq!(spells(&stats), left, "{is_enduring} {has:?}");
        // That's all that someone of this level can lose.
        assert_eq!(stats.enchantments.vitae(), 5);
        // Nobody is told twice.
        test.server.wait(5);
        test.server.world.expire(test.server.now());
        let mut received = ari.pushed();
        received.extend(ari.woken().await);
        assert_eq!(losses(&received), []);
    }
}

/// Whoever logs off while they fall keeps the same.
#[tokio::test]
async fn logging_off_while_dead_keeps_good_spells_too() {
    for (is_enduring, left) in [(true, &[18, COOLDOWN][..]), (false, &[COOLDOWN])] {
        let (test, mut ari) = killed(&with_spells(is_enduring, &[GOOD, BAD])).await;
        assert_eq!(losses(&ari.log_off().await), []);
        assert_eq!(spells(&test.stats().await), left);
    }
}
