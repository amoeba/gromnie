//! Integration tests for titles.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use common::*;
use gromnie_server_core::experience::CharacterStats;

const CREATE_CHARACTER: u32 = 0xF656;
const SET_TITLE: u32 = 0x2C;
const SET_AFK_MESSAGE: u32 = 0x10;
const TITLE_TABLE: u32 = 0x29;
const ADD_OR_SET_TITLE: u32 = 0x2B;
const TEXTBOX_STRING: u32 = 0xF7E0;

const NOT_EARNED: &str = "You haven't earned that title.";
const TOO_OFTEN: &str = "You're changing your title too often. Try again in a moment.";

/// A Character_SendCharGenResult as in retail captures.
fn creation(name: &str, heritage: u32, template: u32) -> Vec<u8> {
    let mut data = string_bytes("one");
    let mut add = |values: &[u32]| data.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    add(&[1, heritage, 1]);
    add(&[0; 14 + 6 * 2]); // Looks
    add(&[template]);
    add(&[10; 6]); // Attributes
    add(&[0, 0]); // Slot and class
    add(&[55]);
    add(&[0; 55]); // Skills
    data.extend(string_bytes(name));
    data.extend([0; 16]); // Start area, admin, sentinel, checksum
    message(CREATE_CHARACTER, &data)
}

/// The payloads of all game events of this kind, as numbers.
fn events(received: &[Received], event: u32) -> Vec<Vec<u32>> {
    let payloads = received
        .iter()
        .filter(|(opcode, payload)| *opcode == GAME_EVENT && payload[8..12] == event.to_le_bytes());
    let number = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
    payloads
        .map(|(_, payload)| payload[12..].chunks(4).map(number).collect())
        .collect()
}

/// The shown title and all others, from the messages for entering the world.
fn table(received: &[Received]) -> (u32, Vec<u32>) {
    let tables = events(received, TITLE_TABLE);
    let [table] = &tables[..] else {
        panic!("not one table: {tables:?}");
    };
    assert_eq!(table[0], 1, "the version");
    assert_eq!(table[2] as usize, table.len() - 3);
    (table[1], table[3..].to_vec())
}

fn text(received: &[Received]) -> String {
    let payload = only(received, TEXTBOX_STRING);
    assert_eq!(opcodes(received), [TEXTBOX_STRING]);
    let length = u16::from_le_bytes([payload[0], payload[1]]) as usize;
    String::from_utf8(payload[2..2 + length].to_vec()).unwrap()
}

fn choice(title: u32) -> Vec<u8> {
    game_action(SET_TITLE, &title.to_le_bytes())
}

async fn choose(player: &mut Player, title: u32) -> Vec<Received> {
    player.send(choice(title)).await
}

/// Have a character that earned the titles 1, 9 and 11, and shows 9.
async fn veteran(server: &Server) -> u32 {
    let id = server.add("one", "Ari").await;
    let titles = r#"{"earned": [1, 9, 11], "shown": 9}"#;
    let stats = CharacterStats {
        titles: serde_json::from_str(titles).unwrap(),
        ..CharacterStats::new()
    };
    server.store.save_stats(id, &stats).await.unwrap();
    id
}

async fn shown(server: &Server, id: u32) -> u64 {
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    let titles = serde_json::to_value(stats.titles).unwrap();
    titles["shown"].as_u64().unwrap()
}

#[tokio::test]
async fn a_new_character_has_the_title_of_its_template() {
    let server = Server::new();
    let mut player = server.log_in("one").await;
    for (name, heritage, template, title) in [
        ("Ari", 1, 0, 1),
        ("Bo", 3, 6, 11),
        ("Cy", 12, 0, 711),
        ("Di", 1, 711, 1),
        ("Ed", 1, u32::MAX, 1),
    ] {
        let received = player.send(creation(name, heritage, template)).await;
        let list = roster(&received);
        let created = list.characters.list.iter().find(|c| c.name == name);
        let id = created.unwrap().character_id.0;
        let received = server.log_in("one").await.enter(id).await;
        assert_eq!(table(&received), (title, vec![title]), "{name}");
    }
}

#[tokio::test]
async fn an_older_character_gets_a_default_title() {
    let server = Server::new();
    let id = server.add("one", "Ari").await;
    // It has played, but there were no titles then.
    let stats = CharacterStats::new();
    server.store.save_stats(id, &stats).await.unwrap();
    for _ in 0..2 {
        let received = server.log_in("one").await.enter(id).await;
        assert_eq!(table(&received), (1, vec![1]));
    }
}

#[tokio::test]
async fn a_player_chooses_which_title_to_show() {
    let server = Server::new();
    let id = veteran(&server).await;
    let mut player = server.log_in("one").await;
    assert_eq!(table(&player.enter(id).await), (9, vec![1, 9, 11]));
    for _ in 0..2 {
        let received = choose(&mut player, 11).await;
        assert_eq!(opcodes(&received), [GAME_EVENT]);
        assert_eq!(events(&received, ADD_OR_SET_TITLE), [[11, 1]]);
    }
    let received = server.log_in("one").await.enter(id).await;
    assert_eq!(table(&received), (11, vec![1, 9, 11]));
}

#[tokio::test]
async fn titles_that_were_not_earned_are_refused() {
    let server = Server::new();
    let id = veteran(&server).await;
    let mut player = server.enter("one", id).await;
    // None, one that exists, one that doesn't, and a huge one
    for title in [0, 10, 5000, u32::MAX] {
        server.wait(100);
        assert_eq!(text(&choose(&mut player, title).await), NOT_EARNED);
    }
    for length in 0..4 {
        let cut_short = game_action(SET_TITLE, &vec![1; length]);
        assert_eq!(player.send(cut_short).await, []);
    }
    let received = server.log_in("one").await.enter(id).await;
    assert_eq!(table(&received), (9, vec![1, 9, 11]));
}

#[tokio::test]
async fn floods_of_choices_are_refused() {
    let server = Server::new();
    let id = veteran(&server).await;
    let mut player = server.enter("one", id).await;
    for turn in 0..100 {
        let received = choose(&mut player, [1, 11][turn % 2]).await;
        if turn >= 5 {
            assert_eq!(text(&received), TOO_OFTEN);
        }
    }
    assert_eq!(shown(&server, id).await, 1);
    server.wait(5);
    let received = choose(&mut player, 11).await;
    assert_eq!(events(&received, ADD_OR_SET_TITLE), [[11, 1]]);
}

#[tokio::test]
async fn a_title_that_could_not_be_stored_is_not_shown() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let id = veteran(&server).await;
    let mut player = server.enter("one", id).await;
    store.failing.store(true, Ordering::Relaxed);
    let received = choose(&mut player, 11).await;
    assert_eq!(
        text(&received),
        "Couldn't change your title. Try again later."
    );
    store.failing.store(false, Ordering::Relaxed);
    assert_eq!(shown(&server, id).await, 9);
}

#[tokio::test]
async fn only_whoever_plays_the_character_can_choose() {
    let server = Server::new();
    let id = veteran(&server).await;
    let mut outside = server.log_in("one").await;
    assert_eq!(choose(&mut outside, 11).await, []);
    let mut old = server.enter("one", id).await;
    let _new = server.enter("one", id).await;
    let replaced = "Your character has entered the world from somewhere else.";
    assert_eq!(text(&choose(&mut old, 11).await), replaced);
    assert_eq!(choose(&mut old, 11).await, []);
    assert_eq!(shown(&server, id).await, 9);
}

#[tokio::test]
async fn a_replaced_session_does_not_overwrite_a_newer_title() {
    // The old session is choosing a title or changing something else while
    // another one takes over.
    let away = game_action(SET_AFK_MESSAGE, &string_bytes("Lunch"));
    for (datagram, afk_message) in [(choice(1), None), (away, Some("Lunch"))] {
        let store = Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        let id = veteran(&server).await;
        let mut old = server.enter("one", id).await;
        store.hanging_stats.store(true, Ordering::Relaxed);
        let mut change = pin!(old.send(datagram));
        let mut context = Context::from_waker(Waker::noop());
        assert!(change.as_mut().poll(&mut context).is_pending());
        store.hanging_stats.store(false, Ordering::Relaxed);

        let mut new = server.enter("one", id).await;
        choose(&mut new, 11).await;
        assert_eq!(change.await, []);
        assert_eq!(shown(&server, id).await, 11);
        let stats = server.store.get_stats(id).await.unwrap().unwrap();
        assert_eq!(stats.afk_message.as_deref(), afk_message);
        assert_eq!(stats.total_experience, 2000, "both logins count");
    }
}
