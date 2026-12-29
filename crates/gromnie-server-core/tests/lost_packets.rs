//! Packets that get lost on the way, which the client and the server ask for again.

#[allow(dead_code)]
mod common;

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::network::crypto::{Isaac, checksum};
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;
use common::*;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::moderation::Role;
use std::io::Cursor;

const RESENT: u32 = PacketHeaderFlags::RETRANSMISSION.bits();
const ENCRYPTED: u32 = PacketHeaderFlags::ENCRYPTED_CHECKSUM.bits();
const FRAGMENTS: u32 = PacketHeaderFlags::BLOB_FRAGMENTS.bits();
const REQUEST: u32 = PacketHeaderFlags::REQUEST_RETRANSMIT.bits();
const REJECT: u32 = PacketHeaderFlags::REJECT_RETRANSMIT.bits();
const ACK: u32 = PacketHeaderFlags::ACK_SEQUENCE.bits();
const TIME_SYNC: u32 = PacketHeaderFlags::TIME_SYNC.bits();
const ECHO_REQUEST: u32 = PacketHeaderFlags::ECHO_REQUEST.bits();
const FLOW: u32 = PacketHeaderFlags::FLOW.bits();

/// The most packets that a retail client asks for at once.
const MOST_AT_ONCE: u32 = 114;

fn u32_at(datagram: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(datagram[at..at + 4].try_into().unwrap())
}

fn sequence(datagram: &[u8]) -> u32 {
    u32_at(datagram, 0)
}

fn flags(datagram: &[u8]) -> u32 {
    u32_at(datagram, 4)
}

fn sequences(datagrams: &[Vec<u8>]) -> Vec<u32> {
    datagrams
        .iter()
        .map(|datagram| sequence(datagram))
        .collect()
}

fn list(sequences: &[u32]) -> Vec<u8> {
    let count = sequences.len() as u32;
    let all = std::iter::once(&count).chain(sequences);
    all.flat_map(|value| value.to_le_bytes()).collect()
}

fn request(sequences: &[u32]) -> Vec<u8> {
    packet(REQUEST, &list(sequences))
}

/// Someone who can send from the player's address, but doesn't have the seed.
/// Retail clients also send some of their requests like this.
fn plain(datagram: &[u8]) -> Vec<u8> {
    PacketSealer::default().seal(datagram)
}

/// The key that a packet from the server was encrypted with.
fn key(datagram: &[u8]) -> u32 {
    let mut header = datagram[..20].to_vec();
    header[8..12].copy_from_slice(&0xBADD_70DD_u32.to_le_bytes());
    let mut payload = 0u32;
    let mut rest = &datagram[20..];
    if flags(datagram) & FRAGMENTS == 0 {
        payload = checksum(rest);
        rest = &[];
    }
    while !rest.is_empty() {
        let size = usize::from(u16::from_le_bytes([rest[10], rest[11]]));
        let sum = checksum(&rest[..16]).wrapping_add(checksum(&rest[16..size]));
        payload = payload.wrapping_add(sum);
        rest = &rest[size..];
    }
    u32_at(datagram, 8).wrapping_sub(checksum(&header)) ^ payload
}

impl Player {
    /// Everything that the server answers, as it's on the wire.
    async fn exchange(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let sealed = self.sealer.seal(datagram);
        self.conn.handle_datagram(&sealed).await
    }

    /// What the server sends when the player says something.
    async fn answer_to_talk(&mut self) -> Vec<u8> {
        let mut answers = self.exchange(&talk("Hi")).await;
        assert_eq!(answers.len(), 1);
        answers.remove(0)
    }
}

async fn player(server: &Server) -> Player {
    let id = server.add("one", "Ari").await;
    server.enter("one", id).await
}

#[tokio::test]
async fn a_lost_packet_is_sent_again() {
    let server = Server::new();
    let mut player = player(&server).await;
    let lost = player.answer_to_talk().await;
    player.answer_to_talk().await;
    server.wait(3);

    let again = player.exchange(&request(&[sequence(&lost)])).await;

    assert_eq!(sequences(&again), [sequence(&lost)]);
    assert_eq!(flags(&again[0]), flags(&lost) | RESENT);
    assert_eq!(again[0][20..], lost[20..]);
    assert_eq!(key(&again[0]), key(&lost));
    // Retail servers put in when they sent it again.
    let time = |datagram: &[u8]| u16::from_le_bytes([datagram[14], datagram[15]]);
    assert_eq!(time(&again[0]), time(&lost) + 3);
}

/// These are the combinations that retail clients sent most.
#[tokio::test]
async fn a_request_can_come_with_anything_else() {
    let server = Server::new();
    let mut player = player(&server).await;
    let time = 1.0f64.to_le_bytes();
    let echo = 1.0f32.to_le_bytes();
    let received = [0u8; 6];
    let hello = talk("Hi")[20..].to_vec();
    let kinds: [(u32, Vec<u8>, usize); 6] = [
        (FLOW, received.to_vec(), 0),
        (TIME_SYNC | ECHO_REQUEST, [&time[..], &echo].concat(), 1),
        (
            TIME_SYNC | ECHO_REQUEST | FLOW,
            [&time[..], &echo, &received].concat(),
            1,
        ),
        (FRAGMENTS, hello.clone(), 1),
        (FLOW | FRAGMENTS, [&received[..], &hello].concat(), 1),
        (ACK, 3u32.to_le_bytes().to_vec(), 0),
    ];
    for (flags, rest, answers) in kinds {
        let lost = player.answer_to_talk().await;
        server.wait(1);
        let body = [list(&[sequence(&lost)]), rest].concat();
        let received = player.exchange(&packet(REQUEST | flags, &body)).await;
        let (again, others): (Vec<_>, Vec<_>) = received
            .into_iter()
            .partition(|datagram| sequence(datagram) == sequence(&lost));
        assert_eq!(again.len(), 1, "{flags:08x}");
        assert_eq!(others.len(), answers, "{flags:08x}");
    }
    assert!(!player.log().contains("UNHANDLED"), "{}", player.log());
}

#[tokio::test]
async fn a_request_does_not_have_to_be_encrypted() {
    let server = Server::new();
    let mut player = player(&server).await;
    let lost = player.answer_to_talk().await;
    let request = plain(&request(&[sequence(&lost)]));
    let again = player.conn.handle_datagram(&request).await;
    assert_eq!(sequences(&again), [sequence(&lost)]);
    assert!(!player.conn.trusts_sender());
}

#[tokio::test]
async fn nobody_can_make_the_server_send_a_lot() {
    let server = Server::new();
    let mut player = player(&server).await;
    let mut sent = Vec::new();
    for _ in 0..200 {
        sent.push(sequence(&player.answer_to_talk().await));
    }
    server.wait(10);
    let forged = plain(&request(&sent));
    let mut resent = 0;
    for _ in 0..1000 {
        resent += player.conn.handle_datagram(&forged).await.len();
    }
    assert_eq!(resent as u32, 2 * MOST_AT_ONCE);

    // This doesn't keep the player from getting what's missing.
    let lost = [sent[3], sent[3], sent[7]];
    let again = player.exchange(&request(&lost)).await;
    assert_eq!(sequences(&again), [sent[3], sent[7]]);

    // Nor can players do it, whose address can be somebody else's.
    let mut resent = 0;
    for _ in 0..1000 {
        resent += player.exchange(&request(&sent[7..])).await.len();
    }
    assert_eq!(resent as u32, MOST_AT_ONCE);

    // A client that still misses something asks again.
    for _ in 0..10 {
        server.wait_millis(600);
        assert_eq!(player.exchange(&request(&[sent[199]])).await.len(), 1);
    }
}

#[tokio::test]
async fn what_the_client_has_is_not_kept() {
    let server = Server::new();
    let mut player = player(&server).await;
    let mut sent = Vec::new();
    for _ in 0..5 {
        sent.push(sequence(&player.answer_to_talk().await));
    }
    let ack = |sequence: u32| packet(ACK, &sequence.to_le_bytes());

    // Anyone could have sent this.
    player.conn.handle_datagram(&plain(&ack(sent[4]))).await;
    let again = player.exchange(&request(&sent)).await;
    assert_eq!(sequences(&again), sent);

    server.wait(1);
    player.exchange(&ack(sent[2])).await;
    let mut again = player.exchange(&request(&sent)).await;
    assert_eq!(rejected(&again.pop().unwrap()), sent[..2]);
    assert_eq!(sequences(&again), sent[2..]);

    // A client asks for the oldest first, so it has everything before that.
    server.wait(1);
    player.exchange(&request(&sent[3..])).await;
    let mut again = player.exchange(&request(&sent)).await;
    assert_eq!(rejected(&again.pop().unwrap()), sent[..3]);
    assert_eq!(sequences(&again), sent[3..]);
}

/// The packets that the server says it won't send again.
fn rejected(datagram: &[u8]) -> Vec<u32> {
    let mut rest = Cursor::new(datagram);
    let packet = S2CPacket::read(&mut rest).unwrap();
    assert_eq!(rest.position(), datagram.len() as u64);
    assert_eq!(packet.flags, PacketHeaderFlags::REJECT_RETRANSMIT);
    assert_eq!(key(datagram), 0, "retail servers sent these without a key");
    packet.reject_sequences.unwrap().list
}

/// The client would wait for them forever, as it asks again until it hears that
/// they're gone.
#[tokio::test]
async fn the_client_hears_which_packets_are_gone() {
    let server = Server::new();
    let mut player = player(&server).await;
    let old = sequence(&player.answer_to_talk().await);
    server.wait(121);
    let new = sequence(&player.answer_to_talk().await);

    for proven in [true, false] {
        // Nor does it hear about numbers that no packet had yet.
        let request = request(&[0, 1, old, new, new + 1, u32::MAX]);
        let answers = if proven {
            player.exchange(&request).await
        } else {
            player.conn.handle_datagram(&plain(&request)).await
        };
        let [again, rejection] = &answers[..] else {
            panic!("{answers:?}");
        };
        assert_eq!((sequence(again), flags(again) & RESENT), (new, RESENT));
        assert_eq!(rejected(rejection), [old]);
        // It repeats the last number, and doesn't use one up.
        assert_eq!(sequence(rejection), new);
    }
    assert_eq!(sequence(&player.answer_to_talk().await), new + 1);
}

#[tokio::test]
async fn a_player_can_go_on_after_asking_for_what_never_was() {
    let server = Server::new();
    let mut player = player(&server).await;
    for wrong in [vec![], vec![0], vec![1, 1_000_000], vec![u32::MAX]] {
        server.wait(2);
        assert_eq!(player.exchange(&request(&wrong)).await, [[0u8; 0]; 0]);
        let forged = plain(&request(&wrong));
        assert_eq!(player.conn.handle_datagram(&forged).await, [[0u8; 0]; 0]);
    }
    let too_long = packet(REQUEST, &u32::MAX.to_le_bytes());
    assert_eq!(player.exchange(&too_long).await, [[0u8; 0]; 0]);
    let lost = sequence(&player.answer_to_talk().await);
    assert_eq!(player.exchange(&request(&[lost])).await.len(), 1);
}

/// The lines about requests for packets that were never sent.
fn refusals(player: &Player) -> Vec<String> {
    let log = player.log();
    let refusals = log
        .lines()
        .filter(|line| line.starts_with("REFUSED_RESEND"));
    refusals.map(String::from).collect()
}

/// It shouldn't happen, so the log has what it takes to find out why it did.
#[tokio::test]
async fn the_log_says_who_asked_for_what_never_was() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    let acknowledged = sequence(&player.answer_to_talk().await);
    let last = sequence(&player.answer_to_talk().await);
    let ack = packet(ACK, &acknowledged.to_le_bytes());
    player.exchange(&ack).await;
    let next = last + 1;

    let wrong = [next + 7, last, next, next + 1];
    assert_eq!(player.exchange(&request(&wrong)).await.len(), 1);

    let expected = format!(
        "REFUSED_RESEND account=one character={id}: 3 packets from {next} to {} were never sent. \
         The next is {next}, and the client's last acknowledgment was for {acknowledged}. \
         Number 1 on this connection, encrypted",
        next + 7
    );
    assert_eq!(refusals(&player), [expected]);
    // The other one was sent again.
    assert!(player.log().contains("RESENT 1 packets, 0 are gone"));
}

#[tokio::test]
async fn nobody_can_fill_the_log_with_requests() {
    let server = Server::new();
    let mut player = player(&server).await;
    let before = player.log().lines().count();
    for _ in 0..1000 {
        server.wait(1);
        player.exchange(&request(&[1_000_000])).await;
        let forged = plain(&request(&[1_000_000]));
        player.conn.handle_datagram(&forged).await;
    }
    // Number 1, 2, 4 and so on, up to 512 of 1000, for each kind of request
    assert_eq!(refusals(&player).len(), 2 * 10);
    // Besides the one line that each packet gets
    let log = player.log();
    let others = log.lines().skip(before);
    let others = others.filter(|line| !line.starts_with("INBOUND"));
    assert_eq!(others.count(), 2 * 10);
}

/// Anyone could have sent those that aren't encrypted, so they don't hide the others.
#[tokio::test]
async fn the_log_tells_requests_without_proof_apart() {
    let server = Server::new();
    let mut player = player(&server).await;
    let wrong = request(&[1_000_000]);
    for _ in 0..3 {
        server.wait(1);
        player.conn.handle_datagram(&plain(&wrong)).await;
    }
    player.exchange(&wrong).await;
    let refusals = refusals(&player);
    let ends = refusals
        .iter()
        .map(|line| line.rsplit(". ").next().unwrap());
    let expected = [
        "Number 1 on this connection, not encrypted",
        "Number 2 on this connection, not encrypted",
        "Number 1 on this connection, encrypted",
    ];
    assert_eq!(ends.collect::<Vec<_>>(), expected);
}

/// The client can't go on without the first ones either, and hears why it can't
/// log in.
#[tokio::test]
async fn packets_of_the_login_are_sent_again() {
    for password in ["pw", "wrong"] {
        let server = Server::new();
        server.add("one", "Ari").await;
        let mut player = server.connect("one");
        *player.conn = player.conn.without_world_port();
        let login = login_request_with("one", password);
        let sent = player.exchange(&login).await;
        player.sealer.receive(&sent[0]);
        let lost = &sent[1..];
        assert!(!lost.is_empty());
        let again = player.exchange(&request(&sequences(lost))).await;
        assert_eq!(sequences(&again), sequences(lost));
    }
}

/// The packets that the server asks the client for.
fn asked_for(datagrams: &[Vec<u8>]) -> Vec<u32> {
    let [datagram] = datagrams else {
        panic!("{datagrams:?}");
    };
    let mut rest = Cursor::new(datagram);
    let packet = S2CPacket::read(&mut rest).unwrap();
    assert_eq!(rest.position(), datagram.len() as u64);
    assert_eq!(packet.flags, PacketHeaderFlags::REQUEST_RETRANSMIT);
    assert_eq!(key(datagram), 0, "retail servers sent these without a key");
    packet.retransmit_sequences.unwrap().list
}

/// The flag isn't part of what the key is for, so clients can add it.
fn again(sealed: &[u8]) -> Vec<u8> {
    let mut again = sealed.to_vec();
    let payload = |datagram: &[u8]| {
        let mut header = datagram[..20].to_vec();
        header[8..12].copy_from_slice(&0xBADD_70DD_u32.to_le_bytes());
        u32_at(datagram, 8).wrapping_sub(checksum(&header))
    };
    let key_and_payload = payload(sealed);
    again[4] |= RESENT as u8;
    let sum = u32_at(&again, 8).wrapping_add(key_and_payload.wrapping_sub(payload(&again)));
    again[8..12].copy_from_slice(&sum.to_le_bytes());
    again
}

impl Player {
    fn seal_talk(&mut self, text: &str) -> Vec<u8> {
        self.sealer.seal(&talk(text))
    }

    async fn deliver(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        self.conn.handle_datagram(datagram).await
    }

    /// The texts of what the player said, in the order that the server took them in.
    async fn hear(&mut self, datagram: &[u8]) -> Vec<String> {
        let heard = self.deliver(datagram).await;
        said(&heard)
    }
}

/// The lines in what the server sent, which all look like "Line 12".
fn said(datagrams: &[Vec<u8>]) -> Vec<String> {
    let all = datagrams.concat();
    let starts = all.windows(5).enumerate();
    let starts = starts.filter(|(_, window)| window == b"Line ");
    starts
        .map(|(at, _)| {
            let digits = all[at + 5..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit());
            digits.map(|digit| char::from(*digit)).collect()
        })
        .collect()
}

#[tokio::test]
async fn the_server_asks_for_lost_packets() {
    let server = Server::new();
    let mut player = player(&server).await;
    let sealed: Vec<_> = (0..4)
        .map(|i| player.seal_talk(&format!("Line {i}")))
        .collect();
    assert_eq!(player.hear(&sealed[0]).await, ["0"]);
    assert_eq!(player.conn.wakes_in(), None);

    // The second one is lost, so the others wait.
    assert_eq!(player.hear(&sealed[2]).await, [""; 0]);
    assert_eq!(player.hear(&sealed[3]).await, [""; 0]);
    for wait in [200, 600, 600] {
        let left = player.conn.wakes_in().unwrap().as_millis();
        assert!((wait - 1..=wait).contains(&left), "{left}");
        server.wait_millis(wait as u64);
        assert_eq!(asked_for(&player.conn.wake().await), [sequence(&sealed[1])]);
    }

    let lost = again(&sealed[1]);
    assert_eq!(player.hear(&lost).await, ["1", "2", "3"]);
    assert_eq!(player.conn.wakes_in(), None);
    // Nothing is handled twice.
    for datagram in [&lost, &sealed[1], &sealed[2]] {
        assert_eq!(player.deliver(datagram).await, [[0u8; 0]; 0]);
    }
}

#[tokio::test]
async fn a_packet_that_was_overtaken_is_not_asked_for() {
    let server = Server::new();
    let mut player = player(&server).await;
    let [first, second] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    assert_eq!(player.hear(&second).await, [""; 0]);
    server.wait_millis(100);
    assert_eq!(player.conn.wake().await, [[0u8; 0]; 0]);
    assert_eq!(player.hear(&first).await, ["1", "2"]);
    assert_eq!(player.conn.wakes_in(), None);
}

/// The client forgets its packets then. Retail servers asked for 3,912 packets in the
/// captures of four of them, and never acknowledged others while they waited.
#[tokio::test]
async fn nothing_is_acknowledged_while_a_packet_is_missing() {
    let server = Server::new();
    let mut player = player(&server).await;
    let [lost, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    server.wait(2);
    assert_eq!(player.conn.acknowledge().len(), 1);
    player.deliver(&next).await;
    assert_eq!(player.conn.acknowledges_in(), None);
    server.wait(3);
    assert!(player.conn.acknowledge().is_empty());

    player.deliver(&again(&lost)).await;
    assert_eq!(
        player.conn.acknowledges_in(),
        Some(std::time::Duration::ZERO)
    );
    let answer = player.conn.acknowledge();
    assert_eq!(u32_at(&answer[0], 20), sequence(&next));
}

/// Pings, acknowledgments and requests don't have to wait, as they'd be of no use later.
#[tokio::test]
async fn only_messages_wait_for_a_lost_packet() {
    let server = Server::new();
    let mut player = player(&server).await;
    let missed = sequence(&player.answer_to_talk().await);
    player.seal_talk("Line 1");
    let ping = [&1.0f64.to_le_bytes()[..], &1.0f32.to_le_bytes()].concat();
    let answers = player
        .exchange(&packet(TIME_SYNC | ECHO_REQUEST, &ping))
        .await;
    assert_eq!(answers.len(), 1);
    let again = player.exchange(&request(&[missed])).await;
    assert_eq!(sequences(&again), [missed]);
}

/// Retail clients reject requests for packets that have nothing left to say.
#[tokio::test]
async fn the_server_goes_on_without_what_the_client_rejects() {
    let server = Server::new();
    let mut player = player(&server).await;
    let [lost, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    player.deliver(&next).await;
    let rejection = packet(REJECT, &list(&[sequence(&lost)]));

    // Anyone could have sent this.
    assert_eq!(player.hear(&plain(&rejection)).await, [""; 0]);
    assert_eq!(said(&player.exchange(&rejection).await), ["2"]);
    assert_eq!(player.conn.wakes_in(), None);
    // The messages after it were already handled.
    assert_eq!(player.hear(&again(&lost)).await, [""; 0]);
    assert!(!player.log().contains("UNHANDLED"), "{}", player.log());
}

/// The retail client sends nothing while it loads the world, which took 15 seconds when
/// this was tried with it. What got lost before that comes afterwards.
#[tokio::test]
async fn a_client_can_take_its_time_to_send_something_again() {
    let server = Server::new();
    let mut player = player(&server).await;
    let [lost, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    player.deliver(&next).await;
    server.wait(60);
    assert_eq!(asked_for(&player.conn.wake().await), [sequence(&lost)]);
    assert_eq!(player.hear(&again(&lost)).await, ["1", "2"]);
}

/// What's lost can't be sent again then, but the rest arrived.
#[tokio::test]
async fn a_client_that_leaves_has_said_all_that_arrived() {
    const DISCONNECT: u32 = PacketHeaderFlags::DISCONNECT.bits();
    let server = Server::new();
    let mut player = player(&server).await;
    let [_, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    player.deliver(&next).await;
    let answers = player.exchange(&packet(DISCONNECT, &[])).await;
    assert_eq!(said(&answers), ["2"]);
    assert!(player.conn.is_over());
}

/// The same when a session ends in another way.
#[tokio::test]
async fn whatever_ends_a_session_nothing_that_arrived_is_lost() {
    const DISCONNECT: u32 = PacketHeaderFlags::DISCONNECT.bits();
    for ending in [
        "plain goodbye",
        "timeout",
        "new login",
        "login from another port",
        "boot",
        "boot at the end",
    ] {
        let store = std::sync::Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        let id = server.add("one", "Ari").await;
        let mut player = server.enter("one", id).await;
        let near = server.add("two", "Bo").await;
        assert!(store.inner.set_role("two", Role::Moderator).unwrap());
        let mut near = server.enter("two", near).await;
        near.pushed();
        let [_, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
        player.deliver(&next).await;
        match ending {
            "plain goodbye" => {
                player.deliver(&plain(&packet(DISCONNECT, &[]))).await;
                assert!(near.pushed().is_empty(), "the client may still be there");
                server.wait(30);
                assert!(player.conn.is_over());
                player.conn.close().await;
            }
            "timeout" => player.conn.close().await,
            "new login" => {
                server.wait(6);
                player.log_in().await;
            }
            "login from another port" => {
                let mut new = server.log_in("one").await;
                let received = while_hosted(&mut player, new.enter(id)).await;
                assert!(entered(&received));
            }
            _ => {
                near.send(talk("@boot Ari")).await;
                // The connection can also end before it sees that.
                if ending == "boot" {
                    player.pushed();
                    assert!(player.conn.is_over());
                }
                player.conn.close().await;
            }
        }
        let heard = opcodes(&near.pushed());
        let heard = heard.contains(&HEAR_SPEECH);
        assert_eq!(heard, !ending.starts_with("boot"), "{ending}");
    }
}

/// The player can be back in the meantime, with another connection.
#[tokio::test]
async fn nobody_enters_the_world_after_they_are_gone() {
    const DISCONNECT: u32 = PacketHeaderFlags::DISCONNECT.bits();
    for ending in ["timeout", "goodbye", "given up", "still there"] {
        let server = Server::new();
        let id = server.add("one", "Ari").await;
        let mut old = server.log_in("one").await;
        old.send(message(ENTER_WORLD_REQUEST, &[])).await;
        let data = [&id.to_le_bytes()[..], &string_bytes("one")].concat();
        let [_, enter] = [talk("Hi"), message(ENTER_WORLD, &data)].map(|it| old.sealer.seal(&it));
        assert!(old.deliver(&enter).await.is_empty());

        let mut new = server.enter("one", id).await;
        new.pushed();
        match ending {
            "timeout" => old.conn.close().await,
            "goodbye" => {
                old.exchange(&packet(DISCONNECT, &[])).await;
            }
            "given up" => {
                server.wait(120);
                assert!(!entered(&old.woken().await));
            }
            _ => {
                server.wait(118);
                old.exchange(&packet(ACK, &[0; 4])).await;
                server.wait(2);
                assert!(entered(&old.woken().await));
            }
        }
        let is_there = opcodes(&new.send(talk("Hi")).await).contains(&HEAR_SPEECH);
        assert_eq!(is_there, ending != "still there", "{ending}");
    }
}

#[tokio::test]
async fn the_server_does_not_wait_forever() {
    let server = Server::new();
    let mut player = player(&server).await;
    let [_, next] = ["Line 1", "Line 2"].map(|text| player.seal_talk(text));
    player.deliver(&next).await;
    server.wait_millis(119_900);
    assert_eq!(asked_for(&player.conn.wake().await).len(), 1);
    server.wait_millis(100);
    assert_eq!(said(&player.conn.wake().await), ["2"]);
    assert_eq!(player.conn.wakes_in(), None);
}

/// Without the first packet, the client can't log in.
#[tokio::test]
async fn a_lost_packet_of_the_login_is_asked_for() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.connect("one");
    player.log_in().await;
    player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
    let first = player.sealer.seal(&message(0xF7E6, &[]));
    assert!(
        player
            .send(message(ENTER_WORLD_REQUEST, &[]))
            .await
            .is_empty()
    );
    server.wait(1);
    assert_eq!(asked_for(&player.conn.wake().await), [sequence(&first)]);
    assert!(player.deliver(&again(&first)).await.len() > 1);
    let data = [&id.to_le_bytes()[..], &string_bytes("one")].concat();
    assert!(!player.send(message(ENTER_WORLD, &data)).await.is_empty());
}

/// Always the same numbers, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

/// Takes packets as the retail client does (`SharedNet::ProcessNewSeqNum`), as far
/// as their numbers and keys go.
struct Receiver {
    isaac: Isaac,
    highest: u32,
    /// Those that are missing, with their keys.
    missing: std::collections::BTreeMap<u32, u32>,
    asked_at: f64,
    /// By number
    received: std::collections::BTreeMap<u32, Vec<u8>>,
}

impl Receiver {
    fn receive(&mut self, datagram: &[u8]) {
        if flags(datagram) & ENCRYPTED == 0 {
            return;
        }
        let sequence = sequence(datagram);
        while self.highest < sequence {
            self.highest += 1;
            self.missing.insert(self.highest, self.isaac.next_key());
        }
        let Some(expected) = self.missing.remove(&sequence) else {
            return;
        };
        assert_eq!(key(datagram), expected, "key of {sequence}");
        self.received.insert(sequence, datagram[20..].to_vec());
    }

    fn ask(&mut self, now: f64) -> Option<Vec<u8>> {
        if self.missing.is_empty() {
            return Some(packet(ACK, &self.highest.to_le_bytes()));
        }
        if now - self.asked_at <= 0.6 {
            return None;
        }
        self.asked_at = now;
        let missing = self.missing.keys().take(MOST_AT_ONCE as usize);
        Some(request(&missing.copied().collect::<Vec<_>>()))
    }
}

/// A connection that loses a fifth of the packets, and doubles and reorders others.
#[derive(Default)]
struct Network(Vec<Vec<u8>>);

impl Network {
    fn send(&mut self, datagram: Vec<u8>, random: &mut Random) {
        let copies = [0, 1, 1, 1, 2][random.below(5) as usize];
        self.0.extend(vec![datagram; copies]);
    }

    /// A quarter of them take longer, and the rest arrives in any order.
    fn deliver(&mut self, random: &mut Random) -> Vec<Vec<u8>> {
        let late = self.0.len() / 4;
        let mut arrived = Vec::new();
        while self.0.len() > late {
            let next = random.below(self.0.len() as u64) as usize;
            arrived.push(self.0.swap_remove(next));
        }
        arrived
    }
}

/// Both sides get everything once and in order, although it's sent over a bad connection.
#[tokio::test]
async fn everything_arrives_in_the_end_over_a_bad_connection() {
    const LINES: usize = 100;
    for seed in 1..=10 {
        let server = Server::new();
        let id = server.add("one", "Ari").await;
        let mut player = server.connect("one");
        let mut random = Random(seed);
        let answer = player.exchange(&login_request("one")).await;
        player.sealer.receive(&answer[0]);
        let mut receiver = Receiver {
            isaac: Isaac::new(u32_at(&answer[0], 40)),
            highest: 1,
            missing: Default::default(),
            asked_at: 0.0,
            received: Default::default(),
        };
        let enter = [&id.to_le_bytes()[..], &string_bytes("one")].concat();
        let mut steps = vec![
            message(0xF7E6, &[]),
            message(ENTER_WORLD_REQUEST, &[]),
            message(ENTER_WORLD, &enter),
        ];
        steps.extend((0..LINES).map(|i| talk(&format!("Line {i}"))));
        let mut steps = steps.into_iter();

        let mut to_client = Network::default();
        let mut to_server = Network::default();
        let connected = packet(0x0008_0000, &1u64.to_le_bytes());
        for answer in player.exchange(&connected).await {
            to_client.send(answer, &mut random);
        }
        // By number, to send them again
        let mut client_sent = std::collections::BTreeMap::new();
        let mut said_lines = Vec::new();
        for round in 0.. {
            assert!(round < 5000, "seed {seed}: {said_lines:?}");
            server.wait_millis(200);
            let ping = || packet(TIME_SYNC | ECHO_REQUEST, &[0; 12]); // Sent every few seconds
            let step = steps.next().unwrap_or_else(ping);
            for datagram in [Some(step), receiver.ask(server.now())]
                .into_iter()
                .flatten()
            {
                let sealed = player.sealer.seal(&datagram);
                client_sent.insert(sequence(&sealed), sealed.clone());
                to_server.send(sealed, &mut random);
            }
            for datagram in to_server.deliver(&mut random) {
                for answer in player.deliver(&datagram).await {
                    to_client.send(answer, &mut random);
                }
            }
            if player.conn.wakes_in().is_some_and(|left| left.is_zero()) {
                for push in player.conn.wake().await {
                    to_client.send(push, &mut random);
                }
            }
            for answer in player.conn.acknowledge() {
                to_client.send(answer, &mut random);
            }
            for datagram in to_client.deliver(&mut random) {
                if flags(&datagram) == ACK {
                    // The client keeps the one that's named, and forgets those before it.
                    client_sent = client_sent.split_off(&u32_at(&datagram, 20));
                }
                if flags(&datagram) == REQUEST {
                    for lost in asked_for(&[datagram]) {
                        to_server.send(again(&client_sent[&lost]), &mut random);
                    }
                } else {
                    receiver.receive(&datagram);
                }
            }
            // What's before the first one that's still missing
            let complete = receiver.missing.keys().next().copied().unwrap_or(u32::MAX);
            let complete = receiver.received.range(..complete);
            let complete: Vec<_> = complete.map(|(_, body)| body.clone()).collect();
            said_lines = said(&complete);
            if said_lines.len() >= LINES && steps.len() == 0 {
                break;
            }
        }
        let expected: Vec<_> = (0..LINES).map(|i| i.to_string()).collect();
        assert_eq!(said_lines, expected, "seed {seed}");
        assert!(!player.log().contains("UNHANDLED"), "{}", player.log());
    }
}
