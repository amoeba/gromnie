//! Integration tests for guests of a house, opening it to everyone, and booting. What
//! isn't said to be ACE's is from the retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{ChatFragmentType, GameAction, GameEvent, WeenieError};
use common::allegiance::{events, texts, word, words};
use common::houses::*;
use common::*;
use gromnie_server_core::ownership::Access;
use gromnie_server_core::store::Store;

const ADD: u32 = GameAction::HouseAddPermanentGuest as u32;
const REMOVE: u32 = GameAction::HouseRemovePermanentGuest as u32;
const REMOVE_ALL: u32 = GameAction::HouseRemoveAllPermanentGuests as u32;
const SET_OPEN: u32 = GameAction::HouseSetOpenHouseStatus as u32;
const BOOT: u32 = GameAction::HouseBootSpecificHouseGuest as u32;
const BOOT_ALL: u32 = GameAction::HouseBootEveryone as u32;
const LIST: u32 = GameAction::HouseRequestFullGuestList as u32;
const GUESTS: u32 = GameEvent::HouseUpdateHAR as u32;
const TEXT: u32 = 0xF7E0;

/// In the yard of the cottage, which only its owner and guests can be in.
const YARD: (u32, [f32; 3]) = (0xB2B3_001F, [86.0, 150.0, 116.0]);
const WELCOME: &str =
    "Ari has added you to their home's guest list.  You now have access to their home.";
const BOOTED: &str = "You have been booted out of Ari's house!";

/// The barrier's rules, without their number and the house's ID.
fn rules(received: &[Received]) -> Vec<Vec<u8>> {
    let rules = all(received, RESTRICTIONS).into_iter();
    rules.map(|it| it[5..].to_vec()).collect()
}

/// Retail's bytes for a house that's open or not, and its guests.
fn retail_rules(is_open: bool, guests: &[u32]) -> Vec<u8> {
    let count = 3 << 24 | guests.len() as u32;
    let guests = guests.iter().flat_map(|id| [*id, 0]);
    let start = [0x1000_0002, u32::from(is_open), 0, count];
    words(&start.into_iter().chain(guests).collect::<Vec<_>>())
}

/// Who the retail client lets in with these rules (`RestrictionDB`). It has 89 buckets for
/// characters, and drops one whose bucket is lower than that of the one before.
fn let_in(rules: &[u8]) -> Vec<u32> {
    let count = word(rules, 12);
    assert_eq!(count >> 24, 3, "the index of 89 in the client's list");
    let mut before = 0;
    let ids = (0..count as usize & 0xFF_FFFF).map(|i| word(rules, 16 + i * 8));
    let mut known: Vec<u32> = ids
        .filter(|id| {
            let in_order = id % 89 >= before;
            before = id % 89;
            in_order
        })
        .collect();
    known.sort_unstable();
    known
}

async fn walk_in(visitor: &mut Visitor, settlement: &Settlement) -> Vec<Received> {
    visitor.pushed();
    let mut received = visitor.walk(settlement, YARD.0, YARD.1).await;
    received.extend(visitor.pushed());
    received
}

#[tokio::test]
async fn guests_can_go_in_until_they_are_removed() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [BOOTED]);

    ari.pushed();
    let received = ari.act_on(ADD, "bo").await;
    assert_eq!(texts(&received), ["Bo has been added to your guest list."]);
    assert_eq!(rules(&received), [retail_rules(false, &[bo.id])]);
    assert_eq!(all(&received, OWNER).len(), 0, "it's the same owner");
    assert_eq!(all(&received, NAME).len(), 0);
    let received = bo.pushed();
    assert_eq!(texts(&received), [WELCOME]);
    let tell = words(&[ChatFragmentType::Tell as u32]);
    assert!(all(&received, TEXT)[0].ends_with(&tell));
    assert_eq!(rules(&received).len(), 1);
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);

    // It's still so after a restart.
    let settlement = settlement.restarted();
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    let (mut bo, _) = settlement.enter("Bo", bo.id).await;
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);

    // The texts and their order are ACE's.
    ari.pushed();
    let received = ari.act_on(REMOVE, "BO").await;
    let removed = [
        "Bo removed from your guest list.",
        "Booted Bo from your house.",
    ];
    assert_eq!(texts(&received), removed);
    assert_eq!(rules(&received), [retail_rules(false, &[])]);
    let received = bo.pushed();
    let removed = "Ari has removed you from their house guest list.";
    let mut told = texts(&received);
    told.sort_unstable();
    assert_eq!(told, [removed, BOOTED]);
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [BOOTED]);
}

/// As the client decides itself who can go in, it has to know all of them. It learned
/// about only some if they weren't in the order of its buckets.
#[tokio::test]
async fn the_client_lets_in_every_guest_and_all_characters_of_the_owner() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    ari.player.log_off().await;
    // Each is known from the first time that they're in the world.
    let mut allowed = Vec::new();
    for name in ["Alt", "Alto", "Alton"] {
        let id = settlement.add("Ari", name, 1, ROAD).await;
        let (mut alt, _) = settlement.enter("Ari", id).await;
        alt.player.log_off().await;
        allowed.push(id);
    }
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    let mut last = Vec::new();
    for name in ["Bo", "Cy", "Di", "Ed", "Flo", "Gus"] {
        allowed.push(settlement.add(name, name, 1, ROAD).await);
        settlement.server.wait(1);
        last = rules(&ari.act_on(ADD, name).await);
    }
    allowed.sort_unstable();
    assert_eq!(let_in(&last[0]), allowed);

    let bo = settlement.store.owned_houses().await.unwrap()[0]
        .access
        .guests
        .iter()
        .find_map(|(id, name)| (name == "Bo").then_some(*id))
        .unwrap();
    let (_, received) = settlement.enter("Bo", bo).await;
    let mut objects = all(&received, CREATE_OBJECT).into_iter();
    let object = objects.find(|it| word(it, 0) == HOUSE).unwrap();
    let version = 0x1000_0002_u32.to_le_bytes();
    let start = object.windows(4).position(|it| it == version).unwrap();
    assert_eq!(let_in(&object[start..]), allowed);
}

/// The refusals are ACE's, apart from the one for someone who isn't a guest.
#[tokio::test]
async fn only_other_players_can_be_guests_and_only_once() {
    let settlement = Settlement::new();
    settlement.add("Ari", "Alt", 1, ROAD).await;
    let mut ari = settlement.owner("Ari").await;
    settlement.add("Bo", "Bo", 1, ROAD).await;
    ari.act_on(ADD, "Bo").await;
    ari.pushed();
    let too_long = "x".repeat(100);
    for (action, name, text) in [
        (ADD, "Bo", "Bo is already on your guest list."),
        (ADD, "Alt", "Alt is already on your guest list."),
        (ADD, "Ari", "You already have access to your house."),
        (ADD, "Nobody", "Nobody not found"),
        (REMOVE, "Nobody", "Nobody is not on your guest list."),
        (REMOVE, "Ari", "You have permanent access to your house."),
        (BOOT, "Bo", "Bo is not online."),
    ] {
        settlement.server.wait(1);
        let received = ari.act_on(action, name).await;
        assert_eq!(texts(&received), [text]);
        assert_eq!(rules(&received).len(), 0, "{text}");
    }
    settlement.server.wait(1);
    assert_eq!(rules(&ari.act_on(ADD, &too_long).await).len(), 0);
    let houses = settlement.store.owned_houses().await.unwrap();
    assert_eq!(houses[0].access.guests.len(), 1);
}

#[tokio::test]
async fn an_open_house_lets_everyone_in_until_it_is_closed() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let mut cy = settlement.visitor("Cy", ROAD).await;
    ari.act_on(ADD, "Cy").await;
    ari.pushed();
    let closed = ["Your house is already closed to the public."];
    assert_eq!(texts(&ari.act(SET_OPEN, &[0]).await), closed);
    settlement.server.wait(1);
    let received = ari.act(SET_OPEN, &[1]).await;
    let open = ["Your house is now open to the public."];
    assert_eq!(texts(&received), open);
    assert_eq!(rules(&received), [retail_rules(true, &[cy.id])]);
    settlement.server.wait(1);
    let open = ["You already have an open house."];
    assert_eq!(texts(&ari.act(SET_OPEN, &[1]).await), open);
    for visitor in [&mut bo, &mut cy] {
        assert_eq!(texts(&walk_in(visitor, &settlement).await), [""; 0]);
    }

    // As in ACE, everyone but the guests has to leave.
    ari.pushed();
    let received = ari.act(SET_OPEN, &[0]).await;
    let closed = [
        "Your house is now closed to the public.",
        "Booted Bo from your house.",
    ];
    assert_eq!(texts(&received), closed);
    assert_eq!(rules(&received), [retail_rules(false, &[cy.id])]);
    assert_eq!(texts(&bo.pushed()), [BOOTED]);
    assert_eq!(texts(&cy.pushed()), [""; 0]);
    settlement.server.wait(1);
    let received = ari.act_on(BOOT, "Cy").await;
    assert_eq!(texts(&received), ["Booted Cy from your house."]);
}

/// Like the owner in Frostfell's captures, who booted the same guest twice.
#[tokio::test]
async fn booted_guests_can_come_back() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.act_on(ADD, "Bo").await;
    // ACE's texts, as nobody is there yet.
    settlement.server.wait(1);
    let received = ari.act_on(BOOT, "Bo").await;
    assert_eq!(texts(&received), ["Bo is not on your property."]);
    settlement.server.wait(1);
    let received = ari.act(BOOT_ALL, &[]).await;
    assert_eq!(texts(&received), ["There is no one else on your property."]);

    for (action, name) in [(BOOT, Some("bo")), (BOOT_ALL, None)] {
        assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);
        ari.pushed();
        let received = match name {
            Some(name) => ari.act_on(action, name).await,
            None => ari.act(action, &[]).await,
        };
        assert_eq!(texts(&received), ["Booted Bo from your house."]);
        assert_eq!(rules(&received).len(), 0, "they're still a guest");
        let received = bo.pushed();
        assert_eq!(texts(&received), [BOOTED]);
        assert_eq!(all(&received, POSITION).len(), 1);
    }

    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);
    ari.pushed();
    let received = ari.act(REMOVE_ALL, &[]).await;
    let removed = [
        "Booted Bo from your house.",
        "You have removed all the guests from your house.",
    ];
    assert_eq!(texts(&received), removed);
    assert_eq!(rules(&received), [retail_rules(false, &[])]);
    settlement.server.wait(1);
    let received = ari.act(REMOVE_ALL, &[]).await;
    assert_eq!(texts(&received), ["Your house guest list is empty."], "ACE");
}

#[tokio::test]
async fn owners_see_their_guests() {
    let settlement = Settlement::new();
    let alt = settlement.add("Ari", "Alt", 1, ROAD).await;
    let mut ari = settlement.owner("Ari").await;
    let bo = settlement.add("Bo", "Thudd", 1, ROAD).await;
    ari.act_on(ADD, "Thudd").await;
    settlement.server.wait(1);
    let received = ari.act(LIST, &[]).await;
    let start = [0x1000_0002, 0, 0, 128 << 16 | 1, bo, 0];
    let mut expected = words(&start);
    expected.extend(b"\x05\0Thudd\0");
    expected.extend(words(&[1, alt]));
    assert_eq!(events(&received, GUESTS), [expected]);
}

#[tokio::test]
async fn only_the_owner_decides_about_guests() {
    let settlement = Settlement::new();
    let alt = settlement.add("Ari", "Alt", 1, ROAD).await;
    let ari = settlement.owner("Ari").await;
    drop(ari);
    let (mut alt, _) = settlement.enter("Ari", alt).await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    for (visitor, error) in [
        (&mut alt, WeenieError::OnlyHouseOwnerCanUseCommand as u32),
        (&mut bo, WeenieError::YouMustOwnHouseToUseCommand as u32),
    ] {
        for action in [ADD, REMOVE, BOOT] {
            settlement.server.wait(1);
            let received = visitor.act_on(action, "Bo").await;
            assert_eq!(errors(&received), [error]);
        }
        for (action, data) in [
            (REMOVE_ALL, &[][..]),
            (SET_OPEN, &[1][..]),
            (BOOT_ALL, &[]),
            (LIST, &[]),
        ] {
            settlement.server.wait(1);
            let received = visitor.act(action, data).await;
            assert_eq!(errors(&received), [error]);
        }
    }
    let houses = settlement.store.owned_houses().await.unwrap();
    assert_eq!(houses[0].access, Default::default());
}

/// The answer of the database is lost, but the change was stored.
#[tokio::test]
async fn a_lost_answer_does_not_leave_a_guest_outside() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let lost = &settlement.store.lost_houses;
    lost.store(true, Ordering::Relaxed);
    ari.act_on(ADD, "Bo").await;
    lost.store(false, Ordering::Relaxed);
    settlement.server.wait(1);
    ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);
}

/// As in ACE. They can come back, as everyone can.
#[tokio::test]
async fn removed_guests_also_leave_an_open_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.act_on(ADD, "Bo").await;
    ari.act(SET_OPEN, &[1]).await;
    walk_in(&mut bo, &settlement).await;
    ari.pushed();
    let received = ari.act_on(REMOVE, "Bo").await;
    assert_eq!(texts(&received)[1..], ["Booted Bo from your house."]);
    assert_eq!(all(&bo.pushed(), POSITION).len(), 1);
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [""; 0]);
}

/// ACE's limit
#[tokio::test]
async fn a_house_has_up_to_128_guests() {
    let settlement = Settlement::new();
    let ari = settlement.owner("Ari").await;
    settlement.add("Bo", "Bo", 1, ROAD).await;
    settlement.add("Cy", "Cy", 1, ROAD).await;
    let before = Access::default();
    let mut access = before.clone();
    let others = (1..=127).map(|id| (id, format!("Guest {id}")));
    access.guests.extend(others);
    let set = settlement
        .store
        .set_house_access(NUMBER, ari.id, &before, &access);
    assert!(set.await.unwrap());
    let settlement = settlement.restarted();
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    ari.pushed();
    let received = ari.act_on(ADD, "Bo").await;
    assert_eq!(texts(&received), ["Bo has been added to your guest list."]);
    let received = ari.act_on(ADD, "Cy").await;
    let full = "Your guest list has already reached the maximum limit (128)";
    assert_eq!(texts(&received), [full]);
}

/// A character with the same name was removed for good before.
#[tokio::test]
async fn removing_a_guest_removes_everyone_with_that_name() {
    let settlement = Settlement::new();
    let ari = settlement.owner("Ari").await;
    let bo = settlement.add("Bo", "Bo", 1, ROAD).await;
    let before = Access::default();
    let mut access = before.clone();
    for (id, name) in [(1, "Bo"), (2, "Cy"), (bo, "Bo")] {
        access.guests.insert(id, name.into());
    }
    let set = (settlement.store).set_house_access(NUMBER, ari.id, &before, &access);
    assert!(set.await.unwrap());
    let settlement = settlement.restarted();
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    let (mut bo, _) = settlement.enter("Bo", bo).await;
    ari.pushed();
    let received = ari.act_on(REMOVE, "Bo").await;
    assert_eq!(texts(&received), ["Bo removed from your guest list."]);
    let removed = "Ari has removed you from their house guest list.";
    assert_eq!(texts(&bo.pushed()), [removed]);
    assert_eq!(texts(&walk_in(&mut bo, &settlement).await), [BOOTED]);
    let houses = settlement.store.owned_houses().await.unwrap();
    let guests: Vec<_> = houses[0].access.guests.keys().collect();
    assert_eq!(guests, [&2]);
}

/// In this order, like for every teleport within sight.
#[tokio::test]
async fn others_hear_where_a_booted_guest_goes_before_they_are_hidden() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let mut cy = settlement.visitor("Cy", ROAD).await;
    ari.act_on(ADD, "Bo").await;
    bo.act(LOADED, &[]).await;
    walk_in(&mut bo, &settlement).await;
    ari.pushed();
    cy.pushed();
    let own = ari.act_on(BOOT, "Bo").await;
    let received = [own, ari.pushed()].concat();
    let arrives = Whereabouts::At(EXIT.0, EXIT.1, 1);
    for received in [received, cy.pushed()] {
        let seen = whereabouts(&received, bo.id);
        assert_eq!(seen, [arrives, Whereabouts::Hidden(true)]);
    }
    bo.act(LOADED, &[]).await;
    for visitor in [&mut ari, &mut cy] {
        let seen = whereabouts(&visitor.pushed(), bo.id);
        assert_eq!(seen, [Whereabouts::Hidden(false)]);
    }
}
