//! When to tell the client which of its packets arrived, so that it can forget them.
//!
//! In the retail captures, servers did that on a steady beat of two seconds, however many
//! packets had come. If there weren't any, they repeated the last number. ACE has the same
//! interval (`timeBetweenAck` in NetworkSession.cs).

use std::time::Duration;

use super::waking::time_left;

/// In seconds.
const INTERVAL: f64 = 2.0;

pub(crate) struct Acknowledgments {
    /// The time of the last beat. There's none before the session starts.
    beat: Option<f64>,
    /// The number of the newest packet.
    newest: u32,
}

impl Acknowledgments {
    pub(crate) fn new() -> Self {
        Self {
            beat: None,
            // The first packet of a session has number 2. ACE starts with this too
            // (`lastReceivedPacketSequence`).
            newest: 1,
        }
    }

    pub(crate) fn start(&mut self, now: f64) {
        self.beat = Some(now);
    }

    /// Only for packets that are surely from the client.
    pub(crate) fn hear(&mut self, sequence: u32) {
        self.newest = self.newest.max(sequence);
    }

    /// How long until the next beat.
    pub(crate) fn time_left(&self, now: f64) -> Option<Duration> {
        let beat = self.beat?;
        Some(time_left(beat + INTERVAL, now, INTERVAL))
    }

    /// The number to tell the client now, if it's time.
    pub(crate) fn next(&mut self, now: f64) -> Option<u32> {
        if !self.time_left(now)?.is_zero() {
            return None;
        }
        // A host can be a bit late, which doesn't move the beat. After a longer time, or
        // if someone changed the clock, a new one starts.
        let beat = self.beat.map(|beat| beat + INTERVAL);
        let beat = beat.filter(|beat| (0.0..INTERVAL).contains(&(now - beat)));
        self.beat = beat.or(Some(now));
        Some(self.newest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Acknowledgments {
        let mut acknowledgments = Acknowledgments::new();
        acknowledgments.start(100.0);
        acknowledgments.hear(2);
        acknowledgments
    }

    fn left(acknowledgments: &Acknowledgments, now: f64) -> f64 {
        acknowledgments.time_left(now).unwrap().as_secs_f64()
    }

    #[test]
    fn a_late_host_does_not_move_the_beat() {
        let mut acknowledgments = started();
        assert_eq!(acknowledgments.next(102.5), Some(2));
        assert_eq!(left(&acknowledgments, 102.5), 1.5);
    }

    #[test]
    fn a_very_late_host_does_not_catch_up() {
        let mut acknowledgments = started();
        assert_eq!(acknowledgments.next(109.0), Some(2));
        assert_eq!(left(&acknowledgments, 109.0), 2.0);
    }

    #[test]
    fn setting_the_clock_back_stops_nothing() {
        let mut acknowledgments = started();
        assert_eq!(acknowledgments.next(50.0), Some(2));
        assert_eq!(acknowledgments.next(51.0), None);
        assert_eq!(acknowledgments.next(52.0), Some(2));
    }
}
