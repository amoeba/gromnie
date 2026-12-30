//! Integration tests for reading and writing books.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, WeenieError};
use asheron_rs::gameactions::{
    InventoryUseEvent, WritingBookAddPage, WritingBookData, WritingBookDeletePage,
    WritingBookModifyPage, WritingBookPageData,
};
use asheron_rs::gameevents::{
    CommunicationHearDirectSpeech, CommunicationTransientString, ItemUseDone,
    WritingBookAddPageResponse, WritingBookDeletePageResponse, WritingBookModifyPageResponse,
    WritingBookOpen, WritingBookPageDataResponse,
};
use asheron_rs::types::{ObjectId, PackableList, PageData, PageDataList};
use common::items::{
    APPLE, BAKING_PAN, FLOUR, Test, WATER, action, drop_item, flinrala, put, read,
};
use common::*;
use gromnie_server_core::items::books::PageChange;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::{MemoryStore, Store};

/// The class ID of Guide to Chat.
const GUIDE: u32 = 29328;
/// The class ID of a Book, which players can write in.
const BOOK: u32 = 364;
/// The same for a Parchment, which only has one page.
const PARCHMENT: u32 = 365;

/// What the client gets as the ID of an author who isn't a player.
const NOBODY: ObjectId = ObjectId(u32::MAX);

/// With an NPC near Ari who sells nothing. Returns its ID too.
async fn with_npc() -> (Test, u32) {
    // Someone who only says one thing
    let npc = NpcRecord {
        greeting: "Hello.".into(),
        emotes: Vec::new(),
        ..flinrala()
    };
    let id = npc.id;
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(vec![npc]);
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let ari = server.add("alice", "Ari").await;
    (Test { server, store, ari }, id)
}

/// A book in which a character wrote these pages.
async fn write(test: &Test, name: &str, id: u32, pages: &[&str]) -> u32 {
    let book = test.give_to(name, BOOK, 1).await;
    for (page, text) in (0..).zip(pages) {
        for change in [PageChange::Add { author: name }, PageChange::Write { text }] {
            let changed = test.store.inner.change_page(id, book, page, change);
            assert!(changed.await.unwrap());
        }
    }
    book
}

async fn texts(test: &Test, book: u32) -> Vec<String> {
    let pages = test.store.inner.item_pages(book).await.unwrap();
    pages.into_iter().map(|page| page.text).collect()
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

fn ask_for_book(book: u32) -> Vec<u8> {
    let ask = WritingBookData {
        object_id: ObjectId(book),
    };
    game_action(GameAction::WritingBookData as u32, &encode_message(&ask))
}

fn add_page(book: u32) -> Vec<u8> {
    let add = WritingBookAddPage {
        object_id: ObjectId(book),
    };
    game_action(GameAction::WritingBookAddPage as u32, &encode_message(&add))
}

fn change_page(book: u32, page_num: i32, text: &str) -> Vec<u8> {
    let modify = WritingBookModifyPage {
        object_id: ObjectId(book),
        page_num,
        page_text: text.into(),
    };
    game_action(
        GameAction::WritingBookModifyPage as u32,
        &encode_message(&modify),
    )
}

/// The client splits messages that don't fit in one packet.
async fn send_in_parts(player: &mut Player, whole: &[u8]) {
    const HEADERS: usize = 20 + 16; // Of the packet and its only fragment
    let parts: Vec<_> = whole[HEADERS..].chunks(448).collect();
    for (index, part) in parts.iter().enumerate() {
        let part = fragment(parts.len() as u16, index as u16, part);
        player.send(packet(4, &part)).await;
    }
}

fn remove_page(book: u32, page_num: i32) -> Vec<u8> {
    let delete = WritingBookDeletePage {
        object_id: ObjectId(book),
        page_num,
    };
    game_action(
        GameAction::WritingBookDeletePage as u32,
        &encode_message(&delete),
    )
}

#[derive(Debug, PartialEq)]
enum Told {
    /// Book, page, and whether it worked.
    Added(u32, u32, bool),
    Written(u32, u32, bool),
    Removed(u32, u32, bool),
    Open(WritingBookOpen),
    Page(WritingBookPageDataResponse),
    Done(WeenieError),
    /// Who said something to the player.
    Speech(u32),
    /// Text over the world.
    Status(String),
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
        if event == GameEvent::WritingBookAddPageResponse as u32 {
            let added: WritingBookAddPageResponse = read(payload);
            return Told::Added(added.book_id.0, added.page_number, added.success);
        }
        if event == GameEvent::WritingBookModifyPageResponse as u32 {
            let written: WritingBookModifyPageResponse = read(payload);
            return Told::Written(written.book_id.0, written.page_number, written.success);
        }
        if event == GameEvent::WritingBookDeletePageResponse as u32 {
            let removed: WritingBookDeletePageResponse = read(payload);
            return Told::Removed(removed.book_id.0, removed.page_number, removed.success);
        }
        if event == GameEvent::CommunicationHearDirectSpeech as u32 {
            let speech: CommunicationHearDirectSpeech = read(payload);
            return Told::Speech(speech.sender_id.0);
        }
        if event == GameEvent::CommunicationTransientString as u32 {
            return Told::Status(read::<CommunicationTransientString>(payload).message);
        }
        assert_eq!(event, GameEvent::ItemUseDone as u32);
        Told::Done(read::<ItemUseDone>(payload).failure_type)
    };
    received.iter().map(one).collect()
}

/// What the client gets for a page that the server can't give it. With any other
/// author, it could take the page for the player's own and write on it, or
/// remove it because it's empty.
fn no_text(book: u32, page: i32) -> Told {
    Told::Page(WritingBookPageDataResponse {
        object_id: ObjectId(book),
        page: page.cast_unsigned(),
        page_data: PageData {
            author_id: NOBODY,
            author_name: String::new(),
            author_account: String::new(),
            version: 0xFFFF_0002,
            text_included: false,
            ignore_author: false,
            page_text: None,
        },
    })
}

/// What the client gets for a book that it can't have, or can't use now. It waits
/// for one after it hears that a page couldn't be added. This has no room for
/// pages, or it would add one to it at once.
fn no_book(book: u32) -> Told {
    Told::Open(WritingBookOpen {
        book_id: ObjectId(book),
        max_num_pages: 0,
        page_data: PageDataList {
            max_num_pages: 0,
            max_num_chars_per_page: 1000,
            pages: PackableList {
                count: 0,
                list: Vec::new(),
            },
        },
        inscription: String::new(),
        scribe_id: ObjectId(0),
        scribe_name: String::new(),
    })
}

/// Which page this is the text of.
fn number_of(told: &[Told]) -> u32 {
    let [Told::Page(page)] = told else {
        panic!("{told:?}");
    };
    assert!(page.page_data.text_included);
    page.page
}

/// Turn pages until the server doesn't answer at once.
async fn use_up_reads(player: &mut Player, book: u32) -> usize {
    let mut pages = 0;
    while !player.send(ask_for_page(book, 0)).await.is_empty() {
        pages += 1;
        assert!(pages < 1000, "there's no limit");
    }
    pages
}

/// Do what a host does all the time.
fn keep_current(test: &Test) {
    test.server.world.expire(test.server.now());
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
    let answer = told(&ari.send(ask_for_page(book, 0)).await);
    assert_eq!(answer, [no_text(book, 0)]);

    ari.send(put(book, test.ari, 0)).await;
    assert_eq!(test.has().await, [(book, 1, 0)]);
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
    assert_eq!(number_of(&told(&ari.send(ask_for_page(book, 0)).await)), 0);
}

/// The client waits for this after using anything.
#[tokio::test]
async fn using_something_else_only_ends_the_wait() {
    let test = Test::new().await;
    let pan = test.give(BAKING_PAN, 1).await;
    let mut ari = test.play().await;
    for id in [pan, test.ari, 0, u32::MAX] {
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
    let answer = told(&ari.send(ask_for_page(book, 0)).await);
    assert_eq!(answer, [no_text(book, 0)]);
}

/// The client can't turn pages until there's an answer. It's the same for all of
/// these, so it doesn't tell anyone what others have.
#[tokio::test]
async fn pages_that_the_player_cannot_read_have_no_text() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    let missing = [(book, -1), (book, 255), (book, i32::MAX)];
    for (id, page) in [(apple, 0), (test.ari, 0), (0, 0)].iter().chain(&missing) {
        let answer = told(&ari.send(ask_for_page(*id, *page)).await);
        assert_eq!(answer, [no_text(*id, *page)]);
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
    let pages = use_up_reads(&mut ari, book).await;
    assert!(pages >= 20, "a book can be leafed through: {pages}");
    // Opening one isn't turning a page.
    assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);

    keep_current(&test);
    assert_eq!(ari.pushed(), [], "it's too early");
    test.server.wait(1);
    keep_current(&test);
    assert_eq!(number_of(&told(&ari.pushed())), 0);
    keep_current(&test);
    assert_eq!(ari.pushed(), [], "one answer is enough");
}

/// It only waits for one page at a time, so one that asks for more gave up on
/// the others, by closing the book.
#[tokio::test]
async fn only_the_last_page_that_a_client_asked_for_waits() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    use_up_reads(&mut ari, book).await;
    for page in [0, 1, 0, 1] {
        assert_eq!(ari.send(ask_for_page(book, page)).await, []);
    }
    test.server.wait(5);
    keep_current(&test);
    assert_eq!(number_of(&told(&ari.pushed())), 1);
    keep_current(&test);
    assert_eq!(ari.pushed(), []);

    // One that's answered at once replaces it too.
    use_up_reads(&mut ari, book).await;
    test.server.wait(5);
    let answer = told(&ari.send(ask_for_page(book, 1)).await);
    assert_eq!(number_of(&answer), 1);
    keep_current(&test);
    assert_eq!(ari.news(), []);
}

/// Hosts stop waiting for news whenever something else happens, and start again.
#[tokio::test]
async fn a_late_page_arrives_even_if_the_database_is_slow() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    use_up_reads(&mut ari, book).await;
    test.server.wait(1);
    test.store.slow_items.store(true, Ordering::Relaxed);
    let mut received = Vec::new();
    for _ in 0..20 {
        keep_current(&test);
        received.extend(ari.pushed());
    }
    assert_eq!(number_of(&told(&received)), 0);
}

#[tokio::test]
async fn a_late_page_that_cannot_be_loaded_has_no_text() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    use_up_reads(&mut ari, book).await;
    test.store.failing_books.store(true, Ordering::Relaxed);
    test.server.wait(1);
    keep_current(&test);
    assert_eq!(told(&ari.pushed()), [no_text(book, 0)]);
}

#[tokio::test]
async fn a_late_page_does_not_follow_the_player_out_of_the_world() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    use_up_reads(&mut ari, book).await;
    let received = ari.log_off().await;
    assert!(!opcodes(&received).contains(&GAME_EVENT), "{received:?}");
    ari.enter(test.ari).await;
    test.server.wait(5);
    keep_current(&test);
    let received = ari.pushed();
    assert!(!opcodes(&received).contains(&GAME_EVENT), "{received:?}");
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
        let answer = told(&ari.send(ask_for_page(book, 0)).await);
        assert_eq!(answer, [no_text(book, 0)]);

        failing.store(false, Ordering::Relaxed);
        assert_eq!(told(&ari.send(use_item(book)).await).len(), 2);
    }
    assert!(ari.log().contains("STORE_ERROR book_pages"));
}

#[tokio::test]
async fn a_player_reads_what_players_wrote() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One", "Two"]).await;
    let mut ari = test.play().await;
    let answer = told(&ari.send(use_item(book)).await);
    let [Told::Open(open), Told::Done(WeenieError::None)] = &answer[..] else {
        panic!("{answer:?}");
    };
    assert_eq!(open.max_num_pages, 50, "there's room for more");
    let pages = &open.page_data.pages.list;
    assert_eq!(pages.len(), 2);
    for page in pages {
        assert_eq!(page.author_id, ObjectId(test.ari));
        assert_eq!(page.author_name, "Ari");
        assert_eq!(page.author_account, "");
    }
    let answer = told(&ari.send(ask_for_page(book, 1)).await);
    let [Told::Page(page)] = &answer[..] else {
        panic!("{answer:?}");
    };
    assert_eq!(page.page_data.page_text.as_deref(), Some("Two"));
}

#[tokio::test]
async fn players_change_and_remove_their_own_pages() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One", "Two", "Three"]).await;
    let mut ari = test.play().await;
    // The client sends pages that stay the same too.
    for text in ["Two", "Two\n\nlines", ""] {
        let written = told(&ari.send(change_page(book, 1, text)).await);
        assert_eq!(written, [Told::Written(book, 1, true)]);
        assert_eq!(texts(&test, book).await, ["One", text, "Three"]);
    }
    let longest = "é".repeat(1000);
    send_in_parts(&mut ari, &change_page(book, 1, &longest)).await;
    assert_eq!(texts(&test, book).await, ["One", &longest, "Three"]);
    let removed = told(&ari.send(remove_page(book, 1)).await);
    assert_eq!(removed, [Told::Removed(book, 1, true)]);
    assert_eq!(texts(&test, book).await, ["One", "Three"]);
}

/// Otherwise the other player would get something else than they looked at.
#[tokio::test]
async fn books_stay_as_they_are_while_they_are_offered_in_a_trade() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let book = write(&test, "Ari", test.ari, &["One", "Two", ""]).await;
    let empty = test.give(BOOK, 1).await;
    let other = write(&test, "Ari", test.ari, &["Other"]).await;
    let mut ari = test.play().await;
    let _bob = test.server.enter("bob", bo).await;
    ari.send(action(GameAction::TradeOpenTradeNegotiations, &[bo]))
        .await;
    for item in [book, empty] {
        ari.send(action(GameAction::TradeAddToTrade, &[item, 0]))
            .await;
    }
    ari.pushed();
    let status = || Told::Status("You can't change a book that you offer in a trade.".into());
    for (change, answer) in [
        (add_page(book), Some(Told::Added(book, 3, false))),
        // The client would try again at once if it heard that this failed.
        (add_page(empty), Some(no_book(empty))),
        (
            change_page(book, 1, "2"),
            Some(Told::Written(book, 1, false)),
        ),
        (remove_page(book, 1), Some(Told::Removed(book, 1, false))),
    ] {
        let mut expected = Vec::from_iter(answer);
        expected.push(status());
        assert_eq!(told(&ari.send(change).await), expected);
    }
    // The client sends pages that stay the same when the player turns them.
    let written = told(&ari.send(change_page(book, 1, "Two")).await);
    assert_eq!(written, [Told::Written(book, 1, true)]);
    assert_eq!(texts(&test, book).await, ["One", "Two", ""]);
    assert_eq!(texts(&test, empty).await, [""; 0]);
    // It also removes empty pages, and would write on the wrong one if that failed.
    let removed = told(&ari.send(remove_page(book, 2)).await);
    assert_eq!(removed, [Told::Removed(book, 2, true)]);
    let written = told(&ari.send(change_page(other, 0, "Changed")).await);
    assert_eq!(written, [Told::Written(other, 0, true)]);

    ari.send(action(GameAction::TradeCloseTradeNegotiations, &[]))
        .await;
    let written = told(&ari.send(change_page(book, 1, "2")).await);
    assert_eq!(written, [Told::Written(book, 1, true)]);
    assert_eq!(texts(&test, book).await, ["One", "2"]);
}

#[tokio::test]
async fn text_that_does_not_belong_on_a_page_is_refused() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    for text in ["a\0b", "a\u{1b}b", "a\tb"] {
        let written = told(&ari.send(change_page(book, 0, text)).await);
        assert_eq!(written, [Told::Written(book, 0, false)]);
        assert_eq!(texts(&test, book).await, ["One"], "{text:?}");
    }
    // With a byte order mark, asheron-rs reads text as UTF-8, so a changed client
    // can send characters that others can't show.
    let text = string_bytes("\u{feff}日本");
    let data = [&book.to_le_bytes()[..], &[0; 4], &text].concat();
    ari.send(game_action(GameAction::WritingBookModifyPage as u32, &data))
        .await;
    assert_eq!(texts(&test, book).await, ["One"]);
    for opcode in [
        GameAction::WritingBookAddPage,
        GameAction::WritingBookModifyPage,
        GameAction::WritingBookDeletePage,
    ] {
        let cut_off = game_action(opcode as u32, &book.to_le_bytes()[..3]);
        assert_eq!(ari.send(cut_off).await, []);
    }
    assert_eq!(ari.log().matches("UNPARSEABLE_PAGE_CHANGE").count(), 3);
}

#[tokio::test]
async fn nobody_changes_the_pages_of_others() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let guide = test.give(GUIDE, 1).await;
    let bos = write(&test, "Bo", bo, &["Bo's"]).await;
    // Ari carries this one, but Bo wrote it.
    let given = write(&test, "Bo", bo, &["Hi Ari"]).await;
    let mut ari = test.play().await;
    let mut bos_player = test.server.enter("bob", bo).await;
    ari.pushed();
    bos_player.send(drop_item(given)).await;
    ari.pushed();
    ari.send(put(given, test.ari, 0)).await;
    assert!(test.has().await.contains(&(given, 1, 0)));
    for (book, page) in [(guide, 0), (bos, 0), (given, 0), (given, -1), (given, 1)] {
        let written = told(&ari.send(change_page(book, page, "x")).await);
        let number = page.cast_unsigned();
        assert_eq!(written, [Told::Written(book, number, false)]);
        let removed = told(&ari.send(remove_page(book, page)).await);
        assert_eq!(removed, [Told::Removed(book, number, false)]);
    }
    assert_eq!(texts(&test, bos).await, ["Bo's"]);
    assert_eq!(texts(&test, given).await, ["Hi Ari"]);
    assert_eq!(texts(&test, guide).await, [""; 0]);
}

#[tokio::test]
async fn pages_that_are_too_long_are_refused() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    send_in_parts(&mut ari, &change_page(book, 0, &"a".repeat(1001))).await;
    assert_eq!(texts(&test, book).await, ["One"]);
}

/// The client sends each page of its own that the player turns away from, mostly
/// without any change.
#[tokio::test]
async fn only_real_changes_count_towards_the_limit() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["0"]).await;
    let mut ari = test.play().await;
    for _ in 0..25 {
        ari.send(change_page(book, 0, "0")).await;
    }
    test.server.wait(60);
    for number in 1..=100 {
        let written = told(&ari.send(change_page(book, 0, &number.to_string())).await);
        assert_eq!(written, [Told::Written(book, 0, true)], "{number}");
    }
    for later in ["later", "even later"] {
        let refused = told(&ari.send(change_page(book, 0, later)).await);
        assert_eq!(refused, [Told::Written(book, 0, false)]);
        test.server.wait(1);
        ari.send(change_page(book, 0, later)).await;
        assert_eq!(texts(&test, book).await, [later]);
    }
}

/// Each of them takes two changes: adding the page, and what it says.
#[tokio::test]
async fn short_pages_that_are_written_very_quickly_are_all_saved() {
    let test = Test::new().await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    let pages: Vec<_> = (0..50).map(|page| format!("Page {page}")).collect();
    for (number, text) in pages.iter().enumerate() {
        let added = told(&ari.send(add_page(book)).await);
        assert_eq!(added, [Told::Added(book, number as u32, true)]);
        let written = told(&ari.send(change_page(book, number as i32, text)).await);
        assert_eq!(written, [Told::Written(book, number as u32, true)]);
    }
    assert_eq!(texts(&test, book).await, pages);
}

#[tokio::test]
async fn pages_stay_as_they_are_while_the_database_fails() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    for failing in [&test.store.failing_books, &test.store.failing_page_changes] {
        failing.store(true, Ordering::Relaxed);
        let written = told(&ari.send(change_page(book, 0, "x")).await);
        assert_eq!(written, [Told::Written(book, 0, false)]);
        let removed = told(&ari.send(remove_page(book, 0)).await);
        assert_eq!(removed, [Told::Removed(book, 0, false)]);
        failing.store(false, Ordering::Relaxed);
    }
    assert_eq!(texts(&test, book).await, ["One"]);
    assert_eq!(ari.log().matches("STORE_ERROR book_pages").count(), 2);
    assert_eq!(ari.log().matches("STORE_ERROR change_page").count(), 2);
    let removed = told(&ari.send(remove_page(book, 0)).await);
    assert_eq!(removed, [Told::Removed(book, 0, true)]);
}

/// Opens a book without using it.
async fn whole_book(player: &mut Player, book: u32) -> WritingBookOpen {
    let mut answer = told(&player.send(ask_for_book(book)).await);
    match (answer.pop(), &answer[..]) {
        (Some(Told::Open(open)), []) => open,
        other => panic!("{other:?}"),
    }
}

/// The client adds a page when the player turns to one that isn't there, and when
/// they open an empty book. Then it can ask for the whole book again.
#[tokio::test]
async fn a_player_fills_an_empty_book() {
    let test = Test::new().await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    let answer = told(&ari.send(use_item(book)).await);
    let [Told::Open(open), Told::Done(WeenieError::None)] = &answer[..] else {
        panic!("{answer:?}");
    };
    assert_eq!((open.max_num_pages, open.page_data.pages.count), (50, 0));

    for (page, text) in [(0, "One"), (1, "Two")] {
        let added = told(&ari.send(add_page(book)).await);
        assert_eq!(added, [Told::Added(book, page, true)]);
        ari.send(change_page(book, page as i32, text)).await;
    }
    assert_eq!(texts(&test, book).await, ["One", "Two"]);
    let open = whole_book(&mut ari, book).await;
    assert_eq!(open.book_id, ObjectId(book));
    let authors = open.page_data.pages.list.iter();
    let authors: Vec<_> = authors.map(|p| (p.author_id.0, &*p.author_name)).collect();
    assert_eq!(authors, [(test.ari, "Ari"); 2]);
}

#[tokio::test]
async fn whoever_carries_a_book_can_add_pages_to_it() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let book = write(&test, "Bo", bo, &["Hi Ari"]).await;
    let mut ari = test.play().await;
    let mut bos_player = test.server.enter("bob", bo).await;
    ari.pushed();
    bos_player.send(drop_item(book)).await;
    ari.pushed();
    // Nobody has it now.
    for player in [&mut ari, &mut bos_player] {
        let refused = told(&player.send(add_page(book)).await);
        assert_eq!(refused, [Told::Added(book, 0, false)]);
        let answer = told(&player.send(ask_for_book(book)).await);
        assert_eq!(answer, [no_book(book)]);
    }
    ari.send(put(book, test.ari, 0)).await;
    let added = told(&ari.send(add_page(book)).await);
    assert_eq!(added, [Told::Added(book, 1, true)]);
    ari.send(change_page(book, 1, "Hi Bo")).await;
    assert_eq!(texts(&test, book).await, ["Hi Ari", "Hi Bo"]);
}

#[tokio::test]
async fn full_books_get_no_more_pages() {
    let test = Test::new().await;
    let parchment = test.give(PARCHMENT, 1).await;
    let guide = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    let added = told(&ari.send(add_page(parchment)).await);
    assert_eq!(added, [Told::Added(parchment, 0, true)]);
    let pages = whole_book(&mut ari, guide).await.page_data.pages.count;
    for (book, pages) in [(parchment, 1), (guide, pages)] {
        // The client asks for the whole book then, to see what's in it.
        let added = told(&ari.send(add_page(book)).await);
        assert_eq!(added, [Told::Added(book, pages, false)]);
        let count = whole_book(&mut ari, book).await.page_data.pages.count;
        assert_eq!(count, pages);
    }
}

/// If the client hears that this failed, it asks for the book, and adds a page to
/// an empty one again. That would never end.
#[tokio::test]
async fn a_page_that_cannot_be_added_to_an_empty_book_closes_it() {
    let test = Test::new().await;
    let empty = test.give(BOOK, 1).await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    let failing = &test.store.failing_page_changes;
    failing.store(true, Ordering::Relaxed);
    assert_eq!(told(&ari.send(add_page(empty)).await), [no_book(empty)]);
    let added = told(&ari.send(add_page(book)).await);
    assert_eq!(added, [Told::Added(book, 1, false)]);
    failing.store(false, Ordering::Relaxed);
    let added = told(&ari.send(add_page(empty)).await);
    assert_eq!(added, [Told::Added(empty, 0, true)]);
}

/// The client doesn't notice if a page wasn't removed, and would write on the wrong
/// one after that. There can't be more to remove than was added.
#[tokio::test]
async fn adding_pages_is_limited_but_removing_them_is_not() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    let mut added = 0;
    while told(&ari.send(add_page(book)).await) == [Told::Added(book, 1, true)] {
        let removed = told(&ari.send(remove_page(book, 1)).await);
        assert_eq!(removed, [Told::Removed(book, 1, true)]);
        added += 1;
        assert!(added <= 100, "there's no limit");
    }
    assert_eq!(added, 100);
    let removed = told(&ari.send(remove_page(book, 0)).await);
    assert_eq!(removed, [Told::Removed(book, 0, true)]);
    test.server.wait(10);
    let added = told(&ari.send(add_page(book)).await);
    assert_eq!(added, [Told::Added(book, 0, true)]);
}

#[tokio::test]
async fn asking_for_a_whole_book_is_limited() {
    let test = Test::new().await;
    let book = test.give(GUIDE, 1).await;
    let apple = test.give(APPLE, 1).await;
    let mut ari = test.play().await;
    for id in [apple, test.ari, 0, u32::MAX] {
        let answer = told(&ari.send(ask_for_book(id)).await);
        assert_eq!(answer, [no_book(id)]);
    }
    let cut_off = game_action(GameAction::WritingBookData as u32, &[1, 2]);
    assert_eq!(ari.send(cut_off).await, []);
    assert_eq!(ari.log().matches("UNPARSEABLE_BOOK_REQUEST").count(), 1);

    test.store.failing_books.store(true, Ordering::Relaxed);
    let answer = told(&ari.send(ask_for_book(book)).await);
    assert_eq!(answer, [no_book(book)]);
    test.store.failing_books.store(false, Ordering::Relaxed);

    let mut books = 0;
    while !ari.send(ask_for_book(book)).await.is_empty() {
        books += 1;
        assert!(books < 1000, "there's no limit");
    }
    assert!(books >= 20, "{books}");
    test.server.wait(1);
    keep_current(&test);
    let answer = told(&ari.pushed());
    let [Told::Open(open)] = &answer[..] else {
        panic!("{answer:?}");
    };
    assert_eq!(open.page_data.pages.count, 3);
}

/// Add a page and remove it again, until the server doesn't answer at once.
/// Returns how often that worked. The book stays as it was.
async fn use_up_pages(test: &Test, player: &mut Player, book: u32) -> usize {
    let number = texts(test, book).await.len() as u32;
    let mut added = 0;
    loop {
        let answer = told(&player.send(add_page(book)).await);
        if answer.is_empty() {
            return added;
        }
        assert_eq!(answer, [Told::Added(book, number, true)]);
        player.send(remove_page(book, number as i32)).await;
        added += 1;
        assert!(added < 1000, "there's no limit");
    }
}

/// The client can't turn pages until it hears about the page.
#[tokio::test]
async fn a_page_that_is_added_too_soon_is_added_later() {
    let test = Test::new().await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    let added = use_up_pages(&test, &mut ari, book).await;
    assert_eq!(added, 100);
    keep_current(&test);
    assert_eq!(ari.pushed(), [], "it's too early");
    test.server.wait(1);
    test.store.slow_items.store(true, Ordering::Relaxed);
    let mut received = Vec::new();
    for _ in 0..20 {
        keep_current(&test);
        received.extend(ari.pushed());
    }
    assert_eq!(told(&received), [Told::Added(book, 0, true)]);
    assert_eq!(texts(&test, book).await.len(), 1, "it's added once");
}

#[tokio::test]
async fn adding_pages_to_a_full_book_does_not_count_towards_the_limit() {
    let test = Test::new().await;
    let guide = test.give(GUIDE, 1).await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    for (id, pages) in [(guide, 3), (0, 0)] {
        for _ in 0..12 {
            let refused = told(&ari.send(add_page(id)).await);
            assert_eq!(refused, [Told::Added(id, pages, false)]);
        }
    }
    assert_eq!(use_up_pages(&test, &mut ari, book).await, 100);
}

/// The same limit counts for reading. Waiting for one doesn't use up the other.
#[tokio::test]
async fn a_page_that_is_added_after_reading_too_fast_is_added_later() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    use_up_reads(&mut ari, book).await;
    for _ in 0..20 {
        assert_eq!(ari.send(add_page(book)).await, []);
    }
    test.server.wait(1);
    keep_current(&test);
    assert_eq!(told(&ari.pushed()), [Told::Added(book, 1, true)]);
    test.server.wait(120);
    assert_eq!(use_up_pages(&test, &mut ari, book).await, 100);
}

#[tokio::test]
async fn a_late_page_that_cannot_be_added_is_refused() {
    let test = Test::new().await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    use_up_pages(&test, &mut ari, book).await;
    test.store.failing_books.store(true, Ordering::Relaxed);
    test.server.wait(5);
    keep_current(&test);
    assert_eq!(told(&ari.pushed()), [Told::Added(book, 0, false)]);
}

/// The other player agrees to a book as it is.
#[tokio::test]
async fn a_late_page_is_added_before_the_book_can_be_offered_in_a_trade() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    let _bob = test.server.enter("bob", bo).await;
    use_up_pages(&test, &mut ari, book).await;
    ari.send(action(GameAction::TradeOpenTradeNegotiations, &[bo]))
        .await;
    test.server.wait(5);
    keep_current(&test);
    test.store.slow_items.store(true, Ordering::Relaxed);
    ari.pushed(); // The server starts to load the book.
    let received = ari
        .send(action(GameAction::TradeAddToTrade, &[book, 0]))
        .await;
    let added = Told::Added(book, 0, true);
    assert_eq!(told(&received[..1]), [added]);
    assert_eq!(texts(&test, book).await.len(), 1);
    assert_eq!(ari.pushed(), []);
}

/// Otherwise the server could still add the page, without telling the client.
#[tokio::test]
async fn a_late_page_that_is_being_added_is_finished_before_anything_else() {
    let test = Test::new().await;
    let book = test.give(BOOK, 1).await;
    let mut ari = test.play().await;
    use_up_pages(&test, &mut ari, book).await;
    test.server.wait(5);
    keep_current(&test);
    test.store.slow_items.store(true, Ordering::Relaxed);
    ari.pushed(); // The server starts to load the book.
    let answer = told(&ari.send(ask_for_page(book, 0)).await);
    assert_eq!(answer[0], Told::Added(book, 0, true));
    assert_eq!(number_of(&answer[1..]), 0);
}

/// While the server adds it, nothing else can change what the character has. That
/// includes what the player does next, or what comes of crafting.
#[tokio::test]
async fn a_late_page_does_not_block_what_the_player_does_next() {
    /// Far more often than any of this waits for the store.
    const POLLS: usize = 100;
    for is_crafting in [false, true] {
        let mut has_paused = false;
        for uses in 0.. {
            let test = Test::new().await;
            test.learn_cooking().await;
            let book = test.give(BOOK, 1).await;
            let flour = test.give(FLOUR, 1).await;
            let water = test.give(WATER, 1).await;
            let mut ari = test.play().await;
            use_up_pages(&test, &mut ari, book).await;
            if is_crafting {
                let use_on = GameAction::InventoryUseWithTargetEvent;
                ari.send(action(use_on, &[flour, water])).await;
            }
            test.server.wait(5);
            keep_current(&test);
            let pushed = match test.store.pause_after(uses, async { ari.pushed() }) {
                Err(pushed) => pushed,
                Ok(_) => panic!("the host waits for it"),
            };
            if told(&pushed).contains(&Told::Added(book, 0, true)) {
                assert!(has_paused, "it never waits for the store");
                break;
            }
            has_paused = true;
            let mut next: Later<_> = Box::pin(async {
                match is_crafting {
                    true => ari.wake().await,
                    false => ari.send(drop_item(flour)).await,
                }
            });
            let done = (0..POLLS).any(|_| poll_once(&mut next).is_some());
            assert!(done, "stuck after {uses} uses, crafting: {is_crafting}");
            drop(next);
            ari.pushed();
            assert_eq!(texts(&test, book).await.len(), 1);
            let items = test.store.inner.list_items(test.ari).await.unwrap();
            assert!(items.iter().all(|item| item.id != flour), "it's still here");
        }
    }
}

/// What the player did next can still wait for a lost packet then.
#[tokio::test]
async fn a_late_page_does_not_block_the_end_of_a_session() {
    /// Far more often than any of this waits for the store.
    const POLLS: usize = 100;
    let mut has_paused = false;
    for uses in 0.. {
        let test = Test::new().await;
        let book = test.give(BOOK, 1).await;
        let flour = test.give(FLOUR, 1).await;
        let mut ari = test.play().await;
        use_up_pages(&test, &mut ari, book).await;
        let [_, next] = [talk("Hi"), drop_item(flour)].map(|it| ari.sealer.seal(&it));
        ari.conn.handle_datagram(&next).await;
        test.server.wait(5);
        keep_current(&test);
        let pushed = match test.store.pause_after(uses, async { ari.pushed() }) {
            Err(pushed) => pushed,
            Ok(_) => panic!("the host waits for it"),
        };
        if told(&pushed).contains(&Told::Added(book, 0, true)) {
            assert!(has_paused, "it never waits for the store");
            break;
        }
        has_paused = true;
        let mut end: Later<_> = Box::pin(ari.conn.close());
        let done = (0..POLLS).any(|_| poll_once(&mut end).is_some());
        assert!(done, "stuck after {uses} uses");
        assert_eq!(texts(&test, book).await.len(), 1);
        let items = test.store.inner.list_items(test.ari).await.unwrap();
        assert!(items.iter().all(|item| item.id != flour), "it's still here");
    }
}

#[tokio::test]
async fn a_page_cannot_be_added_while_the_database_fails() {
    let test = Test::new().await;
    let book = write(&test, "Ari", test.ari, &["One"]).await;
    let mut ari = test.play().await;
    for failing in [&test.store.failing_items, &test.store.failing_books] {
        failing.store(true, Ordering::Relaxed);
        let refused = told(&ari.send(add_page(book)).await);
        assert_eq!(refused, [Told::Added(book, 0, false)]);
        let answer = told(&ari.send(ask_for_book(book)).await);
        assert_eq!(answer, [no_book(book)]);
        failing.store(false, Ordering::Relaxed);
    }
    assert_eq!(whole_book(&mut ari, book).await.page_data.pages.count, 1);
}
