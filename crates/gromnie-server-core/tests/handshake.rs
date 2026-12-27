//! Logging in on a host with one port, while others send logins from the
//! player's address.

#[allow(dead_code)]
mod common;

use std::sync::Arc;

use common::*;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::handshake::{Handshake, MAX_LOGINS};
use gromnie_server_core::moderation::Role;
use gromnie_server_core::protocol::{OPCODE_LOGIN_ACCOUNT_BOOTED, parse_fragment};
use gromnie_server_core::store::MemoryStore;

const DDD_RESPONSE: u32 = 0xF7E6;

fn login(account: &str) -> Vec<u8> {
    PacketSealer::default().seal(&login_request(account))
}

fn handshake(server: &Arc<Server>) -> Handshake {
    let server = server.clone();
    Handshake::new(move || server.connect("").conn.without_world_port())
}

#[tokio::test]
async fn other_logins_do_not_keep_a_player_out() {
    let server = Arc::new(Server::new());
    server.add("player", "Ari").await;
    let mut handshake = handshake(&server);
    handshake.handle_datagram(&login("before")).await;

    let answer = handshake.handle_datagram(&login("player")).await;
    let mut player = server.connect("player");
    player.sealer.receive(&answer[0]);

    for i in 1..MAX_LOGINS {
        let forged = handshake
            .handle_datagram(&login(&format!("after{i}")))
            .await;
        assert_ne!(forged[0], answer[0]);
    }
    assert_eq!(handshake.handle_datagram(&login("player")).await, answer);
    assert!(handshake.take_connection().is_none());

    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    let roster = handshake.handle_datagram(&response).await;
    assert!(!roster.is_empty());
    *player.conn = handshake.take_connection().expect("the player connected");
    let ari = server.store.list_characters("player").await.unwrap()[0].id;
    assert!(entered(&player.enter(ari).await));
}

/// There's a limit to how many can wait, but it never keeps anyone out for good.
#[tokio::test]
async fn a_player_who_was_pushed_out_can_log_in_again() {
    let server = Arc::new(Server::new());
    server.add("player", "Ari").await;
    let mut handshake = handshake(&server);
    let mut player = server.connect("player");
    let answer = handshake.handle_datagram(&login("player")).await;
    player.sealer.receive(&answer[0]);
    for i in 0..MAX_LOGINS {
        handshake.handle_datagram(&login(&format!("{i}"))).await;
    }
    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    assert!(handshake.handle_datagram(&response).await.is_empty());
    assert!(handshake.take_connection().is_none());

    let again = handshake.handle_datagram(&login("player")).await;
    assert_ne!(again, answer);
    player.sealer.receive(&again[0]);
    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    assert!(!handshake.handle_datagram(&response).await.is_empty());
    *player.conn = handshake.take_connection().expect("the player connected");
    let ari = server.store.list_characters("player").await.unwrap()[0].id;
    assert!(entered(&player.enter(ari).await));
}

#[tokio::test]
async fn a_player_who_was_booted_while_waiting_can_log_in_again() {
    let store = Arc::new(MemoryStore::new());
    let server = Arc::new(Server::with_store(store.clone()));
    server.add("player", "Ari").await;
    let mo = server.add("staff", "Mo").await;
    assert!(store.set_role("staff", Role::Moderator).unwrap());
    let mut moderator = server.enter("staff", mo).await;
    let mut handshake = handshake(&server);
    let answer = handshake.handle_datagram(&login("player")).await;

    moderator.send(talk("@boot Ari")).await;
    let booted = handshake.handle_datagram(&login("player")).await;
    assert_eq!(booted.len(), 1);
    assert_ne!(booted, answer);
    let again = handshake.handle_datagram(&login("player")).await;
    assert!(!again.is_empty(), "logging in again gets no answer");
    let mut player = server.connect("player");
    player.sealer.receive(&again[0]);
    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    assert!(!handshake.handle_datagram(&response).await.is_empty());
    assert!(handshake.take_connection().is_some());
}

/// The client may go on with the handshake instead of repeating its login.
#[tokio::test]
async fn a_player_who_was_booted_while_waiting_is_told() {
    let store = Arc::new(MemoryStore::new());
    let server = Arc::new(Server::with_store(store.clone()));
    server.add("player", "Ari").await;
    let mo = server.add("staff", "Mo").await;
    assert!(store.set_role("staff", Role::Moderator).unwrap());
    let mut moderator = server.enter("staff", mo).await;
    let mut handshake = handshake(&server);
    handshake.handle_datagram(&login("before")).await;
    let answer = handshake.handle_datagram(&login("player")).await;
    let after = handshake.handle_datagram(&login("after")).await;

    moderator.send(talk("@boot Ari")).await;
    let mut player = server.connect("player");
    player.sealer.receive(&answer[0]);
    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    let booted = handshake.handle_datagram(&response).await;
    let codes: Vec<_> = booted.iter().filter_map(|d| parse_fragment(d)).collect();
    assert!(
        matches!(codes[..], [(_, OPCODE_LOGIN_ACCOUNT_BOOTED, _)]),
        "{codes:?}"
    );
    assert!(handshake.take_connection().is_none());
    assert!(handshake.handle_datagram(&response).await.is_empty());
    // The others are still waiting.
    assert_eq!(handshake.handle_datagram(&login("after")).await, after);
}

#[tokio::test]
async fn a_login_that_was_booted_takes_no_room() {
    let store = Arc::new(MemoryStore::new());
    let server = Arc::new(Server::with_store(store.clone()));
    server.add("player", "Ari").await;
    let mo = server.add("staff", "Mo").await;
    assert!(store.set_role("staff", Role::Moderator).unwrap());
    let mut moderator = server.enter("staff", mo).await;
    let mut handshake = handshake(&server);
    let oldest = handshake.handle_datagram(&login("oldest")).await;
    for i in 2..MAX_LOGINS {
        handshake.handle_datagram(&login(&format!("{i}"))).await;
    }
    handshake.handle_datagram(&login("player")).await;

    moderator.send(talk("@boot Ari")).await;
    let booted = handshake.handle_datagram(&login("player")).await;
    let again = handshake.handle_datagram(&login("player")).await;
    assert_ne!(again, booted);
    assert_eq!(handshake.handle_datagram(&login("oldest")).await, oldest);
}

/// However many there are.
#[tokio::test]
async fn wrong_passwords_do_not_push_a_player_out() {
    let server = Arc::new(Server::new());
    server.add("player", "Ari").await;
    server.log_in("other").await;
    let mut handshake = handshake(&server);
    let mut player = server.connect("player");
    let answer = handshake.handle_datagram(&login("player")).await;
    player.sealer.receive(&answer[0]);
    let wrong = |i| PacketSealer::default().seal(&login_request_with("other", &format!("{i}")));
    for i in 0..MAX_LOGINS {
        handshake.handle_datagram(&wrong(i)).await;
    }
    // Nor if the others that wait have the right one.
    for i in 1..MAX_LOGINS {
        handshake.handle_datagram(&login(&format!("{i}"))).await;
    }
    handshake.handle_datagram(&wrong(MAX_LOGINS)).await;

    assert_eq!(handshake.handle_datagram(&login("player")).await, answer);
    let response = player.sealer.seal(&message(DDD_RESPONSE, &[]));
    assert!(!handshake.handle_datagram(&response).await.is_empty());
    assert!(handshake.take_connection().is_some());
}

/// They're told when their slot is needed, instead of a waiting player losing
/// theirs.
#[tokio::test]
async fn a_booted_login_makes_room_before_the_others() {
    let store = Arc::new(MemoryStore::new());
    let server = Arc::new(Server::with_store(store.clone()));
    server.add("player", "Ari").await;
    let mo = server.add("staff", "Mo").await;
    assert!(store.set_role("staff", Role::Moderator).unwrap());
    let mut moderator = server.enter("staff", mo).await;
    let mut handshake = handshake(&server);
    let oldest = handshake.handle_datagram(&login("oldest")).await;
    for i in 2..MAX_LOGINS {
        handshake.handle_datagram(&login(&format!("{i}"))).await;
    }
    handshake.handle_datagram(&login("player")).await;

    moderator.send(talk("@boot Ari")).await;
    let answers = handshake.handle_datagram(&login("newest")).await;
    let messages = answers.iter().filter_map(|d| parse_fragment(d));
    let booted = messages.filter(|m| m.1 == OPCODE_LOGIN_ACCOUNT_BOOTED);
    assert_eq!(booted.count(), 1);
    assert_eq!(handshake.handle_datagram(&login("oldest")).await, oldest);
}

#[tokio::test]
async fn garbage_and_repeated_wrong_passwords_take_no_room() {
    let server = Arc::new(Server::new());
    server.add("player", "Ari").await;
    server.log_in("other").await;
    let mut wrong_password = login_request("other");
    let password = wrong_password.windows(2).rposition(|w| w == b"pw");
    wrong_password[password.unwrap()] = b'q';
    let wrong_password = PacketSealer::default().seal(&wrong_password);
    let mut handshake = handshake(&server);
    let answer = handshake.handle_datagram(&login("player")).await;
    let refusal = handshake.handle_datagram(&wrong_password).await;
    for _ in 0..2 * MAX_LOGINS {
        for datagram in [&b"garbage"[..], &talk("Forged")] {
            assert!(handshake.handle_datagram(datagram).await.is_empty());
        }
        let repeated = handshake.handle_datagram(&wrong_password).await;
        assert_eq!(repeated, refusal);
    }
    assert_eq!(handshake.handle_datagram(&login("player")).await, answer);
    assert!(handshake.take_connection().is_none());
}

/// Not even together with a refused login.
#[tokio::test]
async fn a_malformed_login_does_not_end_the_handshake() {
    let server = Arc::new(Server::new());
    server.add("player", "Ari").await;
    let mut handshake = handshake(&server);
    let wrong = PacketSealer::default().seal(&login_request_with("player", "wrong"));
    let malformed = PacketSealer::default().seal(&packet(0x0001_0000, &[0xFF; 8]));
    handshake.handle_datagram(&wrong).await;
    let answer = handshake.handle_datagram(&login("player")).await;
    assert!(handshake.handle_datagram(&malformed).await.is_empty());
    assert!(handshake.take_connection().is_none());
    assert_eq!(handshake.handle_datagram(&login("player")).await, answer);
}

/// Then the host can drop it.
#[tokio::test]
async fn a_client_that_is_refused_ends_the_handshake() {
    let server = Arc::new(Server::new());
    server.log_in("other").await;
    let mut handshake = handshake(&server);
    let login = PacketSealer::default().seal(&login_request_with("other", "wrong"));
    let answer = handshake.handle_datagram(&login).await;
    let mut sealer = PacketSealer::default();
    sealer.receive(&answer[0]);
    let response = sealer.seal(&message(DDD_RESPONSE, &[]));
    assert!(handshake.handle_datagram(&response).await.is_empty());
    assert!(handshake.take_connection().is_some_and(|c| c.is_over()));
}
