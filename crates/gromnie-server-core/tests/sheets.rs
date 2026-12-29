//! The sheets of characters that leave the world, or stay in it for long.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::{Arc, Mutex};

use common::*;
use gromnie_server_core::sheets::{Owned, Sheets};
use gromnie_server_core::store::MemoryStore;

const BOB: &str = "did:web:bob.example.org";

/// A player whose character's sheets end up in the list.
async fn enter(server: &Server, account: &str, id: u32) -> (Player, Arc<Mutex<Vec<Owned>>>) {
    let all = Arc::new(Mutex::new(Vec::new()));
    let list = all.clone();
    let sheets: Sheets = Arc::new(move |owned| list.lock().unwrap().push(owned));
    let mut player = server.log_in(account).await;
    *player.conn = player.conn.with_sheets(Some(sheets));
    assert!(entered(&player.enter(id).await));
    (player, all)
}

async fn linked() -> (Server, u32) {
    let store = Arc::new(MemoryStore::new());
    let server = Server::with_store(store.clone());
    let id = server.add("bob", "Bob").await;
    server.log_in("bob").await; // This makes the account.
    assert!(store.link_account("bob", BOB).unwrap());
    (server, id)
}

#[tokio::test]
async fn logging_off_hands_out_the_sheet_once() {
    let (server, id) = linked().await;
    let (mut bob, sheets) = enter(&server, "bob", id).await;
    assert!(sheets.lock().unwrap().is_empty(), "not before it leaves");
    bob.log_off().await;
    bob.conn.close().await;
    let sheets = sheets.lock().unwrap().clone();
    let [Owned { did, sheet }] = &sheets[..] else {
        panic!("{sheets:?}");
    };
    assert_eq!(did, BOB);
    assert_eq!((sheet.character_id, sheet.name.as_str()), (id, "Bob"));
    let stats = server.store.get_stats(id).await.unwrap().unwrap();
    assert_eq!(sheet.level, stats.level);
    let names = |values: &[gromnie_server_core::sheets::Value]| -> Vec<String> {
        values.iter().map(|it| it.name.clone()).collect()
    };
    let attributes = [
        "Strength",
        "Endurance",
        "Quickness",
        "Coordination",
        "Focus",
        "Self",
    ];
    assert_eq!(names(&sheet.attributes), attributes);
    assert_eq!(sheet.attributes[0].value, stats.attributes[0].base());
    assert_eq!(names(&sheet.vitals), ["Health", "Stamina", "Mana"]);
    assert_eq!(sheet.vitals[0].value, stats.max_vital(0));
    let run = sheet.skills.iter().find(|it| it.name == "Run");
    assert!(run.is_some(), "everyone has it: {:?}", sheet.skills);
}

#[tokio::test]
async fn a_lost_connection_hands_out_the_sheet() {
    let (server, id) = linked().await;
    let (mut bob, sheets) = enter(&server, "bob", id).await;
    bob.conn.close().await;
    assert_eq!(sheets.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_connection_that_is_lost_while_logging_off_hands_out_one_sheet() {
    let (server, id) = linked().await;
    let (mut bob, sheets) = enter(&server, "bob", id).await;
    let started = bob.start_log_off().await;
    assert!(opcodes(&started).contains(&MOTION), "it is under way");
    bob.conn.close().await;
    assert_eq!(sheets.lock().unwrap().len(), 1);
}

/// Some players hardly ever leave.
#[tokio::test]
async fn whoever_stays_hands_out_a_sheet_every_15_minutes_if_it_changed() {
    let (server, id) = linked().await;
    let (mut bob, sheets) = enter(&server, "bob", id).await;
    let count = || sheets.lock().unwrap().len();
    let play = async |bob: &mut Player, minutes: u64| {
        for _ in 0..minutes {
            server.wait(60);
            bob.send(talk("hi")).await;
        }
    };
    play(&mut bob, 14).await;
    assert_eq!(count(), 0);
    play(&mut bob, 2).await;
    assert_eq!(count(), 1, "nobody has seen this one yet");
    play(&mut bob, 40).await;
    assert_eq!(count(), 1, "nothing changed");
    // The site may have been down, or the player may have allowed it only now.
    play(&mut bob, 4 * 60 - 30).await;
    assert_eq!(count(), 2, "the same again after 4 hours");
    play(&mut bob, 40).await;
    assert_eq!(count(), 2);

    let mut stats = server.store.get_stats(id).await.unwrap().unwrap();
    stats.gain_experience(1_000_000);
    server.store.save_stats(id, &stats).await.unwrap();
    play(&mut bob, 16).await;
    assert_eq!(count(), 3);
    let newest = sheets.lock().unwrap()[2].sheet.level;
    assert_eq!(newest, stats.level);

    // It counts from when a character enters.
    play(&mut bob, 10).await;
    bob.log_off().await;
    assert_eq!(count(), 4);
    assert!(entered(&bob.enter(id).await));
    play(&mut bob, 14).await;
    assert_eq!(count(), 4);
}

/// The log-off has its own sheet, and doesn't wait for another one.
#[tokio::test]
async fn whoever_is_leaving_hands_out_only_the_last_one() {
    let (server, id) = linked().await;
    let (mut bob, sheets) = enter(&server, "bob", id).await;
    bob.send(talk("hi")).await;
    server.wait(16 * 60);
    bob.log_off().await;
    assert_eq!(sheets.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn nobody_gets_the_sheet_of_an_account_that_is_not_linked() {
    let server = Server::new();
    let id = server.add("ann", "Ann").await;
    let (mut ann, sheets) = enter(&server, "ann", id).await;
    ann.log_off().await;
    ann.conn.close().await;
    assert!(sheets.lock().unwrap().is_empty());
}
