//! Integration tests for the rent of a house. The messages are compared with those of
//! the retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{ChatFragmentType, GameEvent, WeenieError};
use asheron_rs::gameevents::HouseHouseData;
use common::allegiance::{events, texts, word, words};
use common::houses::*;
use common::items::read;
use common::*;
use gromnie_server_core::store::Store;

const RENT_PAID: u32 = GameEvent::HouseUpdateRentPayment as u32;
const RENT_TIME: u32 = GameEvent::HouseUpdateRentTime as u32;
const TEXT: u32 = 0xF7E0;

const PARTIALLY: &str = "Maintenance partially paid.";
const PAID: &str = "Maintenance paid.";
const COLLECTED: &str = "Maintenance has been collected!";
const WARNING: &str = "Warning!  You have not paid your maintenance costs for the last 30 day maintenance period.  Please pay these costs by this deadline or you will lose your house, and all your items within it.";
const LOST: &str = "Your house has reverted due to non-payment of the maintenance costs.  All items stored in the house have been lost.";
const PREPAID: &str = "The maintenance has already been paid for this period.\nYou may not prepay next period's maintenance.";

/// When the current period started, how much rent there is, and how much of it is paid.
fn rent(received: &[Received]) -> (u32, u32, u32) {
    let data = events(received, HOUSE_DATA);
    let data: HouseHouseData = read(data.first().expect("no house"));
    let [rent] = &data.data.rent.list[..] else {
        panic!("rent is one thing for a cottage");
    };
    assert_eq!(rent.weenie_class_id, PYREAL);
    (data.data.rent_time, rent.required, rent.paid)
}

fn statuses(received: &[Received]) -> Vec<u32> {
    let statuses = events(received, STATUS);
    statuses.iter().map(|it| word(it, 0)).collect()
}

fn has_text(received: &[Received], text: &str) -> bool {
    texts(received).iter().any(|it| it == text)
}

/// Nothing happened, and the client asks for the profile again.
fn assert_unpaid(received: &[Received], why: &str) {
    let failed = words(&[WeenieError::HouseRentFailed as u32]);
    assert_eq!(events(received, TRANSACTION), [failed], "{why}");
    assert_eq!(events(received, RENT_PAID).len(), 0, "{why}");
    assert!(!has_text(received, PAID) && !has_text(received, PARTIALLY));
}

/// Compared with a payment in Frostfell's captures: the owner of a cottage pays 25,000
/// and then the rest.
#[tokio::test]
async fn an_owner_pays_the_rent_in_parts() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let now = settlement.server.now() as u32;
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(rent(&received), (now, 30_000, 0));

    let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 20_000)]);
    let coins = coins.await;
    let received = ari.pay_rent(CRYSTAL, &coins[..1]).await;
    assert!(has_text(&received, PARTIALLY), "{:?}", texts(&received));
    let retail = bytes("0100000030750000A861000011010000060050797265616C00000000");
    assert_eq!(events(&received, RENT_PAID), [retail]);
    let profile = &events(&received, PROFILE)[0];
    let paid = bytes("0100000030750000A861000011010000060050797265616C00000000");
    assert!(profile.ends_with(&paid));
    assert_eq!(ari.coins(&settlement).await, 20_000);

    let received = ari.pay_rent(CRYSTAL, &coins[1..]).await;
    assert!(has_text(&received, PAID), "{:?}", texts(&received));
    assert_eq!(ari.coins(&settlement).await, 15_000, "only what's missing");
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(rent(&received), (now, 30_000, 30_000));

    let received = ari.pay_rent(CRYSTAL, &coins[1..]).await;
    assert_unpaid(&received, "it's paid");
    assert!(has_text(&received, PREPAID));
    assert_eq!(ari.coins(&settlement).await, 15_000);

    // It's still paid after a restart.
    let settlement = settlement.restarted();
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(rent(&received), (now, 30_000, 30_000));
}

/// In the captures, those who paid for a house that wasn't theirs didn't get the event
/// for the house panel.
#[tokio::test]
async fn others_can_pay_the_rent() {
    let settlement = Settlement::new();
    let ari = settlement.owner("Ari").await;
    let alt = settlement.add("Ari", "Alt", 1, FRONT).await;
    drop(ari);
    let (mut alt, _) = settlement.enter("Ari", alt).await;
    let coins = settlement.give("Alt", &[(PYREAL, 25_000), (PYREAL, 5_000)]);
    let received = alt.pay_rent(CRYSTAL, &coins.await).await;
    assert!(has_text(&received, PAID), "{:?}", texts(&received));
    assert_eq!(events(&received, RENT_PAID).len(), 0);
    assert_eq!(alt.coins(&settlement).await, 0);
}

#[tokio::test]
async fn rent_is_only_paid_with_what_it_takes() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(WRIT, 1), (PYREAL, 25_000)]);
    let items = items.await;
    assert_unpaid(&ari.pay_rent(CRYSTAL, &[]).await, "nothing");
    assert_unpaid(&ari.pay_rent(CRYSTAL, &items[..1]).await, "a Writ");
    assert_unpaid(&ari.pay_rent(CRYSTAL, &[12345]).await, "not theirs");
    let received = ari.pay_rent(OTHER_CRYSTAL, &items).await;
    assert_unpaid(&received, "too far away, and nobody's");
    assert_unpaid(&ari.act(PAY_RENT, &[CRYSTAL]).await, "unreadable");
    assert_eq!(ari.has(&settlement).await, 2);
}

#[tokio::test]
async fn the_dead_pay_no_rent() {
    let settlement = Settlement::with(|store| store.with_monsters(vec![killer()]));
    let mut ari = settlement.owner("Ari").await;
    let coins = settlement.give("Ari", &[(PYREAL, 25_000)]).await;
    settlement.kill(&mut ari).await;
    assert_unpaid(&ari.pay_rent(CRYSTAL, &coins).await, "they're dead");
    assert_eq!(ari.coins(&settlement).await, 25_000);
}

#[tokio::test]
async fn nobody_pays_for_a_house_without_an_owner() {
    let settlement = Settlement::new();
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    assert_unpaid(&ari.pay_rent(CRYSTAL, &items).await, "nobody's");
    assert_eq!(ari.has(&settlement).await, items.len());
}

#[tokio::test]
async fn owners_are_warned_until_the_rent_is_paid() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    ari.player.log_off().await;
    let (mut ari, received) = settlement.enter("Ari", ari.id).await;
    let warnings = all(&received, TEXT);
    let warnings = warnings.iter().filter(|it| {
        let text = it.windows(WARNING.len()).any(|it| it == WARNING.as_bytes());
        text && it.ends_with(&words(&[ChatFragmentType::System as u32]))
    });
    assert_eq!(warnings.count(), 1);
    let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 5_000)]);
    ari.pay_rent(CRYSTAL, &coins.await).await;
    ari.player.log_off().await;
    let (_, received) = settlement.enter("Ari", ari.id).await;
    assert!(!has_text(&received, WARNING));
    let (_, received) = {
        let bo = settlement.add("Bo", "Bo", 20, ROAD).await;
        settlement.enter("Bo", bo).await
    };
    assert!(!has_text(&received, WARNING), "they have no house");
}

/// Like the one time in WintersEbb's captures.
#[tokio::test]
async fn paid_rent_is_collected_after_30_days() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let bought = settlement.server.now() as u32;
    let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 5_000)]);
    ari.pay_rent(CRYSTAL, &coins.await).await;
    settlement.server.wait(30 * DAY - 1);
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(rent(&received), (bought, 30_000, 30_000));
    assert!(!has_text(&received, COLLECTED));

    settlement.server.wait(1);
    let mut received = ari.act(QUERY_HOUSE, &[]).await;
    received.extend(ari.player.pushed());
    let next = bought + 30 * DAY as u32;
    assert_eq!(rent(&received), (next, 30_000, 0));
    let collected = texts(&received);
    let collected = collected.iter().filter(|it| *it == COLLECTED);
    assert_eq!(collected.count(), 1);
    assert_eq!(events(&received, RENT_TIME), [words(&[next])]);
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
}

/// The texts are those of the captures.
#[tokio::test]
async fn the_crystal_tells_whether_the_rent_is_paid() {
    const PAID: &str = "The current maintenance has been paid.\n";
    const UNPAID: &str = "The current maintenance has not been paid.\n";
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 5_000)]);
    let coins = coins.await;
    ari.pay_rent(CRYSTAL, &coins[..1]).await;
    assert_eq!(bo.examine(CRYSTAL).await, UNPAID, "only a part");
    ari.pay_rent(CRYSTAL, &coins[1..]).await;
    settlement.server.wait(10);
    assert_eq!(bo.examine(CRYSTAL).await, PAID);
    settlement.server.wait(30 * DAY);
    assert_eq!(bo.examine(CRYSTAL).await, UNPAID, "the next period");
    settlement.server.wait(30 * DAY);
    let text = bo.examine(CRYSTAL).await;
    assert_eq!(text, "This house is available for purchase.\n");
}

#[tokio::test]
async fn nobody_recalls_to_a_house_that_is_lost_by_now() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    settlement.server.wait(30 * DAY);
    let received = ari.act(RECALL, &[]).await;
    let error = WeenieError::YouMustOwnHouseToUseCommand as u32;
    assert_eq!(errors(&received), [error]);
    assert_eq!(settlement.owned().await, []);
}

/// The messages are those of 8 logins in the captures.
#[tokio::test]
async fn an_owner_who_does_not_pay_loses_the_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.player.log_off().await;
    settlement.server.wait(30 * DAY - 60); // Logging off takes a few seconds, too.
    let (mut cy, items) = settlement.buyer("Cy", ROAD).await;
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
    bo.player.pushed();
    settlement.server.wait(60);
    cy.act(QUERY_HOUSE, &[]).await;
    assert_eq!(settlement.owned().await, []);
    let owners = all(&bo.player.pushed(), OWNER);
    assert_eq!(owners.len(), 3);
    assert!(owners.iter().all(|it| word(it, 9) == 0));

    let (mut ari, received) = settlement.enter("Ari", ari.id).await;
    assert!(has_text(&received, LOST), "{:?}", texts(&received));
    assert!(!has_text(&received, WARNING));
    assert_eq!(statuses(&received), [WeenieError::HouseEvicted as u32, 2]);
    assert_eq!(statuses(&ari.act(QUERY_HOUSE, &[]).await), [2]);
    ari.player.log_off().await;
    let (_, received) = settlement.enter("Ari", ari.id).await;
    assert!(!has_text(&received, LOST), "once is enough");

    settlement.place(cy.id, FRONT).await;
    cy.player.log_off().await;
    settlement.place(cy.id, FRONT).await;
    let (mut cy, _) = settlement.enter("Cy", cy.id).await;
    assert!(bought(&cy.buy(CRYSTAL, &items).await));
}

#[tokio::test]
async fn an_owner_who_is_there_hears_that_the_house_is_lost() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    settlement.server.wait(30 * DAY);
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(events(&received, HOUSE_DATA).len(), 0);
    assert_eq!(settlement.owned().await, []);
    ari.player.pushed();
    let received = ari.player.wake().await;
    assert!(has_text(&received, LOST), "{:?}", texts(&received));
    assert_eq!(ari.player.wake().await, []);
    ari.player.log_off().await;
    let (_, received) = settlement.enter("Ari", ari.id).await;
    assert!(!has_text(&received, LOST), "they know");
}

/// The old house is lost by buying the new one.
#[tokio::test]
async fn an_owner_who_moves_too_late_has_the_new_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    ari.player.log_off().await;
    settlement.place(ari.id, OTHER_FRONT).await;
    let items = settlement.give("Ari", &price()).await;
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    settlement.server.wait(30 * DAY);
    let mut received = ari.buy(OTHER_CRYSTAL, &items).await;
    assert!(bought(&received), "{:?}", texts(&received));
    received.extend(ari.player.pushed());
    received.extend(ari.player.wake().await);
    assert!(has_text(&received, LOST));
    let about = [HOUSE_DATA, STATUS].map(u32::to_le_bytes);
    let last = received.iter().rev().find_map(|(opcode, payload)| {
        let event: [u8; 4] = payload.get(8..12)?.try_into().ok()?;
        (*opcode == GAME_EVENT && about.contains(&event)).then_some(u32::from_le_bytes(event))
    });
    assert_eq!(last, Some(HOUSE_DATA), "the panel has to show the new one");
}

/// The database took the house away, but the answer was lost.
#[tokio::test]
async fn an_owner_who_could_not_be_told_hears_it_at_the_next_login() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    settlement.server.wait(30 * DAY);
    settlement.store.lost_houses.store(true, Ordering::Relaxed);
    let mut received = ari.act(QUERY_HOUSE, &[]).await;
    settlement.store.lost_houses.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, []);
    received.extend(ari.player.pushed());
    received.extend(ari.player.wake().await);
    received.extend(ari.player.log_off().await);
    received.extend(settlement.enter("Ari", ari.id).await.1);
    let told = texts(&received);
    assert_eq!(told.iter().filter(|it| *it == LOST).count(), 1);
}

/// Another connection can take a login over that takes more than a minute.
#[tokio::test]
async fn an_owner_hears_about_the_loss_even_if_a_slow_login_fails() {
    for uses in 0.. {
        let settlement = Settlement::new();
        let mut ari = settlement.owner("Ari").await;
        ari.player.log_off().await;
        let rent = settlement.store.owned_houses().await.unwrap()[0].rent();
        assert!(settlement.store.lose_house(&rent).await.unwrap());
        let mut slow = settlement.server.log_in("Ari").await;
        let mut other = settlement.server.log_in("Ari").await;
        let Ok(entering) = settlement.store.pause_after(uses, slow.enter(ari.id)) else {
            assert!(uses > 3, "it has to load the character, not {uses}");
            break;
        };
        settlement.server.wait(61);
        // It has the character now, and the slow one goes on first.
        let Ok(other) = settlement.store.pause_after(1, other.enter(ari.id)) else {
            panic!("it has to load the character");
        };
        let (mut received, others) = tokio::join!(entering, other);
        received.extend(others);
        received.extend(settlement.enter("Ari", ari.id).await.1);
        let told = texts(&received);
        let told = told.iter().filter(|it| *it == LOST).count();
        assert_eq!(told, 1, "after {uses} uses: {:?}", texts(&received));
    }
}

/// Rent is due while the server is off, too.
#[tokio::test]
async fn time_goes_on_while_the_server_is_off() {
    for (days, is_kept) in [(59, true), (60, false)] {
        let settlement = Settlement::new();
        let mut ari = settlement.owner("Ari").await;
        let bought = settlement.server.now() as u32;
        let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 5_000)]);
        ari.pay_rent(CRYSTAL, &coins.await).await;
        let settlement = settlement.restarted();
        settlement.server.wait(days * DAY);
        let (mut ari, received) = settlement.enter("Ari", ari.id).await;
        assert_eq!(has_text(&received, LOST), !is_kept, "{days}");
        assert_eq!(has_text(&received, WARNING), is_kept, "{days}");
        let owned = settlement.owned().await;
        assert_eq!(owned.len(), usize::from(is_kept), "{days}");
        if is_kept {
            let received = ari.act(QUERY_HOUSE, &[]).await;
            let next = bought + 30 * DAY as u32;
            assert_eq!(rent(&received), (next, 30_000, 0));
        }
    }
}

#[tokio::test]
async fn a_lost_answer_does_not_make_rent_paid_twice() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let coins = settlement.give("Ari", &[(PYREAL, 25_000), (PYREAL, 25_000)]);
    let coins = coins.await;
    let lost = &settlement.store.lost_houses;
    lost.store(true, Ordering::Relaxed);
    assert_unpaid(&ari.pay_rent(CRYSTAL, &coins[..1]).await, "nobody knows");
    lost.store(false, Ordering::Relaxed);
    let received = ari.pay_rent(CRYSTAL, &coins[1..]).await;
    assert!(has_text(&received, PAID), "{:?}", texts(&received));
    assert_eq!(ari.coins(&settlement).await, 20_000);
}

#[tokio::test]
async fn a_house_is_lost_later_if_the_store_fails() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.player.log_off().await;
    settlement.server.wait(30 * DAY);
    settlement.store.failing.store(true, Ordering::Relaxed);
    bo.act(QUERY_HOUSE, &[]).await;
    settlement.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);

    // This time, it's stored, but the answer is lost.
    settlement.store.lost_houses.store(true, Ordering::Relaxed);
    bo.act(QUERY_HOUSE, &[]).await;
    settlement.store.lost_houses.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, []);
    bo.player.pushed();
    let (mut cy, items) = settlement.buyer("Cy", FRONT).await;
    assert!(bought(&cy.buy(CRYSTAL, &items).await));
    let (_, received) = settlement.enter("Ari", ari.id).await;
    assert!(has_text(&received, LOST));
}
