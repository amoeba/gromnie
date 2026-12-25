//! What a client does so that the server accepts its packets. Clients that are
//! built on this crate use it, and so do the tests.

use std::io::Cursor;

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::network::crypto::Isaac;
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;

use crate::packet_keys::FIRST_SEQUENCE;
use crate::protocol::{Checksums, PACKET_HEADER_SIZE, safe_parse};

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
    pub fn seal(&mut self, datagram: &[u8]) -> Vec<u8> {
        let mut datagram = datagram.to_vec();
        let Some(flags) = datagram.get(4..8).and_then(|bytes| bytes.try_into().ok()) else {
            return datagram;
        };
        let mut flags = PacketHeaderFlags::from_bits_retain(u32::from_le_bytes(flags));
        let handshake = PacketHeaderFlags::LOGIN_REQUEST | PacketHeaderFlags::CONNECT_RESPONSE;
        let mut key = 0;
        if !flags.intersects(handshake)
            && let Some(isaac) = &mut self.isaac
        {
            flags |= PacketHeaderFlags::ENCRYPTED_CHECKSUM;
            key = isaac.next_key();
            datagram[4..8].copy_from_slice(&flags.bits().to_le_bytes());
            datagram[..4].copy_from_slice(&self.next_sequence.to_le_bytes());
            self.next_sequence += 1;
        }
        if datagram.len() >= PACKET_HEADER_SIZE
            && let Some(checksums) = Checksums::of(&datagram)
        {
            datagram[8..12].copy_from_slice(&checksums.seal(key).to_le_bytes());
        }
        datagram
    }
}
