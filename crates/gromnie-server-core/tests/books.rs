//! Integration tests for reading books.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, WeenieError};
use asheron_rs::gameactions::{InventoryUseEvent, WritingBookPageData};
use asheron_rs::gameevents::{
    CommunicationHearDirectSpeech, ItemUseDone, WritingBookOpen, WritingBookPageDataResponse,
};
use asheron_rs::types::ObjectId;
use common::items::{APPLE, Test, drop_item, put, read};
use common::*;
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::MemoryStore;

/// The class ID of Guide to Chat.
const GUIDE: u32 = 29328;

/// What the client gets as the ID of an author who isn't a player.
const NOBODY: ObjectId = ObjectId(u32::MAX);

/// With an NPC near Ari who sells nothing. Returns its ID too.
async fn with_npc() -> (Test, u32) {
    let [_, npc] = temporary();
    let id = npc.id;
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(vec![npc]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let ari = server.add("alice", "Ari").await;
    (Test { server, store, ari }, id)
}

fn use_item(id: u32) -> Vec<u8> {
    let event = InventoryUseEvent {
        object_id: ObjectId(id),
    };
    game_action(
        GameAction::InventoryUseEvent as u32,
        &encode_message(&event),
    )
}

fn ask_for_page(book: u32, page_num: i32) -> Vec<u8> {
    let ask = WritingBookPageData {
        object_id: ObjectId(book),
        page_num,
    };
    game_action(
        GameAction::WritingBookPageData as u32,
        &encode_message(&ask),
    )
}

#[derive(Debug, PartialEq)]
enum Told {
    Open(WritingBookOpen),
    Page(WritingBookPageDataResponse),
    Done(WeenieError),
    /// Who said something to the player.
    Speech(u32),
}

fn told(received: &[Received]) -> Vec<Told> {
    let one = |(opcode, payload): &Received| {
        assert_eq!(*opcode, GAME_EVENT);
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        let payload = &payload[12..];
        if event == GameEvent::WritingBookOpen as u32 {
            return Told::Open(read(payload));
        }
        if event == GameEvent::WritingBookPageDataResponse as u32 {
            return Told::Page(read(payload));
        }
        if event == GameEvent::CommunicationHearDirectSpeech as u32 {
            let speech: CommunicationHearDirectSpeech = read(payload);
            return Told::Speech(speech.sender_id.0);
        }
        assert_eq!(event, GameEvent::ItemUseDone as u32);
        Told::Done(read::<ItemUseDone>(payload).failure_type)
    };
    received.iter().map(one).collect()
}

const DONE: [Told; 1] = [Told::Done(WeenieError::None)];

#[tokio::test]
async fn a_player_opens_a_book_and_reads_its_pages() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;

    let answer = told(&ari.send(use_item(book)).await);
    let [Told::Open(open), Told::Done(WeenieError::None)] = &answer[..] else {
        panic!("{answer:?}");
    };
    assert_eq!(open.book_id, ObjectId(book));
    assert_eq!(open.inscription, "");
    assert_eq!((open.scribe_id, &*open.scribe_name), (ObjectId(0), ""));
    let pages = &open.page_data;
    assert_eq!(open.max_num_pages, pages.max_num_pages);
    assert_eq!(pages.max_num_chars_per_page, 1000);
    assert_eq!(pages.pages.count as usize, pages.pages.list.len());
    assert!(pages.pages.count >= 2);
    // Otherwise, the client turns to a blank page after the last one, and
    // tries to add it.
    assert_eq!(pages.max_num_pages, pages.pages.count, "it's full");
    for page in &pages.pages.list {
        assert_eq!(page.author_id, NOBODY);
        assert_eq!(page.version, 0xFFFF_0002);
        assert!(!page.ignore_author, "nobody may change it");
        assert_eq!((page.text_included, &page.page_text), (false, &None));
    }

    let mut texts = Vec::new();
    for (number, listed) in (0..).zip(&pages.pages.list) {
        let answer = told(&ari.send(ask_for_page(book, number)).await);
        let [Told::Page(page)] = &answer[..] else {
            panic!("{answer:?}");
        };
        assert_eq!(page.object_id, ObjectId(book));
        assert_eq!(page.page, number as u32);
        assert!(page.page_data.text_included);
        assert_eq!(page.page_data.author_id, NOBODY);
        assert_eq!(page.page_data.author_name, listed.author_name);
        let text = page.page_data.page_text.clone().unwrap();
        assert!((1..=1000).contains(&text.chars().count()));
        assert!(!texts.contains(&text), "each page has its own text");
        texts.push(text);
    }
}

#[tokio::test]
async fn a_dropped_book_can_be_read_again_once_it_is_picked_up() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    ari.send(drop_item(book)).await;
    assert_eq!(test.has().await, []);
    assert_eq!(told(&ari.send(use_item(book)).await), DONE);
    assert_eq!(ari.send(ask_for_page(book, 0)).await, []);

    ari.send(put(book, test.ari, 0)).await;
    assert_eq!(test.has().await, [(book, 1, 0)]);
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
    assert_eq!(told(&ari.send(ask_for_page(book, 0)).await).len(), 1);
}

/// The client waits for this after using anything.
#[tokio::test]
async fn using_something_else_only_ends_the_wait() {
    let test = Test::new().await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    for id in [apple, test.ari, 0, u32::MAX] {
        assert_eq!(told(&ari.send(use_item(id)).await), DONE, "{id:#x}");
    }
    let cut_off = game_action(GameAction::InventoryUseEvent as u32, &[1, 2]);
    assert_eq!(told(&ari.send(cut_off).await), DONE);
    assert_eq!(ari.log().matches("UNPARSEABLE_USE").count(), 1);
}

#[tokio::test]
async fn only_those_who_carry_a_book_can_read_it() {
    let test = Test::new().await;
    test.server.add("bob", "Bo").await;
    let book = test.give_to("Bo", GUIDE, 1).await;
    let mut ari = test.play().await;
    assert_eq!(told(&ari.send(use_item(book)).await), DONE);
    assert_eq!(ari.send(ask_for_page(book, 0)).await, []);
}

#[tokio::test]
async fn pages_that_do_not_exist_get_no_answer() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    for (id, page) in [(book, -1), (book, 255), (book, i32::MAX), (apple, 0)] {
        assert_eq!(ari.send(ask_for_page(id, page)).await, [], "{id:#x} {page}");
    }
    let cut_off = game_action(GameAction::WritingBookPageData as u32, &[1, 2, 3, 4]);
    assert_eq!(ari.send(cut_off).await, []);
    assert_eq!(ari.log().matches("UNPARSEABLE_PAGE_REQUEST").count(), 1);
    assert_eq!(told(&ari.send(ask_for_page(book, 0)).await).len(), 1);
}

#[tokio::test]
async fn a_client_that_reads_too_fast_has_to_wait() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    let mut pages = 0;
    while !ari.send(ask_for_page(book, 0)).await.is_empty() {
        pages += 1;
        assert!(pages < 1000, "there's no limit");
    }
    assert!(pages >= 20, "a book can be leafed through: {pages}");
    // Opening one isn't turning a page.
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);

    test.server.wait(5);
    assert_eq!(told(&ari.send(ask_for_page(book, 0)).await).len(), 1);
}

/// Anything that's used counts once, for the same limit.
#[tokio::test]
async fn books_and_npcs_share_a_limit() {
    let (test, npc) = with_npc().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    for id in [book, npc, book, npc, book] {
        let answer = told(&ari.send(use_item(id)).await);
        let done = answer.iter().filter(|told| **told == DONE[0]).count();
        assert_eq!((answer.len(), done), (2, 1), "{id:#x}: {answer:?}");
        let says = answer.contains(&Told::Speech(npc));
        assert_eq!(says, id == npc);
    }
    let busy = [Told::Done(WeenieError::YoureTooBusy)];
    for id in [book, npc] {
        assert_eq!(told(&ari.send(use_item(id)).await), busy);
    }
    test.server.wait(1);
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
}

#[tokio::test]
async fn a_use_that_makes_no_sense_does_not_count() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    for _ in 0..20 {
        let cut_off = game_action(GameAction::InventoryUseEvent as u32, &[1, 2]);
        assert_eq!(told(&ari.send(cut_off).await), DONE);
    }
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
}

/// They aren't items, so nobody has to look for them there.
#[tokio::test]
async fn npcs_can_be_used_while_the_items_cannot_be_loaded() {
    let (test, npc) = with_npc().await;
    let mut ari = test.play().await;
    test.store.failing_items.store(true, Ordering::Relaxed);
    let answer = told(&ari.send(use_item(npc)).await);
    assert_eq!(answer, [Told::Done(WeenieError::None), Told::Speech(npc)]);
}

#[tokio::test]
async fn a_book_stays_closed_while_the_database_fails() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    for failing in [&test.store.failing_items, &test.store.failing_books] {
        failing.store(true, Ordering::Relaxed);
        let failed = [Told::Done(WeenieError::ActionCancelled)];
        assert_eq!(told(&ari.send(use_item(book)).await), failed);
        assert_eq!(ari.send(ask_for_page(book, 0)).await, []);

        failing.store(false, Ordering::Relaxed);
        assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
    }
    assert!(ari.log().contains("STORE_ERROR book_pages"));
}
