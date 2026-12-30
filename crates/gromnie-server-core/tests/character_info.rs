//! Integration tests for `/age` and `/birth`.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use common::*;
use gromnie_server_core::store::{MAX_TIME_PLAYED, Played};

const QUERY_AGE: u32 = 0x1C2;
const QUERY_BIRTH: u32 = 0x1C4;
const QUERY_AGE_RESPONSE: u32 = 0x1C3;
const TEXTBOX_STRING: u32 = 0xF7E0;
const UPDATE_INT: u32 = 0x2CD;
const DISCONNECT: u32 = 0x8000;
const KEEP_ALIVE: u32 = 0x4000;

const TOO_OFTEN: &str = "You're asking too often. Try again in a moment.";
const NOT_YOURS: &str = "You can only ask about your own character.";
const HOUR: u32 = 3600;
const LOG_OFF: u32 = 0xF653;

fn read_string(data: &[u8]) -> (String, &[u8]) {
    let length = u16::from_le_bytes([data[0], data[1]]) as usize;
    let text = String::from_utf8(data[2..2 + length].to_vec()).unwrap();
    (text, &data[(2 + length).next_multiple_of(4)..])
}

/// The text of the only message, which is a line for the chat window.
fn text(received: &[Received]) -> String {
    let (text, rest) = read_string(only(received, TEXTBOX_STRING));
    assert_eq!(opcodes(received), [TEXTBOX_STRING]);
    assert_eq!(rest, [0; 4], "the type of chat");
    text
}

async fn ask(player: &mut Player, opcode: u32, target: u32) -> Vec<Received> {
    player
        .send(game_action(opcode, &target.to_le_bytes()))
        .await
}

/// Ask with `/age`, and read the answer.
async fn age(player: &mut Player) -> String {
    let received = ask(player, QUERY_AGE, 0).await;
    let event = only(&received, GAME_EVENT);
    assert_eq!(event[8..12], QUERY_AGE_RESPONSE.to_le_bytes());
    let (name, rest) = read_string(&event[12..]);
    assert_eq!(name, "", "that's how the client knows it's about itself");
    let (age, rest) = read_string(rest);
    assert!(rest.is_empty());
    age
}

/// Let `seconds` pass, while the client shows that it's still there.
async fn play(server: &Server, player: &mut Player, seconds: u64) {
    for _ in 0..seconds / 60 {
        server.wait(60);
        player.send(packet(KEEP_ALIVE, &[0; 4])).await;
    }
    server.wait(seconds % 60);
}

async fn stored(server: &Server, id: u32) -> u32 {
    server
        .store
        .save_played(id, Played::default())
        .await
        .unwrap()
        .seconds
}

#[tokio::test]
async fn a_player_asks_how_long_they_have_played() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    assert_eq!(age(&mut player).await, "0s");
    play(&server, &mut player, 3661).await;
    assert_eq!(age(&mut player).await, "1h 1m 1s");

    // Time away doesn't count, only the animation.
    player.send(packet(DISCONNECT, &[])).await;
    server.wait(1_000_000);
    let mut player = server.log_in("one").await;
    let received = player.enter(id).await;
    let age_property = [&[0][..], &125u32.to_le_bytes(), &3666u32.to_le_bytes()].concat();
    assert_eq!(only(&received, UPDATE_INT), age_property);
    server.wait(4);
    assert_eq!(age(&mut player).await, "1h 1m 10s");
}

#[tokio::test]
async fn a_player_asks_when_their_character_was_created() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    for target in [0, id] {
        server.wait(1000);
        let received = ask(&mut player, QUERY_BIRTH, target).await;
        // 1,700,000,000 seconds after 1970
        let expected = "You were born on 11/14/2023 10:13:20 PM UTC.";
        assert_eq!(text(&received), expected);
    }
}

#[tokio::test]
async fn asking_about_someone_else_says_nothing_about_them() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let away = server.add("three", "Cy").await;
    let mut player = server.enter("one", ari).await;
    let _other = server.enter("two", bo).await;
    player.pushed();
    for target in [bo, away, 99, u32::MAX] {
        for opcode in [QUERY_AGE, QUERY_BIRTH] {
            server.wait(1000);
            let received = ask(&mut player, opcode, target).await;
            assert_eq!(text(&received), NOT_YOURS, "0x{opcode:x} {target}");
        }
    }
}

#[tokio::test]
async fn malformed_queries_are_ignored() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    for opcode in [QUERY_AGE, QUERY_BIRTH] {
        for length in 0..4 {
            let received = player.send(game_action(opcode, &vec![0; length])).await;
            assert_eq!(received, []);
        }
    }
    let mut outside = server.log_in("one").await;
    assert_eq!(ask(&mut outside, QUERY_AGE, 0).await, []);
    assert_eq!(ask(&mut outside, QUERY_BIRTH, 0).await, []);
}

#[tokio::test]
async fn floods_of_queries_are_refused() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    let mut refused = 0;
    for turn in 0..100 {
        let opcode = [QUERY_AGE, QUERY_BIRTH][turn % 2];
        let received = ask(&mut player, opcode, 0).await;
        refused +=
            usize::from(opcodes(&received) == [TEXTBOX_STRING] && text(&received) == TOO_OFTEN);
    }
    assert_eq!(refused, 95);
    server.wait(5);
    assert_eq!(age(&mut player).await, "5s");
}

#[tokio::test]
async fn time_is_stored_now_and_then() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    // Whatever happens to the server now, at most 5 minutes are lost.
    play(&server, &mut player, 299).await;
    assert_eq!(stored(&server, id).await, 0);
    server.wait(1);
    player.send(packet(KEEP_ALIVE, &[0; 4])).await;
    assert_eq!(stored(&server, id).await, 300);
    play(&server, &mut player, 240).await;
    assert_eq!(stored(&server, id).await, 300);
    play(&server, &mut player, 60).await;
    assert_eq!(stored(&server, id).await, 600);
}

#[tokio::test]
async fn closing_a_connection_stores_the_time() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    server.wait(50);
    player.conn.close().await;
    player.conn.close().await;
    player.send(packet(DISCONNECT, &[])).await;
    server.wait(50);
    player.send(packet(KEEP_ALIVE, &[0; 4])).await;
    assert_eq!(stored(&server, id).await, 50);
}

#[tokio::test]
async fn logging_off_to_character_select_stores_the_time() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    server.wait(90);
    player.start_log_off().await;
    assert_eq!(player.pushed(), []);
    assert_eq!(stored(&server, id).await, 90);

    // As in ACE, the animation counts, once the character comes back. Time at character select
    // doesn't.
    server.wait(5);
    server.world.expire(server.now());
    assert_eq!(opcodes(&player.pushed())[0], LOG_OFF);
    assert_eq!(stored(&server, id).await, 90);
    server.wait(200);
    player.enter(id).await;
    server.wait(5);
    assert_eq!(age(&mut player).await, "1m 40s");
}

#[tokio::test]
async fn two_connections_do_not_count_twice() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut old = server.enter("one", id).await;
    play(&server, &mut old, 100).await;
    let mut new = server.enter("one", id).await;
    for _ in 0..20 {
        server.wait(60);
        new.send(packet(KEEP_ALIVE, &[0; 4])).await;
        old.send(packet(KEEP_ALIVE, &[0; 4])).await;
    }
    let replaced = "Your character has entered the world from somewhere else.";
    assert_eq!(text(&ask(&mut old, QUERY_AGE, 0).await), replaced);
    assert_eq!(ask(&mut old, QUERY_AGE, 0).await, []);
    assert_eq!(ask(&mut old, QUERY_BIRTH, 0).await, []);
    old.conn.close().await;
    // That includes the 100 seconds before the new one took over.
    assert_eq!(age(&mut new).await, "21m 40s");
    new.conn.close().await;
    assert_eq!(stored(&server, id).await, 1300);
}

#[tokio::test]
async fn logging_in_again_and_again_neither_gains_nor_loses_time() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    for _ in 0..50 {
        let mut player = server.enter("one", id).await;
        server.wait(10); // The world doesn't let anyone in more often.
        player.send(packet(DISCONNECT, &[])).await;
    }
    assert_eq!(stored(&server, id).await, 500);
}

#[tokio::test]
async fn a_store_that_fails_does_not_lose_time() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    store.failing.store(true, Ordering::Relaxed);
    play(&server, &mut player, 400).await;
    let received = ask(&mut player, QUERY_AGE, 0).await;
    assert_eq!(text(&received), "Couldn't look that up. Try again later.");
    assert!(player.log().contains("STORE_ERROR save_played"));
    store.failing.store(false, Ordering::Relaxed);
    assert_eq!(age(&mut player).await, "6m 40s");
    assert_eq!(age(&mut player).await, "6m 40s", "counted once");
}

#[tokio::test]
async fn time_that_could_not_be_stored_waits_for_the_character() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let id = server.add("one", "Ari").await;
    let mut player = server.enter("one", id).await;
    server.wait(100);
    store.failing.store(true, Ordering::Relaxed);
    player.send(packet(DISCONNECT, &[])).await;
    store.failing.store(false, Ordering::Relaxed);
    server.wait(1000);

    let mut player = server.enter("one", id).await;
    assert_eq!(stored(&server, id).await, 105);
    // A host can fail to close a connection.
    server.wait(10);
    player.send(packet(KEEP_ALIVE, &[0; 4])).await;
    drop(player);
    server.enter("one", id).await;
    assert_eq!(stored(&server, id).await, 115);
}

#[tokio::test]
async fn a_slow_store_does_not_delay_logging_off() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    let mut player = server.enter("one", ari).await;
    // Leaving when it's time to store it anyway makes no difference.
    server.wait(300);
    server.world.expire(server.now());
    watcher.pushed();
    store.hanging.store(true, Ordering::Relaxed);
    let disconnect = packet(DISCONNECT, &[]);
    let mut leaving = pin!(player.send(disconnect));
    let mut context = Context::from_waker(Waker::noop());
    assert!(leaving.as_mut().poll(&mut context).is_pending());
    assert_eq!(opcodes(&watcher.pushed()).last(), Some(&MOTION));
    server.wait(5);
    server.world.expire(server.now());
    assert_eq!(opcodes(&watcher.pushed()), [DELETE_OBJECT]);
    store.hanging.store(false, Ordering::Relaxed);
    leaving.await;
    assert_eq!(stored(&server, ari).await, 300);
}

#[tokio::test]
async fn a_session_that_takes_over_is_told_the_whole_age() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    let mut old = server.enter("one", id).await;
    play(&server, &mut old, 125).await;
    let mut new = server.log_in("one").await;
    let received = new.enter(id).await;
    assert_eq!(only(&received, UPDATE_INT)[5..], 125u32.to_le_bytes());
    assert_eq!(age(&mut new).await, "2m 5s");
}

#[tokio::test]
async fn time_played_has_a_limit() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    for seconds in [MAX_TIME_PLAYED - HOUR, u32::MAX, u32::MAX] {
        server
            .store
            .save_played(id, Played::for_seconds(seconds))
            .await
            .unwrap();
    }
    let mut player = server.enter("one", id).await;
    play(&server, &mut player, 600).await;
    assert_eq!(age(&mut player).await, "828mo 15d 3h 14m 7s");
    assert_eq!(stored(&server, id).await, i32::MAX as u32);
}
