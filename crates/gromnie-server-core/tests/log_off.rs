//! Integration tests for logging off to character select.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, Waker};

use common::*;
use gromnie_server_core::store::{Played, Store};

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
    const SET_OPTION: u32 = 0x5;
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
    // Others can invite this one: IgnoreFellowshipRequests in ACE's CharacterOption
    let option = [2u32, 0].map(u32::to_le_bytes).concat();
    friend.send(game_action(SET_OPTION, &option)).await;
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
    for disconnects in [false, true] {
        let mut player = server.enter("one", ari).await;
        // The first half of a message that says something
        let talk_message = &talk("Half")[36..];
        let (first, second) = talk_message.split_at(12);
        player.send(packet(4, &fragment(2, 0, first))).await;

        if disconnects {
            player.send(packet(DISCONNECT, &[])).await;
            pass(&server, 5);
        } else {
            player.log_off().await;
        }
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
        player.conn.close().await; // They come back before that's done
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

/// The motion that a character makes when it logs off, as in the retail
/// captures: standing still, one command, and not the player's doing.
fn log_out_motion(id: u32, [movement, server_control, number]: [u16; 3]) -> Received {
    let mut data = id.to_le_bytes().to_vec();
    for value in [
        1,
        movement,
        server_control,
        0,
        0,
        0x3D,
        0x80,
        0,
        0x11E,
        number,
    ] {
        data.extend_from_slice(&u16::to_le_bytes(value));
    }
    data.extend_from_slice(&1f32.to_le_bytes());
    (MOTION, data)
}

fn pass(server: &Server, seconds: u64) {
    server.wait(seconds);
    server.world.expire(server.now());
}

/// A player and someone who sees them. Both have loaded the world.
async fn two(server: &Server) -> (Player, u32, Player) {
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut player = server.enter("one", ari).await;
    player.send(game_action(LOGIN_COMPLETE, &[])).await;
    let mut watcher = server.enter("two", bo).await;
    watcher.send(game_action(LOGIN_COMPLETE, &[])).await;
    player.pushed();
    watcher.pushed();
    (player, ari, watcher)
}

const LOGIN_COMPLETE: u32 = 0xA1;
const RECALL: u32 = 0x28D; // To the marketplace, which takes no time
const MOVE_TO_STATE: u32 = 0xF61C;

#[tokio::test]
async fn everyone_sees_the_animation_for_five_seconds() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    let received = player.start_log_off().await;
    assert_eq!(received, [log_out_motion(id, [1, 1, 1])]);
    let seen = watcher.pushed();
    assert!(seen.contains(&log_out_motion(id, [1, 1, 1])), "{seen:x?}");

    pass(&server, 4);
    assert_eq!(player.pushed(), []);
    assert_eq!(watcher.pushed(), []);
    pass(&server, 1);
    assert_eq!(
        opcodes(&player.pushed()),
        [LOG_OFF, CHARACTER_LIST, WORLD_INFO]
    );
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);

    // The next one starts over.
    assert!(entered(&player.enter(id).await));
    let received = player.start_log_off().await;
    assert!(received.contains(&log_out_motion(id, [1, 1, 1])));
}

#[tokio::test]
async fn asking_again_changes_nothing() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    player.start_log_off().await;
    watcher.pushed();
    for _ in 0..4 {
        pass(&server, 1);
        assert_eq!(player.start_log_off().await, []);
        assert_eq!(watcher.pushed(), []);
    }
    pass(&server, 1);
    assert_eq!(opcodes(&player.pushed())[0], LOG_OFF);
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);
}

#[tokio::test]
async fn someone_who_logs_off_can_only_talk() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    player.start_log_off().await;
    watcher.pushed();
    let stats = server.store.get_stats(id).await.unwrap();
    for ignored in [
        train(),
        talk("@boot Bo"),
        game_action(RECALL, &[]),
        game_action(MOVE_TO_STATE, &[0; 64]),
        message(ENTER_WORLD_REQUEST, &[]),
        message(0xF656, &[0; 200]), // Create a character
    ] {
        assert_eq!(player.send(ignored).await, []);
    }
    assert_eq!(watcher.pushed(), []);
    assert_eq!(server.store.get_stats(id).await.unwrap(), stats);

    let heard = player.send(talk("Bye")).await;
    assert_eq!(opcodes(&heard), [HEAR_SPEECH]);
    assert_eq!(opcodes(&watcher.pushed()), [HEAR_SPEECH]);
}

#[tokio::test]
async fn a_lost_player_logs_off_too() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    // They closed the window, or the host gave up on them.
    for closes in [true, false] {
        match closes {
            true => assert_eq!(player.send(packet(DISCONNECT, &[])).await, []),
            false => player.conn.close().await,
        }
        drop(player);
        let seen = watcher.pushed();
        assert!(seen.contains(&log_out_motion(id, [1, 1, 1])), "{seen:x?}");
        pass(&server, 4);
        assert_eq!(watcher.news(), []);
        pass(&server, 1);
        assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);
        player = server.enter("one", id).await;
        player.send(game_action(LOGIN_COMPLETE, &[])).await;
        watcher.pushed();
    }
    // Losing the connection in the middle doesn't take longer.
    player.start_log_off().await;
    pass(&server, 3);
    player.conn.close().await;
    drop(player);
    watcher.pushed();
    pass(&server, 1);
    assert_eq!(watcher.news(), []);
    pass(&server, 1);
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);
}

#[tokio::test]
async fn coming_back_ends_the_animation() {
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    player.start_log_off().await;
    watcher.pushed();
    let mut again = server.enter("one", id).await;
    assert_eq!(
        opcodes(&watcher.pushed())[..2],
        [DELETE_OBJECT, CREATE_OBJECT]
    );
    assert_eq!(opcodes(&player.pushed())[0], LOG_OFF);
    pass(&server, 10);
    assert!(!opcodes(&watcher.pushed()).contains(&DELETE_OBJECT));
    assert_eq!(opcodes(&again.send(talk("Hi")).await), [HEAR_SPEECH]);
}

#[tokio::test]
async fn logging_off_shows_someone_who_was_hidden() {
    const SET_STATE: u32 = 0xF74B;
    let server = Server::new();
    let (mut player, id, mut watcher) = two(&server).await;
    player.send(game_action(RECALL, &[])).await;
    watcher.pushed();
    let received = player.start_log_off().await;
    assert_eq!(opcodes(&received), [SET_STATE, MOTION]);
    assert_eq!(received[0].1[4..8], 0x0040_0408u32.to_le_bytes());
    let seen = watcher.pushed();
    assert_eq!(object_id(&seen, SET_STATE), id);
    assert_eq!(opcodes(&seen).last(), Some(&MOTION));
}

#[tokio::test]
async fn a_logout_ends_even_if_nobody_was_there_to_see_it() {
    // Some hosts only do upkeep while someone is connected.
    let server = Server::new();
    let (mut player, _, watcher) = two(&server).await;
    drop(watcher);
    player.conn.close().await;
    drop(player);
    server.wait(100);
    let cy = server.add("three", "Cy").await;
    let mut late = server.log_in("three").await;
    let received = late.enter(cy).await;
    let created = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    assert_eq!(created.count(), 1);
}

#[tokio::test]
async fn a_clock_that_is_set_back_does_not_prolong_a_logout() {
    let server = Server::new();
    let (mut player, _, _watcher) = two(&server).await;
    player.start_log_off().await;
    server.set_back(1000);
    server.world.expire(server.now());
    assert_eq!(opcodes(&player.pushed())[0], LOG_OFF);
}

#[tokio::test]
async fn the_animation_does_not_wait_for_the_store() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut player, id, mut watcher) = two(&server).await;
    server.wait(20);
    watcher.pushed();
    store.hanging.store(true, Ordering::Relaxed);
    let mut context = Context::from_waker(Waker::noop());
    let started = pin!(player.start_log_off()).poll(&mut context);
    let Poll::Ready(received) = started else {
        panic!("it waits for the store");
    };
    assert_eq!(received, [log_out_motion(id, [1, 1, 1])]);
    assert_eq!(player.pushed(), []);
    // The character still leaves in time, and the player hears it later.
    pass(&server, 5);
    assert_eq!(player.pushed(), []);
    assert_eq!(player.send(talk("Hi")).await, []);
    assert_eq!(player.pushed(), []);
    assert_eq!(object_id(&watcher.pushed(), DELETE_OBJECT), id);
    store.hanging.store(false, Ordering::Relaxed);
    let received = player.pushed();
    assert_eq!(opcodes(&received), [LOG_OFF, CHARACTER_LIST, WORLD_INFO]);
    assert_eq!(
        store
            .save_played(id, Played::default())
            .await
            .unwrap()
            .seconds,
        20
    );
    assert!(entered(&player.enter(id).await));

    // Losing the connection doesn't lose what's still to be stored.
    server.wait(20);
    store.hanging.store(true, Ordering::Relaxed);
    player.start_log_off().await;
    store.hanging.store(false, Ordering::Relaxed);
    player.conn.close().await;
    assert_eq!(
        store
            .save_played(id, Played::default())
            .await
            .unwrap()
            .seconds,
        45
    );
}

/// Not even if it's time to store how long the character was played.
#[tokio::test]
async fn the_animation_does_not_wait_for_the_store_after_a_long_time_either() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut player, id, mut watcher) = two(&server).await;
    server.wait(300);
    watcher.pushed();
    store.hanging.store(true, Ordering::Relaxed);
    let mut context = Context::from_waker(Waker::noop());
    let started = pin!(player.start_log_off()).poll(&mut context);
    let Poll::Ready(received) = started else {
        panic!("it waits for the store");
    };
    assert_eq!(received, [log_out_motion(id, [1, 1, 1])]);
    assert!(watcher.pushed().contains(&log_out_motion(id, [1, 1, 1])));
    store.hanging.store(false, Ordering::Relaxed);
    pass(&server, 5);
    assert_eq!(opcodes(&player.pushed())[0], LOG_OFF);
    assert_eq!(
        store
            .save_played(id, Played::default())
            .await
            .unwrap()
            .seconds,
        300
    );
}
