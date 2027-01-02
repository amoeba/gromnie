//! Integration tests for the experience that using a skill gives.
//!
//! The amounts and the order of the messages are those of retail captures from January
//! 2017, for heals, crafts and tinkering.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, MaterialType, S2CMessage, SkillId, Sound};
use asheron_rs::messages::s2c::QualitiesPrivateUpdateSkill;
use common::allegiance::sworn;
use common::fellows::found_fellowship;
use common::items::*;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::skills;
use gromnie_server_core::store::{Played, Store};

const STEEL_BAG: u32 = 20993;
const GIRTH: u32 = 415;
const KIT: u32 = 628;
const TINKERING: u32 = SkillId::ArmorTinkering as u32;
const HEALING: u32 = SkillId::Healing as u32;

/// A full bag of steel with an average workmanship of 5
fn bag() -> NewItem {
    let values = Values {
        value: Some(5000),
        material: Some(MaterialType::Steel as u32),
        workmanship: Some(5),
        items: Some(1),
        ..Values::default()
    };
    special(STEEL_BAG, values)
}

fn girth(workmanship: u32, tinkers: u32) -> NewItem {
    let values = Values {
        armor: Some(130),
        workmanship: Some(workmanship),
        tinkers: (tinkers > 0).then_some(tinkers),
        ..Values::default()
    };
    special(GIRTH, values)
}

/// Stats of someone who trained these skills, with this in all attributes
fn trained(attributes: u32, trained: &[u32]) -> CharacterStats {
    let mut stats = CharacterStats::new();
    for attribute in &mut stats.attributes {
        attribute.innate = attributes;
    }
    // Enough credits for all of them
    stats.gain_experience(10_000_000);
    for id in trained {
        let skill = skills::info(*id).unwrap();
        let price = skill.training_cost;
        stats.train_skill(skill, price, 1).unwrap();
    }
    stats
}

/// Use one on the other, and wait until that's done. Returns what comes then.
async fn use_on(player: &mut Player, source: u32, target: u32) -> Vec<Told> {
    let request = action(GameAction::InventoryUseWithTargetEvent, &[source, target]);
    player.send(request).await;
    told_about_use(&player.wake().await)
}

/// All but vitals, which aren't about items.
fn told_about_use(received: &[Received]) -> Vec<Told> {
    let vital = S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
    let uses = S2CMessage::QualitiesUpdateInt as u32;
    let rest = received.iter().filter(|it| it.0 != vital && it.0 != uses);
    told(&rest.cloned().collect::<Vec<_>>())
}

/// Only what's about experience.
fn gained(told: &[Told]) -> Vec<Told> {
    let is = |it: &&Told| {
        matches!(
            it,
            Told::Experience(_) | Told::Unspent(_) | Told::Skill(..) | Told::Advanced(_)
        )
    };
    told.iter().filter(is).cloned().collect()
}

impl Test {
    async fn stats(&self) -> CharacterStats {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap()
    }
}

#[tokio::test]
async fn tinkering_gives_as_much_as_it_was_hard() {
    let test = Test::new().await;
    let stats = trained(1000, &[TINKERING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let trinket = NewItem::new(TRINKET, 1);
    let ids = test.fill(&[bag(), girth(7, 0), bag(), trinket]).await;
    let mut ari = test.play().await;
    // Its spell doesn't give more for this, as in the captures.
    ari.send(wear(ids[3], TRINKET_SLOT)).await;
    let before = test.stats().await;
    let (total, unspent) = (
        before.total_experience as i64,
        before.available_experience as i64,
    );

    // That difficulty is from a capture. A tenth more is for the player to spend.
    let told = use_on(&mut ari, ids[0], ids[1]).await;
    assert_eq!(
        told[1..6],
        [
            Told::Experience(total + 198),
            Told::Unspent(unspent + 18),
            Told::Skill(TINKERING, 180, 180),
            Told::Hears(test.ari, Sound::RaiseTrait),
            Told::Advanced("Your base Armor Tinkering skill is now 1002!".into()),
        ],
        "after the burden"
    );
    assert!(matches!(told[6], Told::TinkeredBy(..)), "{told:?}");

    // The next is harder, so it counts at once.
    let told = use_on(&mut ari, ids[2], ids[1]).await;
    assert_eq!(
        gained(&told)[..3],
        [
            Told::Experience(total + 198 + 218),
            Told::Unspent(unspent + 18 + 20),
            Told::Skill(TINKERING, 180 + 198, 198),
        ]
    );
    let stats = test.stats().await;
    assert_eq!(stats.total_experience as i64, total + 198 + 218);
}

#[tokio::test]
async fn failing_gives_nothing() {
    let test = Test::new().await;
    let stats = trained(10, &[TINKERING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test.fill(&[bag(), girth(9, 9)]).await;
    let mut ari = test.play().await;
    let before = test.stats().await;
    let told = use_on(&mut ari, ids[0], ids[1]).await;
    assert!(told.contains(&Told::Gone(ids[1])), "{told:?}");
    assert_eq!(gained(&told), []);
    assert_eq!(test.stats().await, before);
}

#[tokio::test]
async fn the_same_again_counts_only_after_a_while() {
    let test = Test::new().await;
    let stats = trained(1000, &[COOKING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test
        .fill(&[NewItem::new(DOUGH, 5), NewItem::new(APPLE, 5)])
        .await;
    let mut ari = test.play().await;
    let mut spent = Vec::new();
    for pause in [0, 30, 600, 60, 900] {
        test.server.wait(pause);
        let told = use_on(&mut ari, ids[0], ids[1]).await;
        spent.push(told.iter().find_map(|it| match it {
            Told::Skill(COOKING, spent, 20) => Some(*spent),
            _ => None,
        }));
    }
    // 631 s after the first, as the second didn't count: 20 * 511 / 780, and a bit for
    // the claps
    assert_eq!(spent, [Some(20), None, Some(33), None, Some(53)]);
}

#[tokio::test]
async fn healing_gives_twice_the_missing_health() {
    let test = Test::new().await;
    let mut stats = trained(10, &[HEALING]);
    // Coordination and focus
    for attribute in &mut stats.attributes[3..5] {
        attribute.innate = 4000;
    }
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let played = Played {
        vitals: Some([3, 60, 60]),
        ..Played::default()
    };
    test.store
        .inner
        .save_played(test.ari, played)
        .await
        .unwrap();
    let kit = test.give(KIT, 1).await;
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    let before = test.stats().await;
    let told = use_on(&mut ari, kit, test.ari).await;
    let difficulty = 2 * (stats.max_vital(0) - 3);
    let extra = i64::from(difficulty + 5) / 10;
    let total = before.total_experience as i64 + i64::from(difficulty) + extra;
    assert_eq!(
        told[..3],
        [
            Told::Experience(total),
            Told::Unspent(before.available_experience as i64 + extra),
            Told::Skill(HEALING, difficulty, difficulty),
        ]
    );
    let text = |it: &Told| matches!(it, Told::Text(text) if text.contains("heal yourself"));
    assert!(told[3..].iter().any(text), "{told:?}");
}

#[tokio::test]
async fn failed_heals_give_nothing() {
    let test = Test::new().await;
    let mut stats = trained(10, &[HEALING]);
    // Endurance, which counts for health
    stats.attributes[1].innate = 8000;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let kit = test.give(KIT, 1).await;
    let played = Played {
        vitals: Some([3, 60, 60]),
        ..Played::default()
    };
    test.store
        .inner
        .save_played(test.ari, played)
        .await
        .unwrap();
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    let before = test.stats().await;
    let told = use_on(&mut ari, kit, test.ari).await;
    let fails = |it: &Told| matches!(it, Told::Text(text) if text.starts_with("You fail to heal"));
    assert!(told.iter().any(fails), "{told:?}");
    assert_eq!(gained(&told), []);
    assert_eq!(test.stats().await, before);
}

/// Clients are told how many seconds ago it was, at login and when someone raises the skill
/// by hand. That doesn't count as a use.
#[tokio::test]
async fn the_last_use_is_remembered_after_logging_off() {
    let test = Test::new().await;
    let stats = trained(1000, &[COOKING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let items = [NewItem::new(DOUGH, 5), NewItem::new(APPLE, 5)];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    let told = use_on(&mut ari, ids[0], ids[1]).await;
    assert!(told.contains(&Told::Skill(COOKING, 20, 20)), "{told:?}");
    ari.log_off().await;
    drop(ari);

    // Logging off takes 5 more.
    test.server.wait(500);
    let mut ari = test.play().await;
    let raise = action(GameAction::TrainTrainSkill, &[COOKING, 1000]);
    let received = ari.send(raise).await;
    let update = S2CMessage::QualitiesPrivateUpdateSkill as u32;
    let update = received.iter().find(|it| it.0 == update).unwrap();
    let skill = read::<QualitiesPrivateUpdateSkill>(&update.1).value;
    assert_eq!(skill.experience_spent, 1020);
    assert_eq!(skill.resistance_of_last_check, 20);
    assert_eq!(skill.last_used_time.round(), 505.0);

    // 506 seconds since the use: 20 * 386 / 780
    let told = use_on(&mut ari, ids[0], ids[1]).await;
    assert!(told.contains(&Told::Skill(COOKING, 1030, 20)), "{told:?}");
}

/// In the captures, fellows only shared the tenth, and nobody else got any of the rest.
#[tokio::test]
async fn fellows_share_only_the_tenth() {
    for (shares, own, others) in [(true, 14, 14), (false, 18, 0)] {
        let test = Test::new().await;
        let stats = trained(1000, &[TINKERING]);
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let ids = test.fill(&[bag(), girth(7, 0)]).await;
        let bo_id = test.server.add("bob", "Bo").await;
        // Those with the same level share evenly.
        test.store.inner.save_stats(bo_id, &stats).await.unwrap();
        let mut bo = test.server.enter("bob", bo_id).await;
        let mut ari = test.play().await;
        bo.pushed();
        found_fellowship(&mut ari, &mut bo, bo_id, shares).await;
        let total = async |id| {
            let stats = test.store.inner.get_stats(id).await.unwrap();
            stats.unwrap().total_experience
        };
        let before = [total(test.ari).await, total(bo_id).await];
        use_on(&mut ari, ids[0], ids[1]).await;
        bo.wake().await;
        let after = [total(test.ari).await, total(bo_id).await];
        assert_eq!(after, [before[0] + 180 + own, before[1] + others]);
        // None of it is for their cloaks, as in the captures for one's own. For fellows, it's from
        // ACE.
        for id in [test.ari, bo_id] {
            let stats = test.store.inner.get_stats(id).await.unwrap();
            assert_eq!(stats.unwrap().item_experience, 0);
        }
    }
}

/// A patron gets some of all experience from using skills. Both have 5 ranks in Loyalty, and
/// Bo has no Leadership.
#[tokio::test]
async fn patrons_get_some_of_it() {
    let test = Test::new().await;
    let stats = trained(1000, &[TINKERING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let ids = test.fill(&[bag(), girth(7, 0)]).await;
    let bo_id = test.server.add("bob", "Bo").await;
    test.store.inner.save_stats(bo_id, &stats).await.unwrap();
    let mut bo = test.server.enter("bob", bo_id).await;
    let mut ari = test.play().await;
    bo.pushed();
    sworn(&mut ari, &mut bo, bo_id).await;
    use_on(&mut ari, ids[0], ids[1]).await;
    bo.wake().await;
    let after = test.store.inner.get_stats(bo_id).await.unwrap().unwrap();
    assert_eq!(
        test.stats().await.total_experience,
        stats.total_experience + 198
    );
    assert_eq!(after.total_experience, stats.total_experience + 50);
}

#[tokio::test]
async fn items_change_even_if_the_experience_cannot_be_stored() {
    let test = Test::new().await;
    let stats = trained(1000, &[COOKING]);
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let items = [NewItem::new(FLOUR, 1), NewItem::new(WATER, 1)];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    test.store.failing_stats.store(true, Ordering::Relaxed);
    let told = use_on(&mut ari, ids[0], ids[1]).await;
    assert!(told.contains(&Told::Text("You make dough.".into())));
    assert_eq!(gained(&told), []);
}
