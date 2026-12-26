//! The keys that prove which packets are from the client.
//!
//! After the handshake, the client encrypts the checksum of every packet that
//! does something, each with the next key from a generator that only it and the
//! server know the seed of. The first of those packets has sequence number 2,
//! and each one after it has the next number. So its number says which key a
//! packet has, whether it arrives late, twice or never.

use std::collections::VecDeque;

use asheron_rs::network::crypto::Isaac;

/// The sequence number of the first packet with an encrypted checksum.
pub(crate) const FIRST_SEQUENCE: u32 = 2;

/// How far a sequence number can be ahead of the newest one. So one packet fewer
/// than this can get lost in a row. It limits how many keys a made-up number can
/// make us work out, which happens once. A burst that's sent newest first starts
/// as far ahead as its last packet is late, so this has to cover the 2,886 below
/// too.
const AHEAD: u32 = 3072;

/// How late a packet can be, in packets that were sent after it. Clients send
/// the newest first when they have many to send. The most that one was late by
/// in the retail captures we checked is 2,886.
const BEHIND: u32 = 4096;

pub(crate) struct PacketKeys {
    isaac: Isaac,
    /// The key of each packet that we could still get, up to `next`, or `None`
    /// if we got it. There can be thousands for each connection, and bytes only
    /// take 5 each.
    keys: VecDeque<Option<[u8; 4]>>,
    /// The sequence number that the generator's next key is for. It goes one
    /// past the last one.
    next: u64,
    /// The highest sequence number of a packet that had the right key.
    newest: u32,
}

impl PacketKeys {
    pub(crate) fn new(seed: u32) -> Self {
        Self {
            isaac: Isaac::new(seed),
            keys: VecDeque::new(),
            next: FIRST_SEQUENCE.into(),
            newest: FIRST_SEQUENCE - 1,
        }
    }

    /// Whether `key` is the one for the packet with this sequence number, and
    /// wasn't used before. The wrong key changes nothing about which other
    /// packets are accepted.
    pub(crate) fn use_up(&mut self, sequence: u32, key: u32) -> bool {
        if sequence > self.newest.saturating_add(AHEAD) {
            return false;
        }
        while self.next <= sequence.into() {
            self.keys
                .push_back(Some(self.isaac.next_key().to_le_bytes()));
            self.next += 1;
        }
        let index = u64::from(sequence).checked_sub(self.oldest());
        let index = index.and_then(|index| usize::try_from(index).ok());
        let Some(known) = index.and_then(|index| self.keys.get_mut(index)) else {
            return false;
        };
        if *known != Some(key.to_le_bytes()) {
            return false;
        }
        *known = None;
        self.newest = self.newest.max(sequence);
        let too_late = u64::from(self.newest.saturating_sub(BEHIND));
        while let Some(known) = self.keys.front()
            && (known.is_none() || self.oldest() < too_late)
        {
            self.keys.pop_front();
        }
        true
    }

    /// The sequence number that the first of `keys` is for.
    fn oldest(&self) -> u64 {
        self.next - self.keys.len() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: u32 = 0x1234_5678;

    /// The key for each sequence number, from `FIRST_SEQUENCE` on.
    fn keys(count: u32) -> impl DoubleEndedIterator<Item = (u32, u32)> {
        let mut isaac = Isaac::new(SEED);
        let keys: Vec<_> = (0..count).map(|_| isaac.next_key()).collect();
        (FIRST_SEQUENCE..)
            .take(keys.len())
            .zip(keys)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn every_key_works_once() {
        let mut window = PacketKeys::new(SEED);
        for (sequence, key) in keys(1000) {
            assert!(window.use_up(sequence, key));
            assert!(!window.use_up(sequence, key));
        }
        assert!(window.keys.is_empty());
    }

    #[test]
    fn packets_can_arrive_in_any_order() {
        let mut window = PacketKeys::new(SEED);
        for (sequence, key) in keys(AHEAD).rev() {
            assert!(window.use_up(sequence, key), "{sequence}");
        }
        assert!(window.keys.is_empty());
    }

    /// The most that a packet was late by in the retail captures is 2,886.
    #[test]
    fn a_long_burst_can_arrive_newest_first() {
        let mut window = PacketKeys::new(SEED);
        for (sequence, key) in keys(2_887).rev() {
            assert!(window.use_up(sequence, key), "{sequence}");
        }
    }

    #[test]
    fn lost_packets_do_not_lock_the_client_out() {
        let mut window = PacketKeys::new(SEED);
        let received = keys(50_000).filter(|(sequence, _)| sequence % AHEAD == 0);
        for (sequence, key) in received {
            assert!(window.use_up(sequence, key), "{sequence}");
            assert!(window.keys.len() <= (BEHIND + 1) as usize);
            // Nor do they or made-up packets use up a lot of memory.
            assert!(!window.use_up(sequence + AHEAD, 0xBAD));
            assert!(window.keys.len() <= (BEHIND + 1 + AHEAD) as usize);
        }
        let bytes = window.keys.capacity() * size_of::<Option<[u8; 4]>>();
        assert!(bytes <= 40 * 1024, "{bytes}");
    }

    #[test]
    fn a_packet_can_only_be_so_far_ahead() {
        let mut window = PacketKeys::new(SEED);
        let all: Vec<_> = keys(AHEAD + 1).collect();
        let (newest, first_key) = all[0];
        assert!(window.use_up(newest, first_key));
        let mut other = PacketKeys::new(SEED);
        assert!(other.use_up(newest, first_key));

        let (sequence, key) = all[AHEAD as usize];
        assert_eq!(sequence, newest + AHEAD);
        assert!(window.use_up(sequence, key));

        let (sequence, key) = keys(AHEAD + 2).next_back().unwrap();
        assert!(!other.use_up(sequence, key));
    }

    #[test]
    fn a_late_packet_is_only_accepted_for_so_long() {
        let all: Vec<_> = keys(BEHIND + 2).collect();
        let mut window = PacketKeys::new(SEED);
        for (sequence, key) in &all[2..] {
            assert!(window.use_up(*sequence, *key));
        }
        let [(first, first_key), (second, second_key)] = [all[0], all[1]];
        assert!(!window.use_up(first, first_key));
        assert!(window.use_up(second, second_key));
    }

    #[test]
    fn wrong_keys_and_numbers_change_nothing() {
        let mut window = PacketKeys::new(SEED);
        for sequence in (0..5000).chain([u32::MAX - 1, u32::MAX]) {
            assert!(!window.use_up(sequence, 0xBAD));
        }
        assert!(window.keys.len() <= AHEAD as usize);
        for (sequence, key) in keys(5000) {
            assert!(!window.use_up(sequence, !key));
            assert!(window.use_up(sequence, key), "{sequence}");
        }
    }

    #[test]
    fn sequence_numbers_can_run_out() {
        let mut window = PacketKeys {
            next: u32::MAX.into(),
            newest: u32::MAX - 1,
            ..PacketKeys::new(SEED)
        };
        let (_, key) = keys(1).next().unwrap();
        assert!(window.use_up(u32::MAX, key));
        assert!(!window.use_up(u32::MAX, key));
    }

    #[test]
    fn a_key_only_works_for_its_own_packet() {
        let mut window = PacketKeys::new(SEED);
        let (sequence, key) = keys(1).next().unwrap();
        assert!(!window.use_up(sequence + 1, key));
        assert!(window.use_up(sequence, key));
    }
}
