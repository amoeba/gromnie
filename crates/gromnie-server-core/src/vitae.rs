//! What dying costs a character: a few percent of its skills and vitals, which it gets
//! back by earning experience.
//!
//! The numbers are those of retail captures from January 2017, with 97 deaths. Only the
//! limits aren't in them, and are ACE's (`InflictVitaePenalty` and `GetMinVitae`).

use serde::{Deserialize, Serialize};

use crate::experience::CharacterStats;

/// How many percent each death takes.
const PENALTY: u8 = 5;
/// The most that deaths can take, in percent.
const MOST: u8 = 40;

/// What a character's deaths left behind, apart from the vitae itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deaths {
    /// How often it died, apart from fights between Player Killers Lite.
    pub count: u32,
    /// Its level when it died last.
    pub level: u32,
    /// The experience that it earned since, as far as that hasn't reduced the vitae yet.
    pub pool: u32,
}

/// Everything about its deaths that a character's client knows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Toll {
    pub(crate) deaths: Deaths,
    pub(crate) vitae: u8,
}

impl Toll {
    pub(crate) fn of(stats: &CharacterStats) -> Self {
        Self {
            deaths: stats.deaths,
            vitae: stats.enchantments.vitae(),
        }
    }
}

/// The most that a character of this level can lose, in percent.
fn limit(level: u32) -> u8 {
    let limit = level.saturating_sub(1).saturating_mul(3);
    limit.clamp(1, MOST.into()) as u8
}

/// How much experience gives back a percent to someone who lost `vitae` percent and
/// died at this level.
fn price(level: u32, vitae: u8) -> u64 {
    let left = 1.0 - f64::from(vitae) / 100.0;
    let price = (f64::from(level).powf(2.5) * 2.5 + 20.0) * left.powi(5);
    ((price + 0.5).floor() as u64).max(1)
}

impl CharacterStats {
    /// The character dies, and gets weaker.
    pub(crate) fn weaken(&mut self) {
        self.deaths = Deaths {
            count: self.deaths.count.saturating_add(1),
            level: self.level,
            pool: 0,
        };
        let vitae = self.enchantments.vitae();
        let more = vitae.saturating_add(PENALTY).min(limit(self.level));
        self.enchantments.set_vitae(more.max(vitae));
    }

    /// The character earned this much experience, which makes up for its deaths. All
    /// percents that it gets back at once have the same price, unlike in ACE: that's
    /// what the captures have.
    pub(crate) fn recover(&mut self, experience: u64) {
        let vitae = self.enchantments.vitae();
        if vitae == 0 {
            return;
        }
        let price = price(self.deaths.level, vitae);
        let pool = experience.saturating_add(self.deaths.pool.into());
        let back = u8::try_from(pool / price).unwrap_or(u8::MAX);
        self.enchantments.set_vitae(vitae.saturating_sub(back));
        self.deaths.pool = u32::try_from(pool % price).unwrap_or(u32::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weak(level: u32, vitae: u8, pool: u32) -> CharacterStats {
        let mut stats = CharacterStats::new();
        stats.enchantments.set_vitae(vitae);
        stats.deaths = Deaths {
            count: 1,
            level,
            pool,
        };
        stats
    }

    #[test]
    fn experience_gives_back_what_it_did_in_the_captures() {
        // Level, vitae and pool, the experience, and the vitae and pool after it
        let gains = [
            ((140, 5, 1030), 1_100_000, (3, 203_760)),
            ((142, 5, 131_615), 831_999, (3, 33_956)),
            ((159, 4, 583_273), 54_455_312, (0, 452_865)),
            ((145, 5, 39), 5_199_999, (0, 302_338)),
            ((158, 5, 251_301), 20_000_000, (0, 219_245)),
            ((5, 1, 4), 7000, (0, 12)),
        ];
        for ((level, vitae, pool), experience, expected) in gains {
            let mut stats = weak(level, vitae, pool);
            stats.recover(experience);
            let left = (stats.enchantments.vitae(), stats.deaths.pool);
            assert_eq!(left, expected, "level {level}");
        }
    }

    #[test]
    fn nothing_is_counted_without_vitae() {
        let mut stats = weak(5, 0, 12);
        stats.recover(1_000_000);
        assert_eq!(stats, weak(5, 0, 12));
    }

    #[test]
    fn any_numbers_are_fine() {
        for level in [0, 1, u32::MAX] {
            let mut stats = weak(level, 100, u32::MAX);
            stats.recover(u64::MAX);
            stats.level = level;
            stats.deaths.count = u32::MAX;
            stats.weaken();
        }
    }

    #[test]
    fn each_death_takes_more() {
        let mut stats = CharacterStats::new();
        stats.level = 100;
        let mut taken = Vec::new();
        for _ in 0..9 {
            stats.weaken();
            taken.push(stats.enchantments.vitae());
        }
        assert_eq!(taken, [5, 10, 15, 20, 25, 30, 35, 40, 40]);
        let deaths = Deaths {
            count: 9,
            level: 100,
            pool: 0,
        };
        assert_eq!(stats.deaths, deaths);
    }

    #[test]
    fn beginners_lose_less() {
        for (level, expected) in [(1, 1), (2, 3), (3, 5), (4, 5)] {
            let mut stats = CharacterStats::new();
            stats.level = level;
            stats.weaken();
            assert_eq!(stats.enchantments.vitae(), expected, "level {level}");
        }
    }
}
