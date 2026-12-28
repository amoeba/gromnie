//! What the server tells clients about the packets that it got from them.

#[allow(dead_code)]
mod common;

use std::time::Duration;

use asheron_rs::enums::PacketHeaderFlags;
use common::*;
use gromnie_server_core::client_packets::PacketSealer;

const ACK: u32 = PacketHeaderFlags::ACK_SEQUENCE.bits();
const TIME_SYNC: u32 = PacketHeaderFlags::TIME_SYNC.bits();
const DISCONNECT: u32 = PacketHeaderFlags::DISCONNECT.bits();

fn u32_at(datagram: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(datagram[at..at + 4].try_into().unwrap())
}

fn ping() -> Vec<u8> {
    packet(TIME_SYNC, &[0; 8])
}

/// Send something to the server. Returns its number, and the last one of the answer.
async fn send(player: &mut Player, datagram: Vec<u8>) -> (u32, Option<u32>) {
    let datagram = player.sealer.seal(&datagram);
    let replies = player.conn.handle_datagram(&datagram).await;
    let last = replies.last().map(|reply| u32_at(reply, 0));
    (u32_at(&datagram, 0), last)
}

/// Wait as a host does. Returns how long that took in seconds, and the packet's number
/// that the server names.
fn acknowledged(server: &Server, player: &mut Player) -> (f64, u32) {
    let left = player.conn.acknowledges_in().expect("nothing is due");
    server.wait_millis(left.as_nanos().div_ceil(1_000_000) as u64);
    let sent = player.conn.acknowledge();
    let [datagram] = &sent[..] else {
        panic!("expected one packet: {sent:?}");
    };
    assert_eq!(u32_at(datagram, 4), ACK);
    assert_eq!(datagram.len(), 24);
    (left.as_secs_f64(), u32_at(datagram, 20))
}

async fn in_world(server: &Server) -> Player {
    let ari = server.add("ari", "Ari").await;
    let mut ari = server.enter("ari", ari).await;
    // What came while entering
    acknowledged(server, &mut ari);
    ari
}

/// In the captures of retail servers, almost all came 2.0 seconds after the one before.
#[tokio::test]
async fn packets_are_acknowledged_every_two_seconds() {
    let server = Server::new();
    let mut ari = in_world(&server).await;
    for _ in 0..3 {
        send(&mut ari, ping()).await;
        server.wait_millis(500);
        let (_, answer) = send(&mut ari, talk("Hello")).await;
        let (newest, _) = send(&mut ari, ping()).await;
        assert!(answer.is_some());
        let (waited, named) = acknowledged(&server, &mut ari);
        assert!((waited - 1.5).abs() < 0.01, "{waited}");
        assert_eq!(named, newest);
    }
}

/// It's a repeated number of the server's, so no key is used up for it.
#[tokio::test]
async fn an_acknowledgment_repeats_the_number_of_the_last_packet() {
    let server = Server::new();
    let mut ari = in_world(&server).await;
    let (_, last) = send(&mut ari, talk("Hello")).await;
    server.wait(2);
    let sent = ari.conn.acknowledge();
    assert_eq!(u32_at(&sent[0], 0), last.unwrap());
    let (_, next) = send(&mut ari, talk("Hello")).await;
    assert_eq!(next, last.map(|last| last + 1));
}

/// In 1,457 of 1,501 cases, retail servers repeated the last one then.
#[tokio::test]
async fn a_client_that_sends_nothing_gets_the_same_again() {
    let server = Server::new();
    let mut ari = in_world(&server).await;
    let (newest, _) = send(&mut ari, ping()).await;
    for _ in 0..3 {
        let (waited, named) = acknowledged(&server, &mut ari);
        assert!((waited - 2.0).abs() < 0.01, "{waited}");
        assert_eq!(named, newest);
    }
    server.wait(1);
    assert!(ari.conn.acknowledge().is_empty(), "it isn't time yet");
}

#[tokio::test]
async fn an_older_packet_that_comes_late_changes_nothing() {
    let server = Server::new();
    let mut ari = in_world(&server).await;
    let late = ari.sealer.seal(&ping());
    let (newest, _) = send(&mut ari, ping()).await;
    ari.conn.handle_datagram(&late).await;
    assert_eq!(acknowledged(&server, &mut ari).1, newest);
}

/// Anyone could have sent these, and they could have any number.
#[tokio::test]
async fn made_up_packets_are_not_acknowledged() {
    let server = Server::new();
    let mut ari = in_world(&server).await;
    let (newest, _) = send(&mut ari, ping()).await;
    let made_up = PacketSealer::default().seal(&packet(ACK, &[0; 4]));
    ari.conn.handle_datagram(&made_up).await;
    let mut wrong_key = ari.sealer.seal(&ping());
    wrong_key[8] ^= 1;
    ari.conn.handle_datagram(&wrong_key).await;
    assert_eq!(acknowledged(&server, &mut ari).1, newest);
}

#[tokio::test]
async fn nothing_is_acknowledged_outside_of_a_session() {
    let server = Server::new();
    server.add("ari", "Ari").await;
    let mut ari = server.connect("ari");
    assert_eq!(ari.conn.acknowledges_in(), None);
    ari.log_in().await;
    assert_eq!(ari.conn.acknowledges_in(), None);
    ari.start().await;
    let left = ari.conn.acknowledges_in();
    assert_eq!(left, Some(Duration::from_secs(2)));
    send(&mut ari, packet(DISCONNECT, &[])).await;
    assert_eq!(ari.conn.acknowledges_in(), None);
    server.wait(2);
    assert!(ari.conn.acknowledge().is_empty());
}
