//! Which packets the server takes as being from the client.

#[allow(dead_code)]
mod common;

use common::*;
use gromnie_server_core::client_packets::PacketSealer;

const DISCONNECT: u32 = 0x8000;
const NET_ERROR_DISCONNECT: u32 = 0x0020_0000;
const ENCRYPTED: u32 = 2;
const LOGIN_COMPLETE: u32 = 0xA1;

/// Someone who can send from the player's address, but doesn't have the seed.
/// They can work out plain checksums.
fn forge(datagram: &[u8]) -> Vec<u8> {
    PacketSealer::default().seal(datagram)
}

fn set_u32(datagram: &mut [u8], at: usize, value: u32) {
    datagram[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn sequence(datagram: &[u8]) -> u32 {
    u32::from_le_bytes(datagram[..4].try_into().unwrap())
}

impl Player {
    /// Hand over a datagram as it is. Returns whether anything was answered.
    async fn deliver(&mut self, datagram: &[u8]) -> bool {
        !self.conn.handle_datagram(datagram).await.is_empty()
    }

    async fn talks(&mut self) -> bool {
        opcodes(&self.send(talk("Hi")).await) == [HEAR_SPEECH]
    }
}

async fn player(server: &Server) -> Player {
    let id = server.add("one", "Ari").await;
    server.enter("one", id).await
}

#[tokio::test]
async fn forged_messages_do_nothing() {
    let server = Server::new();
    let mut player = player(&server).await;
    let mut wrong_key = talk("Forged");
    set_u32(&mut wrong_key, 4, 4 | ENCRYPTED);
    for sequence in (0..3000).chain([u32::MAX]) {
        set_u32(&mut wrong_key, 0, sequence);
        assert!(!player.deliver(&wrong_key).await);
        assert!(!player.conn.trusts_sender());
    }
    for forged in [
        forge(&talk("Forged")),
        talk("Forged"),
        forge(&message(LOG_OFF, &[])),
    ] {
        assert!(!player.deliver(&forged).await);
        assert!(!player.conn.trusts_sender());
    }
    assert!(player.talks().await);
    assert!(player.conn.trusts_sender());
    // Nor do they fill up the log.
    assert!(player.log().matches("DROPPED").count() < 20);
}

#[tokio::test]
async fn a_changed_packet_does_nothing_and_the_real_one_still_works() {
    let server = Server::new();
    let mut player = player(&server).await;
    let sealed = player.sealer.seal(&talk("Hi"));
    for at in 0..sealed.len() {
        let mut changed = sealed.clone();
        changed[at] ^= 1;
        assert!(!player.deliver(&changed).await, "byte {at}");
    }
    assert!(player.deliver(&sealed).await);
}

#[tokio::test]
async fn a_packet_only_counts_once() {
    let server = Server::new();
    let mut player = player(&server).await;
    let sealed = player.sealer.seal(&talk("Hi"));
    assert!(player.deliver(&sealed).await);
    assert!(!player.deliver(&sealed).await);
    assert!(!player.conn.trusts_sender());
    assert!(player.talks().await);
}

#[tokio::test]
async fn lost_and_reordered_packets_do_not_lock_a_player_out() {
    let server = Server::new();
    let mut player = player(&server).await;
    let sent: Vec<_> = (0..250).map(|_| player.sealer.seal(&talk("Hi"))).collect();
    let mut arrived = 0;
    for (i, datagram) in sent.iter().enumerate().rev() {
        if i % 3 != 0 {
            player.deliver(datagram).await;
            assert!(player.conn.trusts_sender(), "{i}");
            arrived += 1;
        }
    }
    for _ in 0..1000 {
        player.sealer.seal(&talk("Lost"));
    }
    player.send(talk("Hi")).await;
    assert!(player.conn.trusts_sender());
    // The server stops waiting for the others at some point.
    server.wait(120);
    let heard = opcodes(&player.woken().await);
    let heard = heard.iter().filter(|opcode| **opcode == HEAR_SPEECH);
    assert_eq!(heard.count(), arrived + 1);
    // Sent again after all of that, with the flag that says so.
    player.deliver(&sent[0]).await;
    assert!(player.conn.trusts_sender());
    assert!(player.talks().await);
}

#[tokio::test]
async fn garbage_does_nothing_at_any_time() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    let mut garbage = vec![vec![], vec![0; 19], vec![0xFF; 40], vec![0; 65_507]];
    // It has a size that fits, and a fragment that doesn't.
    for size in [0u8, 15, 17, 255] {
        let mut packet = talk("Hi");
        packet[30] = size;
        garbage.push(packet);
    }
    for datagram in &garbage {
        assert!(!player.deliver(datagram).await);
    }
    assert_eq!(player.log_in().await, []); // It's only a ConnectRequest
    for datagram in &garbage {
        assert!(!player.deliver(datagram).await);
    }
    player.start().await;
}

#[tokio::test]
async fn nothing_works_before_connecting() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    // A message in the login itself
    let mut login = login_request("one");
    let extra = fragment(1, 0, &0xF7E6u32.to_le_bytes());
    let size = (login.len() - 20 + extra.len()) as u16;
    login.extend(extra);
    login[4] |= 4;
    login[16..18].copy_from_slice(&size.to_le_bytes());
    assert!(!player.deliver(&forge(&login)).await);

    player.log_in().await;
    // Without the cookie, nobody can tell that this client got the seed.
    let early = player.sealer.seal(&message(0xF7E6, &[]));
    assert!(!player.deliver(&early).await);
    player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
    assert!(player.deliver(&early).await, "its key wasn't used up");
}

/// The cookie shows that the client got the answer to its login.
#[tokio::test]
async fn a_wrong_cookie_does_nothing() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    player.log_in().await;
    let wrong = forge(&packet(0x0008_0000, &2u64.to_le_bytes()));
    assert!(!player.deliver(&wrong).await);
    assert!(!player.conn.trusts_sender());
    player.start().await;
}

#[tokio::test]
async fn a_login_with_the_wrong_checksum_does_nothing() {
    let server = Server::new();
    let mut player = server.connect("one");
    assert!(!player.deliver(&login_request("one")).await);
    assert!(server.store.get_account("one").await.unwrap().is_none());
    assert!(player.deliver(&forge(&login_request("one"))).await);
}

#[tokio::test]
async fn a_repeated_login_gets_the_same_answer() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    let login = forge(&login_request("one"));
    let first = player.conn.handle_datagram(&login).await;
    assert_eq!(player.conn.handle_datagram(&login).await, first);
    let other = forge(&login_request("two"));
    assert!(!player.deliver(&other).await);
    player.sealer.receive(&first[0]);
    player.start().await;
    assert!(!player.deliver(&login).await, "it's too late for that now");
    player.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert!(player.conn.trusts_sender());
}

/// On a host with one port, the session starts right away.
#[tokio::test]
async fn a_repeated_login_gets_the_whole_answer_without_a_world_port() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    *player.conn = player.conn.without_world_port();
    let login = forge(&login_request("one"));
    let first = player.conn.handle_datagram(&login).await;
    assert_eq!(first.len(), 3);
    assert_eq!(player.conn.handle_datagram(&login).await, first);
    player.sealer.receive(&first[0]);
    roster(&player.send(message(0xF7E6, &[])).await);
    assert!(!player.deliver(&login).await);
}

#[tokio::test]
async fn every_connection_has_its_own_seeds() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut seeds = std::collections::HashSet::new();
    for _ in 0..4 {
        let mut player = server.connect("one");
        let login = forge(&login_request("one"));
        let reply = player.conn.handle_datagram(&login).await;
        seeds.insert(reply[0][40..44].to_vec());
        seeds.insert(reply[0][44..48].to_vec());
    }
    assert_eq!(seeds.len(), 8);
}

/// Whether someone who watches a character sees it log off, and then vanish.
fn starts_to_leave(server: &Server, watcher: &mut Player) -> bool {
    let seen = opcodes(&watcher.news());
    server.wait(5);
    server.world.expire(server.now());
    seen.last() == Some(&MOTION) && opcodes(&watcher.news()) == [DELETE_OBJECT]
}

#[tokio::test]
async fn an_encrypted_goodbye_counts_right_away() {
    let server = Server::new();
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    let ari = server.add("one", "Ari").await;
    for (flags, body) in [(DISCONNECT, &[][..]), (NET_ERROR_DISCONNECT, &[0; 8])] {
        let mut player = server.enter("one", ari).await;
        watcher.pushed();
        player.send(packet(flags, body)).await;
        assert!(player.conn.is_over());
        assert!(starts_to_leave(&server, &mut watcher));
    }
}

#[tokio::test]
async fn a_plain_goodbye_counts_unless_the_player_is_still_there() {
    let server = Server::new();
    let mut player = player(&server).await;
    let goodbye = forge(&packet(DISCONNECT, &[]));
    player.deliver(&goodbye).await;
    assert!(player.conn.is_leaving());
    server.wait(29);
    assert!(!player.conn.is_over());
    // It was someone else.
    assert!(player.talks().await);
    server.wait(100);
    assert!(!player.conn.is_leaving());
    assert!(!player.conn.is_over());

    player.deliver(&goodbye).await;
    server.wait(29);
    player.deliver(&goodbye).await; // This doesn't start over
    server.wait(1);
    assert!(player.conn.is_over());
    // Even if the host only looks after the next packet
    assert!(!player.talks().await);
    assert!(player.conn.is_over());
}

/// Or anyone could make others see someone log off who didn't.
#[tokio::test]
async fn nobody_sees_a_plain_goodbye_until_it_counts() {
    let server = Server::new();
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    let mut player = player(&server).await;
    for loaded in [&mut watcher, &mut player] {
        loaded.send(game_action(LOGIN_COMPLETE, &[])).await;
    }
    watcher.pushed();
    player.deliver(&forge(&packet(DISCONNECT, &[]))).await;
    server.wait(29);
    server.world.expire(server.now());
    assert_eq!(watcher.news(), []);
    server.wait(1);
    assert!(player.conn.is_over());
    player.conn.close().await;
    assert!(starts_to_leave(&server, &mut watcher));
}

/// A client that crashed or lost its network can come back from the same port,
/// before anyone noticed that it was gone.
#[tokio::test]
async fn a_player_who_went_silent_can_log_in_again() {
    let server = Server::new();
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    let mut player = player(&server).await;
    let login = forge(&login_request("one"));
    let mut wrong_password = login_request("one");
    let password = wrong_password.windows(2).rposition(|w| w == b"pw");
    wrong_password[password.unwrap()] = b'q';
    server.wait(4);
    player.deliver(&login).await;
    assert!(!player.conn.is_over(), "it could be an old one");
    assert!(player.talks().await);
    server.wait(5);
    for other in [forge(&login_request("two")), forge(&wrong_password)] {
        player.deliver(&other).await;
        assert!(!player.conn.is_over());
    }
    watcher.pushed();
    let replies = player.conn.handle_datagram(&login).await;
    assert!(player.conn.trusts_sender(), "so it's where replies go now");
    player.sealer.receive(&replies[0]);
    player.start().await;
    assert!(player.conn.trusts_sender());
    assert!(starts_to_leave(&server, &mut watcher));
    let ari = server.store.list_characters("one").await.unwrap()[0].id;
    assert!(entered(&player.enter(ari).await));
    assert!(player.talks().await);
}

/// The answer to a repeated login can arrive after the client went on.
#[tokio::test]
async fn a_repeated_answer_does_not_make_the_client_start_over() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let mut player = server.connect("one");
    let login = forge(&login_request("one"));
    let answer = player.conn.handle_datagram(&login).await;
    player.sealer.receive(&answer[0]);
    player.start().await;
    player.sealer.receive(&answer[0]);
    player.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert!(player.conn.trusts_sender());
}

/// Retail clients sent these with a plain checksum all the time.
#[tokio::test]
async fn plain_pings_are_fine_but_do_not_count() {
    let server = Server::new();
    let mut player = player(&server).await;
    let ack = forge(&packet(0x4000, &[0; 4]));
    let request = forge(&packet(0x1000, &[1, 0, 0, 0, 9, 0, 0, 0]));
    let command = forge(&packet(0x0040_0000, &[0; 8]));
    // Only the one that asks for a packet again gets an answer.
    for (datagram, answered) in [(ack, false), (request, true), (command, false)] {
        assert_eq!(player.deliver(&datagram).await, answered);
        assert!(!player.conn.trusts_sender());
    }
    assert!(!player.log().contains("DROPPED"));
    assert!(player.talks().await);
}

/// The server would take skipped numbers for lost packets, and wait for them.
#[tokio::test]
async fn packets_that_cannot_be_sent_do_not_use_up_keys() {
    let server = Server::new();
    let mut player = player(&server).await;
    let first = player.sealer.seal(&talk("Hi"));
    assert!(player.deliver(&first).await);
    let before = sequence(&first);
    let too_long = talk(&"x".repeat(1024));
    let mut wrong_size = talk("Hi");
    wrong_size.push(0);
    for _ in 0..2000 {
        for invalid in [&too_long, &wrong_size] {
            player.sealer.seal(invalid);
        }
    }
    assert!(player.talks().await);
    assert_eq!(sequence(&player.sealer.seal(&talk("Hi"))), before + 2);
    assert!(player.sealer.seal(&too_long) == too_long, "changed");
}

/// What a retail client sends: an optional header with an odd size, and more
/// than one message.
#[tokio::test]
async fn several_messages_after_an_odd_header() {
    let server = Server::new();
    let mut player = player(&server).await;
    let mut body = [7u32.to_le_bytes().to_vec(), vec![0; 6]].concat(); // ACK and Flow
    for text in ["One", "Three"] {
        body.extend(&talk(text)[20..]);
    }
    let sealed = player.sealer.seal(&packet(0x0800_4004, &body));
    assert!(sequence(&sealed) > 2);
    let replies = player.conn.handle_datagram(&sealed).await;
    assert_eq!(replies.len(), 2);
}

/// Works out a checksum without the code that the server uses. The header, the
/// optional headers together, and each fragment's header and data are summed up
/// on their own.
#[test]
fn checksums_cover_each_part_of_a_packet() {
    fn sum(bytes: &[u8]) -> u32 {
        let (words, rest) = bytes.split_at(bytes.len() / 4 * 4);
        let words = words
            .chunks(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()));
        let mut last = [0; 4];
        last[..rest.len()].copy_from_slice(rest);
        words.fold((bytes.len() as u32) << 16, u32::wrapping_add) + u32::from_be_bytes(last)
    }
    let optional = [7, 0, 0, 0, 1, 2, 3, 4, 5, 6]; // ACK and Flow
    let mut body = optional.to_vec();
    let mut expected = sum(&optional);
    for data in [&b"abcde"[..], b"abcdefgh", b"abc"] {
        let fragment = fragment(1, 0, data);
        expected = expected.wrapping_add(sum(&fragment[..16]));
        expected = expected.wrapping_add(sum(data));
        body.extend(fragment);
    }
    let mut packet = packet(0x0800_4004, &body);
    set_u32(&mut packet, 8, 0xBADD_70DD);
    expected = expected.wrapping_add(sum(&packet[..20]));
    assert_eq!(forge(&packet)[8..12], expected.to_le_bytes());
}
