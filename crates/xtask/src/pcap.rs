//! Concise PCAP inspector for AC UDP captures.
//!
//! Uses asheron-rs's pcap reader and opcode enums, but does its own fragment
//! assembly (per direction, with actual payload lengths) and prints one line
//! per complete message. This avoids the noisy CLI tracing and the
//! direction-collision/padded-length issues in asheron-rs's FragmentAssembler.

use std::collections::HashMap;
use std::io;

use anyhow::{Context, Result};
use asheron_rs::enums::{C2SMessage, GameAction, GameEvent, S2CMessage};
use asheron_rs::network::pcap;

const FLAG_BLOB_FRAGMENTS: u32 = 0x0000_0004;
const FLAG_REFERRAL: u32 = 0x0000_0800;
const FLAG_ACK_SEQUENCE: u32 = 0x0000_4000;
const FLAG_LOGIN_REQUEST: u32 = 0x0001_0000;
const FLAG_WORLD_LOGIN_REQUEST: u32 = 0x0002_0000;
const FLAG_CONNECT_REQUEST: u32 = 0x0004_0000;
const FLAG_CONNECT_RESPONSE: u32 = 0x0008_0000;
const FLAG_NET_ERROR: u32 = 0x0010_0000;
const FLAG_NET_ERROR_DISCONNECT: u32 = 0x0020_0000;
const FLAG_CICMDCOMMAND: u32 = 0x0040_0000;
const FLAG_TIME_SYNC: u32 = 0x0100_0000;
const FLAG_ECHO_REQUEST: u32 = 0x0200_0000;
const FLAG_ECHO_RESPONSE: u32 = 0x0400_0000;
const FLAG_FLOW: u32 = 0x0800_0000;

struct Pending {
    count: u16,
    parts: Vec<Option<Vec<u8>>>,
    group: u16,
}

struct PcapMessage {
    direction: &'static str,
    opcode: u32,
    name: String,
    group: u16,
    fragment_sequence: u32,
    fragment_count: u16,
    data: Vec<u8>,
}

pub fn inspect(path: &str, raw: bool, limit: Option<usize>) -> Result<()> {
    let mut pending: HashMap<(&'static str, u32), Pending> = HashMap::new();
    let mut next_id = 0usize;

    for packet in pcap::open(path).with_context(|| format!("open pcap {path}"))? {
        let packet = packet?;
        for (direction, payload) in udp_payloads(&packet.data)? {
            let mut pos = 0usize;
            while pos + 20 <= payload.len() {
                let flags = le_u32(payload, pos + 4)?;
                let size = le_u16(payload, pos + 16)? as usize;
                let start = pos;
                let end = start + 20 + size;
                if end > payload.len() {
                    break;
                }
                pos += 20;

                pos = skip_optional_headers(payload, pos, flags, end);
                if flags & FLAG_LOGIN_REQUEST != 0 {
                    pos = end;
                    continue;
                }
                if flags & FLAG_BLOB_FRAGMENTS != 0 {
                    while pos + 16 <= end {
                        let frag_seq = le_u32(payload, pos)?;
                        let _frag_id = le_u32(payload, pos + 4)?;
                        let count = le_u16(payload, pos + 8)?;
                        let frag_size = le_u16(payload, pos + 10)? as usize;
                        let index = le_u16(payload, pos + 12)? as usize;
                        let group = le_u16(payload, pos + 14)?;
                        pos += 16;
                        if frag_size < 16 || pos + (frag_size - 16) > end {
                            break;
                        }
                        let data = payload[pos..pos + frag_size - 16].to_vec();
                        pos += frag_size - 16;

                        let key = (direction, frag_seq);
                        let entry = pending.entry(key).or_insert_with(|| Pending {
                            count,
                            parts: vec![None; count as usize],
                            group,
                        });
                        if entry.parts.len() != count as usize {
                            entry.count = count;
                            entry.parts = vec![None; count as usize];
                        }
                        if index < entry.parts.len() {
                            entry.parts[index] = Some(data);
                        }
                        if entry.parts.iter().all(Option::is_some) {
                            let done = pending.remove(&key).expect("pending entry");
                            let data: Vec<u8> = done
                                .parts
                                .into_iter()
                                .flat_map(|p| p.unwrap_or_default())
                                .collect();
                            let opcode = le_u32(&data, 0).unwrap_or(0);
                            let msg = PcapMessage {
                                direction,
                                opcode,
                                name: message_name(direction, &data),
                                group: done.group,
                                fragment_sequence: frag_seq,
                                fragment_count: done.count,
                                data,
                            };
                            if limit.is_some_and(|l| next_id >= l) {
                                return Ok(());
                            }
                            print_message(next_id, &msg, raw);
                            next_id += 1;
                        }
                    }
                }
                if pos < end {
                    pos = end;
                }
            }
        }
    }
    Ok(())
}

fn print_message(id: usize, msg: &PcapMessage, raw: bool) {
    println!(
        "{id:>3} {:2} op=0x{:04X} {:<36} len={:<4} seq={:<4} group=0x{:X} frags={}",
        msg.direction,
        msg.opcode,
        msg.name,
        msg.data.len(),
        msg.fragment_sequence,
        msg.group,
        msg.fragment_count
    );
    if raw {
        let hex: String = msg
            .data
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        println!("     {hex}");
    }
}

fn message_name(direction: &str, data: &[u8]) -> String {
    let Some(opcode) = data
        .get(0..4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        return "Unknown".to_string();
    };

    if opcode == 0xF7B0 && data.len() >= 16 {
        let event = u32::from_le_bytes(data[12..16].try_into().unwrap());
        let inner = GameEvent::try_from(event)
            .map(|e| e.to_string())
            .unwrap_or_else(|_| format!("0x{event:04X}"));
        return format!("OrderedGameEvent({inner})");
    }
    if opcode == 0xF7B1 && data.len() >= 12 {
        let action = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let inner = GameAction::try_from(action)
            .map(|a| a.to_string())
            .unwrap_or_else(|_| format!("0x{action:04X}"));
        return format!("OrderedGameAction({inner})");
    }

    if direction == "C2S" {
        C2SMessage::try_from(opcode)
            .map(|m| m.to_string())
            .unwrap_or_else(|_| format!("Unknown(0x{opcode:04X})"))
    } else {
        S2CMessage::try_from(opcode)
            .map(|m| m.to_string())
            .unwrap_or_else(|_| format!("Unknown(0x{opcode:04X})"))
    }
}

fn udp_payloads(packet: &[u8]) -> Result<Vec<(&'static str, &[u8])>> {
    // Standard libpcap Ethernet, or the 4-byte-prefixed variant used by aclog.
    let has_prefix = packet.len() > 4 && packet[4] == 0x45;
    let ip_offset = if has_prefix { 4 } else { 14 };
    if packet.len() < ip_offset + 20 {
        return Ok(Vec::new());
    }
    let ip = &packet[ip_offset..];
    let ihl = ((ip[0] & 0x0F) as usize) * 4;
    if ip.len() < ihl + 8 || ip[9] != 17 {
        return Ok(Vec::new());
    }
    let udp = &ip[ihl..];
    let src_port = u16::from_be_bytes([udp[0], udp[1]]);
    let dst_port = u16::from_be_bytes([udp[2], udp[3]]);
    let udp_len = u16::from_be_bytes([udp[4], udp[5]]) as usize;
    if udp_len < 8 || udp.len() < udp_len {
        return Ok(Vec::new());
    }
    let payload = &udp[8..udp_len];
    if payload.len() < 20 {
        return Ok(Vec::new());
    }
    let direction = if dst_port == 9000 || src_port == 12345 {
        "C2S"
    } else {
        "S2C"
    };
    Ok(vec![(direction, payload)])
}

fn skip_optional_headers(payload: &[u8], mut pos: usize, flags: u32, end: usize) -> usize {
    // Order matches ACE PacketHeaderOptional / asheron-rs packet parser.
    if flags & 0x100 != 0 {
        pos += 8;
    }
    if flags & 0x200 != 0 {
        pos += 16;
    }
    if flags & 0x1000 != 0
        && let Ok(n) = le_u32(payload, pos)
    {
        pos += 4 + (n as usize) * 4;
    }
    if flags & 0x2000 != 0
        && let Ok(n) = le_u32(payload, pos)
    {
        pos += 4 + (n as usize) * 4;
    }
    if flags & FLAG_REFERRAL != 0 {
        // Cookie (8) + SocketAddress (16) + IdServer (2) + DWORD alignment (2)
        // + Unknown (4) = 32 bytes.
        pos += 32;
    }
    if flags & FLAG_ACK_SEQUENCE != 0 {
        pos += 4;
    }
    if flags & FLAG_WORLD_LOGIN_REQUEST != 0 {
        pos += 8;
    }
    if flags & FLAG_CONNECT_REQUEST != 0 {
        pos += 32;
    }
    if flags & FLAG_CONNECT_RESPONSE != 0 {
        pos += 8;
    }
    if flags & FLAG_NET_ERROR != 0 {
        pos += 8;
    }
    if flags & FLAG_NET_ERROR_DISCONNECT != 0 {
        pos += 8;
    }
    if flags & FLAG_CICMDCOMMAND != 0 {
        pos += 8;
    }
    if flags & FLAG_TIME_SYNC != 0 {
        pos += 8;
    }
    if flags & FLAG_ECHO_REQUEST != 0 {
        pos += 4;
    }
    if flags & FLAG_ECHO_RESPONSE != 0 {
        pos += 8;
    }
    if flags & FLAG_FLOW != 0 {
        pos += 6;
    }
    pos.min(end)
}

fn le_u16(data: &[u8], offset: usize) -> io::Result<u16> {
    data.get(offset..offset + 2)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "short u16"))
}

fn le_u32(data: &[u8], offset: usize) -> io::Result<u32> {
    data.get(offset..offset + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "short u32"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_optional_headers_handles_referral_and_all_optional_headers() {
        let buf = vec![0u8; 256];

        let flags = 0x100 | 0x200 | FLAG_REFERRAL | FLAG_ACK_SEQUENCE;
        assert_eq!(
            skip_optional_headers(&buf, 0, flags, buf.len()),
            8 + 16 + 32 + 4
        );

        let flags = 0x1000 | 0x2000 | FLAG_REFERRAL;
        assert_eq!(skip_optional_headers(&buf, 0, flags, buf.len()), 4 + 4 + 32);
    }
}
