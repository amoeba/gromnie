//! How much experience goes from vassals to their patrons, and on from there.
//!
//! What a vassal earns itself goes to its patron in two steps: first how much the vassal
//! generates, which depends on its Loyalty, and then how much of that the patron receives,
//! which depends on the patron's Leadership. Of what a patron receives, its own patron gets
//! something in turn, for which it generates much less.
//!
//! The numbers fit updates of allegiances in retail captures. See
//! `docs/server/ace-differences.md`.

use asheron_rs::enums::SkillId;

use crate::experience::CharacterStats;
use crate::skills;

const LEADERSHIP: u32 = SkillId::Leadership as u32;
const LOYALTY: u32 = SkillId::Loyalty as u32;

/// The most of either skill that counts, from ACE (`AllegianceManager.SkillCap`).
const SKILL_CAP: u32 = 291;
/// How long after an oath the time doesn't count for more, in seconds: two years, and 720
/// hours in the world.
const LONGEST_SWORN: f64 = 730.0 * 24.0 * 3600.0;
const LONGEST_PLAYED: f64 = 720.0 * 3600.0;
/// With this many vassals, more of them don't help.
const ENOUGH_VASSALS: f64 = 4.0;

/// What a member of an allegiance brings along for passing up experience.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Merits {
    /// Both skills with enchantments.
    pub loyalty: u32,
    pub leadership: u32,
    /// How many seconds the character has been played.
    pub played: u32,
}

impl Merits {
    pub fn of(stats: &CharacterStats, played: u32) -> Self {
        let level = |id| skills::info(id).map_or(0, |skill| stats.untrained_level(skill));
        Self {
            loyalty: level(LOYALTY),
            leadership: level(LEADERSHIP),
            played,
        }
    }
}

/// How long ago an oath was sworn, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Service {
    pub(crate) sworn_for: f64,
    /// How much of that the vassal was in the world.
    pub(crate) played: f64,
}

impl Service {
    /// From 0 to 1.
    fn worth(self) -> f64 {
        let share = |time: f64, longest: f64| (time / longest).clamp(0.0, 1.0);
        share(self.sworn_for, LONGEST_SWORN) * share(self.played, LONGEST_PLAYED)
    }

    /// The average of several.
    fn average(all: &[Self]) -> Self {
        let count = all.len().max(1) as f64;
        let sum = |time: fn(&Self) -> f64| all.iter().map(time).sum::<f64>() / count;
        Self {
            sworn_for: sum(|it| it.sworn_for),
            played: sum(|it| it.played),
        }
    }
}

/// A skill, as far as it counts, with what adds to it.
fn effective(skill: u32, bonus: f64) -> f64 {
    (f64::from(skill.min(SKILL_CAP)) * (1.0 + bonus)).round()
}

/// 50% and up. Both steps have the same, except for what vassals of vassals earned.
fn share(effective: f64) -> f64 {
    0.5 + 0.225 * effective / f64::from(SKILL_CAP)
}

/// How much a vassal generates out of `experience` that it earned itself or, if it
/// `is_received`, that it got from its own vassals.
pub(crate) fn generated(experience: u64, is_received: bool, loyalty: u32, service: Service) -> u64 {
    let loyalty = effective(loyalty, service.worth());
    let share = match is_received {
        true => 0.055 * loyalty / f64::from(SKILL_CAP),
        false => share(loyalty),
    };
    (experience as f64 * share).round() as u64
}

/// How much a patron with these vassals receives of what one of them generated.
pub(crate) fn received(generated: u64, leadership: u32, vassals: &[Service]) -> u64 {
    let count = (vassals.len() as f64 / ENOUGH_VASSALS).min(1.0);
    let bonus = 0.3 * count + 0.7 * Service::average(vassals).worth();
    (generated as f64 * share(effective(leadership, bonus))).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(hours: f64, days: f64) -> Service {
        Service {
            sworn_for: days * 86400.0,
            played: hours * 3600.0,
        }
    }

    /// Each from a capture: Loyalty, hours, days, what was earned, and what was generated.
    #[test]
    fn vassals_generate_as_much_as_in_retail() {
        for (loyalty, hours, days, earned, expected) in [
            (10, 0.0, 0.0, 9_000_000, 4_569_588),
            (130, 156.0, 4817.0, 81_072_743, 50_440_619),
            (110, 21.0, 70.0, 1_923_998, 1_125_638),
        ] {
            let generated = generated(earned, false, loyalty, service(hours, days));
            assert_eq!(generated, expected, "{loyalty}");
        }
    }

    /// The same for what their own vassals earned. 0.121 is how much the time was worth.
    #[test]
    fn they_generate_much_less_of_what_they_received() {
        let time = service(0.121 * 720.0, 1257.0);
        assert_eq!(generated(596_493, true, 150, time), 18_940);
        assert_eq!(generated(589_139, true, 150, time), 18_707);
        assert_eq!(generated(1_000_000, true, 0, time), 0);
    }

    /// Leadership, the hours and days of each vassal, and what that made of a million.
    #[test]
    fn patrons_receive_as_much_as_in_retail() {
        type Times = &'static [(f64, f64)];
        let cases: [(u32, Times, u64); 5] = [
            (240, &[(86.9, 1257.0), (297.9, 1330.0)], 321),
            (45, &[(24.1, 847.0), (17.7, 845.0)], 53),
            (
                45,
                &[(24.2, 48.0), (28.9, 84.0), (3.6, 48.0), (2.4, 26.0)],
                59,
            ),
            (45, &[(4.4, 108.0), (0.6, 0.0), (0.0, 0.0)], 55),
            (173, &[(14.1, 79.0)], 186),
        ];
        for (leadership, vassals, effective) in cases {
            let vassals: Vec<_> = vassals.iter().map(|(h, d)| service(*h, *d)).collect();
            let expected = (1e6 * share(effective as f64)).round() as u64;
            let received = received(1_000_000, leadership, &vassals);
            assert_eq!(received, expected, "{leadership}");
        }
    }

    /// A time in the world that's longer than what counts makes up for others.
    #[test]
    fn the_average_counts_before_the_limits() {
        let vassals = [service(1440.0, 1460.0), service(0.0, 0.0)];
        assert_eq!(received(1_000_000, 200, &vassals), 786_082);
        assert_eq!(received(1_000_000, 291, &[service(9e9, 9e9); 9]), 950_000);
        assert_eq!(received(1_000_000, 900, &[service(9e9, 9e9); 9]), 950_000);
        let backwards = service(-5.0, -5.0);
        assert_eq!(generated(1_000_000, false, 100, backwards), 577_320);
    }
}
