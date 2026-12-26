//! Integration tests for reading books.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, WeenieError};
use asheron_rs::gameactions::{InventoryUseEvent, WritingBookPageData};
use asheron_rs::gameevents::{ItemUseDone, WritingBookOpen, WritingBookPageDataResponse};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::ObjectId;
use common::*;
use gromnie_server_core::items::{GiveItem, Stack};
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::Store;

// Class IDs
const APPLE: u32 = 258;
const GUIDE: u32 = 29328;

/// What the client gets as the ID of an author who isn't a player.
const NOBODY: ObjectId = ObjectId(u32::MAX);

struct Test {
    server: Server,
    store: Arc<FlakyStore>,
    ari: u32,
}

impl Test {
    async fn new() -> Self {
        let store = Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        let ari = server.add("alice", "Ari").await;
        Self { server, store, ari }
    }

    async fn give(&self, name: &str, class: u32) -> u32 {
        let mut found = self.store.inner.item_definitions(&[class]).await.unwrap();
        let item = Stack::new(found.remove(0), 1).unwrap();
        match self.store.inner.give_item(name, item).unwrap() {
            GiveItem::Given(id) => id,
            other => panic!("couldn't give it: {other:?}"),
        }
    }

    async fn play(&self) -> Player {
        self.server.enter("alice", self.ari).await
    }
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
}

fn told(received: &[Received]) -> Vec<Told> {
    fn read<T: ACDataType>(payload: &[u8]) -> T {
        let mut reader = Cursor::new(payload);
        let value = T::read(&mut reader).unwrap();
        assert_eq!(reader.position(), payload.len() as u64);
        value
    }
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
        assert_eq!(event, GameEvent::ItemUseDone as u32);
        Told::Done(read::<ItemUseDone>(payload).failure_type)
    };
    received.iter().map(one).collect()
}

const DONE: [Told; 1] = [Told::Done(WeenieError::None)];

#[tokio::test]
async fn a_player_opens_a_book_and_reads_its_pages() {
    let test = Test::new().await;
    let book = test.give("Ari", GUIDE).await;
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

/// The client waits for this after using anything.
#[tokio::test]
async fn using_something_else_only_ends_the_wait() {
    let test = Test::new().await;
    let apple = test.give("Ari", APPLE).await;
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
    let book = test.give("Bo", GUIDE).await;
    let mut ari = test.play().await;
    assert_eq!(told(&ari.send(use_item(book)).await), DONE);
    assert_eq!(ari.send(ask_for_page(book, 0)).await, []);
}

#[tokio::test]
async fn pages_that_do_not_exist_get_no_answer() {
    let test = Test::new().await;
    let book = test.give("Ari", GUIDE).await;
    let apple = test.give("Ari", APPLE).await;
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
    let book = test.give("Ari", GUIDE).await;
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
    let test = Test::new().await;
    let book = test.give("Ari", GUIDE).await;
    let mut ari = test.play().await;
    let [npc, _] = temporary();
    for id in [book, npc.id, book, npc.id, book] {
        let received = ari.send(use_item(id)).await;
        let events = received
            .into_iter()
            .filter(|(opcode, _)| *opcode == GAME_EVENT);
        let answer = told(&events.collect::<Vec<_>>());
        let done = answer.iter().filter(|told| **told == DONE[0]).count();
        assert_eq!(done, 1, "{id:#x}: {answer:?}");
        let opened = answer.iter().any(|told| matches!(told, Told::Open(_)));
        assert_eq!(opened, id == book);
    }
    let busy = [Told::Done(WeenieError::YoureTooBusy)];
    for id in [book, npc.id] {
        assert_eq!(told(&ari.send(use_item(id)).await), busy);
    }
    test.server.wait(1);
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
}

#[tokio::test]
async fn a_book_stays_closed_while_the_database_fails() {
    let test = Test::new().await;
    let book = test.give("Ari", GUIDE).await;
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
