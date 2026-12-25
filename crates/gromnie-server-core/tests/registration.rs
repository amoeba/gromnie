//! The first login with a new name registers the account.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use common::{FlakyStore, Player, Server, login_request_with, message, packet};
use gromnie_server_core::store::Store;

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

    let account = store.inner.get_account("bob").await.unwrap().unwrap();
    assert_eq!(account.password, "bob's");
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
