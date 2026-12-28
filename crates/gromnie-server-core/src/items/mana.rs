//! How the spells of an item use up its mana while someone wears it.
//!
//! An item only keeps how much it had at some point, and how long its owner had been played
//! then. So nothing has to be stored whenever a point is gone, and none are used while the
//! character isn't in the world.
//!
//! In retail captures of January 2017, items used a point every so many seconds, always a
//! multiple of 5: the servers looked at them that often. What the rate gave beyond whole points
//! was lost, so an item with 0.049 points a second used one every 25 seconds, not every 20.4:
//! that fits all of 150 times between two examinations. In ACE, nothing is lost.

/// How often servers looked at the items that someone wears, in seconds.
const TICK: u32 = 5;
/// With this much time left, in seconds, the player read that it's low.
const LOW: u32 = 120;

/// What an item's spells use: `points` each time after `every` seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Usage {
    points: u32,
    every: u32,
}

impl Usage {
    /// For a rate in points per second. `None` if that's nothing.
    fn of(rate: f32) -> Option<Self> {
        // Rates such as 1/30 aren't exact.
        const ROUNDING: f64 = 1e-4;
        let per_tick = f64::from(rate) * f64::from(TICK);
        if per_tick.is_nan() || per_tick <= 0.0 {
            return None;
        }
        // These casts can't go beyond the limits of a u32.
        let ticks = (1.0 / per_tick - ROUNDING).ceil().max(1.0) as u32;
        Some(Self {
            points: ((per_tick * f64::from(ticks) + ROUNDING) as u32).max(1),
            every: ticks.saturating_mul(TICK),
        })
    }
}

/// The mana of an item whose spells work. All times are how long the character had been played,
/// in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mana {
    /// How much there was at `since`.
    points: u32,
    since: u32,
    usage: Option<Usage>,
}

impl Mana {
    pub(crate) fn new(points: u32, since: u32, rate: f32) -> Self {
        let usage = Usage::of(rate);
        Self {
            points,
            since,
            usage,
        }
    }

    pub(crate) fn left(&self, age: u32) -> u32 {
        let used = self.usage.map_or(0, |usage| {
            let times = age.saturating_sub(self.since) / usage.every;
            times.saturating_mul(usage.points)
        });
        self.points.saturating_sub(used)
    }

    /// The same mana, counted at `age` or up to some seconds before that, when some was used.
    pub(crate) fn at(&self, age: u32) -> Self {
        let passed = age.saturating_sub(self.since);
        let started = self.usage.map_or(0, |usage| passed % usage.every);
        Self {
            points: self.left(age),
            since: self.since + (passed - started),
            ..*self
        }
    }

    pub(crate) fn points_and_since(&self) -> (u32, u32) {
        (self.points, self.since)
    }

    /// When nothing is left. `None` if that never happens.
    pub(crate) fn runs_out_at(&self) -> Option<u32> {
        let usage = self.usage?;
        let times = self.points.div_ceil(usage.points);
        Some(self.since.saturating_add(times.saturating_mul(usage.every)))
    }

    /// When some is used the next time and it's low then. `None` if none is left by then.
    pub(crate) fn is_low_at(&self) -> Option<u32> {
        let usage = self.usage?;
        let times = self.points.div_ceil(usage.points);
        let first = times.saturating_sub(LOW / usage.every).max(1);
        let at = first.saturating_mul(usage.every);
        (first < times).then(|| self.since.saturating_add(at))
    }
}

/// How much of a charge's mana each of these items gets, which have the first number of points
/// and can have the second.
///
/// In retail captures of January 2017, one item was full before the next one got any: in all of
/// 43 uses that weren't enough for everything, only one of the items wasn't full after it. ACE
/// gives each the same.
pub(crate) fn share(mut charge: u32, items: &[(u32, u32)]) -> Vec<u32> {
    let give = |&(left, max): &(u32, u32)| {
        let given = charge.min(max.saturating_sub(left));
        charge -= given;
        given
    };
    items.iter().map(give).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rates of the Pathwarden armor and the trinket.
    const ARMOR: f32 = 0.033_333_3;
    const TRINKET: f32 = 0.049;

    #[test]
    fn points_are_used_at_every_so_many_ticks() {
        for (rate, points, every) in [
            (ARMOR, 1, 30),
            (1.0 / 30.0, 1, 30),
            (TRINKET, 1, 25),
            (0.2, 1, 5),
            (0.5, 2, 5),
        ] {
            assert_eq!(Usage::of(rate), Some(Usage { points, every }), "{rate}");
        }
        assert_eq!([0.0, -1.0, f32::NAN].map(Usage::of), [None; 3]);
        assert!(Usage::of(f32::MIN_POSITIVE).is_some() && Usage::of(f32::MAX).is_some());
    }

    #[test]
    fn mana_goes_down_until_nothing_is_left() {
        let mana = Mana::new(3, 100, ARMOR);
        let left = [0, 100, 129, 130, 189, 190, u32::MAX].map(|age| mana.left(age));
        assert_eq!(left, [3, 3, 3, 2, 1, 0, 0]);
        assert_eq!(mana.runs_out_at(), Some(190));
        let without = Mana::new(3, 100, 0.0);
        assert_eq!(without.left(u32::MAX), 3);
        assert_eq!([without.runs_out_at(), without.is_low_at()], [None; 2]);
    }

    #[test]
    fn counting_it_again_changes_nothing() {
        let mana = Mana::new(10, 100, ARMOR);
        for age in [0, 100, 129, 130, 250] {
            let counted = mana.at(age);
            assert_eq!(counted.points, mana.left(age));
            for later in age..age + 100 {
                assert_eq!(counted.left(later), mana.left(later), "{age}, {later}");
            }
            assert_eq!(counted.runs_out_at(), mana.runs_out_at());
        }
    }

    #[test]
    fn one_item_after_another_gets_its_share() {
        let items = [(301, 1000), (1000, 1000), (201, 1000), (5, 6)];
        assert_eq!(share(1000, &items), [699, 0, 301, 0]);
        assert_eq!(share(5000, &items), [699, 0, 799, 1]);
        assert_eq!(share(0, &items), [0; 4]);
    }

    #[test]
    fn it_is_low_for_the_last_two_minutes() {
        // 4 points last for 120 seconds. Of the trinket's, those last for 100.
        let low = |points, rate| Mana::new(points, 0, rate).is_low_at();
        assert_eq!(low(10, ARMOR), Some(6 * 30));
        assert_eq!(low(5, ARMOR), Some(30));
        assert_eq!(low(3, ARMOR), Some(30), "when some is used");
        assert_eq!(low(1, ARMOR), None);
        assert_eq!(low(10, TRINKET), Some(6 * 25));
        // Retail said it 90 seconds before if a point lasted for 45.
        assert_eq!(low(10, 0.023), Some(8 * 45));
    }
}
