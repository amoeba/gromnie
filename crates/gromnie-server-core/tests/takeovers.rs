//! Integration tests for another connection that takes over a character while
//! something about it is being stored. Whatever comes first, the new client has to
//! know what the character really has.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, S2CMessage};
use common::allegiance::words;
use common::items::*;
use common::trading::{accept, offer, open};
use common::vendors::{APPLES, buy, sell, vendor};
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::Store;

const LETTER: u32 = 30492;
const BOOK: u32 = 364;
/// To squelch every kind of message, as in `squelch.rs`.
const ALL_MESSAGES: u32 = 1;

/// Two players next to each other, and what the first one does.
struct Scene {
    test: Test,
    ari: Player,
    /// Someone has to be there, even if they do nothing.
    _bob: Player,
    bo: u32,
    act: Act,
}

enum Act {
    Send(Vec<u8>),
    /// What comes when the clap is over.
    Wake,
}

/// Ari has 5 apples, 100 pyreals, a flour, a water, and the letter that Flinrala wants. Bo has 4 loaves.
struct Things {
    ari: u32,
    apples: u32,
    flour: u32,
    water: u32,
    letter: u32,
    bread: u32,
}

/// He gives coins to anyone who uses him for the first time. Here he stands where
/// `flinrala` does.
fn buckminster() -> NpcRecord {
    let npcs = temporary().into_iter();
    let NpcRecord { cell, x, y, z, .. } = flinrala();
    NpcRecord {
        cell,
        x,
        y,
        z,
        ..{ npcs }.find(|npc| npc.name == "Buckminster").unwrap()
    }
}

async fn meet() -> (Test, Player, Player, u32, Things) {
    let test = Test::with_npcs(vec![vendor(), flinrala(), buckminster()]).await;
    test.learn_cooking().await;
    let bo = test.server.add("bob", "Bo").await;
    let things = Things {
        ari: test.ari,
        apples: test.give(APPLE, 5).await,
        flour: test.give(FLOUR, 1).await,
        water: test.give(WATER, 1).await,
        letter: test.give(LETTER, 1).await,
        bread: test.give_to("Bo", BREAD, 4).await,
    };
    test.give(PYREAL, 100).await;
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.pushed();
    bob.pushed();
    (test, ari, bob, bo, things)
}

/// Ari does this.
async fn doing(message: impl Fn(&Things, u32) -> Vec<u8>) -> Scene {
    let (test, ari, _bob, bo, things) = meet().await;
    let act = Act::Send(message(&things, bo));
    Scene {
        test,
        ari,
        _bob,
        bo,
        act,
    }
}

async fn picking_up() -> Scene {
    let mut scene = doing(|things, _| put(things.apples, 0, 0)).await;
    let apples = scene.test.has().await[0].0;
    scene.ari.send(drop_item(apples)).await;
    scene.act = Act::Send(put(apples, scene.test.ari, 0));
    scene
}

async fn clapping() -> Scene {
    let (test, mut ari, _bob, bo, things) = meet().await;
    let use_on = GameAction::InventoryUseWithTargetEvent;
    ari.send(action(use_on, &[things.flour, things.water]))
        .await;
    let seconds = ari.conn.wakes_in().unwrap().as_secs_f64().ceil();
    test.server.wait(seconds as u64);
    let act = Act::Wake;
    Scene {
        test,
        ari,
        _bob,
        bo,
        act,
    }
}

/// Bo has agreed already.
async fn agreeing() -> Scene {
    let (test, mut ari, mut bob, bo, things) = meet().await;
    let told = tell(&mut ari, open(bo)).await;
    let stamp = told.iter().find_map(|told| match told {
        Told::TradeStarts(_, _, stamp) => Some(*stamp),
        _ => None,
    });
    let stamp = stamp.unwrap();
    ari.send(offer(things.apples)).await;
    bob.send(offer(things.bread)).await;
    test.server.wait(5);
    bob.pushed();
    bob.send(accept(stamp, &[things.bread], &[things.apples]))
        .await;
    ari.pushed();
    let act = Act::Send(accept(stamp, &[things.apples], &[things.bread]));
    Scene {
        test,
        ari,
        _bob: bob,
        bo,
        act,
    }
}

/// What the client thinks that it has, after it was told all of this: the amount of
/// each item.
fn knows(character: u32, received: &[Received]) -> BTreeMap<u32, u32> {
    let is_about_items = |(opcode, payload): &&Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        let contains = GameEvent::ItemServerSaysContainId as u32;
        (is(S2CMessage::ItemCreateObject) && payload[3] & 0x80 != 0)
            || is(S2CMessage::ItemUpdateStackSize)
            || is(S2CMessage::ItemServerSaysRemove)
            || *opcode == GAME_EVENT && payload[8..12] == contains.to_le_bytes()
    };
    let received: Vec<_> = received.iter().filter(is_about_items).cloned().collect();
    let mut has = BTreeMap::new();
    for told in told(&received) {
        match told {
            Told::New(id, _, amount) => {
                has.insert(id, amount.into());
            }
            Told::Worn(id, by, ..) if by == character => {
                has.insert(id, 1);
            }
            Told::Size(id, amount, _) => {
                has.insert(id, amount);
            }
            Told::Gone(id) => {
                has.remove(&id);
            }
            Told::Contains(id, by, _) if by != character => {
                has.remove(&id);
            }
            _ => {}
        }
    }
    has
}

async fn stored(test: &Test, character: u32) -> BTreeMap<u32, u32> {
    let items = test.store.inner.list_items(character).await.unwrap();
    items.iter().map(|item| (item.id, item.amount)).collect()
}

/// Whom another connection plays from now on.
#[derive(Clone, Copy, Debug)]
enum Replaced {
    Ari,
    Bo,
}

/// Have another connection take over whenever Ari's one waits for the store. The new
/// client has to wait too if something is being stored, but nothing else.
async fn check(replaced: Replaced, set: impl AsyncFn() -> Scene) {
    let mut has_waited = false;
    for uses in 0.. {
        // It's on the heap as it's large: a test's thread only has a stack of 2 MB.
        let mut scene = Box::pin(set()).await;
        let test = &scene.test;
        let (account, id) = match replaced {
            Replaced::Ari => ("alice", test.ari),
            Replaced::Bo => ("bob", scene.bo),
        };
        let before = stored(test, id).await;
        let mut other = test.server.log_in(account).await;
        let acting = async {
            match scene.act {
                Act::Send(message) => scene.ari.send(message).await,
                Act::Wake => scene.ari.wake().await,
            }
        };
        let Ok(acting) = test.store.pause_after(uses, acting) else {
            assert!(
                has_waited,
                "nothing is safe from a takeover after {uses} uses"
            );
            assert_ne!(stored(test, id).await, before, "nothing happened");
            return;
        };
        let (_, mut received, waited) = interrupt(acting, other.enter(id)).await;
        has_waited |= waited;
        assert!(entered(&received));
        received.extend(other.pushed());
        let now = stored(test, id).await;
        assert_eq!(knows(id, &received), now, "{replaced:?} after {uses} uses");
        received.retain(|(opcode, _)| *opcode == S2CMessage::QualitiesPrivateUpdateInt64 as u32);
        let stats = test.store.inner.get_stats(id).await.unwrap().unwrap();
        let experience = Told::Experience(stats.total_experience as i64);
        assert!(told(&received).contains(&experience), "after {uses} uses");
    }
}

#[tokio::test]
async fn a_new_client_knows_what_was_moved() {
    check(Replaced::Ari, || {
        doing(|things, _| drop_item(things.apples))
    })
    .await;
    check(Replaced::Ari, || {
        doing(|things, _| split(things.apples, things.ari, 0, 2))
    })
    .await;
    check(Replaced::Ari, picking_up).await;
}

#[tokio::test]
async fn a_new_client_knows_what_was_bought_and_sold() {
    check(Replaced::Ari, || doing(|_, _| buy(&[(APPLES, 2)]))).await;
    check(Replaced::Ari, || {
        doing(|things, _| sell(&[(things.apples, 2)]))
    })
    .await;
}

#[tokio::test]
async fn a_new_client_knows_what_an_npc_took_and_gave() {
    check(Replaced::Ari, || {
        doing(|things, _| give(flinrala().id, things.letter, 1))
    })
    .await;
    check(Replaced::Ari, || {
        doing(|_, _| action(GameAction::InventoryUseEvent, &[buckminster().id]))
    })
    .await;
}

#[tokio::test]
async fn a_new_client_knows_what_was_made() {
    check(Replaced::Ari, clapping).await;
}

#[tokio::test]
async fn new_clients_know_what_was_given() {
    for replaced in [Replaced::Ari, Replaced::Bo] {
        check(replaced, || doing(|things, bo| give(bo, things.apples, 2))).await;
        check(replaced, || doing(|things, bo| give(bo, things.apples, 5))).await;
    }
}

#[tokio::test]
async fn new_clients_know_what_was_swapped() {
    for replaced in [Replaced::Ari, Replaced::Bo] {
        check(replaced, agreeing).await;
    }
}

/// Whoever logs in again after a minute can play, and goes on when the store answers
/// after all.
#[tokio::test]
async fn a_store_that_hangs_does_not_lock_anyone_out() {
    /// Until it stores the purchase.
    const USES: usize = 4;
    let (test, mut ari, _bob, _, things) = meet().await;
    let mut others = Vec::new();
    for _ in 0..3 {
        others.push(test.server.log_in("alice").await);
    }
    let buying = ari.send(buy(&[(APPLES, 2)]));
    let buying = test.store.start_after(USES, buying);
    let mut entering: Vec<Later<_>> = Vec::new();
    // One waits, one is refused while that does, and one can play.
    let expected = [None, Some(false), Some(true)];
    for ((other, seconds), expected) in others.iter_mut().zip([0, 59, 1]).zip(expected) {
        test.server.wait(seconds);
        let mut enter: Later<_> = Box::pin(other.enter(test.ari));
        let received = poll_once(&mut enter);
        assert_eq!(received.map(|received| entered(&received)), expected);
        entering.push(enter);
    }
    let (_, late) = tokio::join!(buying, entering.swap_remove(0));
    assert!(!entered(&late), "another one plays by now");
    drop(entering);
    others[2].send(drop_item(things.flour)).await;
    assert!(!stored(&test, test.ari).await.contains_key(&things.flour));
}

/// Whoever had the locks was told that it failed, or is gone.
#[tokio::test]
async fn locks_end_with_an_error_or_when_cancelled() {
    /// Until it stores the gift.
    const USES: usize = 6;
    for cancel in [true, false] {
        let (test, mut ari, _bob, bo, things) = meet().await;
        let mut others = [
            (test.server.log_in("alice").await, test.ari),
            (test.server.log_in("bob").await, bo),
        ];
        let giving = ari.send(give(bo, things.apples, 2));
        if cancel {
            let giving = test.store.start_after(USES, giving);
            for (other, id) in &mut others {
                let mut entering: Later<_> = Box::pin(other.enter(*id));
                assert!(poll_once(&mut entering).is_none(), "{id} isn't locked");
            }
            drop(giving);
        } else {
            test.store.failing_moves.store(true, Ordering::Relaxed);
            giving.await;
        }
        for (other, id) in &mut others {
            let mut entering: Later<_> = Box::pin(other.enter(*id));
            assert!(entered(&poll_once(&mut entering).unwrap()));
        }
    }
}

/// What a player wrote in a book, and what's inscribed on it.
async fn written(test: &Test, book: u32) -> (Vec<String>, String) {
    let store = &test.store.inner;
    let pages = store.item_pages(book).await.unwrap().into_iter();
    let inscription = store.inscription(book).await.unwrap();
    let text = inscription.map(|inscription| inscription.text);
    (
        pages.map(|page| page.text).collect(),
        text.unwrap_or_default(),
    )
}

/// The other player agrees to a book as it is. So nothing that the old connection
/// still writes can change one that the new connection offers.
#[tokio::test]
async fn nobody_writes_in_a_book_that_a_new_client_offers() {
    let add = |book| action(GameAction::WritingBookAddPage, &[book]);
    let messages: [&dyn Fn(u32) -> Vec<u8>; 2] = [&add, &|book| inscribe(book, "Mine")];
    for (kind, message) in messages.into_iter().enumerate() {
        let mut has_waited = false;
        for uses in 0.. {
            let (test, mut ari, mut bob, bo, _) = meet().await;
            let book = test.give(BOOK, 1).await;
            let before = written(&test, book).await;
            let mut other = test.server.log_in("alice").await;
            let writing = ari.send(message(book));
            let Ok(writing) = test.store.pause_after(uses, writing) else {
                assert!(has_waited, "{kind}: nothing is safe from a takeover");
                assert_ne!(written(&test, book).await, before, "nothing happened");
                break;
            };
            let offering = async {
                assert!(entered(&other.enter(test.ari).await));
                bob.pushed();
                other.pushed();
                other.send(open(bo)).await;
                let offered = tell(&mut other, offer(book)).await;
                assert_eq!(offered, [Told::Offers(book)], "{kind}");
                written(&test, book).await
            };
            let (_, offered, waited) = interrupt(writing, offering).await;
            has_waited |= waited;
            let now = written(&test, book).await;
            assert_eq!(now, offered, "{kind} after {uses} uses");
        }
    }
}

/// Blank pages can go during a trade. But the new connection can write on one before
/// it offers the book.
#[tokio::test]
async fn nobody_removes_a_page_that_a_new_client_wrote_on() {
    let mut has_waited = false;
    for uses in 0.. {
        let (test, mut ari, mut bob, bo, _) = meet().await;
        let book = test.give(BOOK, 1).await;
        ari.send(action(GameAction::WritingBookAddPage, &[book]))
            .await;
        let mut other = test.server.log_in("alice").await;
        let removing = ari.send(action(GameAction::WritingBookDeletePage, &[book, 0]));
        let Ok(removing) = test.store.pause_after(uses, removing) else {
            assert!(has_waited, "no page is safe from a takeover");
            assert_eq!(written(&test, book).await.0, [""; 0]);
            return;
        };
        let offering = async {
            assert!(entered(&other.enter(test.ari).await));
            bob.pushed();
            other.pushed();
            let text = [words(&[book, 0]), string_bytes("Mine")].concat();
            let write = GameAction::WritingBookModifyPage as u32;
            other.send(game_action(write, &text)).await;
            other.send(open(bo)).await;
            let offered = tell(&mut other, offer(book)).await;
            assert_eq!(offered, [Told::Offers(book)]);
            written(&test, book).await
        };
        let (_, offered, waited) = interrupt(removing, offering).await;
        has_waited |= waited;
        assert_eq!(written(&test, book).await, offered, "after {uses} uses");
    }
}

/// Otherwise the next squelch would store the list without the one that's missing.
#[tokio::test]
async fn a_new_client_knows_who_is_squelched() {
    let mut has_waited = false;
    for uses in 0.. {
        let (test, mut ari, _bob, _, _) = meet().await;
        let mut other = test.server.log_in("alice").await;
        let data = [words(&[1, 0]), string_bytes("Bo"), words(&[ALL_MESSAGES])].concat();
        let squelch = GameAction::CommunicationModifyCharacterSquelch as u32;
        let squelching = ari.send(game_action(squelch, &data));
        let is_stored = async || {
            let stats = test.store.inner.get_stats(test.ari).await.unwrap().unwrap();
            stats.squelches != Default::default()
        };
        let Ok(squelching) = test.store.pause_after(uses, squelching) else {
            assert!(has_waited, "no squelch is safe from a takeover");
            assert!(is_stored().await, "nothing happened");
            return;
        };
        let (_, received, waited) = interrupt(squelching, other.enter(test.ari)).await;
        has_waited |= waited;
        assert!(entered(&received));
        let event = GameEvent::CommunicationSetSquelchDB as u32;
        let knows = received.iter().any(|(opcode, payload)| {
            *opcode == GAME_EVENT && payload[8..12] == event.to_le_bytes()
        });
        assert_eq!(knows, is_stored().await, "after {uses} uses");
    }
}

impl Player {
    /// The first of these packets is lost for good, so the rest waits for it.
    async fn send_after_lost(&mut self, messages: &[Vec<u8>]) {
        self.sealer.seal(&talk("Lost"));
        for message in messages {
            let sealed = self.sealer.seal(message);
            assert!(self.conn.handle_datagram(&sealed).await.is_empty());
        }
    }
}

/// What arrived counts in order, and once, before the new client gets to know anything.
#[tokio::test]
async fn a_new_client_knows_what_waited_for_a_lost_packet() {
    let (test, mut ari, mut bob, bo, things) = meet().await;
    let messages = [
        give(bo, things.apples, 2),
        drop_item(things.apples),
        talk("Bye"),
    ];
    ari.send_after_lost(&messages).await;
    let before = stored(&test, test.ari).await;
    assert!(before.contains_key(&things.apples));
    let mut other = test.server.log_in("alice").await;

    let mut received = while_hosted(&mut ari, other.enter(test.ari)).await;

    assert!(entered(&received));
    received.extend(other.pushed());
    let now = stored(&test, test.ari).await;
    assert!(!now.contains_key(&things.apples));
    assert_eq!(knows(test.ari, &received), now);
    let ground = test.store.inner.ground_items().await.unwrap();
    assert_eq!(ground.len(), 1);
    let given: u32 = stored(&test, bo).await.values().sum();
    assert_eq!(given, 4 + 2);
    assert!(opcodes(&bob.pushed()).contains(&HEAR_SPEECH));

    // The old one can't do anything from here on, not even what waits again.
    ari.send(drop_item(things.flour)).await;
    ari.send_after_lost(&[drop_item(things.water)]).await;
    ari.conn.close().await;
    assert_eq!(stored(&test, test.ari).await, now);
}

/// The store can be slow at any point, and yet another connection can come.
#[tokio::test]
async fn what_waited_counts_once_however_many_take_over() {
    for uses in 0.. {
        let (test, mut ari, _bob, _, things) = meet().await;
        ari.send_after_lost(&[drop_item(things.apples)]).await;
        let mut second = test.server.log_in("alice").await;
        let mut third = test.server.log_in("alice").await;
        let entering = while_hosted(&mut ari, second.enter(test.ari));
        let Ok(entering) = test.store.pause_after_polls(uses, 100, entering) else {
            assert!(uses > 0);
            return;
        };
        let (second, third, _) = interrupt(entering, third.enter(test.ari)).await;
        assert!(entered(&second) || entered(&third), "after {uses} uses");
        assert!(!stored(&test, test.ari).await.contains_key(&things.apples));
        let ground = test.store.inner.ground_items().await.unwrap();
        assert_eq!(ground.len(), 1, "after {uses} uses");
    }
}

/// A client can have a lot waiting. The player doesn't have to wait for all of that.
#[tokio::test]
async fn an_old_client_cannot_keep_the_player_out() {
    for (seconds, counts) in [(4, true), (5, false)] {
        let (test, mut ari, _bob, _, things) = meet().await;
        ari.send_after_lost(&[drop_item(things.apples)]).await;
        let mut other = test.server.log_in("alice").await;
        let mut entering: Later<_> = Box::pin(other.enter(test.ari));
        assert!(poll_once(&mut entering).is_none());
        test.server.wait(seconds);
        assert!(entered(&while_hosted(&mut ari, entering).await));
        let has = stored(&test, test.ari).await.contains_key(&things.apples);
        assert_eq!(!has, counts, "after {seconds} seconds");
        assert_ne!(ari.log().contains("waiting for too long"), counts);
    }
}

/// The same as for a store that hangs.
#[tokio::test]
async fn an_old_connection_that_hangs_does_not_lock_anyone_out() {
    let (test, mut ari, _bob, _, things) = meet().await;
    ari.send_after_lost(&[drop_item(things.apples)]).await;
    let [mut second, mut third] = [
        test.server.log_in("alice").await,
        test.server.log_in("alice").await,
    ];
    let mut entering: Later<_> = Box::pin(second.enter(test.ari));
    assert!(poll_once(&mut entering).is_none());
    test.server.wait(60);
    assert!(entered(&third.enter(test.ari).await));
    // It's too late for both of these now.
    let late = while_hosted(&mut ari, entering).await;
    assert!(!entered(&late));
    let is_there = opcodes(&third.send(talk("Hi")).await).contains(&HEAR_SPEECH);
    assert!(is_there);
    assert!(stored(&test, test.ari).await.contains_key(&things.apples));
}

#[tokio::test]
async fn nobody_waits_for_a_connection_that_is_gone() {
    let (test, mut ari, _bob, _, things) = meet().await;
    ari.send_after_lost(&[drop_item(things.apples)]).await;
    let mut other = test.server.log_in("alice").await;
    let mut entering: Later<_> = Box::pin(other.enter(test.ari));
    assert!(poll_once(&mut entering).is_none());
    drop(ari);
    assert!(entered(&poll_once(&mut entering).unwrap()));
}

/// Or anyone could have the server give up packets that others can still send again.
#[tokio::test]
async fn only_the_same_account_hurries_a_connection() {
    let (test, mut ari, _bob, _, things) = meet().await;
    ari.send_after_lost(&[drop_item(things.apples)]).await;
    let mut other = test.server.log_in("bob").await;
    assert!(!entered(
        &while_hosted(&mut ari, other.enter(test.ari)).await
    ));
    assert!(stored(&test, test.ari).await.contains_key(&things.apples));
}
