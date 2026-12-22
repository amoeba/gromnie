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
    if limit == Some(0) {
        return Ok(());
    }
    let mut assembler = MessageAssembler::default();
    let mut next_id = 0usize;
    let mut batch = Vec::new();
    for packet in pcap::open(path).with_context(|| format!("open pcap {path}"))? {
        batch.clear();
        assembler.ingest_packet(&packet?.data, &mut batch)?;
        for msg in &batch {
            print_message(next_id, msg, raw);
            next_id += 1;
            if limit.is_some_and(|l| next_id >= l) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct MessageAssembler {
    pending: HashMap<(&'static str, u32), Pending>,
}

impl MessageAssembler {
    /// Extract and assemble AC messages from one raw pcap packet. Direction is
    /// part of the fragment key so concurrent C2S/S2C streams can reuse
    /// sequence numbers.
    fn ingest_packet(&mut self, packet: &[u8], messages: &mut Vec<PcapMessage>) -> Result<()> {
        for (direction, payload) in udp_payloads(packet)? {
            self.ingest_payload(direction, payload, messages)?;
        }
        Ok(())
    }

    fn ingest_payload(
        &mut self,
        direction: &'static str,
        payload: &[u8],
        messages: &mut Vec<PcapMessage>,
    ) -> Result<()> {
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

            pos = skip_optional_headers(direction, payload, pos, flags, end);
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
                    let entry = self.pending.entry(key).or_insert_with(|| Pending {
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
                        let done = self.pending.remove(&key).expect("pending entry");
                        let data: Vec<u8> = done
                            .parts
                            .into_iter()
                            .flat_map(|p| p.unwrap_or_default())
                            .collect();
                        let opcode = le_u32(&data, 0).unwrap_or(0);
                        messages.push(PcapMessage {
                            direction,
                            opcode,
                            name: message_name(direction, &data),
                            group: done.group,
                            fragment_sequence: frag_seq,
                            fragment_count: done.count,
                            data,
                        });
                    }
                }
            }
            if pos < end {
                pos = end;
            }
        }
        Ok(())
    }
}

/// Extract and assemble AC messages from raw pcap packet bytes (test helper).
#[cfg(test)]
fn collect_messages(packets: &[Vec<u8>], limit: Option<usize>) -> Result<Vec<PcapMessage>> {
    let mut assembler = MessageAssembler::default();
    let mut messages = Vec::new();
    if limit == Some(0) {
        return Ok(messages);
    }

    for packet in packets {
        assembler.ingest_packet(packet, &mut messages)?;
        if let Some(limit) = limit
            && messages.len() >= limit
        {
            messages.truncate(limit);
            return Ok(messages);
        }
    }
    Ok(messages)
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
    // Standard Ethernet IPv4 has ethertype 0x0800 at bytes 12..14. The
    // 4-byte-prefixed variant used by aclog starts its IPv4 header at byte 4
    // (0x45). Check Ethernet first so a destination MAC byte equal to 0x45
    // cannot misclassify a normal capture.
    let ip_offset = if packet.len() >= 14
        && packet[12] == 0x08
        && packet[13] == 0x00
        && packet.len() >= 14 + 20
        && packet[14] & 0xF0 == 0x40
    {
        14
    } else if packet.len() >= 4 + 20 && packet[4] == 0x45 {
        4
    } else {
        return Ok(Vec::new());
    };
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

fn skip_optional_headers(
    direction: &str,
    payload: &[u8],
    mut pos: usize,
    flags: u32,
    end: usize,
) -> usize {
    // Match the C2S and S2C schemas separately (asheron-rs protocol.xml).
    if direction == "S2C" {
        if flags & FLAG_ACK_SEQUENCE != 0 {
            pos += 4;
        }
        if flags & 0x200 != 0 {
            pos += 16; // LogonServerAddr
        }
        if flags & FLAG_REFERRAL != 0 {
            // Cookie (8) + SocketAddress (16) + IdServer (2) + alignment (2)
            // + Unknown (4) = 32 bytes.
            pos += 32;
        }
        if flags & FLAG_CONNECT_REQUEST != 0 {
            pos += 32;
        }
        if flags & FLAG_NET_ERROR != 0 {
            pos += 8;
        }
        if flags & FLAG_NET_ERROR_DISCONNECT != 0 {
            pos += 8;
        }
        if flags & FLAG_ECHO_RESPONSE != 0 {
            pos += 8;
        }
    } else {
        if flags & 0x100 != 0 {
            pos += 8; // ServerSwitch
        }
        if flags & 0x1000 != 0
            && let Ok(n) = le_u32(payload, pos)
        {
            pos += 4 + (n as usize) * 4; // RequestRetransmit
        }
        if flags & 0x2000 != 0
            && let Ok(n) = le_u32(payload, pos)
        {
            pos += 4 + (n as usize) * 4; // RejectRetransmit
        }
        if flags & FLAG_ACK_SEQUENCE != 0 {
            pos += 4;
        }
        if flags & FLAG_WORLD_LOGIN_REQUEST != 0 {
            pos += 8;
        }
        if flags & FLAG_CONNECT_RESPONSE != 0 {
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
        if flags & FLAG_FLOW != 0 {
            pos += 6;
        }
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

        let flags = 0x200 | FLAG_REFERRAL | FLAG_ACK_SEQUENCE;
        assert_eq!(
            skip_optional_headers("S2C", &buf, 0, flags, buf.len()),
            16 + 32 + 4
        );

        let flags = 0x100
            | 0x1000
            | 0x2000
            | FLAG_ACK_SEQUENCE
            | FLAG_WORLD_LOGIN_REQUEST
            | FLAG_CONNECT_RESPONSE
            | FLAG_CICMDCOMMAND
            | FLAG_TIME_SYNC
            | FLAG_ECHO_REQUEST
            | FLAG_FLOW;
        assert_eq!(
            skip_optional_headers("C2S", &buf, 0, flags, buf.len()),
            8 + 4 + 4 + 4 + 8 + 8 + 8 + 8 + 4 + 6
        );
    }

    fn ethernet_udp_packet(c2s: bool, payload: &[u8]) -> Vec<u8> {
        let mut ethernet = vec![0u8; 14];
        // Destination MAC whose fifth byte is 0x45 (regression for detection).
        ethernet[4] = 0x45;
        ethernet[12] = 0x08;
        ethernet[13] = 0x00;

        let udp_len = 8 + payload.len();
        let ip_len = 20 + udp_len;
        let mut ip = vec![0u8; 20];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
        ip[9] = 17;
        let (src_port, dst_port): (u16, u16) = if c2s { (12345, 9000) } else { (9000, 12345) };
        ip[12..14].copy_from_slice(&[0x40, 17]);

        let mut udp = vec![0u8; 8];
        udp[0..2].copy_from_slice(&src_port.to_be_bytes());
        udp[2..4].copy_from_slice(&dst_port.to_be_bytes());
        udp[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());

        let mut packet = ethernet;
        packet.extend_from_slice(&ip);
        packet.extend_from_slice(&udp);
        packet.extend_from_slice(payload);
        packet
    }

    fn fragment(seq: u32, count: u16, index: u16, group: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&((16 + data.len()) as u16).to_le_bytes());
        out.extend_from_slice(&index.to_le_bytes());
        out.extend_from_slice(&group.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn ac_payload(flags: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(body.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn message_bytes(opcode: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = opcode.to_le_bytes().to_vec();
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn udp_extraction_prefers_ethernet_over_prefix_false_positive() {
        let payload = ac_payload(
            FLAG_BLOB_FRAGMENTS,
            &fragment(1, 1, 0, 9, &message_bytes(0xF7DF, &[0])),
        );
        let packet = ethernet_udp_packet(false, &payload);
        let found = udp_payloads(&packet).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "S2C");
        assert_eq!(found[0].1, payload.as_slice());

        // 4-byte-prefixed layout also works.
        let mut prefixed = vec![0, 0, 0, 0];
        prefixed.extend_from_slice(&packet[14..]);
        let found = udp_payloads(&prefixed).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "S2C");
        assert_eq!(found[0].1, payload.as_slice());
    }

    #[test]
    fn assembles_fragmented_message_across_packets() {
        let blob = message_bytes(0xF7B0, &[1, 2, 3, 4, 5, 6]);
        let first = fragment(7, 2, 0, 9, &blob[..5]);
        let second = fragment(7, 2, 1, 9, &blob[5..]);
        let packet1 = ethernet_udp_packet(false, &ac_payload(FLAG_BLOB_FRAGMENTS, &first));
        let packet2 = ethernet_udp_packet(false, &ac_payload(FLAG_BLOB_FRAGMENTS, &second));

        let messages = collect_messages(&[packet1, packet2], None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].data, blob);
        assert_eq!(messages[0].opcode, 0xF7B0);
        assert_eq!(messages[0].fragment_count, 2);
    }

    #[test]
    fn reassembles_multi_fragment_packet_in_index_order() {
        let blob = message_bytes(0xF745, &[10, 11, 12, 13, 14, 15]);
        let body = [
            fragment(3, 2, 1, 10, &blob[4..]),
            fragment(3, 2, 0, 10, &blob[..4]),
        ]
        .concat();
        let packet = ethernet_udp_packet(false, &ac_payload(FLAG_BLOB_FRAGMENTS, &body));

        let messages = collect_messages(&[packet], None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].data, blob);
        assert_eq!(messages[0].opcode, 0xF745);
    }

    #[test]
    fn keeps_same_sequence_directions_separate() {
        let c2s_blob = message_bytes(0xF657, &[1, 2]);
        let s2c_blob = message_bytes(0xF7DF, &[3, 4]);
        let c2s_packet = ethernet_udp_packet(
            true,
            &ac_payload(FLAG_BLOB_FRAGMENTS, &fragment(9, 1, 0, 4, &c2s_blob)),
        );
        let s2c_packet = ethernet_udp_packet(
            false,
            &ac_payload(FLAG_BLOB_FRAGMENTS, &fragment(9, 1, 0, 9, &s2c_blob)),
        );

        let messages = collect_messages(&[c2s_packet, s2c_packet], None).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            (messages[0].direction, messages[0].data.as_slice()),
            ("C2S", c2s_blob.as_slice())
        );
        assert_eq!(
            (messages[1].direction, messages[1].data.as_slice()),
            ("S2C", s2c_blob.as_slice())
        );
    }

    #[test]
    fn limit_stops_before_extra_messages() {
        let packet = ethernet_udp_packet(
            false,
            &ac_payload(
                FLAG_BLOB_FRAGMENTS,
                &[
                    fragment(1, 1, 0, 9, &message_bytes(0xF7DF, &[0])),
                    fragment(2, 1, 0, 9, &message_bytes(0xF7DF, &[1])),
                ]
                .concat(),
            ),
        );

        assert!(
            collect_messages(std::slice::from_ref(&packet), Some(0))
                .unwrap()
                .is_empty()
        );
        let one = collect_messages(std::slice::from_ref(&packet), Some(1)).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].fragment_sequence, 1);
        let all = collect_messages(&[packet], None).unwrap();
        assert_eq!(all.len(), 2);
    }
    #[test]
    fn assembles_s2c_fragment_after_ack_and_referral_headers() {
        let blob = message_bytes(0xF7DF, &[7, 8, 9]);
        let mut body = Vec::new();
        body.extend_from_slice(&0x11223344u32.to_le_bytes()); // AckSequence
        body.extend_from_slice(&[0xAB; 32]); // ReferralHeader
        body.extend_from_slice(&fragment(5, 1, 0, 9, &blob));
        let packet = ethernet_udp_packet(
            false,
            &ac_payload(
                FLAG_ACK_SEQUENCE | FLAG_REFERRAL | FLAG_BLOB_FRAGMENTS,
                &body,
            ),
        );

        let messages = collect_messages(&[packet], None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].data, blob);
        assert_eq!(messages[0].opcode, 0xF7DF);
    }

    #[test]
    fn assembles_c2s_fragment_after_retransmit_and_ack_headers() {
        let blob = message_bytes(0xF657, &[1, 2, 3]);
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_le_bytes()); // RequestRetransmit count
        body.extend_from_slice(&77u32.to_le_bytes()); // one sequence
        body.extend_from_slice(&0x55667788u32.to_le_bytes()); // AckSequence
        body.extend_from_slice(&fragment(6, 1, 0, 4, &blob));
        let packet = ethernet_udp_packet(
            true,
            &ac_payload(0x1000 | FLAG_ACK_SEQUENCE | FLAG_BLOB_FRAGMENTS, &body),
        );

        let messages = collect_messages(&[packet], None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].data, blob);
        assert_eq!(messages[0].opcode, 0xF657);
    }
}
