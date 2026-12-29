//! Whether players still get closer to what they run up to for an attack.
//!
//! The client's own rule for that is `CheckProgressMade` in `CMoveToManager.c` of the client from
//! September 2013, in Mag-nus/acclient-AI-RE at 59679b5: once more than a second has passed,
//! someone has to have come closer by a quarter of a meter per second, both since the last check
//! and since they began to run. It fits when retail ended such attacks: mostly 1.2 or 2.3 seconds
//! after it told the client to run.
//!
//! Unlike retail, this server only knows where clients say that their characters are. They do
//! that once a second, and not at all while a character stays where it is, see `STANDING`.

use super::errands::STANDING;
use crate::movement::{CHARGING_RANGE, Position};

/// How long until it matters whether someone came closer, in seconds.
const INTERVAL: f64 = 1.0;
/// How fast they have to come closer, in meters per second.
const SLOWEST: f64 = 0.25;

/// A distance, and when it was that far.
#[derive(Clone, Copy, Debug)]
struct Mark {
    distance: f64,
    at: f64,
}

impl Mark {
    /// Whether it's too far now for this time.
    fn is_missed(self, now: Self) -> bool {
        (self.distance - now.distance) / (now.at - self.at) < SLOWEST
    }
}

/// How an attack ends for someone on the way to the target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Failure {
    /// They don't get any closer.
    Stuck,
    /// They ran further than a charge goes.
    TooFar,
}

/// Someone on the way to what they attack.
#[derive(Clone, Copy, Debug)]
pub(super) struct Charge {
    from: Position,
    /// Whether they only run so far, as they were told.
    is_limited: bool,
    began: Mark,
    checked: Mark,
    here: Position,
    /// When they got here.
    arrived: Mark,
}

impl Charge {
    pub(super) fn new(now: f64, here: Position, there: &Position, is_limited: bool) -> Self {
        let mark = Mark {
            distance: here.distance(there),
            at: now,
        };
        Self {
            from: here,
            is_limited,
            began: mark,
            checked: mark,
            here,
            arrived: mark,
        }
    }

    /// Someone is `here` now, and the target is `there`.
    pub(super) fn go_on(&mut self, now: f64, here: Position, there: &Position) -> Option<Failure> {
        let mark = Mark {
            distance: here.distance(there),
            at: now,
        };
        let turned = here != self.here;
        let has_moved = !here.is_same_place(&self.here);
        self.here = here;
        // The client only begins to count once it has turned to the target. The host's clock may
        // also have been set back.
        if now < self.arrived.at || turned && !has_moved && here.is_same_place(&self.from) {
            *self = Self::new(now, here, there, self.is_limited);
            return None;
        }
        let since = if has_moved {
            self.arrived = mark;
            if now - self.checked.at <= INTERVAL {
                return self.is_too_far();
            }
            self.checked
        } else if now - self.arrived.at < STANDING {
            return None;
        } else {
            self.arrived
        };
        if since.is_missed(mark) || self.began.is_missed(mark) {
            return Some(Failure::Stuck);
        }
        self.checked = mark;
        self.arrived = mark;
        self.is_too_far()
    }

    fn is_too_far(&self) -> Option<Failure> {
        let is_far = self.from.distance(&self.here) > f64::from(CHARGING_RANGE);
        (self.is_limited && is_far).then_some(Failure::TooFar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(meters: f32) -> Position {
        let mut place = Position::HOLTBURG;
        place.origin[0] += meters;
        place
    }

    /// When and how someone's run ends who's at these places at these times, and whose target is
    /// at the others. In between, the server looks 5 times a second.
    fn ends(
        limited: bool,
        own: impl Fn(f64) -> Position,
        target: impl Fn(f64) -> f32,
    ) -> Option<(f64, Failure)> {
        let mut charge = Charge::new(0.0, own(0.0), &at(target(0.0)), limited);
        (1..=100).find_map(|step| {
            let now = f64::from(step) / 5.0;
            let failure = charge.go_on(now, own(now), &at(target(now)));
            failure.map(|failure| (now, failure))
        })
    }

    /// Where someone is known to be who runs this fast up to a door: clients say it once a second.
    fn runs(speed: f64, door: f64) -> impl Fn(f64) -> Position {
        move |now| at((now.floor() * speed).min(door) as f32)
    }

    #[test]
    fn whoever_is_stuck_stops_soon() {
        // Right in front of the door
        assert_eq!(
            ends(true, runs(5.0, 0.0), |_| 9.0),
            Some((2.0, Failure::Stuck))
        );
        // After a second
        assert_eq!(
            ends(true, runs(3.0, 3.0), |_| 9.0),
            Some((3.0, Failure::Stuck))
        );
        assert_eq!(
            ends(false, runs(3.0, 3.0), |_| 9.0),
            Some((3.0, Failure::Stuck))
        );
    }

    #[test]
    fn whoever_slides_along_a_wall_stops_soon() {
        let slides = |now: f64| {
            let mut place = at(3.0);
            place.origin[1] += now.floor() as f32 * 0.1;
            place
        };
        assert_eq!(ends(true, slides, |_| 9.0), Some((2.0, Failure::Stuck)));
    }

    #[test]
    fn whoever_comes_closer_goes_on() {
        assert_eq!(ends(false, runs(2.0, 60.0), |_| 60.0), None);
        // The target comes instead.
        assert_eq!(ends(true, runs(0.0, 0.0), |now| 60.0 - now as f32), None);
        // It runs away, but not as fast.
        assert_eq!(
            ends(false, runs(5.0, 200.0), |now| 60.0 + 4.0 * now as f32),
            None
        );
    }

    #[test]
    fn nobody_runs_after_someone_faster() {
        let flees = |now: f64| 9.0 + 6.0 * now as f32;
        let end = ends(false, runs(5.0, 200.0), flees);
        assert_eq!(end, Some((2.0, Failure::Stuck)));
    }

    #[test]
    fn a_charge_only_goes_so_far() {
        let end = ends(true, runs(4.0, 200.0), |_| 60.0);
        assert_eq!(end, Some((4.0, Failure::TooFar)));
        assert_eq!(
            ends(false, runs(4.0, 60.0), |_| 90.0),
            Some((17.0, Failure::Stuck))
        );
    }

    #[test]
    fn turning_around_first_does_not_count() {
        let turns = |now: f64| match now {
            0.0..2.4 => at(0.0).heading_to(now as f32 * 50.0),
            _ => at(((now - 2.4) * 3.0) as f32),
        };
        assert_eq!(ends(false, turns, |_| 70.0), None);
    }

    #[test]
    fn the_clock_can_be_set_back() {
        let there = at(9.0);
        let mut charge = Charge::new(1000.0, at(0.0), &there, true);
        for now in [1001.0, 5.0, 6.0] {
            assert_eq!(charge.go_on(now, at(0.0), &there), None);
        }
        let end = charge.go_on(7.0, at(0.0), &there);
        assert_eq!(end, Some(Failure::Stuck));
    }
}
