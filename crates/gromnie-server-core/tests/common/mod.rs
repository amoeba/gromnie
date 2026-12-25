//! What several test binaries need to read the server's replies.

use std::collections::HashMap;

/// The opcode and payload of every message in `datagrams`, put back together
/// from its fragments. A datagram without any counts as opcode 0.
#[allow(dead_code)]
pub fn messages(datagrams: &[Vec<u8>]) -> Vec<(u32, Vec<u8>)> {
    let mut partial: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut messages = Vec::new();
    for datagram in datagrams {
        let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
        if flags & 4 == 0 {
            messages.push((0, Vec::new()));
            continue;
        }
        let mut rest = &datagram[20..];
        while !rest.is_empty() {
            let u16_at = |at: usize| u16::from_le_bytes([rest[at], rest[at + 1]]);
            let sequence = u32::from_le_bytes(rest[..4].try_into().unwrap());
            let (count, size, index) = (u16_at(8), u16_at(10) as usize, u16_at(12));
            let data = partial.entry(sequence).or_default();
            data.extend_from_slice(&rest[16..size]); // The server sends them in order
            if index + 1 == count {
                let data = partial.remove(&sequence).unwrap();
                let opcode = u32::from_le_bytes(data[..4].try_into().unwrap());
                messages.push((opcode, data[4..].to_vec()));
            }
            rest = &rest[size..];
        }
    }
    messages
}

/// Change Login_PlayerDescription so that asheron-rs can read it. Its `SkillId`
/// doesn't have Shield (48), so this makes that Challenge (53), which isn't in
/// use.
#[allow(dead_code)]
pub fn readable_description(description: &[u8]) -> Vec<u8> {
    // The number, no ranks, the 1 that's always there, and untrained.
    let shield = [48, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0];
    let mut description = description.to_vec();
    let found = description.windows(shield.len()).position(|w| w == shield);
    description[found.expect("Shield is in there")] = 53;
    description
}
