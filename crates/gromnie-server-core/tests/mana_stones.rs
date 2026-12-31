//! Integration tests for mana stones, which take the mana of an item and give it to others. The
//! texts, numbers and the order of the messages are from retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    EquipMask, GameAction, GameEvent, IconHighlight, PropertyFloat, PropertyInt, PropertyString,
    S2CMessage, WeenieError,
};
use common::allegiance::events;
use common::examining::{examine, mana_of, query, share};
use common::items::*;
use common::trading::{accept, offer, open};
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::store::Store;

const GAUNTLETS: u32 = 33606;
const MINOR: u32 = 27331;
const LESSER: u32 = 2434;
const GREAT_CHARGE: u32 = 4616;
const PORTAL_GEM: u32 = 8976;
const DONE: Told = Told::Used(WeenieError::None);
const NOTHING: u32 = 0;
const GLOWS: u32 = IconHighlight::MAGICAL.bits();

fn use_on(stone: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[stone, target])
}

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

fn with_mana(class: u32, mana: u32) -> NewItem {
    special(
        class,
        Values {
            mana: Some(mana),
            ..Values::default()
        },
    )
}

/// Ari with these, whose stones break as often as `chance` says.
async fn ari(items: &[NewItem], chance: f64) -> (Test, Player, Vec<u32>) {
    let test = Test::new().await;
    *test.store.break_chance.lock().unwrap() = Some(chance);
    let ids = test.fill(items).await;
    let player = test.play().await;
    (test, player, ids)
}

/// What the player is told when a stone took the mana of a Pathwarden Helm in a pack.
fn drained(stone: u32, helm: u32, mana: &str, burden: i32) -> Vec<Told> {
    let says = format!(
        "The Mana Stone drains {mana} points of mana from the Pathwarden Helm.\n\
         The Pathwarden Helm is destroyed."
    );
    vec![
        Told::Burden(burden),
        Told::Text(says),
        DONE,
        Told::Gone(helm),
        Told::Glows(stone, GLOWS),
    ]
}

/// The mana that's stored with an item. `None` if the item isn't there.
async fn stored(test: &Test, id: u32) -> Option<Option<String>> {
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let item = items.into_iter().find(|item| item.id == id)?;
    Some(item.own.map(|own| own.to_string()))
}

#[tokio::test]
async fn an_empty_stone_takes_the_mana_of_an_item_and_destroys_it() {
    // It's rounded down: 0.25 times 303 is 75.75, and 0.1 times 999 is 99.9.
    for (class, had, takes) in [(LESSER, 303, 75), (MINOR, 999, 99)] {
        let (test, mut ari, ids) = ari(&[NewItem::new(class, 1), with_mana(HELM, had)], 0.0).await;
        let received = ari.send(use_on(ids[0], ids[1])).await;
        let expected = drained(ids[0], ids[1], &takes.to_string(), 50);
        assert_eq!(told(&received), expected);
        assert_eq!(test.has().await, [(ids[0], 1, 0)]);
        assert_eq!(mana_of(&mut ari, ids[0]).await, takes);
    }
}

/// These are the numbers of a captured Lesser Mana Stone, apart from its mana.
#[tokio::test]
async fn examining_a_stone_shows_its_mana_and_what_it_does() {
    const DRAINS: &str = "Use on a magic item to destroy that item and drain its Mana.";
    const GIVES: &str = "Use on a magic item to give the stone's stored Mana to that item.";
    let test = Test::new().await;
    let ids = test
        .fill(&[NewItem::new(LESSER, 1), with_mana(LESSER, 307)])
        .await;
    let mut ari = test.play().await;
    for (id, mana, how) in [(ids[0], 0, DRAINS), (ids[1], 307, GIVES)] {
        let seen = examine(&mut ari, id).await;
        let ints = [
            (PropertyInt::EncumbranceVal, 50),
            (PropertyInt::Value, 500),
            (PropertyInt::ItemCurMana, mana),
        ];
        assert_eq!(seen.ints, ints.map(|(key, it)| (key as u32, it)).into());
        let floats = [
            (PropertyFloat::ItemEfficiency, 0.25),
            (PropertyFloat::ManaStoneDestroyChance, 0.05),
        ];
        assert_eq!(seen.floats, floats.map(|(key, it)| (key as u32, it)).into());
        assert_eq!(
            seen.strings,
            [(PropertyString::Use as u32, how.into())].into()
        );
    }
}

#[tokio::test]
async fn a_full_stone_fills_what_the_player_wears_and_is_empty_then() {
    let items = [
        with_mana(LESSER, 1200),
        with_mana(HELM, 301),
        with_mana(GAUNTLETS, 201),
        with_mana(HELM, 700),
    ];
    let (test, mut ari, ids) = ari(&items, 0.0).await;
    ari.send(wear(ids[1], EquipMask::HEAD)).await;
    ari.send(wear(ids[2], EquipMask::HANDS)).await;
    let gives = "The Mana Stone gives 1,200 points of mana to the following items: \
                 Pathwarden Helm, Pathwarden Gauntlets\nYou need 300 more mana to fully charge \
                 your items.";
    let used = tell(&mut ari, use_on(ids[0], test.ari)).await;
    assert_eq!(used, [text(gives), DONE, Told::Glows(ids[0], NOTHING)]);
    assert_eq!(mana_of(&mut ari, ids[1]).await, 1000);
    assert_eq!(mana_of(&mut ari, ids[2]).await, 700);
    assert_eq!(mana_of(&mut ari, ids[0]).await, 0);
    assert_eq!(stored(&test, ids[0]).await, Some(None), "as a new one");

    // So it can take mana again.
    let used = tell(&mut ari, use_on(ids[0], ids[3])).await;
    assert!(used.contains(&Told::Glows(ids[0], GLOWS)), "{used:?}");
    assert_eq!(mana_of(&mut ari, ids[0]).await, 175);
}

/// What the item can't take is lost, also if the stone doesn't break.
#[tokio::test]
async fn a_full_stone_fills_a_single_item() {
    let (_test, mut ari, ids) = ari(&[with_mana(MINOR, 500), with_mana(HELM, 900)], 0.0).await;
    ari.send(query(ids[1])).await;
    let received = ari.send(use_on(ids[0], ids[1])).await;
    assert_eq!(share(&received), [(ids[1], 1.0)]);
    let gives = "The Mana Stone gives 500 points of mana to the Pathwarden Helm.";
    let news = told(&received[..3]);
    assert_eq!(news, [text(gives), DONE, Told::Glows(ids[0], NOTHING)]);
    assert_eq!(mana_of(&mut ari, ids[1]).await, 1000);
    assert_eq!(mana_of(&mut ari, ids[0]).await, 0);
}

#[tokio::test]
async fn a_stone_can_break_when_it_gives_mana() {
    let (test, mut ari, ids) = ari(&[with_mana(MINOR, 100), with_mana(HELM, 5)], 1.0).await;
    let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
    let expected = [
        text("The Mana Stone gives 100 points of mana to the Pathwarden Helm."),
        Told::Burden(600),
        text("The Mana Stone is destroyed."),
        DONE,
        Told::Gone(ids[0]),
    ];
    assert_eq!(used, expected);
    assert_eq!(test.has().await, [(ids[1], 1, 0)]);
    assert_eq!(mana_of(&mut ari, ids[1]).await, 105);
}

#[tokio::test]
async fn taking_mana_breaks_no_stone() {
    let (test, mut ari, ids) = ari(&[NewItem::new(MINOR, 1), with_mana(HELM, 100)], 1.0).await;
    let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
    assert_eq!(used, drained(ids[0], ids[1], "10", 50));
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
}

#[tokio::test]
async fn a_full_stone_is_not_used_up_for_nothing() {
    let items = [
        with_mana(LESSER, 100),
        with_mana(HELM, 1000),
        NewItem::new(DAGGER, 1),
        NewItem::new(MINOR, 1),
    ];
    let (test, mut ari, ids) = ari(&items, 1.0).await;
    let before = test.has().await;
    let not_on_that = "You can't use a Mana Stone on that!";
    for (target, says) in [
        (test.ari, "No wielded items require mana."),
        (ids[1], "The Pathwarden Helm is already full of mana."),
        (ids[2], not_on_that),
        (ids[3], not_on_that),
        (ids[0], not_on_that),
    ] {
        let used = tell(&mut ari, use_on(ids[0], target)).await;
        assert_eq!(used, [text(says), DONE]);
    }
    // An empty one doesn't take it out of a full one either.
    let used = tell(&mut ari, use_on(ids[3], ids[0])).await;
    assert_eq!(used, [text(not_on_that), DONE]);
    assert_eq!(test.has().await, before);
    assert_eq!(mana_of(&mut ari, ids[0]).await, 100);
}

/// No capture shows it, but ACE does it, and the client lets players choose what they wear.
#[tokio::test]
async fn what_the_player_wears_can_be_drained_too() {
    let (test, mut ari, ids) = ari(&[NewItem::new(LESSER, 1), with_mana(HELM, 403)], 0.0).await;
    ari.send(wear(ids[1], EquipMask::HEAD)).await;
    // Putting it on took one, and a minute takes two.
    test.server.wait(60);
    let received = ari.send(use_on(ids[0], ids[1])).await;
    let ended = events(&received, GameEvent::MagicDispelEnchantment as u32);
    assert_eq!(ended.len(), 2, "focus and self");
    // `told` doesn't know these, nor what the player looks like.
    let is_known = |(opcode, payload): &&Received| match *opcode {
        GAME_EVENT => payload[8..12] != (GameEvent::MagicDispelEnchantment as u32).to_le_bytes(),
        opcode => opcode != S2CMessage::ItemObjDescEvent as u32,
    };
    let known: Vec<_> = received.iter().filter(is_known).cloned().collect();
    let mut expected = taken_off(ids[1], test.ari, false);
    expected.extend(drained(ids[0], ids[1], "100", 50));
    assert_eq!(told(&known), expected);
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
    // Its mana can't run out anymore.
    test.server.wait(100_000);
    assert_eq!(told(&ari.wake().await), []);
}

/// The least that a stone got in the captures was 7 points.
#[tokio::test]
async fn a_stone_that_got_nothing_is_still_empty() {
    let items = [
        NewItem::new(MINOR, 1),
        with_mana(HELM, 9),
        with_mana(HELM, 10),
    ];
    let (test, mut ari, ids) = ari(&items, 0.0).await;
    let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
    let mut expected = drained(ids[0], ids[1], "0", 650);
    expected[4] = Told::Glows(ids[0], NOTHING);
    assert_eq!(used, expected);
    assert_eq!(stored(&test, ids[0]).await, Some(None));
    let used = tell(&mut ari, use_on(ids[0], ids[2])).await;
    assert_eq!(used, drained(ids[0], ids[2], "1", 50));
}

#[tokio::test]
async fn a_second_use_finds_the_item_gone() {
    let (test, mut ari, ids) = ari(&[NewItem::new(LESSER, 1), with_mana(HELM, 400)], 0.0).await;
    ari.send(use_on(ids[0], ids[1])).await;
    assert_eq!(tell(&mut ari, use_on(ids[0], ids[1])).await, [DONE]);
    assert_eq!(mana_of(&mut ari, ids[0]).await, 100);
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    for stone in [NewItem::new(LESSER, 1), with_mana(LESSER, 50)] {
        let (test, mut ari, ids) = ari(&[stone, with_mana(HELM, 400)], 0.0).await;
        let before = [stored(&test, ids[0]).await, stored(&test, ids[1]).await];
        test.store.failing_moves.store(true, Ordering::Relaxed);
        let failed = [Told::Used(WeenieError::ActionCancelled)];
        assert_eq!(tell(&mut ari, use_on(ids[0], ids[1])).await, failed);
        test.store.failing_moves.store(false, Ordering::Relaxed);
        let after = [stored(&test, ids[0]).await, stored(&test, ids[1]).await];
        assert_eq!(after, before);
        assert!(tell(&mut ari, use_on(ids[0], ids[1])).await.len() > 2);
    }
}

/// The deal was stored, so using the stone again can't do it twice.
#[tokio::test]
async fn nothing_is_doubled_if_an_answer_is_lost() {
    let (test, mut ari, ids) = ari(&[NewItem::new(LESSER, 1), with_mana(HELM, 400)], 0.0).await;
    test.store.lost_deals.store(true, Ordering::Relaxed);
    ari.send(use_on(ids[0], ids[1])).await;
    test.store.lost_deals.store(false, Ordering::Relaxed);
    assert_eq!(tell(&mut ari, use_on(ids[0], ids[1])).await, [DONE]);
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
    let own = stored(&test, ids[0]).await;
    assert_eq!(own, Some(Some("mana=100".into())));
}

/// As in ACE, it takes the mana of one. In the captures, somebody drained a single portal gem.
#[tokio::test]
async fn a_stone_takes_one_of_a_stack() {
    let items = [
        NewItem::new(LESSER, 1),
        NewItem::new(PORTAL_GEM, 2),
        NewItem::new(LESSER, 1),
    ];
    let (test, mut ari, ids) = ari(&items, 0.0).await;
    let says = "The Mana Stone drains 12 points of mana from the Holtburg Portal Gem.\n\
                The Holtburg Portal Gem is destroyed.";
    let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
    let expected = [
        Told::Burden(110),
        text(says),
        DONE,
        Told::Size(ids[1], 1, 500),
        Told::Glows(ids[0], GLOWS),
    ];
    assert_eq!(used, expected);
    let left = [(ids[0], 1, 0), (ids[1], 1, 0), (ids[2], 1, 0)];
    assert_eq!(test.has().await, left);
    let used = tell(&mut ari, use_on(ids[2], ids[1])).await;
    assert!(used.contains(&Told::Gone(ids[1])), "{used:?}");
    assert_eq!(test.has().await, [(ids[0], 1, 0), (ids[2], 1, 0)]);
    for stone in [ids[0], ids[2]] {
        assert_eq!(mana_of(&mut ari, stone).await, 12);
    }
}

/// Only an operator can make such stones. Otherwise all of them would be full, or the others be
/// lost.
#[tokio::test]
async fn several_stones_in_one_item_stay_as_they_are() {
    let several = |mut item: NewItem| {
        item.amount = 3;
        item
    };
    for (chance, items) in [
        (
            0.0,
            [several(NewItem::new(LESSER, 1)), with_mana(HELM, 400)],
        ),
        (0.0, [several(with_mana(LESSER, 40)), with_mana(HELM, 400)]),
        (1.0, [several(with_mana(LESSER, 40)), with_mana(HELM, 400)]),
    ] {
        let (test, mut ari, ids) = ari(&items, chance).await;
        let before = test.has().await;
        let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
        assert_eq!(used, [Told::Used(WeenieError::ActionCancelled)]);
        assert_eq!(test.has().await, before);
        assert_eq!(mana_of(&mut ari, ids[1]).await, 400);
    }
}

#[tokio::test]
async fn offered_items_are_not_drained_and_a_full_stone_keeps_its_mana_in_a_trade() {
    let items = [
        NewItem::new(LESSER, 1),
        with_mana(TRINKET, 400),
        with_mana(LESSER, 70),
    ];
    let (test, mut ari, ids) = ari(&items, 0.0).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.pushed();
    let started = tell(&mut ari, open(bo)).await;
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    let traded = [Told::Used(WeenieError::TradeItemBeingTraded)];
    ari.send(offer(ids[1])).await;
    let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
    assert_eq!(used, traded);
    ari.send(offer(ids[2])).await;
    let used = tell(&mut ari, use_on(ids[2], test.ari)).await;
    assert_eq!(used, traded);
    assert_eq!(test.has().await.len(), 3);

    // The other player has to have seen it for a moment.
    test.server.wait(2);
    ari.send(accept(*stamp, &ids[1..], &[])).await;
    bob.send(accept(*stamp, &[], &ids[1..])).await;
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
    assert_eq!(mana_of(&mut bob, ids[2]).await, 70);
}

#[tokio::test]
async fn the_mana_is_still_there_after_logging_off() {
    let (test, mut ari, ids) = ari(&[NewItem::new(LESSER, 1), with_mana(HELM, 400)], 0.0).await;
    ari.send(use_on(ids[0], ids[1])).await;
    ari.log_off().await;
    let mut ari = test.play().await;
    assert_eq!(mana_of(&mut ari, ids[0]).await, 100);
    assert_eq!(test.has().await, [(ids[0], 1, 0)]);
}

/// Someone's connection can end at any time. Either all of it happened then, or nothing.
#[tokio::test]
async fn leaving_in_the_middle_loses_and_doubles_nothing() {
    for (full, before, after) in [
        (false, [None, Some(400)], [Some(100), None]),
        (true, [Some(50), Some(400)], [None, Some(450)]),
    ] {
        let mut seen = Vec::new();
        for uses in 0.. {
            let stone = match full {
                true => with_mana(LESSER, 50),
                false => NewItem::new(LESSER, 1),
            };
            let (test, mut ari, ids) = ari(&[stone, with_mana(HELM, 400)], 0.0).await;
            let using = async { ari.send(use_on(ids[0], ids[1])).await };
            let Ok(waiting) = test.store.pause_after(uses, using) else {
                break;
            };
            drop(waiting);
            drop(ari);
            let mut ari = test.play().await;
            let mut now = [None, None];
            for (id, now) in ids.iter().zip(&mut now) {
                let own = stored(&test, *id).await.flatten();
                *now = own.map(|own| own.strip_prefix("mana=").unwrap().parse().unwrap());
            }
            assert!(now == before || now == after, "{now:?} after {uses} uses");
            seen.push(now);
            // The stone is there either way, and nothing holds it up.
            let shown = mana_of(&mut ari, ids[0]).await;
            assert_eq!(shown, now[0].unwrap_or(0));
            let left = test.has().await.len();
            assert_eq!(left, if now == after && !full { 1 } else { 2 });
            let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
            assert!(used.contains(&DONE), "{used:?}");
        }
        assert!(seen.contains(&before) && seen.contains(&after), "{seen:?}");
    }
}

/// The same character enters again while the old connection still uses the stone.
#[tokio::test]
async fn two_uses_at_once_take_the_mana_once() {
    for uses in 0.. {
        let (test, mut old, ids) = ari(&[NewItem::new(LESSER, 1), with_mana(HELM, 400)], 0.0).await;
        let first = async { old.send(use_on(ids[0], ids[1])).await };
        let Ok(first) = test.store.pause_after(uses, first) else {
            assert!(uses > 0);
            break;
        };
        let second = async {
            let mut new = test.play().await;
            new.send(use_on(ids[0], ids[1])).await
        };
        interrupt(first, second).await;
        assert_eq!(test.has().await, [(ids[0], 1, 0)], "after {uses} uses");
        let own = stored(&test, ids[0]).await;
        assert_eq!(own, Some(Some("mana=100".into())), "after {uses} uses");
    }
}

/// Only an operator can make an empty one. It works like a stone that takes everything.
#[tokio::test]
async fn an_empty_mana_charge_can_be_filled_and_used_again() {
    let items = [
        with_mana(GREAT_CHARGE, 0),
        with_mana(HELM, 400),
        with_mana(HELM, 5),
    ];
    for (chance, left) in [(0.0, Some(0)), (1.0, None)] {
        let (test, mut ari, ids) = ari(&items, chance).await;
        assert_eq!(mana_of(&mut ari, ids[0]).await, 0);
        let used = tell(&mut ari, use_on(ids[0], ids[1])).await;
        assert_eq!(used, drained(ids[0], ids[1], "400", 650));
        assert_eq!(mana_of(&mut ari, ids[0]).await, 400);
        ari.send(use_on(ids[0], ids[2])).await;
        assert_eq!(mana_of(&mut ari, ids[2]).await, 405);
        let charge = test.has().await.iter().any(|it| it.0 == ids[0]);
        assert_eq!(charge, left.is_some());
        if let Some(left) = left {
            assert_eq!(mana_of(&mut ari, ids[0]).await, left);
        }
    }
}

/// An operator's own stones don't need these numbers.
#[tokio::test]
async fn stones_without_numbers_take_nothing_and_always_break() {
    let test = Test::new().await;
    test.store.vague_mana_stones.store(true, Ordering::Relaxed);
    let items = [
        NewItem::new(LESSER, 1),
        with_mana(LESSER, 50),
        with_mana(HELM, 400),
    ];
    let ids = test.fill(&items).await;
    let mut ari = test.play().await;
    let before = test.has().await;
    let used = tell(&mut ari, use_on(ids[0], ids[2])).await;
    assert_eq!(used, [Told::Used(WeenieError::ActionCancelled)]);
    assert_eq!(test.has().await, before);
    assert_eq!(mana_of(&mut ari, ids[2]).await, 400);

    let used = tell(&mut ari, use_on(ids[1], ids[2])).await;
    assert!(used.contains(&Told::Gone(ids[1])), "{used:?}");
    assert_eq!(mana_of(&mut ari, ids[2]).await, 450);
}
