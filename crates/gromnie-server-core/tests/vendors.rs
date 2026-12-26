//! Integration tests for vendors: NPCs that sell things.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::{GameAction, GameEvent, ItemType, S2CMessage, WeenieError};
use asheron_rs::gameevents::{ItemSetAppraiseInfo, ItemUseDone, VendorVendorInfo};
use asheron_rs::messages::s2c::CharacterServerSaysAttemptFailed;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{ItemProfile, ItemProfileTypeNeg1};
use common::allegiance::{TEXT, events, words};
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::MemoryStore;
use gromnie_server_core::vendors::ShopRecord;

const USE: u32 = GameAction::InventoryUseEvent as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const TOLD: u32 = GameEvent::CommunicationHearDirectSpeech as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const BUY: u32 = GameAction::VendorBuy as u32;
const SELL: u32 = GameAction::VendorSell as u32;
const REASON: u32 = GameEvent::CommunicationTransientString as u32;
const FAILED: u32 = S2CMessage::CharacterServerSaysAttemptFailed as u32;
const SHOP: u32 = GameEvent::VendorVendorInfo as u32;

const APPLE: u32 = 258;
const BREAD: u32 = 259;
const SACK: u32 = 166;

fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64, "bytes are left");
    value
}

fn vendor() -> NpcRecord {
    let [orla, _] = temporary();
    assert!(orla.shop.is_some());
    orla
}

fn with_shop(change: impl FnOnce(&mut ShopRecord)) -> NpcRecord {
    let mut vendor = vendor();
    change(vendor.shop.as_mut().unwrap());
    vendor
}

async fn enter(npcs: Vec<NpcRecord>) -> (Server, Player) {
    let server = Server::with_store(Arc::new(MemoryStore::new().with_npcs(npcs)));
    let id = server.add("Ari", "Ari").await;
    let mut player = server.log_in("Ari").await;
    player.enter(id).await;
    (server, player)
}

async fn use_object(player: &mut Player, id: u32) -> Vec<Received> {
    player.send(game_action(USE, &words(&[id]))).await
}

fn shop(received: &[Received]) -> VendorVendorInfo {
    let shops = events(received, SHOP);
    assert_eq!(shops.len(), 1, "one window");
    read(&shops[0])
}

fn goods(shop: &VendorVendorInfo) -> Vec<&ItemProfileTypeNeg1> {
    let goods = shop.items.list.iter().map(|item| match item {
        ItemProfile::TypeNeg1(item) => item,
        other => panic!("not what retail sent: {other:?}"),
    });
    goods.collect()
}

/// The order and the values are those of retail captures.
#[tokio::test]
async fn using_a_vendor_opens_the_shop() {
    let vendor = vendor();
    let (_server, mut ari) = enter(vec![vendor.clone()]).await;
    let received = use_object(&mut ari, vendor.id).await;
    let kinds: Vec<[u8; 4]> = received
        .iter()
        .map(|(_, payload)| payload[8..12].try_into().unwrap())
        .collect();
    assert_eq!(kinds, [USED, SHOP, TOLD].map(u32::to_le_bytes));

    let shop = shop(&received);
    assert_eq!(shop.object_id.0, vendor.id);
    let profile = &shop.profile;
    assert_eq!(profile.categories, ItemType::FOOD | ItemType::CONTAINER);
    assert_eq!((profile.min_value, profile.max_value), (0, 100_000));
    assert!(profile.deals_magic);
    assert_eq!((profile.buy_price, profile.sell_price), (0.9, 1.0));
    assert_eq!((profile.currency_id, profile.currency_amount), (0, 0));
    assert_eq!(profile.currency_name, "");

    let goods = goods(&shop);
    let summary = goods.iter().map(|item| {
        let weenie = &item.weenie_description;
        assert_eq!(item.packed_amount, u32::MAX, "unlimited");
        assert_eq!(weenie.container_id.unwrap().0, vendor.id);
        (
            item.object_id.0,
            weenie.weenie_class_id.0,
            weenie.name.as_str(),
            weenie.value,
            weenie.stack_size,
        )
    });
    // The value is of one, as the client multiplies it.
    assert_eq!(
        summary.collect::<Vec<_>>(),
        [
            (0x7F00_0000, APPLE, "Apple", Some(7), Some(1)),
            (0x7F00_0001, BREAD, "Bread", Some(5), Some(1)),
            (0x7F00_0002, SACK, "Sack", Some(65), None),
        ]
    );
}

#[tokio::test]
async fn vendors_never_share_the_ids_of_what_they_sell() {
    let first = vendor();
    let second = NpcRecord {
        id: first.id + 7,
        class: first.class + 7,
        ..first.clone()
    };
    let (_server, mut ari) = enter(vec![first.clone(), second.clone()]).await;
    let mut ids = Vec::new();
    for vendor in [&first, &second, &first] {
        let shop = shop(&use_object(&mut ari, vendor.id).await);
        ids.push(goods(&shop).iter().map(|item| item.object_id.0).collect());
    }
    let [one, two, again]: [Vec<u32>; 3] = ids.try_into().unwrap();
    assert_eq!(one, again);
    assert!(one.iter().all(|id| !two.contains(id)));
}

#[tokio::test]
async fn a_shop_leaves_out_what_has_no_definition() {
    let vendor = with_shop(|shop| shop.goods = vec![12_345, BREAD]);
    let (_server, mut ari) = enter(vec![vendor.clone()]).await;
    let shop = shop(&use_object(&mut ari, vendor.id).await);
    let goods = goods(&shop);
    assert_eq!(goods.len(), 1);
    assert_eq!(goods[0].weenie_description.name, "Bread");
    assert!(ari.log().contains("UNKNOWN_GOODS"));
}

/// With these, players could make money out of nothing, or clients would show
/// nonsense. The NPC is still there.
#[tokio::test]
async fn a_shop_with_impossible_rates_does_not_open() {
    let changes: [fn(&mut ShopRecord); 5] = [
        |shop| shop.buy_rate = 1.01,
        |shop| shop.sell_rate = 0.99,
        |shop| shop.buy_rate = -0.1,
        |shop| shop.sell_rate = f32::INFINITY,
        |shop| shop.buy_rate = f32::NAN,
    ];
    for change in changes {
        let vendor = with_shop(change);
        let (_server, mut ari) = enter(vec![vendor.clone()]).await;
        let received = use_object(&mut ari, vendor.id).await;
        assert_eq!(events(&received, SHOP).len(), 0);
        assert_eq!(events(&received, TOLD).len(), 1);
        assert_eq!(events(&received, USED).len(), 1);
        assert!(ari.log().contains("UNUSABLE_SHOP"));
    }
}

#[tokio::test]
async fn a_shop_that_is_too_far_away_does_not_open() {
    let vendor = NpcRecord {
        x: 108.0,
        y: 113.5,
        ..vendor()
    };
    let (_server, mut ari) = enter(vec![vendor.clone()]).await;
    let received = use_object(&mut ari, vendor.id).await;
    assert_eq!(events(&received, SHOP).len(), 0);
    let text = only(&received, TEXT);
    assert!(text.windows(7).any(|part| part == b"too far"));
}

/// The client can't use anything until it's told that this is over. The answer is
/// what retail servers sent when they refused a sale.
#[tokio::test]
async fn buying_and_selling_is_refused_with_an_answer() {
    let vendor = vendor();
    let (server, mut ari) = enter(vec![vendor.clone()]).await;
    let me = server.store.list_characters("Ari").await.unwrap()[0].id;
    let before = server.store.list_items(me).await.unwrap();
    let request = words(&[vendor.id, 1, 1, 0x7F00_0000, 0]);
    for (action, data) in [(BUY, &request[..]), (SELL, &request[..16]), (BUY, &[1])] {
        let received = ari.send(game_action(action, data)).await;
        let kinds: Vec<[u8; 4]> = received
            .iter()
            .map(|(_, payload)| payload[8..12].try_into().unwrap())
            .collect();
        assert_eq!(kinds, [REASON, FAILED, USED].map(u32::to_le_bytes));
        let failed: CharacterServerSaysAttemptFailed = read(&events(&received, FAILED)[0]);
        assert_eq!((failed.object_id.0, failed.reason), (me, WeenieError::None));
        let done: ItemUseDone = read(&events(&received, USED)[0]);
        assert_eq!(done.failure_type, WeenieError::None);
    }
    assert_eq!(server.store.list_items(me).await.unwrap(), before);
}

/// As for the items that players carry, there's nothing more to see yet. But the
/// client waits for an answer.
#[tokio::test]
async fn examining_goods_gets_an_answer() {
    let vendor = vendor();
    let (_server, mut ari) = enter(vec![vendor.clone()]).await;
    use_object(&mut ari, vendor.id).await;
    let received = ari.send(game_action(EXAMINE, &words(&[0x7F00_0000]))).await;
    let answers = events(&received, EXAMINED);
    assert_eq!(answers.len(), 1);
    let answer: ItemSetAppraiseInfo = read(&answers[0]);
    assert_eq!(answer.object_id.0, 0x7F00_0000);
}
