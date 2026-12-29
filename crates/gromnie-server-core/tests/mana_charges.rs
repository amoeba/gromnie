//! Integration tests for filling up the mana of items with a Great Mana Charge. The texts and
//! how the mana is shared are from retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::time::Duration;

use asheron_rs::enums::{
    EquipMask, GameAction, GameEvent, PropertyFloat, PropertyInt, PropertyString, WeenieError,
};
use asheron_rs::gameevents::CommunicationTransientString;
use common::allegiance::events;
use common::examining::{examine, mana_of, query, share};
use common::items::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;

const CHARGE: u32 = 4616;
const GAUNTLETS: u32 = 33606;
const MINOR_MANA_STONE: u32 = 27331;
const LESSER_MANA_STONE: u32 = 2434;
const DONE: Told = Told::Used(WeenieError::None);

fn use_on(charge: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[charge, target])
}

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

/// Ari with a Great Mana Charge, and with armor that has this much mana.
async fn ari(items: &[(u32, u32)]) -> (Test, Player, u32, Vec<u32>) {
    let test = Test::new().await;
    let armor = items.iter().map(|(class, mana)| {
        let values = Values {
            mana: Some(*mana),
            ..Values::default()
        };
        special(*class, values)
    });
    let mut all = vec![NewItem::new(CHARGE, 1)];
    all.extend(armor);
    let mut ids = test.fill(&all).await;
    let charge = ids.remove(0);
    let player = test.play().await;
    (test, player, charge, ids)
}

/// What the player is told when it worked.
fn filled(charge: u32, gives: &str, burden: i32) -> Vec<Told> {
    vec![
        text(gives),
        Told::Burden(burden),
        text("The Mana Stone is destroyed."),
        DONE,
        Told::Gone(charge),
    ]
}

#[tokio::test]
async fn a_charge_fills_what_the_player_wears() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 301), (GAUNTLETS, 201)]).await;
    let [helm, gauntlets] = armor[..] else {
        panic!("{armor:?}");
    };
    for (item, slot) in [(helm, EquipMask::HEAD), (gauntlets, EquipMask::HANDS)] {
        ari.send(wear(item, slot)).await;
    }
    let used = tell(&mut ari, use_on(charge, test.ari)).await;
    let gives = "The Mana Stone gives 1,000 points of mana to the following items: \
                 Pathwarden Helm, Pathwarden Gauntlets\nYou need 500 more mana to fully charge \
                 your items.";
    assert_eq!(used, filled(charge, gives, 1500));
    // One is full before the next one gets any.
    assert_eq!(mana_of(&mut ari, helm).await, 1000);
    assert_eq!(mana_of(&mut ari, gauntlets).await, 500);
}

#[tokio::test]
async fn what_is_left_of_a_charge_is_lost() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 901), (GAUNTLETS, 1)]).await;
    ari.send(wear(armor[0], EquipMask::HEAD)).await;
    let used = tell(&mut ari, use_on(charge, test.ari)).await;
    let gives = "The Mana Stone gives 1,000 points of mana to the following items: \
                 Pathwarden Helm\nYour items are fully charged.";
    assert_eq!(used, filled(charge, gives, 1500));
    assert_eq!(mana_of(&mut ari, armor[0]).await, 1000);
    assert_eq!(mana_of(&mut ari, armor[1]).await, 1, "it isn't worn");
}

#[tokio::test]
async fn a_charge_fills_a_single_item() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 5)]).await;
    let helm = armor[0];
    let used = tell(&mut ari, use_on(charge, helm)).await;
    let gives = "The Mana Stone gives 1,000 points of mana to the Pathwarden Helm.";
    assert_eq!(used, filled(charge, gives, 600));
    assert_eq!(mana_of(&mut ari, helm).await, 1000);
    assert_eq!(test.has().await, [(helm, 1, 0)]);
}

#[tokio::test]
async fn a_charge_is_not_used_up_for_nothing() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 1000), (GAUNTLETS, 0)]).await;
    let dagger = test.give(DAGGER, 1).await;
    for (target, says) in [
        (test.ari, "No wielded items require mana."),
        (armor[0], "The Pathwarden Helm is already full of mana."),
        (dagger, "You can't use a Mana Stone on that!"),
        (charge, "You can't use a Mana Stone on that!"),
    ] {
        let used = tell(&mut ari, use_on(charge, target)).await;
        assert_eq!(used, [text(says), DONE]);
    }
    assert_eq!(tell(&mut ari, use_on(charge, 0x8123_4567)).await, [DONE]);
    assert_eq!(test.has().await.len(), 4);
}

/// The texts are from the captures, where the player didn't clap either.
#[tokio::test]
async fn an_empty_stone_finds_no_mana() {
    let (test, mut ari, charge, armor) = ari(&[(GAUNTLETS, 0)]).await;
    let dagger = test.give(DAGGER, 1).await;
    for class in [MINOR_MANA_STONE, LESSER_MANA_STONE] {
        let stone = test.give(class, 1).await;
        let before = test.has().await;
        for (target, says) in [
            (dagger, "You can't use a Mana Stone on that!"),
            (charge, "You can't use a Mana Stone on that!"),
            (stone, "You can't use a Mana Stone on that!"),
            (test.ari, "That item has no Mana to drain."),
            (armor[0], "That item has no Mana to drain."),
        ] {
            let received = ari.send(use_on(stone, target)).await;
            assert_eq!(received.len(), 2, "there's no clap");
            assert_eq!(told(&received), [text(says), DONE]);
        }
        let nobody = tell(&mut ari, use_on(stone, 0x8123_4567)).await;
        assert_eq!(nobody, [DONE]);
        assert_eq!(test.has().await, before);
    }
}

/// Retail drained the item and destroyed it. That isn't here yet, so the player reads what they
/// do about any two items that don't go together.
#[tokio::test]
async fn an_empty_stone_does_not_drain_an_item_yet() {
    let (test, mut ari, _, armor) = ari(&[(HELM, 5)]).await;
    let stone = test.give(MINOR_MANA_STONE, 1).await;
    let before = test.has().await;
    ari.send(use_on(stone, armor[0])).await;
    let received = ari.wake().await;
    let texts = events(&received, GameEvent::CommunicationTransientString as u32);
    let reads: CommunicationTransientString = read(&texts[0]);
    let cannot = "You cannot use Minor Mana Stone on Pathwarden Helm.";
    assert_eq!(reads.message, cannot);
    let done = events(&received, GameEvent::ItemUseDone as u32);
    assert_eq!(done.len(), 1);
    assert_eq!(test.has().await, before);
    assert_eq!(mana_of(&mut ari, armor[0]).await, 5);
}

/// Clients wait until they hear that it's done. No capture shows what retail said about a pea.
#[tokio::test]
async fn using_a_stone_or_a_pea_by_itself_does_nothing() {
    const LEAD_PEA: u32 = 8329;
    let (test, mut ari, ..) = ari(&[]).await;
    for class in [MINOR_MANA_STONE, LEAD_PEA] {
        let item = test.give(class, 1).await;
        let using = action(GameAction::InventoryUseEvent, &[item]);
        assert_eq!(tell(&mut ari, using).await, [DONE]);
    }
    assert_eq!(test.has().await.len(), 3);
}

#[tokio::test]
async fn empty_stones_wait_for_trades_and_crafts() {
    let (test, mut ari, ..) = ari(&[]).await;
    let stone = test.give(MINOR_MANA_STONE, 1).await;
    let dagger = test.give(DAGGER, 1).await;
    let (flour, water) = (test.give(FLOUR, 1).await, test.give(WATER, 1).await);
    ari.send(use_on(flour, water)).await;
    let busy = [Told::Mistake(WeenieError::YoureTooBusy), DONE];
    assert_eq!(tell(&mut ari, use_on(stone, test.ari)).await, busy);
    ari.wake().await;

    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.pushed();
    let told = tell(&mut ari, open(bo)).await;
    assert!(matches!(told[..], [.., Told::TradeStarts(..)]), "{told:?}");
    let traded = [Told::Used(WeenieError::TradeItemBeingTraded)];
    ari.send(offer(dagger)).await;
    assert_eq!(tell(&mut ari, use_on(stone, dagger)).await, traded);
    ari.send(offer(stone)).await;
    assert_eq!(tell(&mut ari, use_on(stone, test.ari)).await, traded);
}

/// The spells of what still had some go on, and use what's there now.
#[tokio::test]
async fn filled_items_go_on_using_mana() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 7)]).await;
    let helm = armor[0];
    ari.send(wear(helm, EquipMask::HEAD)).await;
    test.server.wait(75);
    ari.send(use_on(charge, test.ari)).await;
    assert_eq!(mana_of(&mut ari, helm).await, 1000);
    test.server.wait(15);
    assert_eq!(mana_of(&mut ari, helm).await, 999);
    // The player hears of it again two minutes before it's gone.
    let news = Duration::from_secs(30 * (999 - 4));
    assert_eq!(ari.conn.wakes_in(), Some(news));
    ari.log_off().await;
    let mut ari = test.play().await;
    test.server.wait(30);
    assert!(mana_of(&mut ari, helm).await < 999);
}

/// The client shows that as a bar, and doesn't ask again by itself.
#[tokio::test]
async fn clients_hear_how_much_mana_the_selected_item_has_now() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 500), (GAUNTLETS, 0)]).await;
    let [helm, gauntlets] = armor[..] else {
        panic!("{armor:?}");
    };
    ari.send(wear(gauntlets, EquipMask::HANDS)).await;
    ari.send(query(gauntlets)).await;
    let received = ari.send(use_on(charge, test.ari)).await;
    assert_eq!(share(&received), [(gauntlets, 1.0)]);

    let charge = test.give(CHARGE, 1).await;
    ari.send(query(gauntlets)).await;
    assert_eq!(share(&ari.send(use_on(charge, helm)).await), []);
}

/// If it had none left, the player has to put it on again.
#[tokio::test]
async fn spells_that_ended_do_not_begin_again_by_themselves() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 2)]).await;
    let helm = armor[0];
    ari.send(wear(helm, EquipMask::HEAD)).await;
    ari.wake().await;
    ari.send(use_on(charge, test.ari)).await;
    let level = async |ari: &mut Player| {
        let seen = examine(ari, helm).await;
        seen.ints[&(PropertyInt::ArmorLevel as u32)]
    };
    for _ in 0..2 {
        test.server.wait(100);
        assert_eq!(mana_of(&mut ari, helm).await, 1000);
        assert_eq!(level(&mut ari).await, 120);
        ari.log_off().await;
        ari = test.play().await;
    }
    ari.send(put(helm, test.ari, 0)).await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    assert_eq!(mana_of(&mut ari, helm).await, 999);
    assert_eq!(level(&mut ari).await, 170);
}

/// Otherwise the other player wouldn't get what they agreed to.
#[tokio::test]
async fn offered_items_are_not_filled() {
    let (test, mut ari, charge, armor) = ari(&[(TRINKET, 5)]).await;
    let trinket = armor[0];
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.pushed();
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    let told = tell(&mut ari, open(bo)).await;
    assert!(matches!(told[..], [.., Told::TradeStarts(..)]), "{told:?}");
    ari.send(offer(trinket)).await;
    let traded = [Told::Used(WeenieError::TradeItemBeingTraded)];
    assert_eq!(tell(&mut ari, use_on(charge, trinket)).await, traded);
    let nothing = [text("No wielded items require mana."), DONE];
    assert_eq!(tell(&mut ari, use_on(charge, test.ari)).await, nothing);
    ari.send(offer(charge)).await;
    assert_eq!(tell(&mut ari, use_on(charge, test.ari)).await, traded);
    assert_eq!(test.has().await.len(), 2);
}

#[tokio::test]
async fn busy_players_cannot_use_a_charge() {
    let (test, mut ari, charge, armor) = ari(&[(HELM, 5)]).await;
    let (flour, water) = (test.give(FLOUR, 1).await, test.give(WATER, 1).await);
    ari.send(use_on(flour, water)).await;
    let busy = [Told::Mistake(WeenieError::YoureTooBusy), DONE];
    assert_eq!(tell(&mut ari, use_on(charge, armor[0])).await, busy);
    assert_eq!(mana_of(&mut ari, armor[0]).await, 5);
}

#[tokio::test]
async fn examining_a_charge_shows_its_mana() {
    let (_test, mut ari, charge, _) = ari(&[]).await;
    let seen = examine(&mut ari, charge).await;
    let ints = [
        (PropertyInt::EncumbranceVal, 50),
        (PropertyInt::Value, 5500),
        (PropertyInt::ItemCurMana, 1000),
    ];
    assert_eq!(seen.ints, ints.map(|(key, it)| (key as u32, it)).into());
    let floats = [
        (PropertyFloat::ItemEfficiency, 1.0),
        (PropertyFloat::ManaStoneDestroyChance, 1.0),
    ];
    assert_eq!(seen.floats, floats.map(|(key, it)| (key as u32, it)).into());
    let how = "Use on a magic item to give the stone's stored Mana to that item.";
    assert_eq!(
        seen.strings,
        [(PropertyString::Use as u32, how.into())].into()
    );
}
