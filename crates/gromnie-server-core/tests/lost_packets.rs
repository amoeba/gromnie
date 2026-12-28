//! Packets that get lost on the way to the client, which asks for them again.

#[allow(dead_code)]
mod common;

use asheron_rs::enums::PacketHeaderFlags;
use asheron_rs::network::crypto::{Isaac, checksum};
use asheron_rs::packets::s2c_packet::S2CPacket;
use asheron_rs::readers::ACDataType;
use common::*;
use gromnie_server_core::client_packets::PacketSealer;
use std::io::Cursor;

const RESENT: u32 = PacketHeaderFlags::RETRANSMISSION.bits();
const ENCRYPTED: u32 = PacketHeaderFlags::ENCRYPTED_CHECKSUM.bits();
const FRAGMENTS: u32 = PacketHeaderFlags::BLOB_FRAGMENTS.bits();
const REQUEST: u32 = PacketHeaderFlags::REQUEST_RETRANSMIT.bits();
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
    received: Vec<Vec<u8>>,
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
        self.received.push(datagram[20..].to_vec());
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

#[tokio::test]
async fn everything_arrives_in_the_end_over_a_bad_connection() {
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
            received: Vec::new(),
        };
        let enter = [&id.to_le_bytes()[..], &string_bytes("one")].concat();
        let mut steps = vec![
            packet(0x0008_0000, &1u64.to_le_bytes()),
            message(0xF7E6, &[]),
            message(ENTER_WORLD_REQUEST, &[]),
            message(ENTER_WORLD, &enter),
        ];
        steps.extend((0..100).map(|i| talk(&format!("Line {i}"))));

        let mut sent = Vec::new();
        let mut steps = steps.into_iter();
        let mut on_the_way: Vec<Vec<u8>> = Vec::new();
        for round in 0.. {
            assert!(round < 5000, "seed {seed}: {:?}", receiver.missing);
            server.wait_millis(200);
            let step = steps.next();
            let is_last = step.is_none();
            let step = step.unwrap_or_else(|| {
                packet(TIME_SYNC | ECHO_REQUEST, &[0; 12]) // Sent every few seconds
            });
            let asked = receiver.ask(server.now());
            for datagram in [Some(step), asked].into_iter().flatten() {
                for answer in player.exchange(&datagram).await {
                    if flags(&answer) & (RESENT | ENCRYPTED) == ENCRYPTED {
                        sent.push(answer[20..].to_vec());
                    }
                    let copies = [0, 1, 1, 1, 2][random.below(5) as usize];
                    on_the_way.extend(vec![answer; copies]);
                }
            }
            // A quarter of them take longer, and the rest arrives in any order.
            let late = on_the_way.len() / 4;
            while on_the_way.len() > late {
                let next = random.below(on_the_way.len() as u64) as usize;
                receiver.receive(&on_the_way.swap_remove(next));
            }
            if is_last && receiver.received.len() >= 110 && receiver.missing.is_empty() {
                break;
            }
        }
        on_the_way
            .iter()
            .for_each(|datagram| receiver.receive(datagram));
        // The newest ones can still be lost, as nothing came after them.
        let mut left = sent.clone();
        for received in &receiver.received {
            let at = left.iter().position(|sent| sent == received);
            left.remove(at.expect("it was sent, and arrived once"));
        }
        assert_eq!(sent.len() - left.len(), receiver.received.len());
        assert!(left.len() < 10, "seed {seed}");
    }
}
