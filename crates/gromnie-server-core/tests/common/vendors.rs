//! Players at a vendor.

use asheron_rs::enums::{EmoteType, GameAction, GameEvent, S2CMessage, Sound, WeenieError};
use gromnie_server_core::npcs::{NpcRecord, temporary};

use super::allegiance::words;
use super::items::*;
use super::*;

pub const USED: u32 = GameEvent::ItemUseDone as u32;
pub const SHOP: u32 = GameEvent::VendorVendorInfo as u32;
pub const REASON: u32 = GameEvent::CommunicationTransientString as u32;
pub const SOUND: u32 = S2CMessage::EffectsSoundEvent as u32;

// What `vendor` sells, for 7, 5 and 65 pyreals.
pub const APPLES: u32 = 0x7F00_0000;
pub const LOAVES: u32 = 0x7F00_0001;
pub const SACKS: u32 = 0x7F00_0002;

pub const FAR: &str = "You're too far away.";

/// The temporary vendor, but with fewer goods, and prices that are easier to check.
pub fn vendor() -> NpcRecord {
    let [mut orla, ..] = temporary();
    if let Some(shop) = &mut orla.shop {
        shop.sell_rate = 1.0;
        shop.goods = vec![APPLE, BREAD, SACK];
    }
    orla
}

/// Others only greet players four times in five.
pub fn greets_everyone(mut vendor: NpcRecord) -> NpcRecord {
    let turns = EmoteType::TurnToTargetEmoteType as u32;
    vendor.emotes.retain(|emote| emote.action != turns);
    vendor
}

pub fn event(received: &Received) -> u32 {
    match received {
        (GAME_EVENT, payload) => u32::from_le_bytes(payload[8..12].try_into().unwrap()),
        (opcode, _) => *opcode,
    }
}

pub fn buy_from(vendor: u32, wanted: &[(u32, u32)]) -> Vec<u8> {
    let mut data = vec![vendor, wanted.len() as u32];
    data.extend(wanted.iter().flat_map(|(good, amount)| [*amount, *good]));
    data.push(0); // Pyreals
    game_action(GameAction::VendorBuy as u32, &words(&data))
}

pub fn buy(wanted: &[(u32, u32)]) -> Vec<u8> {
    buy_from(vendor().id, wanted)
}

pub fn sell_to(vendor: u32, wanted: &[(u32, u32)]) -> Vec<u8> {
    let mut data = vec![vendor, wanted.len() as u32];
    data.extend(wanted.iter().flat_map(|(item, amount)| [*amount, *item]));
    game_action(GameAction::VendorSell as u32, &words(&data))
}

pub fn sell(wanted: &[(u32, u32)]) -> Vec<u8> {
    sell_to(vendor().id, wanted)
}

/// Ari, with 5 apples and 100 pyreals.
pub async fn customer(npcs: Vec<NpcRecord>) -> Test {
    let test = Test::with_npcs(npcs).await;
    test.give(APPLE, 5).await;
    test.give(PYREAL, 100).await;
    test
}

/// The same, in the world.
pub async fn shopping(npcs: Vec<NpcRecord>) -> (Test, Player) {
    let test = customer(npcs).await;
    let player = test.play().await;
    (test, player)
}

/// Whether it's the sound of someone who gets a gift.
fn is_gift(message: &Received) -> bool {
    event(message) == SOUND
        && matches!(
            told(std::slice::from_ref(message))[..],
            [Told::Hears(_, Sound::ReceiveItem)]
        )
}

/// Buy or sell, and return what the client was told about the items and gifts.
pub async fn traded(player: &mut Player, message: Vec<u8>) -> Vec<Told> {
    let received = player.send(message).await;
    let (about_items, rest): (Vec<_>, Vec<_>) = received.into_iter().partition(|message| {
        ![USED, SHOP, REASON, SOUND].contains(&event(message)) || is_gift(message)
    });
    let rest: Vec<u32> = rest.iter().map(event).collect();
    assert_eq!(rest, [SOUND, SHOP, USED]);
    told(&about_items)
}

/// Try to, and return the reason why not. A sale fails with the ID of the vendor, and a
/// purchase with the player's.
pub async fn refused(test: &Test, player: &mut Player, message: Vec<u8>) -> String {
    let sale = game_action(GameAction::VendorSell as u32, &[]);
    let action = &sale[sale.len() - 12..];
    let start = message.windows(12).position(|part| part == action);
    let vendor = start.map(|start| &message[start + 12..start + 16]);
    let about = vendor.map_or(test.ari, |id| u32::from_le_bytes(id.try_into().unwrap()));
    refused_about(about, test, player, message).await
}

/// Try to buy something without room for it. In the only capture of that, retail sent this, and no
/// ID that it failed with.
pub async fn has_no_room(test: &Test, player: &mut Player, message: Vec<u8>) {
    let before = test.has().await;
    let received = player.send(message).await;
    shows_again(&received, "You are too encumbered to purchase that!");
    assert_eq!(test.has().await, before);
}

/// Try to buy something that the vendor doesn't have anymore.
pub async fn is_sold_out(test: &Test, player: &mut Player, message: Vec<u8>) -> Vec<Received> {
    let before = test.has().await;
    let received = player.send(message).await;
    shows_again(&received, "You can't buy that.");
    assert_eq!(test.has().await, before);
    received
}

/// The player reads this, and gets a new window.
pub fn shows_again(received: &[Received], reason: &str) {
    let kinds: Vec<u32> = received.iter().map(event).collect();
    assert_eq!(kinds, [REASON, SHOP, USED]);
    assert_eq!(texts(received), [reason]);
}

/// The same as `refused`, if it fails with this ID.
pub async fn refused_about(
    about: u32,
    test: &Test,
    player: &mut Player,
    message: Vec<u8>,
) -> String {
    let before = test.has().await;
    let received = player.send(message).await;
    let kinds: Vec<u32> = received.iter().map(event).collect();
    let failed = GameEvent::CharacterServerSaysAttemptFailed as u32;
    assert_eq!(kinds, [REASON, failed, USED]);
    assert_eq!(
        told(&received[1..2]),
        [Told::Refused(about, WeenieError::None)]
    );
    assert_eq!(test.has().await, before);
    texts(&received).remove(0)
}

/// The reasons in what the client was told.
pub fn texts(received: &[Received]) -> Vec<String> {
    let reasons = received.iter().filter(|message| event(message) == REASON);
    let text = |(_, payload): &Received| {
        let reason = &payload[12..];
        let length = usize::from(u16::from_le_bytes([reason[0], reason[1]]));
        String::from_utf8(reason[2..2 + length].to_vec()).unwrap()
    };
    reasons.map(text).collect()
}
