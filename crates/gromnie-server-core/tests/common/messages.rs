//! Reading the server's replies. The tests of other crates use this too.

use std::collections::HashMap;

/// The queue that retail sent a message in. The retail client drops a message
/// that comes in another one.
pub fn queue_of(opcode: u32) -> u16 {
    match opcode {
        0xF7DE => 4,                                      // Chat channels
        0xF7E2..=0xF7EB => 5,                             // Data files
        0xF619 | 0xF625 | 0xF745..=0xF755 | 0xF7DB => 10, // Objects, how they move, and effects
        _ => 9,
    }
}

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
                assert_eq!(u16_at(14), queue_of(opcode), "queue of 0x{opcode:04X}");
                messages.push((opcode, data[4..].to_vec()));
            }
            rest = &rest[size..];
        }
    }
    messages
}
