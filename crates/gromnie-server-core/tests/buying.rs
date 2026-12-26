//! Integration tests for buying from vendors.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameAction, GameEvent, S2CMessage, Sound, WeenieError};
use asheron_rs::gameevents::ItemUseDone;
use asheron_rs::messages::s2c::EffectsSoundEvent;
use common::allegiance::words;
use common::items::*;
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};

const USED: u32 = GameEvent::ItemUseDone as u32;
const SHOP: u32 = GameEvent::VendorVendorInfo as u32;
const REASON: u32 = GameEvent::CommunicationTransientString as u32;
const SOUND: u32 = S2CMessage::EffectsSoundEvent as u32;

// What the temporary vendor sells, for 7, 5 and 65 pyreals.
const APPLES: u32 = 0x7F00_0000;
const LOAVES: u32 = 0x7F00_0001;
const SACKS: u32 = 0x7F00_0002;

const EXPENSIVE: &str = "You don't have enough pyreals.";
const NO_ROOM: &str = "You don't have enough room in your main pack to buy that.";
const HEAVY: &str = "You are too encumbered to buy that!";
const FAR: &str = "You're too far away.";
const FAILED: &str = "You can't buy that.";

fn vendor() -> NpcRecord {
    let [orla, _] = temporary();
    orla
}

fn buy_from(vendor: u32, wanted: &[(u32, u32)]) -> Vec<u8> {
    let mut data = vec![vendor, wanted.len() as u32];
    data.extend(wanted.iter().flat_map(|(good, amount)| [*amount, *good]));
    data.push(0); // Pyreals
    game_action(GameAction::VendorBuy as u32, &words(&data))
}

fn buy(wanted: &[(u32, u32)]) -> Vec<u8> {
    buy_from(vendor().id, wanted)
}

fn event(received: &Received) -> u32 {
    match received {
        (GAME_EVENT, payload) => u32::from_le_bytes(payload[8..12].try_into().unwrap()),
        (opcode, _) => *opcode,
    }
}

/// Ari, with 5 apples, 5 loaves of bread and 100 pyreals as everyone has first,
/// who has used the vendor.
async fn shopping(npcs: Vec<NpcRecord>) -> (Test, Player) {
    let test = Test::with_npcs(npcs).await;
    test.give(APPLE, 5).await;
    test.give(PYREAL, 100).await;
    let player = test.play().await;
    (test, player)
}

/// Buy, and return what the client was told about the items.
async fn bought(player: &mut Player, message: Vec<u8>) -> Vec<Told> {
    let received = player.send(message).await;
    let (about_items, rest): (Vec<_>, Vec<_>) = received
        .into_iter()
        .partition(|message| ![USED, SHOP, REASON, SOUND].contains(&event(message)));
    let rest: Vec<u32> = rest.iter().map(event).collect();
    assert_eq!(rest, [SOUND, SHOP, USED]);
    told(&about_items)
}

/// Try to buy, and return the reason why not.
async fn refused(test: &Test, player: &mut Player, message: Vec<u8>) -> String {
    let before = test.has().await;
    let received = player.send(message).await;
    let kinds: Vec<u32> = received.iter().map(event).collect();
    let failed = S2CMessage::CharacterServerSaysAttemptFailed as u32;
    assert_eq!(kinds, [REASON, failed, USED]);
    assert_eq!(
        told(&received[1..2]),
        [Told::Refused(test.ari, WeenieError::None)]
    );
    assert_eq!(test.has().await, before);
    let reason = &received[0].1[12..];
    let length = usize::from(u16::from_le_bytes([reason[0], reason[1]]));
    String::from_utf8(reason[2..2 + length].to_vec()).unwrap()
}

/// The order is that of retail captures.
#[tokio::test]
async fn players_buy_what_a_vendor_sells() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let me = test.ari;
    let before = test.has().await;
    let [apples, coins] = [before[0].0, before[1].0];

    let received = ari.send(buy(&[(APPLES, 3)])).await;
    let kinds: Vec<u32> = received.iter().map(event).collect();
    assert_eq!(
        kinds,
        [
            S2CMessage::QualitiesPrivateUpdateInt as u32,
            S2CMessage::ItemUpdateStackSize as u32,
            SOUND,
            S2CMessage::QualitiesPrivateUpdateInt as u32,
            GameEvent::ItemServerSaysContainId as u32,
            S2CMessage::ItemCreateObject as u32,
            SHOP,
            USED,
        ]
    );
    let sound: EffectsSoundEvent = read(&received[2].1);
    assert_eq!(sound.sound_type, Sound::PickUpItem);
    let done: ItemUseDone = read(&received[7].1[12..]);
    assert_eq!(done.failure_type, WeenieError::None);

    let new = coins + 1;
    let [first, second] = [&received[..2], &received[3..6]].map(told);
    assert_eq!(first, [Told::Coins(79), Told::Size(coins, 79, 79)]);
    assert_eq!(
        second,
        [
            Told::Burden(8 * 50),
            Told::Contains(new, me, 0),
            Told::New(new, me, 3),
        ]
    );
    assert_eq!(
        test.has().await,
        [(apples, 5, 0), (coins, 79, 0), (new, 3, 0)]
    );

    // It's in front, now and after logging in again.
    ari.log_off().await;
    let mut ari = test.play().await;
    let moved = tell(&mut ari, put(apples, me, 0)).await;
    assert!(moved.contains(&Told::Contains(apples, me, 0)));
}

#[tokio::test]
async fn several_things_can_be_bought_at_once() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let me = test.ari;
    let coins = test.has().await[1].0;
    let told = bought(&mut ari, buy(&[(APPLES, 5), (SACKS, 1)])).await;
    let [apples, sack] = [coins + 1, coins + 2];
    // That was all of the money.
    assert_eq!(
        told,
        [
            Told::Coins(0),
            Told::Gone(coins),
            Told::Burden(10 * 50 + 15),
            Told::Contains(apples, me, 0),
            Told::New(apples, me, 5),
            Told::ContainsPack(sack, me, 0),
            Told::New(sack, me, 1),
        ]
    );
    // They're like any others.
    let told = tell(&mut ari, put(apples, sack, 0)).await;
    assert!(told.contains(&Told::Contains(apples, sack, 0)));
}

#[tokio::test]
async fn each_reason_not_to_sell_is_told() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    for (wanted, reason) in [
        (vec![(APPLES, 15)], EXPENSIVE),
        (vec![(APPLES, 10), (LOAVES, 10)], EXPENSIVE),
        (vec![(APPLES, 0x00FF_FFFF); 40], EXPENSIVE),
        (vec![], FAILED),
        (vec![(APPLES, 0)], FAILED),
        // It isn't for sale here, or it isn't from a vendor at all.
        (vec![(SACKS + 1, 1)], FAILED),
        (vec![(APPLES, 1), (test.has().await[0].0, 1)], FAILED),
        // This says that a description follows.
        (vec![(APPLES, 0xFF00_0001)], FAILED),
    ] {
        assert_eq!(refused(&test, &mut ari, buy(&wanted)).await, reason);
    }
    let short = game_action(GameAction::VendorBuy as u32, &words(&[vendor().id, 9, 1]));
    assert_eq!(refused(&test, &mut ari, short).await, FAILED);

    // Everyone starts with a strength of 10 here, which is good for 4,500.
    test.give(PYREAL, 25_000).await;
    assert_eq!(refused(&test, &mut ari, buy(&[(APPLES, 86)])).await, HEAVY);
    assert_eq!(refused(&test, &mut ari, buy(&[(SACKS, 8)])).await, NO_ROOM);
    assert_eq!(
        refused(&test, &mut ari, buy(&[(LOAVES, 4_999)])).await,
        HEAVY
    );
    bought(&mut ari, buy(&[(APPLES, 85)])).await;
}

#[tokio::test]
async fn only_vendors_nearby_sell_and_only_their_own_goods() {
    let [orla, tomas] = temporary();
    let second = NpcRecord {
        id: orla.id + 7,
        class: orla.class + 7,
        ..orla.clone()
    };
    let (test, mut ari) = shopping(vec![orla.clone(), tomas.clone(), second.clone()]).await;
    let one = [(APPLES, 1)];
    for id in [second.id, tomas.id, orla.id + 100, test.ari, 0] {
        assert_eq!(refused(&test, &mut ari, buy_from(id, &one)).await, FAILED);
    }
    // The IDs of the second vendor's goods come after those of the first.
    bought(&mut ari, buy_from(second.id, &[(SACKS + 1, 1)])).await;

    ari.send(stand_at(1, [orla.x, orla.y - 6.0, orla.z])).await;
    assert_eq!(refused(&test, &mut ari, buy(&one)).await, FAR);
}

#[tokio::test]
async fn nothing_is_bought_if_it_cant_be_stored() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    let wanted = buy(&[(APPLES, 3)]);
    test.store.failing_moves.store(true, Ordering::Relaxed);
    assert_eq!(refused(&test, &mut ari, wanted.clone()).await, FAILED);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    test.store.failing_items.store(true, Ordering::Relaxed);
    let received = ari.send(wanted.clone()).await;
    assert_eq!(event(&received[0]), REASON);
    test.store.failing_items.store(false, Ordering::Relaxed);
    assert_eq!(bought(&mut ari, wanted).await[0], Told::Coins(79));
}

/// The client waits for an answer, however often it asks.
#[tokio::test]
async fn nobody_can_buy_all_the_time() {
    let (test, mut ari) = shopping(vec![vendor()]).await;
    for _ in 0..30 {
        refused(&test, &mut ari, buy(&[])).await;
    }
    let reason = refused(&test, &mut ari, buy(&[(APPLES, 1)])).await;
    assert_eq!(reason, "You're too busy. Try again in a moment.");
}
