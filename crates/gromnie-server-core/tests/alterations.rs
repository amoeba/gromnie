//! Integration tests for gems that change what players chose for their character: its skills
//! and its attributes.
//!
//! The questions, the order of the messages, the errors and all numbers are from retail captures
//! of January 2017, where players were asked 112 times, unless a test says otherwise.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use asheron_rs::enums::{
    AttributeId, ConfirmationType, CurVitalId, EquipMask, GameAction, GameEvent, HeritageGroup,
    ItemType, PropertyBool, PropertyInt, PropertyString, S2CMessage, SkillAdvancementClass,
    SkillId, Usable, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::ItemUseDone;
use asheron_rs::messages::s2c::{ItemCreateObject, ItemDeleteObject, QualitiesPrivateUpdateSkill};
use common::allegiance::events;
use common::examining::*;
use common::items::*;
use common::looks::{self, object};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::Definition;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::skills::{self, Advancement, CREATION_SKILLS, SkillInfo, Skills};
use gromnie_server_core::store::{MemoryStore, Played, Store};

/// Summoning Gem of Enlightenment
const ENLIGHTENMENT: u32 = 49484;
/// Summoning Gem of Forgetfulness
const FORGETFULNESS: u32 = 49481;
const LOWERS_STRENGTH: u32 = 22942;
const RAISES_COORDINATION: u32 = 22943;
const STRENGTH_TO_COORDINATION: u32 = 23070;
const SUMMONING: u32 = SkillId::Summoning as u32;
/// It takes the 8 credits of training Summoning to train it, and 4 more to specialize it.
const LEVEL: u32 = 10;

fn summoning() -> &'static SkillInfo {
    skills::info(SUMMONING).unwrap()
}

/// Someone who has these skills besides the free ones, and Summoning with this much experience.
fn with_skills(chosen: &[(u32, u32)], experience: u32) -> CharacterStats {
    let mut classes = [0; CREATION_SKILLS];
    for (skill, class) in chosen {
        classes[*skill as usize] = *class;
    }
    let mut stats = CharacterStats::new();
    stats.welcome();
    stats.level = LEVEL;
    stats.skills = Skills::choose(&classes, 1).unwrap();
    if let Some(stat) = stats.skills.get(SUMMONING) {
        let missing = experience - stat.experience_spent;
        stats.available_experience = missing.into();
        if missing > 0 {
            stats.raise_skill(summoning(), missing).unwrap();
        }
    }
    stats.available_experience = 1000;
    stats
}

/// Someone with these innate points in Strength and Coordination, who also raised both.
fn with_attributes(strength: u32, coordination: u32) -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.welcome();
    for (index, innate) in [(0, strength), (3, coordination)] {
        stats.attributes[index].innate = innate;
        stats.available_experience = 1000;
        stats.train_attribute(index, 1000).unwrap();
    }
    stats
}

const TRAINED: u32 = SkillAdvancementClass::Trained as u32;
const SPECIALIZED: u32 = SkillAdvancementClass::Specialized as u32;

impl Test {
    async fn is(&self, stats: &CharacterStats) {
        let store = &self.store.inner;
        store.save_stats(self.ari, stats).await.unwrap();
    }

    async fn stats(&self) -> CharacterStats {
        let stats = self.store.inner.get_stats(self.ari).await;
        stats.unwrap().unwrap()
    }

    /// Whether the character is like this. Everyone gets a title when they enter the world.
    async fn is_still(&self, expected: &CharacterStats) -> bool {
        let stats = self.stats().await;
        let titles = stats.titles.clone();
        stats
            == (CharacterStats {
                titles,
                ..expected.clone()
            })
    }
}

fn use_it(id: u32) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[id])
}

fn answer(kind: ConfirmationType, number: u32, is_yes: bool) -> Vec<u8> {
    let answer = [kind as u32, number, is_yes.into()];
    action(GameAction::CharacterConfirmationResponse, &answer)
}

/// Use a gem, which has to ask this and nothing else. Returns the number of the question.
async fn ask(player: &mut Player, gem: u32, kind: ConfirmationType, question: &str) -> u32 {
    let told = tell(player, use_it(gem)).await;
    let [Told::AsksAbout(asked_for, number, asked)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!((asked_for, &asked[..]), (&kind, question));
    *number
}

const SPECIALIZE: &str = "This action will specialize your Summoning skill and cost 4 credits.";
const UNSPECIALIZE: &str = "This action will lower your Summoning skill from specialized to trained and refund the skill credits and experience invested in this skill.";
const UNTRAIN: &str = "This action will lower your Summoning skill from trained to untrained and refund the skill credits and experience invested in this skill.";
const TRANSFER: &str =
    "This action will transfer 10 points from your Strength to your Coordination.";

/// What the player is told when the next thing is due.
async fn tell_later(player: &mut Player) -> Vec<Told> {
    told(&player.wake().await)
}

/// How far it's trained, its ranks, and the points that come with specializing it.
fn skill(received: &[Received]) -> (SkillAdvancementClass, u16, u32) {
    let update = only(received, S2CMessage::QualitiesPrivateUpdateSkill as u32);
    let update: QualitiesPrivateUpdateSkill = read(update);
    assert_eq!(update.key, SkillId::Summoning);
    let skill = update.value;
    (
        skill.training_level,
        skill.points_raised,
        skill.innate_points,
    )
}

/// All of it is from the captures: 31 messages about the first gem, 10 about the second, 12, 11 and
/// 5 about the others.
///
/// Retail also said of the two for combining that each is a stack of 1, which our server does for
/// no item.
#[tokio::test]
async fn the_gems_look_as_in_the_captures() {
    let test = Test::new().await;
    let (raising, lowering) = (0x0200_0E48, 0x0200_0E47);
    let (gem, misc) = (ItemType::GEM, ItemType::MISC);
    let alone = Usable::SOURCE_CONTAINED;
    let on_others = Usable::SOURCE_CONTAINED | Usable::TARGET_CONTAINED;
    let target = Some(ItemType::MISC);
    for (class, name, kind, setup, icons, usable, target, header) in [
        (
            ENLIGHTENMENT,
            "Summoning Gem of Enlightenment",
            gem,
            raising,
            (0x28FC, Some(0x7412)),
            alone,
            None,
            0x4020_4010,
        ),
        (
            FORGETFULNESS,
            "Summoning Gem of Forgetfulness",
            gem,
            lowering,
            (0x28FD, Some(0x7412)),
            alone,
            None,
            0x4020_4010,
        ),
        (
            LOWERS_STRENGTH,
            "Gem of Lowering Strength",
            misc,
            lowering,
            (0x28FD, Some(0x29AF)),
            on_others,
            target,
            0x4028_4010,
        ),
        (
            RAISES_COORDINATION,
            "Gem of Raising Coordination",
            misc,
            raising,
            (0x28FC, Some(0x29AA)),
            on_others,
            target,
            0x4028_4010,
        ),
        (
            STRENGTH_TO_COORDINATION,
            "Strength To Coordination Gem",
            misc,
            lowering,
            (0x29A5, None),
            alone,
            None,
            0x0020_4010,
        ),
    ] {
        let gem = test.give(class, 1).await;
        let received = test.server.log_in("alice").await.enter(test.ari).await;
        let object = object(&received, gem).unwrap();
        let weenie = &object.weenie_description;
        assert_eq!((&weenie.name[..], &weenie.type_), (name, &kind));
        assert_eq!(weenie.behavior.bits(), 0x12, "{name}");
        assert_eq!(weenie.header, header, "{name}");
        let overlay = weenie.icon_overlay.map(|it| it.0);
        assert_eq!((weenie.icon.0, overlay), icons, "{name}");
        assert_eq!((weenie.value, weenie.burden), (None, Some(10)));
        assert_eq!(
            (weenie.useability, weenie.target_type),
            (Some(usable), target)
        );
        let physics = &object.physics_description;
        assert_eq!((physics.flags, physics.state.bits()), (0x2_0001, 0x414));
        assert_eq!(physics.setup_id.as_ref().unwrap().0, setup, "{name}");
    }
}

/// The texts end as in the captures.
#[tokio::test]
async fn examining_the_gems_tells_what_they_do() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    for (class, text) in [
        (
            ENLIGHTENMENT,
            "Use this gem to specialize a trained skill. It will cost you four skill credits to specialize the Summoning skill.",
        ),
        (
            FORGETFULNESS,
            "Use this gem to lower a specialized skill to trained, or a trained skill to untrained. This gem will return four skill credits when used to unspecialize or eight skill credits when used to untrain the Summoning skill. ",
        ),
        (
            LOWERS_STRENGTH,
            "Combine this gem with an attribute raising gem to transfer up to 10 points of strength to another attribute. ",
        ),
        (
            RAISES_COORDINATION,
            "Combine this gem with an attribute lowering gem to transfer up to 10 points of another attribute to your coordination. ",
        ),
        (
            STRENGTH_TO_COORDINATION,
            "Use this gem to transfer up to 10 points of your Strength into your Coordination. ",
        ),
    ] {
        let gem = test.give(class, 1).await;
        let ints = [
            (VALUE, 0),
            (BURDEN, 10),
            (PropertyInt::Bonded, 1),
            (PropertyInt::Attuned, 1),
        ];
        let mut expected = Seen::new(&ints, &[(PropertyString::Use, text)]);
        if class == STRENGTH_TO_COORDINATION {
            expected.flags = 0xB;
            let bools = appraise(&mut ari, gem).await.bool_properties.unwrap().table;
            assert_eq!(
                bools,
                [(PropertyBool::IsSellable, false)].into_iter().collect()
            );
        }
        assert_eq!(examine(&mut ari, gem).await, expected);
    }
}

/// In the captures, players combined such gems 16 times. Both ways are in ACE World.
#[tokio::test]
async fn two_gems_make_one_that_moves_points() {
    for is_lowering_first in [true, false] {
        let test = Test::new().await;
        test.is(&with_attributes(100, 40)).await;
        let lowering = test.give(LOWERS_STRENGTH, 1).await;
        let raising = test.give(RAISES_COORDINATION, 1).await;
        let mut ari = test.play().await;
        let [source, target] = match is_lowering_first {
            true => [lowering, raising],
            false => [raising, lowering],
        };
        let using = action(GameAction::InventoryUseWithTargetEvent, &[source, target]);
        ari.send(using).await;
        let told = tell_later(&mut ari).await;
        let made = "You combine the gems into an Attribute Transfer gem.";
        assert_eq!(told[..2], [Told::Burden(10), Told::Text(made.into())]);
        let [(gem, 1, 0)] = test.has().await[..] else {
            panic!("one gem");
        };
        assert!(told.contains(&Told::New(gem, test.ari, 1)));
        ask(&mut ari, gem, ConfirmationType::AlterAttribute, TRANSFER).await;
    }
}

/// The experience stays, and gives more ranks than before.
#[tokio::test]
async fn a_trained_skill_can_be_specialized() {
    let test = Test::new().await;
    test.is(&with_skills(&[(SUMMONING, TRAINED)], 10_448)).await;
    let gem = test.give(ENLIGHTENMENT, 1).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, gem, ConfirmationType::AlterSkill, SPECIALIZE).await;
    let credits = test.stats().await.available_skill_credits(1);
    let received = ari
        .send(answer(ConfirmationType::AlterSkill, number, true))
        .await;
    let done = WeenieErrorWithString::YouHaveSucceededSpecializingSkill;
    let expected = [
        Told::Credits(credits as i32 - 4),
        Told::Skill(SUMMONING, 10_448, 0),
        Told::Burden(0),
        Told::Error(done, "Summoning".into()),
        Told::Used(WeenieError::None),
        Told::Gone(gem),
    ];
    assert_eq!(told(&received), expected);
    // It was 26 ranks before.
    assert_eq!(
        skill(&received),
        (SkillAdvancementClass::Specialized, 39, 10)
    );
    let stats = test.stats().await;
    let stat = stats.skills.get(SUMMONING).unwrap();
    assert_eq!(stat.advancement, Advancement::Specialized);
    assert_eq!(stat.experience_spent, 10_448);
    assert_eq!(stats.available_skill_credits(1), credits - 4);
    assert_eq!(stats.available_experience, 1000);
    assert_eq!(test.has().await, []);
}

fn done(what: WeenieErrorWithString) -> [Told; 2] {
    [
        Told::Error(what, "Summoning".into()),
        Told::Used(WeenieError::None),
    ]
}

/// Whether the gem is still there, and nothing else about the character changed.
async fn is_unchanged(test: &Test, before: &CharacterStats, gem: u32) {
    assert!(test.is_still(before).await);
    assert_eq!(test.has().await, [(gem, 1, 0)]);
}

/// Ari, who was asked about using this gem. Returns what they were like before too.
async fn asked(
    stats: &CharacterStats,
    class: u32,
    kind: ConfirmationType,
    question: &str,
) -> (Test, Player, u32, Vec<u8>) {
    let test = Test::new().await;
    test.is(stats).await;
    let gem = test.give(class, 1).await;
    let mut ari = test.play().await;
    let number = ask(&mut ari, gem, kind.clone(), question).await;
    (test, ari, gem, answer(kind, number, true))
}

async fn asked_to_specialize() -> (Test, Player, u32, Vec<u8>, CharacterStats) {
    let stats = with_skills(&[(SUMMONING, TRAINED)], 10_448);
    let kind = ConfirmationType::AlterSkill;
    let (test, ari, gem, yes) = asked(&stats, ENLIGHTENMENT, kind, SPECIALIZE).await;
    (test, ari, gem, yes, stats)
}

/// In the captures, someone went from specialized to trained 3 times, and from trained to
/// untrained 8 times.
#[tokio::test]
async fn a_skill_can_be_lowered_twice() {
    let test = Test::new().await;
    test.is(&with_skills(&[(SUMMONING, SPECIALIZED)], 10_000))
        .await;
    let gems = [
        test.give(FORGETFULNESS, 1).await,
        test.give(FORGETFULNESS, 1).await,
        test.give(FORGETFULNESS, 1).await,
    ];
    let mut ari = test.play().await;
    let credits = test.stats().await.available_skill_credits(1) as i32;
    let kind = ConfirmationType::AlterSkill;

    let number = ask(&mut ari, gems[0], kind.clone(), UNSPECIALIZE).await;
    let received = ari.send(answer(kind.clone(), number, true)).await;
    let [what, over] = done(WeenieErrorWithString::YouHaveSucceededUnspecializingSkill);
    let expected = [
        Told::Skill(SUMMONING, 0, 0),
        Told::Unspent(11_000),
        Told::Credits(credits + 4),
        Told::Burden(20),
        what,
        over,
        Told::Gone(gems[0]),
    ];
    assert_eq!(told(&received), expected);
    assert_eq!(skill(&received), (SkillAdvancementClass::Trained, 0, 0));

    // There's no experience in it anymore, so the client hears nothing about that.
    let number = ask(&mut ari, gems[1], kind.clone(), UNTRAIN).await;
    let received = ari.send(answer(kind, number, true)).await;
    let [what, over] = done(WeenieErrorWithString::YouHaveSucceededUntrainingSkill);
    let expected = [
        Told::Skill(SUMMONING, 0, 0),
        Told::Credits(credits + 12),
        Told::Burden(10),
        what,
        over,
        Told::Gone(gems[1]),
    ];
    assert_eq!(told(&received), expected);
    assert_eq!(skill(&received), (SkillAdvancementClass::Untrained, 0, 0));

    // The captures don't show the third. It's from ACE.
    let told = tell(&mut ari, use_it(gems[2])).await;
    assert_eq!(
        told,
        done(WeenieErrorWithString::YourSkillIsAlreadyUntrained)
    );
    ari.log_off().await;
    let _ari = test.play().await;
    let stats = test.stats().await;
    assert_eq!(stats.skills.get(SUMMONING), None);
    assert_eq!(stats.available_experience, 11_000);
    assert_eq!(stats.available_skill_credits(1) as i32, credits + 12);
    assert_eq!(test.has().await, [(gems[2], 1, 0)]);
}

/// The client gets both attributes, and then the end of the use has the text. The ranks stay.
#[tokio::test]
async fn points_can_move_from_one_attribute_to_another() {
    let before = with_attributes(100, 40);
    let ranks = before.attributes[0].ranks;
    assert!(ranks > 0);
    let kind = ConfirmationType::AlterAttribute;
    let (test, mut ari, gem, yes) = asked(&before, STRENGTH_TO_COORDINATION, kind, TRANSFER).await;
    let expected = [
        Told::Attribute(AttributeId::Strength, 90, ranks, 1000),
        Told::Attribute(AttributeId::Coordination, 50, ranks, 1000),
        Told::Burden(0),
        Told::Used(WeenieError::YouHaveSucceededTransferringAttributes),
        Told::Gone(gem),
    ];
    assert_eq!(tell(&mut ari, yes).await, expected);
    let mut after = before;
    (after.attributes[0].innate, after.attributes[3].innate) = (90, 50);
    assert!(test.is_still(&after).await);
    assert_eq!(test.has().await, []);
}

/// No capture has these. The limits and the texts are ACE's.
#[tokio::test]
async fn attributes_have_limits() {
    for (points, error, text) in [
        (
            (10, 40),
            WeenieErrorWithString::AttributeTransferFromTooLow,
            "Your innate level of Strength is already as low as it can be. You may not reduce it any further.",
        ),
        (
            (60, 100),
            WeenieErrorWithString::AttributeTransferToTooHigh,
            "Your innate level of Coordination is already as high as it can be. You may not increase it any further.",
        ),
    ] {
        let test = Test::new().await;
        let before = with_attributes(points.0, points.1);
        test.is(&before).await;
        let gem = test.give(STRENGTH_TO_COORDINATION, 1).await;
        let mut ari = test.play().await;
        let told = tell(&mut ari, use_it(gem)).await;
        let expected = [
            Told::Error(error, text.into()),
            Told::Used(WeenieError::None),
        ];
        assert_eq!(told, expected);
        is_unchanged(&test, &before, gem).await;
    }
}

/// Both players in the captures who did this were only told that it's over.
#[tokio::test]
async fn a_no_changes_nothing() {
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    let number = number_of(&yes);
    let no = answer(ConfirmationType::AlterSkill, number, false);
    assert_eq!(tell(&mut ari, no).await, [Told::Used(WeenieError::None)]);
    assert_eq!(tell(&mut ari, yes).await, []);
    is_unchanged(&test, &before, gem).await;
    let kind = ConfirmationType::AlterSkill;
    assert_ne!(ask(&mut ari, gem, kind, SPECIALIZE).await, number);
}

/// The number of the question that this answers.
fn number_of(answer: &[u8]) -> u32 {
    let start = answer.len() - 8;
    u32::from_le_bytes(answer[start..start + 4].try_into().unwrap())
}

/// Not trained came 3 times in the captures, and too few credits 6 times. The limit of 70 credits is
/// ACE's.
#[tokio::test]
async fn not_every_skill_can_be_specialized() {
    use WeenieErrorWithString::*;
    let trained = (SUMMONING, TRAINED);
    let poor = |level| {
        // 44 credits are in others, and 8 in Summoning.
        let mut stats = with_skills(
            &[(34, SPECIALIZED), (31, TRAINED), (32, TRAINED), trained],
            526,
        );
        stats.level = level;
        stats
    };
    let mut full = with_skills(
        &[
            (34, SPECIALIZED),
            (14, SPECIALIZED),
            (36, SPECIALIZED),
            trained,
        ],
        526,
    );
    full.level = 275;
    let void = skills::info(43).unwrap();
    full.train_skill(void, void.training_cost, 1).unwrap();
    let (life, life_cost) = (skills::info(33).unwrap(), 12);
    full.train_skill(life, life_cost, 1).unwrap();
    // With Void Magic, 60 credits are in specialized skills, and Summoning would take 12.
    let mut too_full = serde_json::to_value(&full).unwrap();
    too_full["skills"]["43"]["advancement"] = "specialized".into();
    let too_full: CharacterStats = serde_json::from_value(too_full).unwrap();
    assert!(too_full.available_skill_credits(1) >= 4);
    for (stats, error) in [
        (too_full, TooManyCreditsInSpecializedSkills),
        (with_skills(&[], 0), YourSkillMustBeTrained),
        (
            with_skills(&[(SUMMONING, SPECIALIZED)], 0),
            YourSkillMustBeTrained,
        ),
        (poor(1), NotEnoughSkillCreditsToSpecialize),
        (poor(4), NotEnoughSkillCreditsToSpecialize),
    ] {
        let test = Test::new().await;
        test.is(&stats).await;
        let gem = test.give(ENLIGHTENMENT, 1).await;
        let mut ari = test.play().await;
        assert_eq!(tell(&mut ari, use_it(gem)).await, done(error));
        is_unchanged(&test, &stats, gem).await;
    }
    let kind = ConfirmationType::AlterSkill;
    for stats in [poor(5), full] {
        asked(&stats, ENLIGHTENMENT, kind.clone(), SPECIALIZE).await;
    }
}

/// No gem here is for such a skill, but operators can add some. Nobody can specialize Item
/// Tinkering, and everyone has Run.
#[tokio::test]
async fn a_gem_for_something_impossible_changes_nothing() {
    for (class, change) in [
        (
            ENLIGHTENMENT,
            (|it| it.altered_skill = Some(SkillId::ItemTinkering as u32)) as fn(&mut Definition),
        ),
        (FORGETFULNESS, |it| {
            it.altered_skill = Some(SkillId::Run as u32)
        }),
    ] {
        let test = Test::new().await;
        let stats = with_skills(&[(SkillId::ItemTinkering as u32, TRAINED)], 0);
        test.is(&stats).await;
        let gem = test.give(class, 1).await;
        let mut ari = test.play().await;
        *test.store.other_definitions.lock().unwrap() = Some(change);
        let failed = [Told::Used(WeenieError::YouFailToAlterSkill)];
        assert_eq!(tell(&mut ari, use_it(gem)).await, failed);
        is_unchanged(&test, &stats, gem).await;
    }
}

/// Nobody in the captures let the question run out. The time is ACE's.
#[tokio::test]
async fn no_answer_is_a_no_after_30_seconds() {
    let too_late = |number| {
        [
            Told::Text("You waited too long to answer the question!".into()),
            Told::AsksAboutNoMore(ConfirmationType::AlterSkill, number),
            Told::Used(WeenieError::None),
        ]
    };
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    let number = number_of(&yes);
    let left = ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((left - 30.0).abs() < 0.01, "{left}");
    assert_eq!(tell_later(&mut ari).await, too_late(number));
    assert_eq!(tell(&mut ari, yes).await, []);
    is_unchanged(&test, &before, gem).await;
    ask(&mut ari, gem, ConfirmationType::AlterSkill, SPECIALIZE).await;

    // The host can be late.
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    test.server.wait(29);
    test.server.wait_millis(1001);
    let number = number_of(&yes);
    assert_eq!(tell(&mut ari, yes).await, too_late(number));
    is_unchanged(&test, &before, gem).await;

    let (test, mut ari, _, yes, _) = asked_to_specialize().await;
    test.server.wait(29);
    assert_eq!(tell(&mut ari, yes).await.len(), 6);
    assert_eq!(test.has().await, []);
}

/// Nobody can get the second one for the price of the first, or change something else meanwhile.
#[tokio::test]
async fn only_one_gem_can_ask_at_a_time() {
    let (test, mut ari, _, yes, _) = asked_to_specialize().await;
    let second = test.give(FORGETFULNESS, 1).await;
    let third = test.give(STRENGTH_TO_COORDINATION, 1).await;
    for gem in [second, third] {
        let told = tell(&mut ari, use_it(gem)).await;
        assert_eq!(told, [Told::Used(WeenieError::YoureTooBusy)]);
    }
    assert_eq!(tell(&mut ari, yes.clone()).await.len(), 6);
    // The answer counts once.
    assert_eq!(tell(&mut ari, yes).await, []);
    assert_eq!(test.has().await.len(), 2);
    let stats = test.stats().await;
    assert_eq!(
        stats.skills.get(SUMMONING).unwrap().advancement,
        Advancement::Specialized
    );
}

/// The answer has to be to this question, and of its kind.
#[tokio::test]
async fn answers_to_something_else_do_not_count() {
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    let number = number_of(&yes);
    for other in [
        answer(ConfirmationType::AlterSkill, number + 1, true),
        answer(ConfirmationType::AlterAttribute, number, true),
        answer(ConfirmationType::Craft, number, true),
        answer(ConfirmationType::YesNo, number, true),
    ] {
        assert_eq!(tell(&mut ari, other).await, []);
    }
    is_unchanged(&test, &before, gem).await;
    assert_eq!(tell(&mut ari, yes).await.len(), 6);
}

const FAILED: [Told; 1] = [Told::Used(WeenieError::YouFailToAlterSkill)];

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
        let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
        failing(&test.store).store(true, Ordering::Relaxed);
        assert_eq!(tell(&mut ari, yes).await, FAILED);
        failing(&test.store).store(false, Ordering::Relaxed);
        is_unchanged(&test, &before, gem).await;
        let kind = ConfirmationType::AlterSkill;
        let number = ask(&mut ari, gem, kind.clone(), SPECIALIZE).await;
        assert_eq!(tell(&mut ari, answer(kind, number, true)).await.len(), 6);
    }
    let before = with_attributes(100, 40);
    let kind = ConfirmationType::AlterAttribute;
    let (test, mut ari, gem, yes) = asked(&before, STRENGTH_TO_COORDINATION, kind, TRANSFER).await;
    test.store.failing_hand_ins.store(true, Ordering::Relaxed);
    let failed = [Told::Used(WeenieError::YouHaveFailedToAlterAttributes)];
    assert_eq!(tell(&mut ari, yes).await, failed);
    is_unchanged(&test, &before, gem).await;
}

/// The credits can go into another skill, or an operator can change the character.
#[tokio::test]
async fn everything_is_checked_again_after_the_answer() {
    // 6 credits are left, and 2 after this.
    let leadership = skills::info(35).unwrap();
    let void = [
        (34, SPECIALIZED),
        (47, TRAINED),
        (SUMMONING, TRAINED),
        (52, TRAINED),
        (49, TRAINED),
    ];
    let mut stats = with_skills(&void, 526);
    (stats.level, stats.total_experience) = (1, 0);
    let kind = ConfirmationType::AlterSkill;
    let (test, mut ari, gem, yes) = asked(&stats, ENLIGHTENMENT, kind, SPECIALIZE).await;
    let numbers = [leadership.id, leadership.training_cost];
    ari.send(action(
        GameAction::TrainTrainSkillAdvancementClass,
        &numbers,
    ))
    .await;
    let before = test.stats().await;
    assert!(before.skills.get(leadership.id).is_some());
    let refused = done(WeenieErrorWithString::NotEnoughSkillCreditsToSpecialize);
    assert_eq!(tell(&mut ari, yes).await, refused);
    is_unchanged(&test, &before, gem).await;

    // The player agreed to unspecialize it, not to lose it.
    let stats = with_skills(&[(SUMMONING, SPECIALIZED)], 1000);
    let kind = ConfirmationType::AlterSkill;
    let (test, mut ari, gem, yes) = asked(&stats, FORGETFULNESS, kind, UNSPECIALIZE).await;
    let trained = with_skills(&[(SUMMONING, TRAINED)], 1000);
    test.is(&trained).await;
    assert_eq!(tell(&mut ari, yes).await, FAILED);
    is_unchanged(&test, &trained, gem).await;

    // More experience in it comes back too.
    let stats = with_skills(&[(SUMMONING, TRAINED)], 1000);
    let kind = ConfirmationType::AlterSkill;
    let (test, mut ari, _, yes) = asked(&stats, FORGETFULNESS, kind, UNTRAIN).await;
    let numbers = [SUMMONING, 700];
    ari.send(action(GameAction::TrainTrainSkill, &numbers))
        .await;
    assert_eq!(test.stats().await.available_experience, 300);
    let told = tell(&mut ari, yes).await;
    assert_eq!(told[1], Told::Unspent(2000));
    assert_eq!(test.stats().await.available_experience, 2000);
}

/// The character gets experience from elsewhere at any point of the change, such as from a vassal.
/// Then all of it is there, whether the change worked or not.
#[tokio::test]
async fn nothing_else_that_changes_meanwhile_is_lost() {
    let mut outcomes = [0, 0];
    for uses in 0..20 {
        let stats = with_skills(&[(SUMMONING, TRAINED)], 5000);
        let kind = ConfirmationType::AlterSkill;
        let (test, mut ari, gem, yes) = asked(&stats, FORGETFULNESS, kind, UNTRAIN).await;
        let Ok(rest) = test.store.pause_after(uses, ari.send(yes)) else {
            break;
        };
        let mut more = test.stats().await;
        more.available_experience += 70;
        test.is(&more).await;
        let told = told(&rest.await);
        let after = test.stats().await;
        // Whoever changed the stats last did so on top of the other.
        if told == FAILED {
            outcomes[0] += 1;
            is_unchanged(&test, &more, gem).await;
        } else {
            outcomes[1] += 1;
            assert_eq!(after.skills.get(SUMMONING), None, "{uses}");
            assert_eq!(after.available_experience, 6070, "{uses}");
            assert_eq!(test.has().await, []);
        }
    }
    let [failed, worked] = outcomes;
    assert!(failed > 0 && worked > 0, "{outcomes:?}");
}

#[tokio::test]
async fn a_gem_that_is_gone_changes_nothing() {
    let (test, mut ari, _, yes, before) = asked_to_specialize().await;
    test.fill(&[]).await;
    assert_eq!(tell(&mut ari, yes).await, FAILED);
    assert!(test.is_still(&before).await);
}

/// These gems are attuned, but operators can have others.
#[tokio::test]
async fn a_gem_in_a_trade_changes_nothing() {
    let refused = [Told::Used(WeenieError::TradeItemBeingTraded)];
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    *test.store.other_definitions.lock().unwrap() = Some(|it| it.attuned = None);
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let open = |with| action(GameAction::TradeOpenTradeNegotiations, &[with]);
    bob.send(open(test.ari)).await;
    ari.pushed();
    let offered = tell(&mut ari, action(GameAction::TradeAddToTrade, &[gem, 0])).await;
    assert_eq!(offered, [Told::Offers(gem)]);
    assert_eq!(tell(&mut ari, yes).await, refused);
    assert_eq!(tell(&mut ari, use_it(gem)).await, refused);
    is_unchanged(&test, &before, gem).await;
}

/// As in ACE. No capture shows it.
#[tokio::test]
async fn olthoi_can_not_use_such_gems() {
    let test = Test::new().await;
    test.store.inner.set_look_tables(looks::tables()).unwrap();
    let olthoi = looks::Choice {
        heritage: HeritageGroup::Olthoi as u32,
        ..looks::CHOICE
    };
    let me = looks::create(&test.server, "Novice", olthoi).await;
    let gem = test.give_to("Novice", FORGETFULNESS, 1).await;
    let mut novice = test.server.enter("Novice", me).await;
    let refused = [
        Told::Status("Olthoi can't interact with that!".into()),
        Told::Used(WeenieError::None),
    ];
    assert_eq!(tell(&mut novice, use_it(gem)).await, refused);
}

/// Neither the gem nor the skill changes for someone who isn't there.
#[tokio::test]
async fn whoever_leaves_during_the_question_changes_nothing() {
    let (test, mut ari, _, yes, before) = asked_to_specialize().await;
    ari.start_log_off().await;
    ari.send(yes).await;
    assert!(test.is_still(&before).await, "it's on its way out");

    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    ari.log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(tell(&mut ari, yes.clone()).await, []);
    ari.enter(test.ari).await;
    assert_eq!(tell(&mut ari, yes).await, []);
    is_unchanged(&test, &before, gem).await;
    ask(&mut ari, gem, ConfirmationType::AlterSkill, SPECIALIZE).await;

    // Another connection plays the character now.
    let (test, mut ari, gem, yes, before) = asked_to_specialize().await;
    let mut second = test.play().await;
    ari.send(yes).await;
    is_unchanged(&test, &before, gem).await;
    ask(&mut second, gem, ConfirmationType::AlterSkill, SPECIALIZE).await;
}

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

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

/// Dying ends it, as it ends everything else that a character does.
#[tokio::test]
async fn whoever_dies_during_the_question_changes_nothing() {
    let test = Test::with_store(MemoryStore::new().with_monsters(vec![killer()])).await;
    test.is(&with_skills(&[(SUMMONING, TRAINED)], 10_448)).await;
    let gem = test.give(ENLIGHTENMENT, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.send(stand_at(1, SPAWN)).await;
    let kind = ConfirmationType::AlterSkill;
    let mut ends = Vec::new();
    let mut yes = Vec::new();
    for second in 0..100 {
        // It has to be open when the drudge hits.
        if second % 25 == 0 {
            let number = ask(&mut ari, gem, kind.clone(), SPECIALIZE).await;
            yes = answer(kind.clone(), number, true);
        }
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        let mut received = ari.pushed();
        if ari.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(ari.woken().await);
        }
        ends = events(&received, GameEvent::ItemUseDone as u32);
        if !ends.is_empty() {
            break;
        }
        if second % 25 == 24 {
            let no = answer(kind.clone(), number_of(&yes), false);
            ari.send(no).await;
        }
    }
    let reasons = ends.iter().map(|it| read::<ItemUseDone>(it).failure_type);
    assert_eq!(reasons.collect::<Vec<_>>(), [WeenieError::ActionCancelled]);
    ari.send(yes).await;
    let stats = test.stats().await;
    let stat = stats.skills.get(SUMMONING).unwrap();
    assert_eq!(stat.advancement, Advancement::Trained);
    assert!(test.has().await.contains(&(gem, 1, 0)), "it's bonded");
}

const RENEGADE: u32 = 27453;

/// In the captures, someone with arrows that need a Fletching of 375 moved 60 points one by one,
/// until the next gem would have left them with 373. That was refused twice, after the yes, and
/// worked without the arrows. Three others wore something that needs a skill, and had more than
/// enough of it.
///
/// The Renegade Hauberk needs a strength of 200.
#[tokio::test]
async fn worn_items_have_to_fit_after_the_change() {
    let test = Test::new().await;
    let mut stats = with_attributes(100, 40);
    stats.available_experience = u64::from(u32::MAX);
    while stats.attributes[0].base() < 210 {
        stats.train_attribute(0, 100_000).unwrap();
    }
    let ranks = stats.attributes[0].ranks;
    stats.attributes[0].innate = 210 - ranks;
    test.is(&stats).await;
    let mut gems = Vec::new();
    for _ in 0..2 {
        gems.push(test.give(STRENGTH_TO_COORDINATION, 1).await);
    }
    let hauberk = test.give(RENEGADE, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(hauberk, HAUBERK_SLOTS)).await;
    let kind = ConfirmationType::AlterAttribute;
    let mut change = async |gem| {
        let number = ask(&mut ari, gem, kind.clone(), TRANSFER).await;
        tell(&mut ari, answer(kind.clone(), number, true)).await
    };
    let worked = Told::Used(WeenieError::YouHaveSucceededTransferringAttributes);
    assert!(change(gems[0]).await.contains(&worked));
    let before = test.stats().await;
    assert_eq!(before.attributes[0].base(), 200);
    let is = |index: usize, id| {
        let it = &before.attributes[index];
        Told::Attribute(id, it.innate, it.ranks, it.experience_spent)
    };
    let refused = [
        is(0, AttributeId::Strength),
        is(3, AttributeId::Coordination),
        Told::Used(WeenieError::CannotTransferAttributesWhileWieldingItem),
    ];
    for _ in 0..2 {
        assert_eq!(change(gems[1]).await, refused);
        assert!(test.is_still(&before).await);
    }
    ari.send(put(hauberk, test.ari, 0)).await;
    let number = ask(&mut ari, gems[1], kind.clone(), TRANSFER).await;
    let told = tell(&mut ari, answer(kind, number, true)).await;
    assert!(told.contains(&worked), "{told:?}");
}

/// No capture shows this for skills. ACE refuses it for everything worn that needs the skill,
/// whatever is left of that.
#[tokio::test]
async fn worn_items_have_to_fit_after_lowering_a_skill() {
    // 10,000 is 25 ranks, a third of endurance and self is 20, and specializing adds 10.
    for (requirement, is_refused) in [
        ("1 54 20", false),
        ("1 54 21", true),
        ("2 54 21", true),
        ("2 34 21", false),
        ("1 54 1000", false), // It was so before.
    ] {
        let test = Test::new().await;
        let mut stats = with_skills(&[(SUMMONING, TRAINED)], 10_000);
        (stats.attributes[1].innate, stats.attributes[5].innate) = (30, 30);
        test.is(&stats).await;
        let gem = test.give(FORGETFULNESS, 1).await;
        let cap = test.give(CAP, 1).await;
        let mut ari = test.play().await;
        let worn = tell(&mut ari, wear(cap, EquipMask::HEAD)).await;
        assert!(worn.contains(&Told::Wears(cap, EquipMask::HEAD.bits())));
        let change: fn(&mut Definition) = match requirement {
            "1 54 20" => |it| need(it, "1 54 20"),
            "1 54 21" => |it| need(it, "1 54 21"),
            "2 54 21" => |it| need(it, "2 54 21"),
            "2 34 21" => |it| need(it, "2 34 21"),
            _ => |it| need(it, "1 54 1000"),
        };
        *test.store.other_definitions.lock().unwrap() = Some(change);
        let kind = ConfirmationType::AlterSkill;
        let number = ask(&mut ari, gem, kind.clone(), UNTRAIN).await;
        let before = test.stats().await;
        let told = tell(&mut ari, answer(kind, number, true)).await;
        if is_refused {
            let error = WeenieErrorWithString::CannotLowerSkillWhileWieldingItem;
            assert_eq!(told, done(error), "{requirement}");
            assert!(test.is_still(&before).await);
            assert_eq!(test.has().await.len(), 2);
        } else {
            assert_eq!(told.len(), 7, "{requirement}");
        }
    }
}

fn need(definition: &mut Definition, requirement: &str) {
    if definition.class == CAP {
        definition.requirements = Some(requirement.into());
    }
}

/// No gem here moves points of Endurance yet, but operators can add some. In the captures, what
/// was too much was gone with the next regeneration, and here it is at once.
#[tokio::test]
async fn nobody_keeps_more_health_than_they_can_have() {
    let test = Test::new().await;
    let mut stats = with_attributes(40, 40);
    stats.attributes[1].innate = 60;
    let max = [0, 1, 2].map(|index| stats.max_vital(index));
    stats.set_vitals(max);
    test.is(&stats).await;
    let gem = test.give(STRENGTH_TO_COORDINATION, 1).await;
    *test.store.other_definitions.lock().unwrap() = Some(|it| {
        if it.class == STRENGTH_TO_COORDINATION {
            it.lowers_attribute = Some(AttributeId::Endurance as u32);
        }
    });
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.pushed();
    let kind = ConfirmationType::AlterAttribute;
    let question = "This action will transfer 10 points from your Endurance to your Coordination.";
    let number = ask(&mut ari, gem, kind.clone(), question).await;
    let mut told_all = tell(&mut ari, answer(kind, number, true)).await;
    told_all.extend(told(&ari.pushed()));
    for lower in [
        Told::Vital(CurVitalId::CurrentHealth, max[0] - 5),
        Told::Vital(CurVitalId::CurrentStamina, max[1] - 10),
    ] {
        assert!(told_all.contains(&lower), "{told_all:?}");
    }
    let is_mana = |it: &Told| matches!(it, Told::Vital(CurVitalId::CurrentMana, _));
    assert!(!told_all.iter().any(is_mana));
    ari.log_off().await;
    let played = test
        .store
        .inner
        .save_played(test.ari, Played::default())
        .await
        .unwrap();
    assert_eq!(played.vitals, Some([max[0] - 5, max[1] - 10, max[2]]));
}

const ESSENCE: u32 = 48886;

/// Nothing of this is new: a golem is there until its time is over, and an essence asks for the
/// skill each time, also to send a golem away. No capture shows it.
#[tokio::test]
async fn a_golem_stays_when_its_owner_unlearns_summoning() {
    let store = MemoryStore::new().with_monsters(monsters::pets());
    let test = Test::with_store(store).await;
    // 30 of attributes, and 25 ranks: enough for the 50 that the essence needs.
    let mut stats = with_skills(&[(SUMMONING, TRAINED)], 10_000);
    (stats.attributes[1].innate, stats.attributes[5].innate) = (45, 45);
    test.is(&stats).await;
    let essence = test.give(ESSENCE, 1).await;
    let gem = test.give(FORGETFULNESS, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    ari.pushed();
    let received = ari.send(use_it(essence)).await;
    let golem = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let golem = golem.map(|(_, payload)| read::<ItemCreateObject>(payload).object_id.0);
    let [golem] = golem.collect::<Vec<_>>()[..] else {
        panic!("one golem");
    };

    let kind = ConfirmationType::AlterSkill;
    let number = ask(&mut ari, gem, kind.clone(), UNTRAIN).await;
    let told = tell(&mut ari, answer(kind, number, true)).await;
    assert!(!told.contains(&Told::Vanishes(golem)));
    let untrained = "You must have Summoning trained to use that item's magic";
    let refused = [
        Told::Status(untrained.into()),
        Told::Used(WeenieError::None),
    ];
    assert_eq!(tell(&mut ari, use_it(essence)).await, refused);
    test.server.wait(39);
    test.server.world.expire(test.server.now());
    assert!(!is_gone(&ari.pushed(), golem));
    test.server.wait(7);
    test.server.world.expire(test.server.now());
    assert!(is_gone(&ari.pushed(), golem));
    assert_eq!(tell(&mut ari, use_it(essence)).await, refused);

    // Trained again, it has no ranks.
    ari.send(action(
        GameAction::TrainTrainSkillAdvancementClass,
        &[SUMMONING, 8],
    ))
    .await;
    let too_low = WeenieErrorWithString::YourIsTooLowToUseItemMagic;
    assert_eq!(tell(&mut ari, use_it(essence)).await, done(too_low));
}

fn is_gone(received: &[Received], id: u32) -> bool {
    let mut gone = received
        .iter()
        .filter(|(opcode, _)| *opcode == DELETE_OBJECT);
    gone.any(|(_, payload)| read::<ItemDeleteObject>(payload).object_id.0 == id)
}

/// All of it comes back each time, and none of it twice.
#[tokio::test]
async fn nothing_is_lost_or_doubled_by_changing_again_and_again() {
    let test = Test::new().await;
    let first = with_skills(&[(SUMMONING, TRAINED)], 5000);
    test.is(&first).await;
    let mut ari = test.play().await;
    let kind = ConfirmationType::AlterSkill;
    let whole = first.available_experience + 5000;
    let credits = first.available_skill_credits(1);
    for round in 0..5 {
        for (class, question, credits, is_back) in [
            (ENLIGHTENMENT, SPECIALIZE, credits - 4, false),
            (FORGETFULNESS, UNSPECIALIZE, credits, true),
            (FORGETFULNESS, UNTRAIN, credits + 8, true),
        ] {
            test.server.wait(1);
            let gem = test.give(class, 1).await;
            let number = ask(&mut ari, gem, kind.clone(), question).await;
            ari.send(answer(kind.clone(), number, true)).await;
            let stats = test.stats().await;
            assert_eq!(stats.available_skill_credits(1), credits, "{round}");
            let spent = if is_back { 0 } else { 5000 };
            assert_eq!(stats.available_experience, whole - spent, "{round}");
            assert_eq!(stats.total_experience, first.total_experience);
        }
        ari.send(action(GameAction::TrainTrainSkill, &[SUMMONING, 5000]))
            .await;
        let untrained = test.stats().await;
        assert_eq!(untrained.available_experience, whole, "it isn't trained");
        ari.send(action(
            GameAction::TrainTrainSkillAdvancementClass,
            &[SUMMONING, 8],
        ))
        .await;
        ari.send(action(GameAction::TrainTrainSkill, &[SUMMONING, 5000]))
            .await;
        // The client asks for a few more than that each second.
        test.server.wait(2);
        assert!(test.is_still(&first).await, "{round}");
    }
    assert_eq!(test.has().await, []);
}

/// Characters from before there were skills or attributes to choose have all credits, and an innate
/// 10 in each. This one is at level 2, with 53 credits.
#[tokio::test]
async fn old_characters_can_change_too() {
    let test = Test::new().await;
    let stored = serde_json::to_value(CharacterStats::new()).unwrap();
    let mut old = stored.clone();
    old.as_object_mut().unwrap().remove("skills").unwrap();
    let old: CharacterStats = serde_json::from_value(old).unwrap();
    test.is(&old).await;
    let gems = [
        test.give(ENLIGHTENMENT, 1).await,
        test.give(FORGETFULNESS, 1).await,
        test.give(STRENGTH_TO_COORDINATION, 1).await,
    ];
    let mut ari = test.play().await;
    let told = tell(&mut ari, use_it(gems[0])).await;
    assert_eq!(told, done(WeenieErrorWithString::YourSkillMustBeTrained));
    let told = tell(&mut ari, use_it(gems[2])).await;
    assert!(matches!(
        told[0],
        Told::Error(WeenieErrorWithString::AttributeTransferFromTooLow, _)
    ));

    ari.send(action(
        GameAction::TrainTrainSkillAdvancementClass,
        &[SUMMONING, 8],
    ))
    .await;
    let kind = ConfirmationType::AlterSkill;
    for (gem, question, credits) in [(gems[0], SPECIALIZE, 41), (gems[1], UNSPECIALIZE, 45)] {
        let number = ask(&mut ari, gem, kind.clone(), question).await;
        ari.send(answer(kind.clone(), number, true)).await;
        assert_eq!(test.stats().await.available_skill_credits(1), credits);
    }
}
