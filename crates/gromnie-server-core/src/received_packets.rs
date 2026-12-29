//! Puts the client's packets in the order that it sent them in, and finds those that
//! got lost on the way.
//!
//! Retail clients always sent their packets in the order of their numbers. So a gap
//! means that one got lost, or that a later one overtook it.

use std::collections::BTreeMap;
use std::time::Duration;

use asheron_rs::types::BlobFragments;

use crate::packet_keys::{BEHIND, FIRST_SEQUENCE};

/// How long to wait for a packet before asking for it, in seconds. In the retail
/// captures, servers first asked about that long after a newer packet (the median).
const FIRST_REQUEST: f64 = 0.2;

/// How long to wait before asking again, in seconds. It's the same in the captures.
const NEXT_REQUEST: f64 = 0.6;

/// How long to wait for a packet at most, in seconds. That's our own choice, and as long
/// as the server keeps packets for the client. Retail servers waited for 12.2 seconds or
/// more, and ACE never goes on without one. Clients send nothing while they load the world,
/// so this shouldn't be short.
const LONGEST_WAIT: f64 = 120.0;

/// The most packets to ask for at once. Retail clients refuse longer lists.
const MOST_AT_ONCE: usize = 114;

/// How many bytes can wait for a missing packet, so that a client can't use up the
/// memory. Then the packet is given up early.
const MOST_BYTES: usize = 1024 * 1024;

/// A packet whose messages wait for an earlier one.
pub(crate) struct Held {
    pub(crate) datagram: Vec<u8>,
    pub(crate) fragments: Vec<BlobFragments>,
}

pub(crate) struct ReceivedPackets {
    /// The number of the first packet that isn't done.
    next: u32,
    /// The highest number of a packet that arrived.
    newest: u32,
    /// Those that arrived but aren't done. Without messages, there's nothing in them.
    held: BTreeMap<u32, Option<Held>>,
    /// The size of all of them.
    bytes: usize,
    /// Those that didn't arrive, and when a later one did.
    missing: BTreeMap<u32, f64>,
    asked_at: Option<f64>,
}

impl ReceivedPackets {
    pub(crate) fn new() -> Self {
        Self {
            next: FIRST_SEQUENCE,
            newest: FIRST_SEQUENCE - 1,
            held: BTreeMap::new(),
            bytes: 0,
            missing: BTreeMap::new(),
            asked_at: None,
        }
    }

    /// Take a packet that's surely from the client, and that wasn't received before.
    /// Returns whether it's still of use: its messages are dropped if it was given up
    /// already, as later ones may have been handled.
    pub(crate) fn add(&mut self, now: f64, sequence: u32, held: Option<Held>) -> bool {
        // The keys of those that are later than this aren't kept.
        let too_late = self.newest.max(sequence).saturating_sub(BEHIND);
        self.missing = self.missing.split_off(&too_late);
        for lost in self.newest.saturating_add(1).max(too_late)..sequence {
            self.missing.insert(lost, now);
        }
        self.newest = self.newest.max(sequence);
        self.missing.remove(&sequence);
        if sequence < self.next {
            return false;
        }
        self.bytes += size(held.as_ref());
        self.held.insert(sequence, held);
        true
    }

    /// Whether there are gaps. The client must not forget its packets then.
    pub(crate) fn misses_any(&self) -> bool {
        !self.missing.is_empty()
    }

    /// Don't wait for these, as the client won't send them again.
    pub(crate) fn give_up(&mut self, sequences: &[u32]) {
        for sequence in sequences {
            self.missing.remove(sequence);
        }
    }

    /// Don't wait for anything, as the client is leaving.
    pub(crate) fn give_up_all(&mut self) {
        self.missing.clear();
    }

    /// Whether packets wait for one that's missing.
    pub(crate) fn holds_any(&self) -> bool {
        !self.held.is_empty()
    }

    /// Drop all packets that wait.
    pub(crate) fn drop_held(&mut self) {
        self.next = self.newest.saturating_add(1);
        self.held.clear();
        self.bytes = 0;
        self.missing.clear();
    }

    /// The next packet with messages, once nothing before it is missing anymore.
    pub(crate) fn next(&mut self, now: f64) -> Option<Held> {
        loop {
            let (&sequence, _) = self.held.first_key_value()?;
            let has_room = self.bytes <= MOST_BYTES;
            // Everything that's missing before it was given up at the same time or
            // earlier, as gaps are noticed in the order of their numbers.
            while let Some((&lost, &since)) = self.missing.first_key_value()
                && lost < sequence
            {
                if has_room && !is_over(since, LONGEST_WAIT, now) {
                    return None;
                }
                self.missing.remove(&lost);
            }
            let held = self.held.remove(&sequence)?;
            self.next = sequence.saturating_add(1);
            self.bytes -= size(held.as_ref());
            if held.is_some() {
                return held;
            }
        }
    }

    /// The packets to ask the client for now, if any.
    pub(crate) fn request(&mut self, now: f64) -> Vec<u32> {
        let is_soon = |at: f64| !is_over(at, NEXT_REQUEST, now);
        if self.asked_at.is_some_and(is_soon) {
            return Vec::new();
        }
        let late = self.missing.iter();
        let late = late.filter(|(_, since)| is_over(**since, FIRST_REQUEST, now));
        let late: Vec<_> = late.map(|(lost, _)| *lost).take(MOST_AT_ONCE).collect();
        if !late.is_empty() {
            self.asked_at = Some(now);
        }
        late
    }

    /// How long until there's something to ask for or to give up.
    pub(crate) fn time_left(&self, now: f64) -> Option<Duration> {
        let since = *self.missing.values().next()?;
        let first = left(since, FIRST_REQUEST, now);
        let next = self.asked_at.map_or(0.0, |at| left(at, NEXT_REQUEST, now));
        let request = first.max(next);
        let seconds = request.min(left(since, LONGEST_WAIT, now));
        Some(Duration::from_secs_f64(seconds))
    }
}

/// What a packet takes in memory, also if it has no messages.
fn size(held: Option<&Held>) -> usize {
    // The datagram and its fragments, which have the same bytes again.
    size_of::<Held>() + held.map_or(0, |held| 2 * held.datagram.len())
}

fn is_over(since: f64, wait: f64, now: f64) -> bool {
    left(since, wait, now) == 0.0
}

/// How much is left of a wait. Nothing, if someone set the clock back.
fn left(since: f64, wait: f64, now: f64) -> f64 {
    let left = since + wait - now;
    // The clock's numbers are so large that this is rounded, by less than that.
    if (0.000_001..=wait + 0.000_001).contains(&left) {
        left
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: f64 = 1_798_000_000.0;

    fn held(sequence: u32) -> Option<Held> {
        Some(Held {
            datagram: sequence.to_le_bytes().to_vec(),
            fragments: Vec::new(),
        })
    }

    /// The numbers of the packets that are ready.
    fn ready(packets: &mut ReceivedPackets, now: f64) -> Vec<u32> {
        std::iter::from_fn(|| packets.next(now))
            .map(|held| u32::from_le_bytes(held.datagram.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn packets_wait_for_the_ones_before() {
        let mut packets = ReceivedPackets::new();
        for sequence in [2, 5, 4] {
            assert!(packets.add(START, sequence, held(sequence)));
        }
        assert_eq!(ready(&mut packets, START), [2]);
        packets.add(START, 3, None);
        assert_eq!(ready(&mut packets, START), [4, 5]);
        assert_eq!(packets.time_left(START), None);
        assert_eq!(packets.bytes, 0);
    }

    #[test]
    fn missing_packets_are_asked_for_again_and_again() {
        let mut packets = ReceivedPackets::new();
        packets.add(START, 4, held(4));
        let mut asked = Vec::new();
        let mut now = START;
        while let Some(left) = packets.time_left(now) {
            now += left.as_secs_f64();
            let request = packets.request(now);
            if !request.is_empty() {
                assert_eq!(request, [2, 3]);
                asked.push(((now - START) * 10.0).round() / 10.0);
            }
            ready(&mut packets, now);
        }
        assert_eq!(asked[..4], [0.2, 0.8, 1.4, 2.0]);
        assert_eq!(asked.len(), 200);
        assert!((now - START - LONGEST_WAIT).abs() < 0.001);
        // They come too late now.
        assert!(!packets.add(now, 3, held(3)));
        assert_eq!(ready(&mut packets, now), [0u32; 0]);
    }

    #[test]
    fn only_so_many_are_asked_for_at_once() {
        let mut packets = ReceivedPackets::new();
        packets.add(START, 1000, held(1000));
        let request = packets.request(START + 1.0);
        assert_eq!(request, (2..116).collect::<Vec<_>>());
    }

    #[test]
    fn nobody_waits_for_what_the_client_does_not_have() {
        let mut packets = ReceivedPackets::new();
        packets.add(START, 5, held(5));
        packets.give_up(&[2, 4, 77]);
        assert_eq!(ready(&mut packets, START), [0u32; 0]);
        packets.give_up(&[3]);
        assert_eq!(ready(&mut packets, START), [5]);
    }

    #[test]
    fn waiting_packets_do_not_use_up_memory() {
        let mut packets = ReceivedPackets::new();
        for sequence in 3..20_000 {
            let datagram = vec![0; 484];
            let fragments = Vec::new();
            packets.add(
                START,
                sequence,
                Some(Held {
                    datagram,
                    fragments,
                }),
            );
            while packets.next(START).is_some() {}
            assert!(packets.bytes <= MOST_BYTES);
        }
        // Nor do those that never arrive.
        for i in 1..1000 {
            packets.add(START, 20_000 + i * 3000, None);
            assert!(packets.missing.len() <= BEHIND as usize);
        }
    }

    #[test]
    fn a_clock_that_is_set_back_holds_nothing_up() {
        let mut packets = ReceivedPackets::new();
        packets.add(START, 3, held(3));
        assert_eq!(packets.request(START + 1.0), [2]);
        assert_eq!(ready(&mut packets, START - 5000.0), [3]);
    }

    #[test]
    fn numbers_can_run_out() {
        let mut packets = ReceivedPackets::new();
        packets.add(START, u32::MAX, held(u32::MAX));
        assert_eq!(ready(&mut packets, START + LONGEST_WAIT), [u32::MAX]);
    }
}
