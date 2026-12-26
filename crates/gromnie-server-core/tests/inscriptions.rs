//! Integration tests for examining items that a player carries, and inscribing
//! them.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, PropertyInt, PropertyString};
use asheron_rs::gameactions::{InventoryUseEvent, ItemAppraise, WritingSetInscription};
use asheron_rs::gameevents::{ItemSetAppraiseInfo, WritingBookOpen};
use asheron_rs::types::ObjectId;
use common::items::{APPLE, SACK, Test, Told, drop_item, give, put, read, tell};
use common::*;
use gromnie_server_core::items::FIRST_ITEM_ID;
use gromnie_server_core::items::books::PageChange;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::store::Store;

/// The class ID of Guide to Chat.
const GUIDE: u32 = 29328;

// Which parts a response has, from the masks in asheron-rs's protocol.xml.
const INTS: u32 = 0x1;
const STRINGS: u32 = 0x8;

impl Test {
    async fn text(&self, item: u32) -> Option<String> {
        let inscription = self.store.inner.inscription(item).await.unwrap();
        inscription.map(|inscription| inscription.text)
    }
}

fn inscribe(item: u32, text: &str) -> Vec<u8> {
    let set = WritingSetInscription {
        object_id: ObjectId(item),
        inscription: text.into(),
    };
    game_action(
        GameAction::WritingSetInscription as u32,
        &encode_message(&set),
    )
}

/// The payload of the only event, which has to be this one.
fn event(received: &[Received], expected: GameEvent) -> &[u8] {
    let [(GAME_EVENT, payload)] = received else {
        panic!("{received:?}");
    };
    assert_eq!(payload[8..12], (expected as u32).to_le_bytes());
    &payload[12..]
}

/// What a player sees of an item.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    success: bool,
    flags: u32,
    ints: BTreeMap<u32, i32>,
    strings: BTreeMap<u32, String>,
}

impl Seen {
    fn new(ints: &[(PropertyInt, i32)], strings: &[(PropertyString, &str)]) -> Self {
        let string_flag = if strings.is_empty() { 0 } else { STRINGS };
        let strings = strings.iter().map(|(k, v)| (k.clone() as u32, (*v).into()));
        Self {
            success: true,
            flags: INTS | string_flag,
            ints: ints.iter().map(|(k, v)| (k.clone() as u32, *v)).collect(),
            strings: strings.collect(),
        }
    }
}

async fn examine(player: &mut Player, item: u32) -> Seen {
    let appraise = ItemAppraise {
        object_id: ObjectId(item),
    };
    let ask = game_action(GameAction::ItemAppraise as u32, &encode_message(&appraise));
    let received = player.send(ask).await;
    let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
    assert_eq!(info.object_id, ObjectId(item));
    let ints = info.int_properties.into_iter().flat_map(|t| {
        assert_eq!(t.max_size, 16, "as in retail");
        t.table
    });
    let strings = info.string_properties.into_iter().flat_map(|t| {
        assert_eq!(t.max_size, 8, "as in retail");
        t.table
    });
    Seen {
        success: info.success,
        flags: info.flags,
        ints: ints.map(|(k, v)| (k as u32, v)).collect(),
        strings: strings.map(|(k, v)| (k as u32, v)).collect(),
    }
}

const VALUE: PropertyInt = PropertyInt::Value;
const BURDEN: PropertyInt = PropertyInt::EncumbranceVal;

#[tokio::test]
async fn a_player_examines_what_they_carry() {
    let test = Test::new().await;
    let apples = test.give(APPLE, 3).await;
    let sack = test.give(SACK, 1).await;
    let guide = test.give(GUIDE, 1).await;
    let mut ari = test.play().await;
    let expected = Seen::new(&[(VALUE, 21), (BURDEN, 150)], &[]);
    assert_eq!(examine(&mut ari, apples).await, expected);
    let known = [
        (VALUE, 0),
        (BURDEN, 5),
        (PropertyInt::AppraisalPages, 3),
        (PropertyInt::AppraisalMaxPages, 3),
    ];
    let expected = Seen::new(&known, &[]);
    assert_eq!(examine(&mut ari, guide).await, expected);

    // A book that someone wrote one page in.
    let book = test.give(364, 1).await;
    let page = PageChange::Add { author: "Ari" };
    let added = test.store.inner.change_page(test.ari, book, 0, page).await;
    assert!(added.unwrap());
    let known = [
        (VALUE, 450),
        (BURDEN, 460),
        (PropertyInt::AppraisalPages, 1),
        (PropertyInt::AppraisalMaxPages, 50),
    ];
    assert_eq!(examine(&mut ari, book).await, Seen::new(&known, &[]));

    // A pack weighs as much as it does with everything in it.
    let expected = Seen::new(&[(VALUE, 65), (BURDEN, 15)], &[]);
    assert_eq!(examine(&mut ari, sack).await, expected);
    ari.send(put(apples, sack, 0)).await;
    let expected = Seen::new(&[(VALUE, 65), (BURDEN, 165)], &[]);
    assert_eq!(examine(&mut ari, sack).await, expected);
}

#[tokio::test]
async fn nobody_examines_what_others_carry() {
    let test = Test::new().await;
    test.server.add("bob", "Bo").await;
    let sack = test.give_to("Bo", SACK, 1).await;
    let mine = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    for item in [sack, mine + 1] {
        assert_eq!(examine(&mut ari, item).await, Seen::default());
    }
    test.store.failing_items.store(true, Ordering::Relaxed);
    assert_eq!(examine(&mut ari, mine).await, Seen::default());
}

#[tokio::test]
async fn a_player_inscribes_what_they_carry() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    let plain = [(VALUE, 65), (BURDEN, 15)];
    let longest = "é".repeat(300);
    for text in ["Ari's", "Two\nlines", &longest] {
        assert_eq!(ari.send(inscribe(sack, text)).await, [], "as in retail");
        let strings = [
            (PropertyString::Inscription, text),
            (PropertyString::ScribeName, "Ari"),
        ];
        assert_eq!(examine(&mut ari, sack).await, Seen::new(&plain, &strings));
    }
    ari.send(inscribe(sack, "")).await;
    assert_eq!(examine(&mut ari, sack).await, Seen::new(&plain, &[]));
}

/// It stays the same however the item gets to someone else, and nobody but the
/// writer can change it, who has to have the item for that.
#[tokio::test]
async fn an_inscription_stays_with_an_item_that_changes_hands() {
    let test = Test::new().await;
    let bo = test.server.add("bob", "Bo").await;
    let sack = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    // Both have been told that the other one is there.
    ari.pushed();
    bob.pushed();
    let plain = [(VALUE, 65), (BURDEN, 15)];
    let strings = [
        (PropertyString::Inscription, "Ari's"),
        (PropertyString::ScribeName, "Ari"),
    ];
    let inscribed = Seen::new(&plain, &strings);
    ari.send(inscribe(sack, "Ari's")).await;

    for by_hand in [true, false] {
        if by_hand {
            ari.send(give(bo, sack, 1)).await;
        } else {
            ari.send(drop_item(sack)).await;
            bob.pushed();
            // Nobody has it now, not even the writer.
            for player in [&mut ari, &mut bob] {
                player.send(inscribe(sack, "Lying")).await;
                player.send(inscribe(sack, "")).await;
            }
            assert_eq!(test.text(sack).await.as_deref(), Some("Ari's"));
            let taken = tell(&mut bob, put(sack, bo, 0)).await;
            assert!(
                taken.contains(&Told::ContainsPack(sack, bo, 0)),
                "{taken:?}"
            );
        }
        assert_eq!(test.has().await, [], "by hand: {by_hand}");
        bob.pushed();
        assert_eq!(examine(&mut bob, sack).await, inscribed);
        for player in [&mut ari, &mut bob] {
            for text in ["Mine", ""] {
                assert_eq!(player.send(inscribe(sack, text)).await, []);
            }
        }
        assert_eq!(examine(&mut bob, sack).await, inscribed);

        bob.send(give(test.ari, sack, 1)).await;
        assert_eq!(test.has().await, [(sack, 1, 0)]);
        ari.pushed();
        assert_eq!(examine(&mut ari, sack).await, inscribed);
        test.server.wait(60);
    }

    // It's the writer's again, who can remove it. Then anyone who has the item can
    // write on it.
    ari.send(inscribe(sack, "")).await;
    assert_eq!(test.text(sack).await, None);
    ari.send(give(bo, sack, 1)).await;
    bob.pushed();
    bob.send(inscribe(sack, "Bo's")).await;
    let strings = [
        (PropertyString::Inscription, "Bo's"),
        (PropertyString::ScribeName, "Bo"),
    ];
    assert_eq!(examine(&mut bob, sack).await, Seen::new(&plain, &strings));
}

#[tokio::test]
async fn an_inscription_that_is_not_allowed_changes_nothing() {
    let test = Test::new().await;
    test.server.add("bob", "Bo").await;
    let sack = test.give(SACK, 1).await;
    let apple = test.give(APPLE, 1).await;
    let guide = test.give(GUIDE, 1).await;
    let bos = test.give_to("Bo", SACK, 1).await;
    let mut ari = test.play().await;
    ari.send(inscribe(sack, "Ari's")).await;
    for text in [&"a".repeat(301), "a\0b", "a\u{1b}b", "a\tb"] {
        assert_eq!(ari.send(inscribe(sack, text)).await, []);
        assert_eq!(test.text(sack).await.as_deref(), Some("Ari's"), "{text:?}");
    }
    // With a byte order mark, asheron-rs reads text as UTF-8, so a changed client
    // can send characters that others can't show.
    let data = [&sack.to_le_bytes()[..], &string_bytes("\u{feff}日本")].concat();
    let set = GameAction::WritingSetInscription as u32;
    ari.send(game_action(set, &data)).await;
    assert_eq!(test.text(sack).await.as_deref(), Some("Ari's"));

    for item in [apple, guide, bos, 0, u32::MAX] {
        assert_eq!(ari.send(inscribe(item, "Ari's")).await, []);
        assert_eq!(test.text(item).await, None, "{item:#x}");
    }
    assert_eq!(ari.send(game_action(set, &[1, 2, 3, 4])).await, []);
    assert_eq!(ari.log().matches("UNPARSEABLE_INSCRIPTION").count(), 1);
}

#[tokio::test]
async fn a_book_shows_its_inscription_when_it_is_opened() {
    let test = Test::new().await;
    let guide = test.give(GUIDE, 1).await;
    // Players can't inscribe this one, but the store doesn't know that.
    let inscription = Inscription {
        scribe_id: test.ari,
        scribe: "Ari".into(),
        text: "Read this".into(),
    };
    let store = &test.store.inner;
    assert!(store.inscribe(guide, &inscription).await.unwrap());
    let mut ari = test.play().await;
    let event_ = InventoryUseEvent {
        object_id: ObjectId(guide),
    };
    let open = game_action(
        GameAction::InventoryUseEvent as u32,
        &encode_message(&event_),
    );
    let received = ari.send(open).await;
    let open: WritingBookOpen = read(event(&received[..1], GameEvent::WritingBookOpen));
    assert_eq!(open.inscription, "Read this");
    assert_eq!(open.scribe_id, ObjectId(test.ari));
    assert_eq!(open.scribe_name, "Ari");
}

#[tokio::test]
async fn a_client_that_inscribes_too_fast_has_to_wait() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    let mut written = 0;
    for number in 1..=25 {
        let text = number.to_string();
        ari.send(inscribe(sack, &text)).await;
        if test.text(sack).await != Some(text) {
            break;
        }
        written = number;
    }
    assert!((5..25).contains(&written), "{written}");
    test.server.wait(10);
    ari.send(inscribe(sack, "later")).await;
    assert_eq!(test.text(sack).await.as_deref(), Some("later"));
}

#[tokio::test]
async fn an_inscription_that_cannot_be_read_is_left_out() {
    let test = Test::new().await;
    let sack = test.give(SACK, 1).await;
    let mut ari = test.play().await;
    ari.send(inscribe(sack, "Ari's")).await;
    test.store
        .failing_inscriptions
        .store(true, Ordering::Relaxed);
    ari.send(inscribe(sack, "Other")).await;
    let plain = Seen::new(&[(VALUE, 65), (BURDEN, 15)], &[]);
    assert_eq!(examine(&mut ari, sack).await, plain);
    for error in ["STORE_ERROR inscribe", "STORE_ERROR inscription"] {
        assert_eq!(ari.log().matches(error).count(), 1, "{error}");
    }
    assert_eq!(test.text(sack).await.as_deref(), Some("Ari's"));
}

/// They have IDs of their own, so nobody has to look for them there.
#[tokio::test]
async fn what_cannot_be_an_item_does_not_load_the_items() {
    let test = Test::new().await;
    let mut ari = test.play().await;
    test.store.failing_items.store(true, Ordering::Relaxed);
    for id in [1, test.ari + 1, FIRST_ITEM_ID - 1, u32::MAX] {
        examine(&mut ari, id).await;
        ari.send(inscribe(id, "Ari's")).await;
    }
    assert!(!ari.log().contains("STORE_ERROR"));
    examine(&mut ari, FIRST_ITEM_ID).await;
    assert!(ari.log().contains("STORE_ERROR"));
}
