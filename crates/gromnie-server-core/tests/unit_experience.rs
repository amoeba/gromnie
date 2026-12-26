//! Unit tests for the experience/training mechanics in `experience.rs`.
//! These exercise the public game-domain API directly — the flow tests
//! cover observable behavior, these cover the pure mechanics.

use gromnie_server_core::experience::{
    CharacterStats, INNATE_ATTRIBUTE_POINTS, INNATE_VITAL_POINTS, MAX_LEVEL, WELCOME_EXPERIENCE,
    level_for,
};
use gromnie_server_core::skills::RaiseError;

#[test]
fn level_for_zero_experience_is_level_one() {
    assert_eq!(level_for(0), 1);
    assert_eq!(level_for(999), 1);
    assert_eq!(level_for(1000), 2);
    assert_eq!(level_for(1999), 2);
    // Level 3 needs 1000 + 2000 = 3000 total.
    assert_eq!(level_for(3000), 3);
}

#[test]
fn level_for_caps_at_max_level() {
    // 1..100 requires 1000 * (1 + 2 + ... + 99) = 1000 * 4950.
    let max_total = 1000 * 4950;
    assert_eq!(level_for(max_total), MAX_LEVEL);
    assert_eq!(level_for(max_total + 1_000_000), MAX_LEVEL);
}

#[test]
fn new_character_starts_at_level_one_with_innate_values() {
    let stats = CharacterStats::new();
    assert_eq!(stats.level, 1);
    assert_eq!(stats.total_experience, 0);
    assert_eq!(stats.available_experience, 0);
    for attr in &stats.attributes {
        assert_eq!(attr.innate, INNATE_ATTRIBUTE_POINTS);
        assert_eq!(attr.ranks, 0);
        assert_eq!(attr.experience_spent, 0);
    }
    for vital in &stats.vitals {
        assert_eq!(vital.innate, INNATE_VITAL_POINTS);
        assert_eq!(vital.current, INNATE_VITAL_POINTS);
        assert_eq!(vital.ranks, 0);
        assert_eq!(vital.experience_spent, 0);
    }
}

#[test]
fn gain_experience_accumulates_total_and_available() {
    let mut stats = CharacterStats::new();
    let leveled = stats.gain_experience(WELCOME_EXPERIENCE);
    assert!(leveled, "1000 experience levels the character to 2");
    assert_eq!(stats.total_experience, WELCOME_EXPERIENCE);
    assert_eq!(stats.available_experience, WELCOME_EXPERIENCE);
    assert_eq!(stats.level, 2);
}

#[test]
fn gain_experience_does_not_level_when_below_threshold() {
    let mut stats = CharacterStats::new();
    assert!(!stats.gain_experience(999));
    assert_eq!(stats.level, 1);
    assert_eq!(stats.available_experience, 999);
}

fn with_experience(experience: u64) -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.gain_experience(experience);
    stats
}

/// Ranks and the experience for them, as retail servers sent them in January
/// 2017.
#[test]
fn ranks_take_as_much_experience_as_in_retail() {
    let most = 4_019_438_644;
    for (rank, spent) in [
        (1, 110),
        (11, 4459),
        (41, 67_975),
        (42, 72_295),
        (190, most),
    ] {
        let mut stats = with_experience(u64::from(spent));
        assert_eq!(stats.train_attribute(0, spent - 1), Ok(rank - 1));
        assert_eq!(stats.train_attribute(0, 1), Ok(1));
        assert_eq!(stats.attributes[0].ranks, rank);
        assert_eq!(stats.attributes[0].experience_spent, spent);
        assert_eq!(stats.available_experience, 0);
    }
    for (rank, spent) in [(1, 73), (10, 2472), (13, 4015), (196, 4_285_430_197)] {
        let mut stats = with_experience(u64::from(spent));
        assert_eq!(stats.train_vital(2, spent - 1), Ok(rank - 1));
        assert_eq!(stats.train_vital(2, 1), Ok(1));
        assert_eq!(stats.vitals[2].ranks, rank);
        assert_eq!(stats.available_experience, 0);
    }
}

#[test]
fn nothing_can_be_raised_past_the_last_rank() {
    let mut stats = with_experience(u64::MAX / 2);
    let before = stats.clone();
    assert_eq!(stats.train_attribute(0, u32::MAX), Err(RaiseError::TooMuch));
    assert_eq!(stats.train_vital(0, u32::MAX), Err(RaiseError::TooMuch));
    assert_eq!(stats, before);
    assert_eq!(stats.train_attribute(0, 4_019_438_644), Ok(190));
    assert_eq!(stats.train_vital(0, 4_285_430_197), Ok(196));
    let before = stats.clone();
    assert_eq!(stats.train_attribute(0, 1), Err(RaiseError::TooMuch));
    assert_eq!(stats.train_vital(0, 1), Err(RaiseError::TooMuch));
    assert_eq!(stats, before);
}

#[test]
fn it_is_all_or_nothing() {
    let mut stats = with_experience(109);
    let before = stats.clone();
    let result = stats.train_attribute(0, 110);
    assert_eq!(result, Err(RaiseError::NotEnoughExperience));
    assert_eq!(stats.train_vital(0, 0), Err(RaiseError::Nothing));
    assert_eq!(stats, before);
}

#[test]
fn raising_a_vital_only_changes_its_maximum() {
    let mut stats = with_experience(1000);
    // Half of endurance, all of endurance, and self
    assert_eq!([0, 1, 2].map(|index| stats.max_vital(index)), [55, 60, 60]);
    stats.train_vital(0, 183).unwrap();
    assert_eq!(stats.vitals[0].current, INNATE_VITAL_POINTS);
    // 11 / 2, rounded up like in retail
    stats.train_attribute(1, 110).unwrap();
    assert_eq!([0, 1, 2].map(|index| stats.max_vital(index)), [58, 61, 60]);
}

/// Every rank used to cost 100 more than the last, and a rank of a vital added
/// 10 points to it.
#[test]
fn characters_keep_what_they_had_before_retail_costs() {
    let mut stats = with_experience(1000);
    stats.available_experience = 0;
    stats.attributes[0].ranks = 1;
    stats.attributes[0].experience_spent = 100;
    stats.attributes[1].ranks = 2;
    stats.attributes[1].experience_spent = 300;
    stats.vitals[0].ranks = 3;
    stats.vitals[0].experience_spent = 600;
    stats.vitals[0].current = 80;
    let old = stats.clone();
    stats.settle_ranks();
    // 100 isn't enough for this rank anymore, but it stays.
    assert_eq!(stats.attributes, old.attributes);
    // 600 is enough for another one now.
    assert_eq!(stats.vitals[0].ranks, 4);
    assert_eq!(stats.vitals[0].experience_spent, 600);
    assert_eq!(stats.vitals[0].current, stats.max_vital(0));
    let settled = stats.clone();
    stats.settle_ranks();
    assert_eq!(stats, settled);

    // The client asks for what's missing to the retail cost of the next rank.
    stats.gain_experience(177);
    assert_eq!(stats.train_attribute(0, 10), Ok(0), "still not lost");
    assert_eq!(stats.attributes[0].ranks, 1);
    assert_eq!(stats.train_attribute(0, 167), Ok(1));
}
