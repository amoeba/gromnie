//! What players inscribe on items has to be kept the same way in every store.

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::books::PageChange;
use gromnie_server_core::items::deals::{PYREAL, Terms};
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::{FIRST_ITEM_ID, NewItem, Position, Spot};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

const SACK: u32 = 166;
const FIRST: u32 = FIRST_ITEM_ID;
const SECOND: u32 = FIRST_ITEM_ID + 1;

fn stores() -> [Box<dyn Store>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

/// A new character with this many sacks.
async fn add(store: &dyn Store, name: &str, sacks: usize) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    let sack = NewItem::new(SACK, 1);
    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let sacks = vec![sack; sacks];
    let created = store.create_character(name, name, setup, 0.0, Some(&stats), &sacks);
    match created.await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("{other:?}"),
    }
}

async fn inscribe(store: &dyn Store, who: u32, name: &str, item: u32, text: &str) -> bool {
    let inscription = Inscription {
        scribe_id: who,
        scribe: name.into(),
        text: text.into(),
    };
    store.inscribe(item, &inscription).await.unwrap()
}

async fn text(store: &dyn Store, item: u32) -> Option<String> {
    let inscription = store.inscription(item).await.unwrap();
    inscription.map(|inscription| inscription.text)
}

fn spot() -> Spot {
    Spot {
        position: Position::from_text("3991797797 108 108 0.005 1 0").unwrap(),
        since: 0.0,
    }
}

/// How an item gets from one character to another.
#[derive(Clone, Copy, Debug)]
enum Way {
    Gift,
    Ground,
}

async fn hand_over(store: &dyn Store, way: Way, from: u32, to: u32, item: u32) {
    let definitions = by_class(store.item_definitions(&[SACK]).await.unwrap());
    let has = async |owner| {
        let records = store.list_items(owner).await.unwrap();
        Inventory::new(records, &definitions).0
    };
    if let Way::Gift = way {
        let given = has(from).await.give(item, 1, to, &has(to).await).unwrap().0;
        store.move_items(from, &given).await.unwrap().unwrap();
        return;
    }
    let dropped = has(from).await.drop(item, spot()).unwrap().0;
    store.move_items(from, &dropped).await.unwrap().unwrap();
    let on_ground = store.ground_items().await.unwrap();
    let (lying, spot) = on_ground[0].item(&definitions).unwrap();
    let mut others = has(to).await;
    others.reach_for(lying, spot);
    let taken = others.put(item, 0, 0).unwrap().0;
    store.move_items(to, &taken).await.unwrap().unwrap();
}

#[tokio::test]
async fn inscriptions_can_be_written_changed_and_removed() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari", 2).await;
        assert_eq!(store.inscription(FIRST).await.unwrap(), None);
        for words in ["Ari's", "It's\nmine, é"] {
            assert!(inscribe(store, ari, "Ari", FIRST, words).await);
            let expected = Inscription {
                scribe_id: ari,
                scribe: "Ari".into(),
                text: words.into(),
            };
            assert_eq!(store.inscription(FIRST).await.unwrap(), Some(expected));
        }
        assert_eq!(text(store, SECOND).await, None);
        assert!(inscribe(store, ari, "Ari", FIRST, "").await);
        assert_eq!(text(store, FIRST).await, None);
    }
}

#[tokio::test]
async fn only_the_scribe_can_change_an_inscription_and_only_while_they_have_it() {
    let ways = [Way::Gift, Way::Ground].into_iter();
    for (way, store) in ways.flat_map(|way| stores().map(|store| (way, store))) {
        let store = &*store;
        let ari = add(store, "Ari", 2).await;
        let bo = add(store, "Bo", 0).await;
        assert!(inscribe(store, ari, "Ari", FIRST, "Ari's").await);
        assert!(!inscribe(store, bo, "Bo", FIRST, "Bo's").await);
        assert!(!inscribe(store, bo, "Bo", SECOND, "Bo's").await);
        assert!(!inscribe(store, ari, "Ari", FIRST + 9, "Nobody's").await);

        hand_over(store, way, ari, bo, FIRST).await;
        for words in ["Mine", ""] {
            assert!(!inscribe(store, bo, "Bo", FIRST, words).await);
            assert!(!inscribe(store, ari, "Ari", FIRST, words).await);
        }
        assert_eq!(
            text(store, FIRST).await.as_deref(),
            Some("Ari's"),
            "{way:?}"
        );

        // Once Ari has removed it, anyone who has the item can write.
        hand_over(store, way, bo, ari, FIRST).await;
        assert!(inscribe(store, ari, "Ari", FIRST, "").await);
        hand_over(store, way, ari, bo, FIRST).await;
        assert!(inscribe(store, bo, "Bo", FIRST, "Bo's").await);
        assert_eq!(text(store, SECOND).await, None);
    }
}

/// Vendors don't take these for new.
#[tokio::test]
async fn stores_know_what_players_wrote_on() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari", 4).await;
        let bo = add(store, "Bo", 1).await;
        let theirs = FIRST + 4;
        let written =
            async |owners: &[u32]| -> Vec<u32> { store.written_items(owners).await.unwrap() };
        assert_eq!(written(&[ari, bo]).await, Vec::<u32>::new());

        assert!(inscribe(store, ari, "Ari", SECOND, "Ari's").await);
        assert!(inscribe(store, bo, "Bo", theirs, "Bo's").await);
        for (item, author) in [(FIRST, "Ari"), (SECOND, "Ari"), (FIRST + 2, "Ari")] {
            let change = PageChange::Add { author };
            assert!(store.change_page(ari, item, 0, change).await.unwrap());
        }
        assert_eq!(written(&[ari]).await, [FIRST, SECOND, FIRST + 2]);
        assert_eq!(written(&[bo]).await, [theirs]);
        assert_eq!(
            written(&[bo, ari]).await,
            [FIRST, SECOND, FIRST + 2, theirs]
        );
        assert_eq!(written(&[]).await, Vec::<u32>::new());
        assert_eq!(written(&[bo + 1]).await, Vec::<u32>::new());

        // A page that was emptied is still its author's. One that was removed is gone.
        let empty = PageChange::Write { text: "" };
        assert!(store.change_page(ari, FIRST, 0, empty).await.unwrap());
        for item in [SECOND, FIRST + 2] {
            let change = store.change_page(ari, item, 0, PageChange::Remove);
            assert!(change.await.unwrap());
        }
        assert!(inscribe(store, ari, "Ari", SECOND, "").await);
        assert_eq!(written(&[ari]).await, [FIRST]);
    }
}

#[tokio::test]
async fn inscriptions_go_with_their_item() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari", 2).await;
        for item in [FIRST, SECOND] {
            assert!(inscribe(store, ari, "Ari", item, "Ari's").await);
        }
        let definitions = by_class(store.item_definitions(&[SACK]).await.unwrap());
        let records = store.list_items(ari).await.unwrap();
        let has = Inventory::new(records, &definitions).0;
        let dropped = has.drop(FIRST, spot()).unwrap().0;
        store.move_items(ari, &dropped).await.unwrap().unwrap();
        assert!(text(store, FIRST).await.is_some());
        store.remove_ground_items(&[FIRST]).await.unwrap();
        assert_eq!(text(store, FIRST).await, None);

        assert!(text(store, SECOND).await.is_some());
        store.delete_character("Ari", ari, 5.0).await.unwrap();
        store.remove_deleted(10.0).await.unwrap();
        assert_eq!(text(store, SECOND).await, None);
    }
}

#[tokio::test]
async fn selling_an_item_removes_its_inscription() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari", 2).await;
        for item in [FIRST, SECOND] {
            assert!(inscribe(store, ari, "Ari", item, "Ari's").await);
        }
        let definitions = by_class(store.item_definitions(&[SACK, PYREAL]).await.unwrap());
        let records = store.list_items(ari).await.unwrap();
        let has = Inventory::new(records, &definitions).0;
        let terms = Terms {
            rate: 1.0,
            kinds: u32::MAX,
            min_value: 0,
            max_value: u32::MAX,
        };
        let sale = has.sell(&terms, &[(FIRST, 1)], &definitions[&PYREAL]);
        let deal = sale.exchange.unwrap().deal;
        store.make_deal(ari, &deal).await.unwrap().unwrap();
        assert_eq!(text(store, FIRST).await, None);
        assert_eq!(text(store, SECOND).await.as_deref(), Some("Ari's"));
    }
}
