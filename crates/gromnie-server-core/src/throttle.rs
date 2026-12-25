//! How often something may happen: a few times at once, and then at a steady
//! rate.

use std::collections::HashMap;

/// Counts something for each key, like an account.
pub(crate) struct Throttle {
    /// How long it takes to earn one more use, in seconds.
    interval: f64,
    /// How long it takes to earn back all of them.
    window: f64,
    /// When each key has earned back all of its uses. Those that already have
    /// aren't kept.
    full_at: HashMap<String, f64>,
}

impl Throttle {
    /// Allow `burst` uses at once, and one more every `interval` seconds.
    pub(crate) fn new(burst: u32, interval: f64) -> Self {
        Self {
            interval,
            window: f64::from(burst) * interval,
            full_at: HashMap::new(),
        }
    }

    /// Whether `key` may do it at this time. If so, that's one use.
    pub(crate) fn allow(&mut self, now: f64, key: &str) -> bool {
        self.full_at.retain(|_, full_at| *full_at > now);
        // The minimum is for a clock that was set back.
        let latest = now + self.window;
        let full_at = self.full_at.get(key).map_or(now, |at| at.min(latest));
        let next = full_at + self.interval;
        // A clock in seconds only has so many digits, and rounding must not cost
        // anyone a use.
        let allowed = next <= latest + 1e-3;
        let full_at = if allowed { next } else { full_at };
        self.full_at.insert(key.to_string(), full_at);
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(throttle: &mut Throttle, now: f64, key: &str) -> usize {
        (0..100).filter(|_| throttle.allow(now, key)).count()
    }

    #[test]
    fn a_burst_is_followed_by_a_steady_rate() {
        let mut throttle = Throttle::new(3, 10.0);
        let now = 1_700_000_000.0;
        assert_eq!(uses(&mut throttle, now, "a"), 3);
        assert_eq!(uses(&mut throttle, now, "b"), 3, "keys are separate");
        assert_eq!(uses(&mut throttle, now + 9.9, "a"), 0);
        assert_eq!(uses(&mut throttle, now + 10.0, "a"), 1);
        assert_eq!(uses(&mut throttle, now + 1000.0, "a"), 3);
    }

    #[test]
    fn only_recent_keys_are_kept() {
        let mut throttle = Throttle::new(3, 10.0);
        for key in 0..100 {
            throttle.allow(0.0, &key.to_string());
        }
        throttle.allow(11.0, "last");
        assert_eq!(throttle.full_at.len(), 1);
    }

    #[test]
    fn setting_the_clock_back_does_not_lock_anyone_out() {
        let mut throttle = Throttle::new(3, 10.0);
        uses(&mut throttle, 1_000_000.0, "a");
        assert_eq!(uses(&mut throttle, 0.0, "a"), 0);
        assert_eq!(uses(&mut throttle, 10.0, "a"), 1);
    }
}
