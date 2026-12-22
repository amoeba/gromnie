//! Unit tests for the experience/training mechanics in `experience.rs`.
//! These exercise the public game-domain API directly — the flow tests
//! cover observable behavior, these cover the pure mechanics.

use gromnie_server_core::experience::{
    CharacterStats, INNATE_ATTRIBUTE_POINTS, INNATE_VITAL_POINTS, MAX_LEVEL, VITAL_POINTS_PER_RANK,
    WELCOME_EXPERIENCE, level_for, rank_cost,
};

#[test]
fn rank_cost_is_linear_with_rank() {
    assert_eq!(rank_cost(0), 100);
    assert_eq!(rank_cost(1), 200);
    assert_eq!(rank_cost(2), 300);
    assert_eq!(rank_cost(99), 10_000);
}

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

#[test]
fn train_attribute_spends_exact_cost_rank_by_rank() {
    let mut stats = CharacterStats::new();
    stats.total_experience = 1000;
    stats.available_experience = 1000;

    // 600 = 100 + 200 + 300 -> exactly 3 ranks, 0 leftover.
    let outcome = stats.train_attribute(0, 600);
    assert_eq!(outcome.ranks_gained, 3);
    assert_eq!(outcome.experience_spent, 600);
    assert_eq!(stats.attributes[0].ranks, 3);
    assert_eq!(stats.attributes[0].experience_spent, 600);
    assert_eq!(stats.available_experience, 400);
}

#[test]
fn train_attribute_buys_only_what_the_pool_can_afford() {
    let mut stats = CharacterStats::new();
    stats.total_experience = 300;
    stats.available_experience = 300;

    // 300 available: rank 0 (100) + rank 1 (200) = 300 spent exactly;
    // rank 2 would cost 300 more, so only 2 ranks.
    let outcome = stats.train_attribute(0, 1_000);
    assert_eq!(outcome.ranks_gained, 2);
    assert_eq!(outcome.experience_spent, 300);
    assert_eq!(stats.available_experience, 0);
}

#[test]
fn train_attribute_refuses_when_pool_is_empty() {
    let mut stats = CharacterStats::new();
    let outcome = stats.train_attribute(0, 100);
    assert_eq!(outcome.ranks_gained, 0);
    assert_eq!(outcome.experience_spent, 0);
    assert_eq!(stats.available_experience, 0);
    assert_eq!(stats.attributes[0].ranks, 0);
}

#[test]
fn train_vital_recomputes_current_from_ranks() {
    let mut stats = CharacterStats::new();
    stats.total_experience = 1000;
    stats.available_experience = 1000;

    let outcome = stats.train_vital(0, 600);
    assert_eq!(outcome.ranks_gained, 3);
    let vital = &stats.vitals[0];
    assert_eq!(vital.ranks, 3);
    assert_eq!(
        vital.current,
        INNATE_VITAL_POINTS + 3 * VITAL_POINTS_PER_RANK,
        "each rank adds VITAL_POINTS_PER_RANK to current"
    );
    assert_eq!(stats.available_experience, 400);
}

#[test]
fn train_vital_refuses_when_pool_is_empty() {
    let mut stats = CharacterStats::new();
    let outcome = stats.train_vital(0, 100);
    assert_eq!(outcome.ranks_gained, 0);
    assert_eq!(stats.vitals[0].current, INNATE_VITAL_POINTS);
}

#[test]
fn train_experience_spent_is_per_stat_and_not_shared() {
    let mut stats = CharacterStats::new();
    stats.total_experience = 1000;
    stats.available_experience = 1000;

    stats.train_attribute(0, 300);
    assert_eq!(stats.attributes[0].experience_spent, 300);
    assert_eq!(stats.attributes[1].experience_spent, 0);
}
