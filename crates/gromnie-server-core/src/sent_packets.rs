//! The packets that a client may still ask for, as they can get lost on the way.
//!
//! Each one keeps its sequence number and key when it's sent again. The client
//! works out the key of a packet that it misses as soon as it sees a newer one,
//! so the keys of both sides stay in step.

use std::collections::VecDeque;

use crate::protocol::resend_s2c_packet;
use crate::throttle::Throttle;

/// How long a packet is kept, in seconds. It's the same in ACE
/// (`cachedPacketRetentionTime` in NetworkSession.cs).
const KEPT_SECONDS: f64 = 120.0;

/// How many are kept for a client. In the retail captures of five servers, one that
/// was sent again was up to 4,057 packets old.
const MOST_KEPT: usize = 4096;

/// How many bytes they can take, so that clients which acknowledge nothing can't use
/// up the memory. Most packets are much shorter than the limit of 484 bytes.
const MOST_BYTES: usize = 1024 * 1024;

/// How often a packet is sent again for requests that anyone could have sent. In the
/// same captures, no packet arrived again more often.
const MOST_WITHOUT_PROOF: u8 = 15;

/// The most that a retail client asks for at once (`ReceiverData::GetNaks` in the
/// build of 2013), and also the most that one did in the retail captures.
const MOST_AT_ONCE: usize = 114;

/// How often a client can ask: this many times at once, and then once per
/// interval, in seconds. Retail clients wait that long before they ask again
/// (`SharedNet::EnqueueNaks`). Two of their requests can arrive together.
const REQUESTS: (u32, f64) = (2, 0.6);

struct SentPacket {
    sequence: u32,
    sent_at: f64,
    datagram: Vec<u8>,
    /// How often it was sent again without proof that the client asked.
    without_proof: u8,
}

pub(crate) struct SentPackets {
    /// The oldest is first, so they're in the order of their numbers.
    packets: VecDeque<SentPacket>,
    /// The size of all of them.
    bytes: usize,
    /// The number in the client's last acknowledgment.
    acknowledged: Option<u32>,
    requests: Throttle,
    /// The same for requests that anyone could have sent. They're counted on their
    /// own, so that nobody can use up those of the client.
    plain_requests: Throttle,
}

/// What a client gets for its request.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Resent {
    pub(crate) datagrams: Vec<Vec<u8>>,
    /// The packets that it asked for, but that aren't there anymore.
    pub(crate) missing: Vec<u32>,
}

impl SentPackets {
    pub(crate) fn new() -> Self {
        Self {
            packets: VecDeque::new(),
            bytes: 0,
            acknowledged: None,
            requests: Throttle::new(REQUESTS.0, REQUESTS.1),
            plain_requests: Throttle::new(REQUESTS.0, REQUESTS.1),
        }
    }

    pub(crate) fn add(&mut self, now: f64, sequence: u32, datagram: &[u8]) {
        let is_old = |packet: &SentPacket| now - packet.sent_at > KEPT_SECONDS;
        while self.packets.len() >= MOST_KEPT
            || self.bytes + datagram.len() > MOST_BYTES
            || self.packets.front().is_some_and(is_old)
        {
            if !self.forget_oldest() {
                break;
            }
        }
        self.bytes += datagram.len();
        self.packets.push_back(SentPacket {
            sequence,
            sent_at: now,
            datagram: datagram.to_vec(),
            without_proof: 0,
        });
    }

    /// Returns whether there was one.
    fn forget_oldest(&mut self) -> bool {
        let oldest = self.packets.pop_front();
        self.bytes -= oldest.as_ref().map_or(0, |packet| packet.datagram.len());
        oldest.is_some()
    }

    /// The client has all packets before this one.
    pub(crate) fn acknowledge(&mut self, sequence: u32) {
        self.acknowledged = Some(sequence);
        self.forget_before(sequence);
    }

    /// The last one that the client named itself.
    pub(crate) fn acknowledged(&self) -> Option<u32> {
        self.acknowledged
    }

    /// Like the retail client and ACE, this keeps the one that's named.
    fn forget_before(&mut self, sequence: u32) {
        while self
            .packets
            .front()
            .is_some_and(|packet| packet.sequence < sequence)
        {
            self.forget_oldest();
        }
    }

    /// Answer a request for these packets. `proven` says that it's surely from the
    /// client. Returns nothing if it asks too often.
    pub(crate) fn resend(
        &mut self,
        now: f64,
        time: u16,
        sequences: &[u32],
        proven: bool,
    ) -> Option<Resent> {
        let requests = if proven {
            &mut self.requests
        } else {
            &mut self.plain_requests
        };
        if !requests.allow(now, "") {
            return None;
        }
        let mut wanted = sequences[..sequences.len().min(MOST_AT_ONCE)].to_vec();
        wanted.sort_unstable();
        wanted.dedup();
        // The client asks for all that it misses, or for the oldest of them. So it
        // has everything before the first one.
        if let Some(first) = wanted.first().filter(|_| proven) {
            self.forget_before(*first);
        }
        let mut resent = Resent::default();
        for sequence in wanted {
            let found = self
                .packets
                .binary_search_by_key(&sequence, |packet| packet.sequence);
            let Ok(index) = found else {
                resent.missing.push(sequence);
                continue;
            };
            let packet = &mut self.packets[index];
            if !proven {
                if packet.without_proof == MOST_WITHOUT_PROOF {
                    continue;
                }
                packet.without_proof += 1;
            }
            resent
                .datagrams
                .extend(resend_s2c_packet(&packet.datagram, time));
        }
        Some(resent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATAGRAM: [u8; 24] = [0; 24];

    fn sent(sequences: impl IntoIterator<Item = u32>) -> SentPackets {
        let mut sent = SentPackets::new();
        for sequence in sequences {
            sent.add(0.0, sequence, &DATAGRAM);
        }
        sent
    }

    fn missing(sent: &mut SentPackets, now: f64, sequences: &[u32]) -> Vec<u32> {
        sent.resend(now, 0, sequences, true).unwrap().missing
    }

    #[test]
    fn a_client_that_acknowledges_nothing_does_not_use_up_memory() {
        let newest = 10_000;
        let mut sent = sent(2..=newest);
        assert_eq!(sent.packets.len(), MOST_KEPT);
        let oldest = newest + 1 - MOST_KEPT as u32;
        assert_eq!(missing(&mut sent, 0.0, &[oldest - 1, oldest]), [oldest - 1]);
    }

    #[test]
    fn long_packets_do_not_use_up_memory_either() {
        let mut sent = SentPackets::new();
        for sequence in 2..=MOST_KEPT as u32 {
            sent.add(0.0, sequence, &[0; 484]);
        }
        assert_eq!(sent.packets.len(), MOST_BYTES / 484);
        assert_eq!(sent.bytes, sent.packets.len() * 484);
        sent.acknowledge(u32::MAX);
        assert_eq!((sent.packets.len(), sent.bytes), (0, 0));
    }

    #[test]
    fn a_packet_is_only_sent_so_often_without_proof() {
        let mut sent = sent([2]);
        let mut resent = 0;
        for i in 0..100 {
            let answer = sent.resend(f64::from(i), 0, &[2], false).unwrap();
            resent += answer.datagrams.len();
        }
        assert_eq!(resent, usize::from(MOST_WITHOUT_PROOF));
        let answer = sent.resend(100.0, 0, &[2], true).unwrap();
        assert_eq!(answer.datagrams.len(), 1);
    }

    #[test]
    fn packets_are_not_kept_for_long() {
        let mut sent = sent([2, 3]);
        sent.add(KEPT_SECONDS, 4, &DATAGRAM);
        assert!(missing(&mut sent, KEPT_SECONDS, &[2, 3, 4]).is_empty());
        sent.add(KEPT_SECONDS + 1.0, 5, &DATAGRAM);
        let now = KEPT_SECONDS + 1.0;
        assert_eq!(missing(&mut sent, now, &[2, 3, 4, 5]), [2, 3]);
    }

    #[test]
    fn a_request_without_proof_forgets_nothing() {
        let mut sent = sent([2, 3, 4]);
        sent.resend(0.0, 0, &[4], false);
        assert!(missing(&mut sent, 0.0, &[2, 3, 4]).is_empty());
    }
}
