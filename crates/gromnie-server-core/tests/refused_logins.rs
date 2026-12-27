//! What players are told if they can't log in with what they typed.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::passwords::Passwords;

const BOOTED: u32 = 0xF7DC;
const DDD_RESPONSE: u32 = 0xF7E6;
const WRONG_PASSWORD: &str = " because the password entered for this account was not correct";

/// A server where bob has an account, and how many passwords it has checked.
async fn server() -> (Server, Arc<Passwords>, Arc<AtomicUsize>) {
    let server = Server::new();
    server.add("bob", "Bob").await;
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let passwords = Passwords::new(1, move |job| {
        count.fetch_add(1, Ordering::Relaxed);
        job();
    });
    (server, Arc::new(passwords), checks)
}

fn connect_response() -> Vec<u8> {
    packet(0x0008_0000, &1u64.to_le_bytes())
}

/// Someone's login with a ticket that a login server of retail made.
fn ticket(account: &str) -> Vec<u8> {
    let mut login = login_request_with(account, "ticket");
    login[32..36].copy_from_slice(&0x4000_0002u32.to_le_bytes());
    login
}

fn size(datagrams: &[Vec<u8>]) -> usize {
    datagrams.iter().map(Vec::len).sum()
}

#[tokio::test]
async fn a_wrong_password_gets_an_explanation() {
    let (server, passwords, checks) = server().await;
    let mut bob = server.connect("bob");
    *bob.conn = bob.conn.with_passwords(passwords);

    // Anyone can send a login from someone else's address. So the server says
    // no more than for the right password, until the client answers.
    let login = PacketSealer::default().seal(&login_request_with("bob", "wrong"));
    let answer = bob.conn.handle_datagram(&login).await;
    assert_eq!(answer.len(), 1);
    assert!(size(&answer) <= login.len());
    for _ in 0..20 {
        assert_eq!(bob.conn.handle_datagram(&login).await, answer);
    }
    assert_eq!(checks.load(Ordering::Relaxed), 1);
    assert!(!bob.conn.is_over());

    bob.sealer.receive(&answer[0]);
    let told = bob.send(connect_response()).await;
    assert_eq!(told, [(BOOTED, string_bytes(WRONG_PASSWORD))]);
    assert!(bob.conn.is_over());
    assert!(bob.send(message(DDD_RESPONSE, &[])).await.is_empty());
}

/// There, the client's answer can't reach the server.
#[tokio::test]
async fn a_wrong_password_gets_an_explanation_without_a_world_port() {
    let (server, passwords, checks) = server().await;
    let mut right = server.connect("bob").conn.without_world_port();
    let login = PacketSealer::default().seal(&login_request("bob"));
    let usual_answer = right.handle_datagram(&login).await;

    let mut bob = server.connect("bob");
    *bob.conn = bob.conn.without_world_port().with_passwords(passwords);
    let told = bob.send(login_request_with("bob", "wrong")).await;
    assert_eq!(told, [(BOOTED, string_bytes(WRONG_PASSWORD))]);

    // It can get lost, so the client gets it again.
    let login = PacketSealer::default().seal(&login_request_with("bob", "wrong"));
    let answer = bob.conn.handle_datagram(&login).await;
    assert_eq!(answer.len(), 2);
    assert!(size(&answer) <= size(&usual_answer) + 16);
    assert_eq!(bob.conn.handle_datagram(&login).await, answer);
    assert_eq!(checks.load(Ordering::Relaxed), 1);
    assert!(!bob.conn.is_over());

    // Now it certainly has it.
    assert!(bob.send(message(DDD_RESPONSE, &[])).await.is_empty());
    assert!(bob.conn.is_over());
}

#[tokio::test]
async fn a_ticket_is_not_a_password() {
    let (server, passwords, checks) = server().await;
    for account in ["bob", "new"] {
        let mut player = server.connect(account);
        *player.conn = player.conn.with_passwords(passwords.clone());
        assert_eq!(player.send(ticket(account)).await, []);
        let told = player.send(connect_response()).await;
        // ID_CHAR_ERROR_ACCOUNT_INVALID
        assert_eq!(told, [(CHARACTER_ERROR, 9u32.to_le_bytes().to_vec())]);
        assert!(player.conn.is_over());
    }
    assert_eq!(checks.load(Ordering::Relaxed), 0);
    let new = server.store.get_account("new").await.unwrap();
    assert!(new.is_none());
}

#[tokio::test]
async fn a_wrong_password_does_not_affect_who_is_logged_in() {
    let server = Server::new();
    let id = server.add("bob", "Bob").await;
    let mut bob = server.enter("bob", id).await;
    let mut other = server.connect("bob");
    other.send(login_request_with("bob", "wrong")).await;
    other.send(connect_response()).await;
    assert!(other.conn.is_over());
    // Also if it comes from the same address.
    assert_eq!(bob.send(login_request_with("bob", "wrong")).await, []);
    assert_eq!(bob.send(ticket("bob")).await, []);
    assert!(!bob.conn.is_over());
    assert!(!bob.send(talk("Still here")).await.is_empty());
}

/// Not even one that's empty.
#[tokio::test]
async fn a_ticket_does_not_affect_who_logs_in_without_a_password() {
    let server = Server::new();
    let mut player = server.connect("new");
    *player.conn = player.conn.without_world_port();
    let empty = PacketSealer::default().seal(&login_request_with("new", ""));
    let answer = player.conn.handle_datagram(&empty).await;
    assert_eq!(player.conn.handle_datagram(&empty).await, answer);
    let ticket = PacketSealer::default().seal(&ticket("new"));
    assert!(player.conn.handle_datagram(&ticket).await.is_empty());
}
