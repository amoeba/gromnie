//! Integration tests for items whose spells use up their mana while someone wears them. The
//! texts, the times and the sound are from retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, EquipMask, GameAction, PropertyInt, S2CMessage};
use asheron_rs::messages::s2c::{CommunicationTextboxString, EffectsSoundEvent};
use common::examining::{examine, mana_of, query, share};
use common::items::*;
use common::trading::{accept, offer, open};
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;

fn helm(mana: u32) -> NewItem {
    let values = Values {
        mana: Some(mana),
        ..Values::default()
    };
    special(HELM, values)
}

fn take_off(test: &Test, item: u32) -> Vec<u8> {
    let into_pack = [item, test.ari, 0];
    action(GameAction::InventoryPutItemInContainer, &into_pack)
}

#[tokio::test]
async fn items_use_mana_while_they_are_worn() {
    let test = with_focus().await;
    // Everything is a multiple of 5 seconds, so the trinket needs 25 for a point, not 20.4.
    for (class, slots, max, every) in [
        (HELM, EquipMask::HEAD, 1000, 30),
        (TRINKET, TRINKET_SLOT, 6000, 25),
    ] {
        let item = test.fill(&[NewItem::new(class, 1)]).await[0];
        let mut ari = test.play().await;
        test.server.wait(100);
        assert_eq!(mana_of(&mut ari, item).await, max, "in the pack");
        ari.send(wear(item, slots)).await;
        assert_eq!(mana_of(&mut ari, item).await, max - 1);
        test.server.wait(every - 1);
        assert_eq!(mana_of(&mut ari, item).await, max - 1);
        test.server.wait(1);
        assert_eq!(mana_of(&mut ari, item).await, max - 2);
        test.server.wait(2 * every + 3);
        assert_eq!(mana_of(&mut ari, item).await, max - 4);

        ari.send(take_off(&test, item)).await;
        let mana = |left| Some(Arc::from(format!("mana={left}")));
        assert_eq!(own_values(&test).await, mana(max - 4));
        test.server.wait(100);
        assert_eq!(mana_of(&mut ari, item).await, max - 4);
        ari.log_off().await;
    }
}

/// What makes Ari's only item different.
async fn own_values(test: &Test) -> Option<Arc<str>> {
    let items = test.server.store.list_items(test.ari).await.unwrap();
    assert_eq!(items.len(), 1);
    items[0].own.clone()
}

#[tokio::test]
async fn items_use_no_mana_while_their_owner_is_away() {
    let test = Test::new().await;
    let helm = test.fill(&[helm(500)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    test.server.wait(65);
    ari.log_off().await;
    test.server.wait(3600);
    let mut ari = test.play().await;
    assert_eq!(mana_of(&mut ari, helm).await, 497);
    test.server.wait(40);
    assert_eq!(mana_of(&mut ari, helm).await, 496);
}

/// Texts about mana and sounds, in the order that they came.
fn heard(received: &[Received]) -> Vec<String> {
    let mut heard = Vec::new();
    for (opcode, payload) in received {
        if *opcode == S2CMessage::CommunicationTextboxString as u32 {
            let text: CommunicationTextboxString = read(payload);
            assert_eq!(text.type_, ChatFragmentType::Magic);
            heard.push(text.text);
        } else if *opcode == S2CMessage::EffectsSoundEvent as u32 {
            let sound: EffectsSoundEvent = read(payload);
            heard.push(format!("{:?}", sound.sound_type));
        }
    }
    heard
}

#[tokio::test]
async fn players_hear_when_mana_is_low_and_gone() {
    let test = Test::new().await;
    let helm = test.fill(&[helm(7)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    // Two of the 6 points are used first.
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(60)));
    let received = ari.wake().await;
    assert_eq!(heard(&received), ["Your Pathwarden Helm is low on Mana."]);
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(120)));
    let armor = async |ari: &mut Player| {
        let seen = examine(ari, helm).await;
        seen.ints[&(PropertyInt::ArmorLevel as u32)]
    };
    assert_eq!(armor(&mut ari).await, 170);
    test.server.wait(118);
    ari.send(query(helm)).await;
    let received = ari.wake().await;
    let out = ["Your Pathwarden Helm is out of Mana.", "ItemManaDepleted"];
    assert_eq!(heard(&received), out);
    assert_eq!(share(&received), [(helm, 0.0)]);
    assert_eq!(ari.conn.wakes_in(), None);
    assert_eq!(armor(&mut ari).await, 120);
    assert_eq!(mana_of(&mut ari, helm).await, 0);
    drop(ari);
    let mut ari = test.play().await;
    assert_eq!(armor(&mut ari).await, 120);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Clients ask about what the player selected, and show the answer as a bar.
#[tokio::test]
async fn clients_hear_again_how_much_mana_is_left() {
    let test = Test::new().await;
    let items = test.fill(&[helm(501), helm(500)]).await;
    let (worn, other) = (items[0], items[1]);
    let mut ari = test.play().await;
    ari.send(wear(worn, EquipMask::HEAD)).await;
    assert_eq!(share(&ari.send(query(worn)).await), [(worn, 0.5)]);
    for _ in 0..5 {
        assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(5)));
        assert_eq!(share(&ari.wake().await), [(worn, 0.5)]);
    }
    assert_eq!(share(&ari.wake().await), [(worn, 0.499)]);

    let is_quiet = |ari: &Player| ari.conn.wakes_in() > Some(Duration::from_secs(5));
    assert_eq!(share(&ari.send(query(other)).await), [(other, 0.5)]);
    assert!(is_quiet(&ari), "nothing changes");
    ari.send(query(worn)).await;
    assert!(!is_quiet(&ari));
    assert_eq!(ari.send(query(0)).await, []);
    assert!(is_quiet(&ari));

    ari.send(query(worn)).await;
    ari.send(take_off(&test, worn)).await;
    assert_eq!(share(&ari.wake().await), []);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Ari, whose Focus is enough for the trinket's Arcane Lore.
async fn with_focus() -> Test {
    let test = Test::new().await;
    test.learn_lore().await;
    test
}

/// It has less mana by the time that both agree, but it's still what was offered.
#[tokio::test]
async fn a_worn_item_can_be_traded_while_it_uses_mana() {
    let test = with_focus().await;
    let bo = test.server.add("bob", "Bo").await;
    let trinket = test.fill(&[NewItem::new(TRINKET, 1)]).await[0];
    let mut ari = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    test.server.wait(30);
    let started = tell(&mut ari, open(bo)).await;
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    ari.send(offer(trinket)).await;
    bob.pushed();
    assert_eq!(mana_of(&mut bob, trinket).await, 5998);
    test.server.wait(50);
    assert_eq!(mana_of(&mut bob, trinket).await, 5996);
    ari.send(accept(*stamp, &[trinket], &[])).await;
    bob.send(accept(*stamp, &[], &[trinket])).await;
    assert_eq!(test.has().await, []);
    let items = test.server.store.list_items(bo).await.unwrap();
    assert_eq!(items[0].own, Some("mana=5996".into()));
}

/// Arcane Lore only matters when someone puts an item on.
#[tokio::test]
async fn items_go_on_working_with_less_arcane_lore() {
    let test = with_focus().await;
    let trinket = test.fill(&[NewItem::new(TRINKET, 1)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(trinket, TRINKET_SLOT)).await;
    ari.log_off().await;
    let store = &test.server.store;
    store
        .save_stats(test.ari, &CharacterStats::new())
        .await
        .unwrap();
    let mut ari = test.play().await;
    ari.send(query(trinket)).await;
    assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(5)));
}

/// The player can have selected it before its spells work.
#[tokio::test]
async fn clients_hear_of_the_mana_of_what_was_just_put_on() {
    let test = Test::new().await;
    let helm = test.fill(&[helm(500)]).await[0];
    let mut ari = test.play().await;
    assert_eq!(share(&ari.send(query(helm)).await), [(helm, 0.5)]);
    assert_eq!(ari.conn.wakes_in(), None);
    for _ in 0..2 {
        test.server.wait(60);
        ari.send(wear(helm, EquipMask::HEAD)).await;
        assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(5)));
        assert_eq!(share(&ari.wake().await).len(), 1);
        ari.send(take_off(&test, helm)).await;
        ari.wake().await;
        assert_eq!(ari.conn.wakes_in(), None);
    }
}

#[tokio::test]
async fn clients_hear_nothing_of_mana_after_logging_off() {
    let test = Test::new().await;
    let helm = test.fill(&[helm(500)]).await[0];
    let mut ari = test.play().await;
    ari.send(wear(helm, EquipMask::HEAD)).await;
    ari.send(query(helm)).await;
    ari.start_log_off().await;
    test.server.wait(5);
    assert_eq!(share(&ari.woken().await), []);
}

/// Ari comes back with this on after the server started again, and its spells can't be read.
async fn come_back_without_spells(test: &mut Test, item: u32, slots: EquipMask) -> Player {
    let mut ari = test.play().await;
    ari.send(wear(item, slots)).await;
    ari.log_off().await;
    test.server.restart();
    test.store.failing_spells.store(true, Ordering::Relaxed);
    test.play().await
}

/// It uses as much mana as if they had worked all the time.
#[tokio::test]
async fn items_work_later_if_their_spells_cannot_be_read_at_login() {
    let mut test = Test::new().await;
    let helm = test.fill(&[helm(500)]).await[0];
    let mut ari = come_back_without_spells(&mut test, helm, EquipMask::HEAD).await;
    let armor = async |ari: &mut Player| {
        let seen = examine(ari, helm).await;
        seen.ints[&(PropertyInt::ArmorLevel as u32)]
    };
    assert_eq!(armor(&mut ari).await, 120);
    for _ in 0..13 {
        assert_eq!(ari.conn.wakes_in(), Some(Duration::from_secs(5)));
        assert_eq!(heard(&ari.wake().await), [""; 0]);
    }
    assert_eq!(mana_of(&mut ari, helm).await, 497);
    test.store.failing_spells.store(false, Ordering::Relaxed);
    assert_eq!(heard(&ari.wake().await), [""; 0]);
    assert_eq!(armor(&mut ari).await, 170);
    assert_eq!(mana_of(&mut ari, helm).await, 497);
    test.server.wait(20);
    assert_eq!(mana_of(&mut ari, helm).await, 496);
    ari.send(take_off(&test, helm)).await;
    assert_eq!(own_values(&test).await, Some("mana=496".into()));
    assert_eq!(armor(&mut ari).await, 120);
    assert_eq!(ari.conn.wakes_in(), None);
}

/// Another player has it by then, who doesn't wear it.
#[tokio::test]
async fn items_that_were_traded_do_not_work_later() {
    let mut test = with_focus().await;
    let bo = test.server.add("bob", "Bo").await;
    let trinket = test.fill(&[NewItem::new(TRINKET, 1)]).await[0];
    let mut ari = come_back_without_spells(&mut test, trinket, TRINKET_SLOT).await;
    let mut bob = test.server.enter("bob", bo).await;
    let started = tell(&mut ari, open(bo)).await;
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    ari.send(offer(trinket)).await;
    // Nobody can agree right after the offer changed.
    test.server.wait(4);
    ari.send(accept(*stamp, &[trinket], &[])).await;
    bob.send(accept(*stamp, &[], &[trinket])).await;
    assert_eq!(test.has().await, []);
    test.store.failing_spells.store(false, Ordering::Relaxed);
    ari.wake().await;
    for player in [&mut ari, &mut bob] {
        player.send(query(trinket)).await;
        assert_eq!(player.conn.wakes_in(), None, "nothing uses mana");
    }
}

/// Without mana, there's nothing to wait for.
#[tokio::test]
async fn items_that_ran_out_meanwhile_do_not_work_later() {
    let mut test = Test::new().await;
    let helm = test.fill(&[helm(2)]).await[0];
    let mut ari = come_back_without_spells(&mut test, helm, EquipMask::HEAD).await;
    test.server.wait(60);
    test.store.failing_spells.store(false, Ordering::Relaxed);
    ari.wake().await;
    assert_eq!(mana_of(&mut ari, helm).await, 0);
    assert_eq!(ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn items_do_not_work_later_for_someone_who_logs_off() {
    let mut test = Test::new().await;
    let helm = test.fill(&[helm(500)]).await[0];
    let mut ari = come_back_without_spells(&mut test, helm, EquipMask::HEAD).await;
    ari.log_off().await;
    assert_eq!(ari.conn.wakes_in(), None);
}
