//! Integration tests for logging off to character select.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::store::Store;

/// What the server says when a character can't be placed in the world now.
const COULD_NOT_PLACE: u32 = 0x14;
const NO_ACCOUNT_INFORMATION: u32 = 3;
const DISCONNECT: u32 = 0x8000;

fn object_id(received: &[Received], opcode: u32) -> u32 {
    let payload = only(received, opcode);
    u32::from_le_bytes(payload[..4].try_into().unwrap())
}

async fn experience(store: &dyn Store, id: u32) -> u64 {
    let stats = store.get_stats(id).await.unwrap().unwrap();
    stats.total_experience
}

#[tokio::test]
async fn logging_off_goes_back_to_character_select() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("one", "Bo").await;
    let cy = server.add("two", "Cy").await;
    let mut watcher = server.enter("two", cy).await;
    let mut player = server.enter("one", ari).await;
    assert_eq!(object_id(&watcher.pushed(), CREATE_OBJECT), ari);

    let received = player.log_off().await;
    assert_eq!(opcodes(&received), [LOG_OFF, CHARACTER_LIST, WORLD_INFO]);
    assert_eq!(received[0].1, [], "the confirmation has no payload");
    assert_eq!(names(&roster(&received)), ["Ari", "Bo"]);
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), ari);
    assert_eq!(player.pushed(), []);

    // Any character can enter now.
    for id in [bo, ari] {
        assert!(entered(&player.enter(id).await));
        assert_eq!(object_id(&watcher.pushed(), CREATE_OBJECT), id);
        player.log_off().await;
        assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);
    }
}

#[tokio::test]
async fn logging_off_leaves_the_fellowship() {
    const CREATE: u32 = 0xA2;
    const RECRUIT: u32 = 0xA5;
    const CONFIRMATION_REQUEST: u32 = 0x274;
    const CONFIRMATION_RESPONSE: u32 = 0x275;
    const QUIT: u32 = 0xA3;
    fn events(received: &[Received]) -> Vec<(u32, &[u8])> {
        let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
        let split = events.map(|(_, payload)| {
            let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            (event, &payload[12..])
        });
        split.collect()
    }

    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut leader = server.enter("one", ari).await;
    let mut friend = server.enter("two", bo).await;
    leader.pushed();
    let name = [&string_bytes("Us")[..], &1u32.to_le_bytes()].concat();
    leader.send(game_action(CREATE, &name)).await;
    leader.send(game_action(RECRUIT, &bo.to_le_bytes())).await;
    let invitation = friend.pushed();
    let request = events(&invitation)[0];
    assert_eq!(request.0, CONFIRMATION_REQUEST);
    let accept = [&request.1[..8], &1u32.to_le_bytes()].concat();
    friend
        .send(game_action(CONFIRMATION_RESPONSE, &accept))
        .await;
    leader.pushed();

    friend.log_off().await;
    let received = leader.pushed();
    let quit = (QUIT, &bo.to_le_bytes()[..]);
    assert!(events(&received).contains(&quit), "{received:x?}");
}

#[tokio::test]
async fn messages_after_logging_off_do_nothing() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    for leave in [message(LOG_OFF, &[]), packet(DISCONNECT, &[])] {
        let mut player = server.enter("one", ari).await;
        // The first half of a message that says something
        let talk_message = &talk("Half")[36..];
        let (first, second) = talk_message.split_at(12);
        player.send(packet(4, &fragment(2, 0, first))).await;

        player.send(leave).await;
        watcher.pushed();
        let stats = server.store.get_stats(ari).await.unwrap();
        for late in [talk("Hi"), train(), message(LOG_OFF, &[])] {
            assert_eq!(player.send(late).await, []);
        }
        assert_eq!(watcher.pushed(), []);
        assert_eq!(server.store.get_stats(ari).await.unwrap(), stats);

        if player.conn.is_over() {
            continue; // It said goodbye, so it can't enter again.
        }
        // Not even if another character is in the world by now.
        assert!(entered(&player.enter(ari).await));
        watcher.pushed();
        player.send(packet(4, &fragment(2, 1, second))).await;
        assert_eq!(watcher.pushed(), []);
        drop(player);
        watcher.pushed();
    }
}

#[tokio::test]
async fn logging_off_at_the_wrong_time_does_nothing() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let mut player = server.log_in("one").await;
    assert_eq!(player.log_off().await, []);
    player.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert_eq!(player.log_off().await, []);
    assert!(entered(&player.enter(ari).await));
    assert_ne!(player.log_off().await, []);
    assert_eq!(player.log_off().await, []);
}

#[tokio::test]
async fn logging_off_works_without_the_store() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut watcher = server.enter("two", bo).await;
    let mut player = server.enter("one", ari).await;
    watcher.pushed();

    store.failing.store(true, Ordering::Relaxed);
    let received = player.log_off().await;
    assert_eq!(opcodes(&received[..1]), [LOG_OFF]);
    assert_eq!(error(&received[1..]), NO_ACCOUNT_INFORMATION);
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), ari);

    store.failing.store(false, Ordering::Relaxed);
    assert!(entered(&player.enter(ari).await));
}

/// Another connection plays the character by then.
#[tokio::test]
async fn a_replaced_connection_cannot_act_for_the_character_or_log_it_off() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut old = server.enter("one", ari).await;
    let mut new = server.enter("one", ari).await;
    let mut watcher = server.enter("two", bo).await;
    new.pushed();

    let stats = server.store.get_stats(ari).await.unwrap();
    old.send(train()).await; // It's told that it was replaced
    assert_eq!(old.send(train()).await, []);
    assert_eq!(server.store.get_stats(ari).await.unwrap(), stats);

    assert_eq!(names(&roster(&old.log_off().await)), ["Ari"]);
    assert_eq!(watcher.pushed(), []);
    assert_eq!(opcodes(&new.send(talk("Still here")).await), [HEAR_SPEECH]);
}

#[tokio::test]
async fn logging_in_again_does_not_earn_experience() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    for _ in 0..3 {
        let mut player = server.enter("one", ari).await;
        assert_eq!(experience(&*server.store, ari).await, 1000);
        player.send(packet(DISCONNECT, &[])).await;
    }
    // Nor does it if all of it is spent.
    let mut stats = server.store.get_stats(ari).await.unwrap().unwrap();
    stats.available_experience = 0;
    server.store.save_stats(ari, &stats).await.unwrap();
    server.enter("one", ari).await;
    let stats = server.store.get_stats(ari).await.unwrap().unwrap();
    assert_eq!(stats.available_experience, 0);
}

#[tokio::test]
async fn logging_off_and_on_does_not_earn_experience() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("one", "Bo").await;
    let mut player = server.enter("one", ari).await;
    let earned = experience(&*server.store, ari).await;
    for id in [bo, ari] {
        player.log_off().await;
        assert!(entered(&player.enter(id).await));
        assert_eq!(experience(&*server.store, id).await, earned);
    }
}

/// Neither other characters nor new connections get around this.
#[tokio::test]
async fn an_account_cannot_flood_others_by_logging_off_and_on() {
    let server = Server::new();
    let ids = [
        server.add("one", "Ari").await,
        server.add("one", "Bo").await,
    ];
    let cy = server.add("two", "Cy").await;
    let mut watcher = server.enter("two", cy).await;
    let mut entries = 0;
    let mut last = Vec::new();
    for attempt in 0..100 {
        let mut player = server.log_in("one").await;
        last = player.enter(ids[attempt % 2]).await;
        entries += usize::from(entered(&last));
        player.log_off().await;
        watcher.pushed();
    }
    assert!((3..=10).contains(&entries), "{entries} entries");
    assert_eq!(error(&last), COULD_NOT_PLACE);

    // That's only for this account, and it passes.
    let mut other = watcher;
    other.log_off().await;
    assert!(entered(&other.enter(cy).await));
    server.wait(60);
    server.enter("one", ids[0]).await;
}

/// The client starts over with each character.
#[tokio::test]
async fn sequences_start_over_with_the_next_character() {
    const TRAIN_VITAL: u32 = 0x44;
    const SET_AFK_MODE: u32 = 0xF;
    const TRAIN_SKILL: u32 = 0x47;
    // Int, int64, bool, skill, attribute, vital
    const UPDATES: [u32; 6] = [0x2CD, 0x2CF, 0x2D1, 0x2DD, 0x2E3, 0x2E7];
    /// Enter the world and get one of each numbered message.
    async fn sequences(player: &mut Player, id: u32) -> Vec<(u32, Vec<u8>)> {
        let mut received = player.enter(id).await;
        received.extend(player.send(train()).await);
        let vital = [1u32, 100].map(u32::to_le_bytes).concat();
        received.extend(player.send(game_action(TRAIN_VITAL, &vital)).await);
        let cooking = [39u32, 4].map(u32::to_le_bytes).concat();
        received.extend(player.send(game_action(TRAIN_SKILL, &cooking)).await);
        let afk = game_action(SET_AFK_MODE, &1u32.to_le_bytes());
        received.extend(player.send(afk).await);
        for wanted in [&[GAME_EVENT][..], &UPDATES].concat() {
            assert!(opcodes(&received).contains(&wanted), "0x{wanted:x}");
        }
        let numbered = received
            .iter()
            .filter_map(|(opcode, payload)| match opcode {
                &GAME_EVENT => Some((*opcode, payload[4..8].to_vec())),
                _ if UPDATES.contains(opcode) => Some((*opcode, payload[..1].to_vec())),
                _ => None,
            });
        numbered.collect()
    }
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let mut player = server.log_in("one").await;
    let first = sequences(&mut player, ari).await;
    player.log_off().await;
    assert_eq!(sequences(&mut player, ari).await, first);
}
