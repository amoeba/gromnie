//! The first login with a new name registers the account.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FlakyStore, Player, Server, login_request_with, message, packet};
use gromnie_server_core::passwords::Passwords;

/// Whether the server lets `player`, who sent a login request, go on to
/// character select.
async fn got_in(player: &mut Player) -> bool {
    let connect_response = packet(0x0008_0000, &1u64.to_le_bytes());
    player.send(connect_response).await;
    !player.send(message(0xF7E6, &[])).await.is_empty()
}

/// Bob registers after someone else's login found that there's no such account,
/// but before it creates one. Returns whether each of them gets in.
async fn race(their_password: &str) -> (bool, bool) {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let mut other = server.connect("bob");
    let mut bob = server.connect("bob");

    let request = login_request_with("bob", their_password);
    // It has looked the account up, and is about to create it.
    let login = store.start_after(1, other.send(request));
    bob.send(login_request_with("bob", "bob's")).await;
    login.await;

    (got_in(&mut bob).await, got_in(&mut other).await)
}

#[tokio::test]
async fn only_the_password_that_was_stored_gets_in() {
    assert_eq!(race("other").await, (true, false));
}

#[tokio::test]
async fn the_same_password_gets_in_twice() {
    assert_eq!(race("bob's").await, (true, true));
}

/// Clients repeat their login every 2 seconds, and each check takes a lot of CPU.
#[tokio::test]
async fn repeated_logins_are_checked_once() {
    let server = Server::new();
    server.add("bob", "Bob").await;
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let passwords = Arc::new(Passwords::new(1, move |job| {
        count.fetch_add(1, Ordering::Relaxed);
        job();
    }));

    for (password, right) in [("wrong", false), ("pw", true)] {
        checks.store(0, Ordering::Relaxed);
        let mut bob = server.connect("bob");
        bob.conn = bob.conn.with_passwords(passwords.clone());
        for _ in 0..20 {
            bob.send(login_request_with("bob", password)).await;
        }
        assert_eq!(checks.load(Ordering::Relaxed), 1, "{password}");
        assert_eq!(got_in(&mut bob).await, right, "{password}");
    }
}
