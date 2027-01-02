//! Integration tests for vendors: NPCs that sell things.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::{GameAction, GameEvent, ItemType};
use asheron_rs::gameevents::{CommunicationHearDirectSpeech, VendorVendorInfo};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{ItemProfile, ItemProfileTypeNeg1};
use common::allegiance::{events, words};
use common::items::stand_at;
use common::vendors::greets_everyone;
use common::*;
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::MemoryStore;
use gromnie_server_core::vendors::ShopRecord;

const USE: u32 = GameAction::InventoryUseEvent as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const TOLD: u32 = GameEvent::CommunicationHearDirectSpeech as u32;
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
    let [orla, ..] = temporary();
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
    assert_eq!((profile.buy_price, profile.sell_price), (0.9, 1.35));
    assert_eq!((profile.currency_id, profile.currency_amount), (0, 0));
    assert_eq!(profile.currency_name, "");

    let goods = goods(&shop);
    let summary = goods.iter().map(|item| {
        let weenie = &item.weenie_description;
        assert_eq!(item.packed_amount, -1, "unlimited");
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
            (0x7F00_0003, 4761, "Flour", Some(3), Some(1)),
            (0x7F00_0004, 4746, "Water", Some(2), Some(1)),
            (0x7F00_0005, 4754, "Baking Pan", Some(50), None),
            (0x7F00_0006, 377, "Potion of Healing", Some(170), Some(1)),
            (0x7F00_0007, 378, "Stamina Potion", Some(75), Some(1)),
            (0x7F00_0008, 379, "Mana Potion", Some(170), Some(1)),
            (0x7F00_0009, 628, "Handy Healing Kit", Some(10), None),
            (0x7F00_000A, 15268, "Foci of Enchantment", Some(500), None),
            (0x7F00_000B, 15269, "Foci of Artifice", Some(500), None),
            (0x7F00_000C, 15270, "Foci of Verdancy", Some(500), None),
            (0x7F00_000D, 15271, "Foci of Strife", Some(500), None),
            (0x7F00_000E, 12741, "Training Shortbow", Some(25), None),
            (0x7F00_000F, 31717, "Arrow", Some(1), Some(1)),
            (0x7F00_0010, 20646, "Ust", Some(10), None),
            (0x7F00_0011, 513, "Plain Lockpick", Some(200), None),
            (0x7F00_0012, 514, "Excellent Lockpick", Some(750), None),
        ]
    );
}

/// All 197 windows in the captures had these terms, and these wares in this order, among others
/// that don't exist here yet. This greeting came 42 times.
#[tokio::test]
async fn archmage_cindrue_sells_what_spells_need() {
    let cindrue = temporary().into_iter().find(|it| it.id == 0x7A9B_4033);
    // Here the archmage stands where players arrive.
    let there = vendor();
    let cindrue = NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        qw: there.qw,
        qz: there.qz,
        ..cindrue.unwrap()
    };
    let (_server, mut ari) = enter(vec![greets_everyone(cindrue.clone())]).await;
    let received = use_object(&mut ari, cindrue.id).await;
    let shop = shop(&received);
    let profile = &shop.profile;
    let kinds = ItemType::SPELL_COMPONENTS
        | ItemType::WRITABLE
        | ItemType::CASTER
        | ItemType::PROMISSORY_NOTE
        | ItemType::MANA_STONE;
    assert_eq!(kinds.bits(), 831_488);
    assert_eq!(profile.categories, kinds);
    assert_eq!((profile.min_value, profile.max_value), (0, 1_000_000));
    assert_eq!((profile.buy_price, profile.sell_price), (0.9, 1.35));
    let goods = goods(&shop);
    let goods = goods.iter().map(|item| {
        let weenie = &item.weenie_description;
        let class = weenie.weenie_class_id.0;
        (class, weenie.name.as_str(), weenie.value.unwrap())
    });
    assert_eq!(
        goods.collect::<Vec<_>>(),
        [
            (691, "Lead Scarab", 10),
            (689, "Iron Scarab", 50),
            (686, "Copper Scarab", 100),
            (688, "Silver Scarab", 250),
            (20631, "Prismatic Taper", 22),
            (8180, "Evaporate All Magic Other", 1000),
            (8181, "Extinguish All Magic Other", 2000),
            (8182, "Cleanse All Magic Other", 3000),
            (2621, "Trade Note (100)", 100),
            (2622, "Trade Note (500)", 500),
            (2623, "Trade Note (1,000)", 1_000),
            (2624, "Trade Note (5,000)", 5_000),
            (2625, "Trade Note (10,000)", 10_000),
            (2626, "Trade Note (50,000)", 50_000),
            (2627, "Trade Note (100,000)", 100_000),
            (20628, "Trade Note (150,000)", 150_000),
            (20629, "Trade Note (200,000)", 200_000),
            (20630, "Trade Note (250,000)", 250_000),
            (8976, "Holtburg Portal Gem", 500),
        ]
    );
    let greeting: CommunicationHearDirectSpeech = read(&events(&received, TOLD)[0]);
    assert_eq!(greeting.message, "Welcome! What's your pleasure today?");
}

/// All 150 windows in the captures had these terms, and these wares in this order, among others
/// that don't exist here yet. This greeting came 43 times.
#[tokio::test]
async fn renald_sells_all_sorts_of_things() {
    let renald = temporary().into_iter().find(|it| it.id == 0x7A9B_4021);
    // Here he stands where players arrive.
    let there = vendor();
    let renald = NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        qw: there.qw,
        qz: there.qz,
        ..renald.unwrap()
    };
    let (_server, mut ari) = enter(vec![greets_everyone(renald.clone())]).await;
    let received = use_object(&mut ari, renald.id).await;
    let shop = shop(&received);
    let profile = &shop.profile;
    let kinds = ItemType::MELEE_WEAPON
        | ItemType::MISSILE_WEAPON
        | ItemType::ARMOR
        | ItemType::CLOTHING
        | ItemType::FOOD
        | ItemType::MISC
        | ItemType::CONTAINER
        | ItemType::USELESS
        | ItemType::WRITABLE
        | ItemType::KEY
        | ItemType::PROMISSORY_NOTE
        | ItemType::CRAFT_FLETCHING_INTERMEDIATE
        | ItemType::TINKERING_MATERIAL;
    assert_eq!(kinds.bits(), 0x4804_67A7);
    assert_eq!(profile.categories, kinds);
    assert_eq!((profile.min_value, profile.max_value), (0, 1_000_000));
    assert_eq!((profile.buy_price, profile.sell_price), (0.9, 1.35));
    let goods = goods(&shop);
    let goods = goods.iter().map(|item| {
        let weenie = &item.weenie_description;
        let class = weenie.weenie_class_id.0;
        (class, weenie.name.as_str(), weenie.value.unwrap())
    });
    assert_eq!(
        goods.collect::<Vec<_>>(),
        [
            (115, "Leather Boots", 1100),
            (119, "Cowl", 1010),
            (44, "Buckler", 1100),
            (258, "Apple", 7),
            (4761, "Flour", 3),
            (4746, "Water", 2),
            (4754, "Baking Pan", 50),
            (365, "Parchment", 10),
            (513, "Plain Lockpick", 200),
            (545, "Reliable Lockpick", 400),
            (20646, "Ust", 10),
            // He had none of these of his own in the captures.
            (44840, "Cloak", 49),
            (44850, "Chevron Cloak", 45),
        ]
    );
    let greeting: CommunicationHearDirectSpeech = read(&events(&received, TOLD)[0]);
    assert_eq!(greeting.message, "Welcome! What's your pleasure today?");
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
async fn a_shop_opens_once_the_player_has_walked_there() {
    let vendor = NpcRecord {
        x: 84.0,
        y: 12.6,
        ..vendor()
    };
    let (server, mut ari) = enter(vec![vendor.clone()]).await;
    let received = use_object(&mut ari, vendor.id).await;
    assert_eq!(opcodes(&received), [MOTION]);
    server.wait(1);
    let received = ari.send(stand_at(1, [84.0, 9.0, 94.005])).await;
    assert_eq!(events(&received, SHOP).len(), 1);
    assert_eq!(events(&received, USED).len(), 1);
}

/// The client closes the window if there are more than 3 m between the two, who are both
/// 0.679 m wide. In the real client, it stayed open at 4.32 m, and not from 4.38 m on.
#[tokio::test]
async fn a_shop_only_opens_where_the_client_keeps_it_open() {
    let vendor = NpcRecord {
        x: 84.0,
        y: 12.6,
        ..vendor()
    };
    let (server, mut ari) = enter(vec![vendor.clone()]).await;
    for (number, meters, opens) in [(1, 4.34, true), (2, 4.38, false), (3, 4.45, false)] {
        server.wait(5);
        let place = [84.0, 12.6 - meters, 94.005];
        ari.send(stand_at(number, place)).await;
        let received = use_object(&mut ari, vendor.id).await;
        assert_eq!(
            events(&received, SHOP).len(),
            usize::from(opens),
            "{meters}"
        );
        assert_eq!(opcodes(&received).contains(&MOTION), !opens, "{meters}");
        ari.pushed();
    }
    server.wait(1);
    let received = ari.send(stand_at(4, [84.0, 8.25, 94.005])).await;
    assert_eq!(events(&received, SHOP).len(), 1);
}

/// It would close at once.
#[tokio::test]
async fn a_shop_stays_closed_for_whoever_cannot_get_there() {
    let vendor = NpcRecord {
        x: 84.0,
        y: 12.6,
        ..vendor()
    };
    let (server, mut ari) = enter(vec![vendor.clone()]).await;
    ari.send(stand_at(1, [84.0, 7.8, 94.005])).await;
    let received = use_object(&mut ari, vendor.id).await;
    assert_eq!(opcodes(&received), [MOTION]);
    server.wait(2);
    let received = ari.woken().await;
    for (kind, times) in [(SHOP, 0), (TOLD, 0), (USED, 1)] {
        assert_eq!(events(&received, kind).len(), times);
    }
}

/// From ACE World, as no capture shows him.
#[tokio::test]
async fn jeeves_sells_dyes_and_buys_nothing() {
    let jeeves = temporary().into_iter().find(|it| it.id == 0x7018_A0B5);
    // Here he stands where players arrive.
    let there = vendor();
    let jeeves = NpcRecord {
        cell: there.cell,
        x: there.x,
        y: there.y,
        z: there.z,
        ..jeeves.unwrap()
    };
    let (_server, mut ari) = enter(vec![jeeves.clone()]).await;
    let received = use_object(&mut ari, jeeves.id).await;
    let shop = shop(&received);
    let profile = &shop.profile;
    assert_eq!(profile.categories, ItemType::empty());
    assert_eq!((profile.min_value, profile.max_value), (0, 0));
    assert_eq!((profile.buy_price, profile.sell_price), (0.0, 1.0));
    let goods = goods(&shop);
    let goods = goods.iter().map(|item| {
        let weenie = &item.weenie_description;
        let class = weenie.weenie_class_id.0;
        (class, weenie.name.as_str(), weenie.value.unwrap())
    });
    assert_eq!(
        goods.collect::<Vec<_>>(),
        [
            (8044, "Hennacin Dye Pot", 100),
            (8650, "Lapyan Dye Pot", 100),
        ]
    );
}
