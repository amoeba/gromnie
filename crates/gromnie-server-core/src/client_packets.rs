//! What a client does so that the server accepts its packets. Clients that are
//! built on this crate use it, and so do the tests.

use std::io::Cursor;

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::network::crypto::Isaac;
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;

use crate::packet_keys::FIRST_SEQUENCE;
use crate::protocol::{Checksums, safe_parse};

/// Gives a client's packets their checksums and sequence numbers.
pub struct PacketSealer {
    /// Set once the server sent its seed.
    isaac: Option<Isaac>,
    seed: Option<u32>,
    next_sequence: u32,
}

impl Default for PacketSealer {
    fn default() -> Self {
        Self {
            isaac: None,
            seed: None,
            next_sequence: FIRST_SEQUENCE,
        }
    }
}

impl PacketSealer {
    /// Look at a datagram from the server, as its ConnectRequest has the seed
    /// of the keys. The server can repeat it, which doesn't start them over.
    /// The other datagrams don't matter.
    pub fn receive(&mut self, datagram: &[u8]) {
        let request = safe_parse(|| {
            let packet = S2CPacket::read(&mut Cursor::new(datagram)).ok()?;
            packet.connect_request
        });
        if let Some(request) = request
            && self.seed != Some(request.incoming_seed)
        {
            *self = Self {
                isaac: Some(Isaac::new(request.incoming_seed)),
                seed: Some(request.incoming_seed),
                ..Self::default()
            };
        }
    }

    /// Finish a packet, whose sequence number and checksum don't matter yet.
    /// Those of the handshake get a plain checksum. All others get an encrypted
    /// one, and the next sequence number.
    ///
    /// The server drops packets that are too long or make no sense. Those are
    /// returned as they are, and don't use up a number.
    pub fn seal(&mut self, datagram: &[u8]) -> Vec<u8> {
        self.try_seal(datagram).unwrap_or_else(|| datagram.to_vec())
    }

    fn try_seal(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        let mut sealed = datagram.to_vec();
        let flags = u32::from_le_bytes(*datagram.get(4..)?.first_chunk()?);
        let mut flags = PacketHeaderFlags::from_bits_retain(flags);
        let handshake = PacketHeaderFlags::LOGIN_REQUEST | PacketHeaderFlags::CONNECT_RESPONSE;
        let isaac = self.isaac.as_mut().filter(|_| !flags.intersects(handshake));
        if isaac.is_some() {
            flags |= PacketHeaderFlags::ENCRYPTED_CHECKSUM;
            sealed[..4].copy_from_slice(&self.next_sequence.to_le_bytes());
            sealed[4..8].copy_from_slice(&flags.bits().to_le_bytes());
        }
        let checksums = Checksums::of(&sealed)?;
        let key = isaac.map_or(0, |isaac| {
            self.next_sequence += 1;
            isaac.next_key()
        });
        sealed[8..12].copy_from_slice(&checksums.seal(key).to_le_bytes());
        Some(sealed)
    }
}
