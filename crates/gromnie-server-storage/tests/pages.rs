//! What players write in books has to be kept the same way in every store.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::books::{Page, PageChange};
use gromnie_server_core::items::{FIRST_ITEM_ID, NewItem};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

const PARCHMENT: u32 = 365;
const BOOK: u32 = FIRST_ITEM_ID;
const OTHER_BOOK: u32 = FIRST_ITEM_ID + 1;

fn stores() -> [Box<dyn Store>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

/// A new character with this many books.
async fn add(store: &dyn Store, name: &str, books: usize) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let book = NewItem {
        class: PARCHMENT,
        amount: 1,
    };
    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let books = vec![book; books];
    let created = store.create_character(name, name, setup, 0.0, Some(&stats), &books);
    match created.await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("{other:?}"),
    }
}

async fn texts(store: &dyn Store, item: u32) -> Vec<String> {
    let pages = store.item_pages(item).await.unwrap();
    pages.into_iter().map(|page| page.text).collect()
}

#[tokio::test]
async fn pages_can_be_added_written_and_removed() {
    for store in stores() {
        let ari = add(&*store, "Ari", 2).await;
        let change = async |item, page, change| {
            let changed = store.change_page(ari, item, page, change).await;
            changed.unwrap()
        };
        for page in 0..3 {
            assert!(change(BOOK, page, PageChange::Add { author: "Ari" }).await);
        }
        for (page, text) in [(0, "one"), (1, "it's\ntwo"), (2, "three é")] {
            assert!(change(BOOK, page, PageChange::Write { text }).await);
        }
        assert!(change(OTHER_BOOK, 0, PageChange::Add { author: "Ari" }).await);
        let expected = Page {
            author_id: Some(ari),
            author: "Ari".into(),
            text: "it's\ntwo".into(),
        };
        assert_eq!(store.item_pages(BOOK).await.unwrap()[1], expected);

        // The pages after one that's gone move up.
        assert!(change(BOOK, 1, PageChange::Remove).await);
        assert_eq!(texts(&*store, BOOK).await, ["one", "three é"]);
        let text = "two";
        assert!(change(BOOK, 1, PageChange::Write { text }).await);
        assert!(change(BOOK, 2, PageChange::Add { author: "Ari" }).await);
        assert_eq!(texts(&*store, BOOK).await, ["one", "two", ""]);
        assert_eq!(texts(&*store, OTHER_BOOK).await, [""]);
    }
}

#[tokio::test]
async fn nothing_changes_if_the_book_is_not_as_expected() {
    for store in stores() {
        let ari = add(&*store, "Ari", 1).await;
        let bo = add(&*store, "Bo", 1).await;
        let add = PageChange::Add { author: "Ari" };
        assert!(store.change_page(ari, BOOK, 0, add).await.unwrap());
        for (who, item, page, change) in [
            (ari, BOOK, 0, add), // It's there already
            (ari, BOOK, 2, add),
            (ari, BOOK, 1, PageChange::Remove),
            (ari, BOOK, 1, PageChange::Write { text: "x" }),
            (ari, OTHER_BOOK, 0, add), // Bo's
            (bo, BOOK, 1, add),
            (bo, BOOK, 0, PageChange::Remove),
            (bo, BOOK, 0, PageChange::Write { text: "x" }),
            (ari, FIRST_ITEM_ID + 2, 0, add), // Nobody's
        ] {
            let changed = store.change_page(who, item, page, change).await;
            assert!(!changed.unwrap(), "{who} {item} {page} {change:?}");
        }
        assert_eq!(texts(&*store, BOOK).await, [""]);
        assert_eq!(store.item_pages(OTHER_BOOK).await.unwrap(), []);
    }
}

/// Whoever carries the book now can add pages, but not change others' pages.
#[tokio::test]
async fn only_its_author_can_change_a_page() {
    let dir = std::env::temp_dir().join(format!("gromnie-pages-{}", std::process::id()));
    let _guard = Remove(dir.clone());
    let store = SqliteStore::open_file(&dir).unwrap();
    let ari = add(&store, "Ari", 1).await;
    let bo = add(&store, "Bo", 0).await;
    let first = PageChange::Add { author: "Ari" };
    assert!(store.change_page(ari, BOOK, 0, first).await.unwrap());
    let shard = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    let sql = "UPDATE items SET owner = ?1 WHERE id = ?2";
    assert_eq!(shard.execute(sql, [bo, BOOK]), Ok(1));

    let write = PageChange::Write { text: "x" };
    for change in [PageChange::Remove, write] {
        assert!(!store.change_page(bo, BOOK, 0, change).await.unwrap());
        let is_his = store.change_page(ari, BOOK, 0, change).await.unwrap();
        assert!(!is_his, "Ari doesn't have it anymore");
    }
    let second = PageChange::Add { author: "Bo" };
    assert!(store.change_page(bo, BOOK, 1, second).await.unwrap());
    assert!(store.change_page(bo, BOOK, 1, write).await.unwrap());
    assert_eq!(texts(&store, BOOK).await, ["", "x"]);
}

struct Remove(PathBuf);

impl Drop for Remove {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A character that's gone takes their books along, but not others'.
#[tokio::test]
async fn pages_go_with_their_book() {
    for store in stores() {
        let ari = add(&*store, "Ari", 1).await;
        let bo = add(&*store, "Bo", 1).await;
        for (who, item) in [(ari, BOOK), (bo, OTHER_BOOK)] {
            let add = PageChange::Add { author: "Someone" };
            assert!(store.change_page(who, item, 0, add).await.unwrap());
        }
        store.delete_character("Ari", ari, 5.0).await.unwrap();
        store.remove_deleted(10.0).await.unwrap();
        assert_eq!(store.list_items(ari).await.unwrap(), []);
        assert_eq!(store.item_pages(BOOK).await.unwrap(), []);
        assert_eq!(store.item_pages(OTHER_BOOK).await.unwrap().len(), 1);
    }
}
