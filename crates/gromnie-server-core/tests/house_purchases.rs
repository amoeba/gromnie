//! Integration tests for buying a house. What the messages are compared with is from
//! a purchase in the retail captures of January 2017: a cottage with the same price.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{
    ChatFragmentType, Command, GameAction, GameEvent, PropertyInstanceId, PropertyInt,
    PropertyString, S2CMessage, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, ItemCreateObject, MovementSetObjectMovement,
};
use asheron_rs::types::MovementData;
use common::allegiance::{events, texts, word, words};
use common::items::read;
use common::*;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::temporary;
use gromnie_server_core::items::Position;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs;
use gromnie_server_core::store::{MemoryStore, Played, Store};

const BUY_HOUSE: u32 = GameAction::HouseBuyHouse as u32;
const ABANDON: u32 = GameAction::HouseAbandonHouse as u32;
const QUERY_HOUSE: u32 = GameAction::HouseQueryHouse as u32;
const QUERY_LORD: u32 = GameAction::HouseQueryLord as u32;
const RECALL: u32 = GameAction::HouseTeleToHouse as u32;
const LOADED: u32 = GameAction::CharacterLoginCompleteNotification as u32;
const EXAMINE: u32 = GameAction::ItemAppraise as u32;
const HOUSE_DATA: u32 = GameEvent::HouseHouseData as u32;
const PROFILE: u32 = GameEvent::HouseHouseProfile as u32;
const STATUS: u32 = GameEvent::HouseHouseStatus as u32;
const TRANSACTION: u32 = GameEvent::HouseHouseTransaction as u32;
const ERROR: u32 = GameEvent::CommunicationWeenieError as u32;
const ERROR_ABOUT: u32 = GameEvent::CommunicationWeenieErrorWithString as u32;
const USE: u32 = GameAction::InventoryUseEvent as u32;
const USED: u32 = GameEvent::ItemUseDone as u32;
const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
const OWNER: u32 = S2CMessage::QualitiesUpdateInstanceId as u32;
const NAME: u32 = S2CMessage::QualitiesUpdateString as u32;
const RESTRICTIONS: u32 = S2CMessage::HouseUpdateRestrictions as u32;
const POSITION: u32 = 0xF748;

const DAY: u64 = 24 * 60 * 60;

/// The cottage in the north of Evensong Settlement: its house object and its crystal.
const HOUSE: u32 = 0x7B2B_309D;
const CRYSTAL: u32 = 0x7B2B_30A5;
const NUMBER: u32 = 130;
/// In front of its door, and too far away to use the crystal.
const FRONT: &str = "2998075423 86 150 116 1 0";
const ROAD: &str = "2998075421 84 110 116 1 0";

/// The one to the west, and a place at its crystal.
const OTHER_CRYSTAL: u32 = 0x7B2B_30A4;
const OTHER_FRONT: &str = "2998075407 43 152 116 1 0";

const PYREAL: u32 = 273;
const WRIT: u32 = 11710;
const IRON_HEART: u32 = 3672;

const CONGRATULATIONS: &str = "Congratulations!  You now own this dwelling.";

fn bytes(hex: &str) -> Vec<u8> {
    let digits = (0..hex.len()).step_by(2);
    digits
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// What a buyer pays with: a full price in stacks of 25,000 pyreals.
fn price() -> Vec<(u32, u32)> {
    let coins = std::iter::repeat_n((PYREAL, 25_000), 12);
    coins.chain([(WRIT, 1), (IRON_HEART, 1)]).collect()
}

/// A server with the cottages.
struct Settlement {
    server: Server,
    store: Arc<FlakyStore>,
}

impl Settlement {
    fn new() -> Self {
        Self::with(|store| store)
    }

    fn with(more: impl FnOnce(MemoryStore) -> MemoryStore) -> Self {
        let mut store = FlakyStore::default();
        store.inner = more(MemoryStore::new().with_fixtures(temporary()));
        let store = Arc::new(store);
        let server = Server::with_store(store.clone());
        Self { server, store }
    }

    /// Add a character of this level at this place.
    async fn add(&self, account: &str, name: &str, level: u32, place: &str) -> u32 {
        let id = self.server.add(account, name).await;
        let stats = CharacterStats {
            level,
            total_experience: 1, // Not a new one, who gets a level
            ..CharacterStats::new()
        };
        self.store.save_stats(id, &stats).await.unwrap();
        self.place(id, place).await;
        id
    }

    async fn place(&self, id: u32, place: &str) {
        let place = Position::from_text(place).unwrap();
        let progress = Played {
            place: Some(place),
            ..Played::default()
        };
        let saved = self.store.save_played(id, progress).await;
        saved.unwrap();
    }

    async fn give(&self, name: &str, items: &[(u32, u32)]) -> Vec<u32> {
        let mut ids = Vec::new();
        for (class, amount) in items {
            ids.push(self.store.give(name, *class, *amount).await);
        }
        ids
    }

    async fn enter(&self, account: &str, id: u32) -> (Visitor, Vec<Received>) {
        let mut player = self.server.log_in(account).await;
        let received = player.enter(id).await;
        let sequence = 0;
        let visitor = Visitor {
            player,
            sequence,
            id,
        };
        (visitor, received)
    }

    /// Someone at this place, with nothing.
    async fn visitor(&self, name: &str, place: &str) -> Visitor {
        let id = self.add(name, name, 20, place).await;
        self.enter(name, id).await.0
    }

    /// Someone who can buy a house, and what they have for that.
    async fn buyer(&self, name: &str, place: &str) -> (Visitor, Vec<u32>) {
        let id = self.add(name, name, 20, place).await;
        let items = self.give(name, &price()).await;
        (self.enter(name, id).await.0, items)
    }

    /// Someone who has just bought the cottage.
    async fn owner(&self, name: &str) -> Visitor {
        let (mut owner, items) = self.buyer(name, FRONT).await;
        let received = owner.buy(CRYSTAL, &items).await;
        assert!(bought(&received), "{:?}", texts(&received));
        owner
    }

    /// The numbers of the houses that somebody owns, and their owners.
    async fn owned(&self) -> Vec<(u32, u32)> {
        let houses = self.store.owned_houses().await.unwrap();
        houses.iter().map(|it| (it.house, it.owner)).collect()
    }

    /// The same data after a restart.
    fn restarted(self) -> Self {
        let store = self.store;
        let mut server = Server::with_store(store.clone());
        server.world = Arc::new(gromnie_server_core::world::World::new());
        server.wait(self.server.now() as u64 - server.now() as u64);
        Self { server, store }
    }
}

struct Visitor {
    player: Player,
    sequence: u32,
    id: u32,
}

impl Visitor {
    async fn act(&mut self, opcode: u32, data: &[u32]) -> Vec<Received> {
        self.sequence += 1;
        let data = words(&[&[self.sequence, opcode], data].concat());
        self.player.send(message(0xF7B1, &data)).await
    }

    async fn buy(&mut self, crystal: u32, items: &[u32]) -> Vec<Received> {
        let count = u32::try_from(items.len()).unwrap();
        self.act(BUY_HOUSE, &[&[crystal, count], items].concat())
            .await
    }

    /// Say that the character is at this place now.
    async fn walk(&mut self, settlement: &Settlement, cell: u32, at: [f32; 3]) -> Vec<Received> {
        const AUTONOMOUS_POSITION: u32 = GameAction::MovementAutonomousPosition as u32;
        settlement.server.wait(1);
        self.sequence += 1;
        let mut data = words(&[self.sequence, AUTONOMOUS_POSITION, cell]);
        let [x, y, z] = at;
        let place = [x, y, z, 1.0, 0.0, 0.0, 0.0];
        data.extend(place.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1u16, 0, 0, 0, 1, 0]; // The last two are the contact.
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        self.player.send(message(0xF7B1, &data)).await
    }

    async fn has(&self, settlement: &Settlement) -> usize {
        let items = settlement.store.list_items(self.id).await;
        items.unwrap().len()
    }
}

fn bought(received: &[Received]) -> bool {
    texts(received).iter().any(|it| it == CONGRATULATIONS)
}

fn all(received: &[Received], kind: u32) -> Vec<Vec<u8>> {
    let all = received.iter().filter(|(opcode, _)| *opcode == kind);
    all.map(|(_, payload)| payload.clone()).collect()
}

/// The object as this client sees it.
fn shown(received: &[Received], id: u32) -> ItemCreateObject {
    let objects = all(received, CREATE_OBJECT);
    let mut objects = objects.iter().filter(|it| word(it, 0) == id);
    read(objects.next().expect("the object isn't there"))
}

/// Which house the client was told that it has: where its crystal is.
fn home(received: &[Received]) -> Option<[f32; 3]> {
    let data = events(received, HOUSE_DATA);
    let data: asheron_rs::gameevents::HouseHouseData = read(data.first()?);
    let place = data.data.position.frame.origin;
    Some([place.x, place.y, place.z])
}

const CRYSTAL_PLACE: [f32; 3] = [82.938, 152.199, 116.065];

/// The error that a refused buyer sees.
fn errors(received: &[Received]) -> Vec<u32> {
    let errors = [ERROR, ERROR_ABOUT].map(|kind| events(received, kind));
    errors.concat().iter().map(|it| word(it, 0)).collect()
}

/// Nothing happened but a refusal.
fn assert_refused(received: &[Received], why: &str) {
    let failed = words(&[WeenieError::HouseBuyFailed as u32]);
    assert_eq!(events(received, TRANSACTION), [failed], "{why}");
    assert!(!bought(received), "{why}");
    assert_eq!(events(received, HOUSE_DATA).len(), 0, "{why}");
}

/// Compared with the purchase in Verdantine's capture, whose buyer got a cottage at
/// another place.
#[tokio::test]
async fn a_player_buys_a_cottage() {
    let settlement = Settlement::new();
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    let received = ari.buy(CRYSTAL, &items).await;
    assert!(bought(&received), "{:?}", texts(&received));
    assert_eq!(ari.has(&settlement).await, 0, "the price has to be paid");
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);

    let now = settlement.server.now() as u32;
    let time = [&[PropertyInt::HousePurchaseTimestamp as u32], &[now][..]].concat();
    let ints = all(&received, S2CMessage::QualitiesPrivateUpdateInt as u32);
    assert!(ints.iter().any(|it| it[1..] == words(&time)));

    let paid = "03000000E0930400E093040011010000060050797265616C000000000100000001000000BE2D00000E0057726974206F66205265667567650F005772697473206F66205265667567650000000100000001000000580E00000A0049726F6E2048656172740000000001000000307500000000000011010000060050797265616C00000000";
    let retail = bytes(&format!(
        "60408D5860408D580100000000000000{paid}3400A3CA428023430FEBAD42DF4F20429FFA11BD000000000000000062D67FBF"
    ));
    let data = &events(&received, HOUSE_DATA)[0];
    assert_eq!(data.len(), retail.len());
    assert_eq!(data[..8], words(&[now, now]));
    assert_eq!(data[8..data.len() - 32], retail[8..data.len() - 32]);
    assert_eq!(home(&received), Some(CRYSTAL_PLACE));

    let retail = format!(
        "9E30AA7C580100006E8F03500100000014000000FFFFFFFFFFFFFFFFFFFFFFFF00000000010000000300417269000000{paid}"
    );
    let mut retail = bytes(&retail);
    retail[..12].copy_from_slice(&words(&[CRYSTAL, NUMBER, ari.id]));
    // The name is the buyer's: "Ari" has 3 letters, which fill up to 8 bytes with less.
    let profile = &events(&received, PROFILE)[0];
    let split = 40;
    assert_eq!(profile[..split], retail[..split]);
    assert_eq!(profile[profile.len() - 156..], retail[retail.len() - 156..]);

    let order = |kind: u32| {
        let is = |(opcode, payload): &Received| {
            *opcode == kind || *opcode == GAME_EVENT && word(payload, 8) == kind
        };
        received.iter().position(is).unwrap()
    };
    let order = [HOUSE_DATA, PROFILE, OWNER].map(order);
    assert!(order.is_sorted(), "{order:?}");
}

/// The messages are those of the same capture, apart from their numbers.
#[tokio::test]
async fn everyone_near_sees_who_bought_it() {
    let settlement = Settlement::new();
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    bo.player.pushed();
    let own = ari.buy(CRYSTAL, &items).await;
    let others = bo.player.pushed();
    for (who, received) in [("the buyer", own), ("a neighbour", others)] {
        let owners = all(&received, OWNER);
        let expected = [HOUSE, CRYSTAL].map(|object| {
            let key = PropertyInstanceId::HouseOwner as u32;
            words(&[object, key, ari.id])
        });
        // Retail had the object after the number, and then the property.
        let owners: Vec<_> = owners.iter().map(|it| it[1..].to_vec()).collect();
        assert_eq!(owners, expected, "{who}");

        let names = all(&received, NAME);
        assert_eq!(names.len(), 1, "{who}");
        // Unlike above, retail had the property before the object. The string starts at
        // a multiple of 4 bytes, with the opcode.
        let mut expected = words(&[PropertyString::Name as u32, CRYSTAL]);
        expected.extend([0; 3]);
        expected.extend(b"\x0D\0Ari's Cottage\0");
        assert_eq!(names[0][1..], expected, "{who}");

        let rules = all(&received, RESTRICTIONS);
        let mut retail = bytes("009630AA7C02000010000000000000000000000003");
        retail[1..5].copy_from_slice(&HOUSE.to_le_bytes());
        assert_eq!(rules.len(), 1, "{who}");
        assert_eq!(rules[0][1..], retail[1..], "{who}");

        let motions = all(&received, MOTION);
        let mut motions = motions.iter().filter(|it| word(it, 0) == CRYSTAL);
        let motion = motions.next().unwrap();
        assert_eq!(motion[10..], bytes("000000003D00020000000B000000"), "{who}");
        assert!(motions.next().is_none(), "{who}");
    }
    // Only the buyer is told the rest.
    assert_eq!(texts(&bo.player.pushed()), [""; 0]);
}

#[tokio::test]
async fn those_who_come_later_see_the_owner() {
    let settlement = Settlement::new();
    let ari = settlement.owner("Ari").await;
    let settlement = settlement.restarted();
    let id = settlement.add("Bo", "Bo", 20, FRONT).await;
    let (mut bo, received) = settlement.enter("Bo", id).await;
    let crystal = shown(&received, CRYSTAL);
    let desc = &crystal.weenie_description;
    assert_eq!(desc.name, "Ari's Cottage");
    assert_eq!(desc.owner_id.as_ref().map(|it| it.0), Some(ari.id));
    let motion = crystal.physics_description.movement_buffer.unwrap();
    assert_eq!(motion.list[8], 0x0B);
    let house = shown(&received, HOUSE).weenie_description;
    assert_eq!(house.name, "Cottage");
    assert_eq!(house.owner_id.map(|it| it.0), Some(ari.id));
    let other = shown(&received, OTHER_CRYSTAL).weenie_description;
    assert_eq!((other.name.as_str(), other.owner_id), ("Cottage", None));

    let received = bo.act(EXAMINE, &[CRYSTAL]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    let text = info.string_properties.unwrap().table;
    let text = &text[&PropertyString::LongDesc];
    assert_eq!(text, "The current maintenance has not been paid.\n");
}

#[tokio::test]
async fn a_house_is_only_sold_for_its_price() {
    let settlement = Settlement::new();
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    let (_, others) = settlement.buyer("Bo", ROAD).await;
    let without = |left_out: usize| {
        let mut items = items.clone();
        items.remove(left_out);
        items
    };
    let mut others_writ = without(12);
    others_writ.push(others[12]);
    for (why, crystal, offered) in [
        ("nothing", CRYSTAL, vec![]),
        ("25,000 pyreals less", CRYSTAL, without(0)),
        ("no Writ", CRYSTAL, without(12)),
        ("no Iron Heart", CRYSTAL, without(13)),
        ("another's Writ", CRYSTAL, others_writ),
        ("the house itself", HOUSE, items.clone()),
        ("too far away", OTHER_CRYSTAL, items.clone()),
        ("no such object", 0x7B2B_3FFF, items.clone()),
    ] {
        let received = ari.buy(crystal, &offered).await;
        assert_refused(&received, why);
        settlement.server.wait(5);
    }
    assert_eq!(ari.has(&settlement).await, items.len());
    assert_eq!(settlement.owned().await, []);
    // The client asks what it costs again after a refusal.
    let received = ari.act(QUERY_LORD, &[CRYSTAL]).await;
    let profile = events(&received, PROFILE);
    assert_eq!(profile.len(), 1);
    assert_eq!(word(&profile[0], 8), 0, "nobody owns it");
    assert!(bought(&ari.buy(CRYSTAL, &items).await));
}

#[tokio::test]
async fn unreadable_purchases_are_refused() {
    let settlement = Settlement::new();
    let mut ari = settlement.visitor("Ari", FRONT).await;
    let received = ari.act(BUY_HOUSE, &[CRYSTAL]).await;
    assert_refused(&received, "without items");
    assert!(ari.player.log().contains("UNPARSEABLE_HOUSE_PURCHASE"));
}

#[tokio::test]
async fn buyers_need_level_20() {
    let settlement = Settlement::new();
    let id = settlement.add("Ari", "Ari", 19, FRONT).await;
    let items = settlement.give("Ari", &price()).await;
    let (mut ari, _) = settlement.enter("Ari", id).await;
    let received = ari.buy(CRYSTAL, &items).await;
    assert_refused(&received, "level 19");
    let error = WeenieErrorWithString::YouMustBeAboveLevelToBuyHouse as u32;
    assert_eq!(errors(&received), [error]);
    assert_eq!(ari.has(&settlement).await, items.len());
}

#[tokio::test]
async fn a_house_has_one_owner_and_an_account_one_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let (mut bo, items) = settlement.buyer("Bo", FRONT).await;
    let received = bo.buy(CRYSTAL, &items).await;
    assert_refused(&received, "it's Ari's");
    assert_eq!(bo.has(&settlement).await, items.len());

    // Another character of the same account can't get another house.
    ari.player.log_off().await;
    let id = settlement.add("Ari", "Ari Two", 20, OTHER_FRONT).await;
    let items = settlement.give("Ari Two", &price()).await;
    let (mut two, _) = settlement.enter("Ari", id).await;
    settlement.server.wait(31 * DAY);
    let received = two.buy(OTHER_CRYSTAL, &items).await;
    assert_refused(&received, "the account has a house");
    assert!(texts(&received).contains(&"You already own a house!".to_string()));
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
}

/// The store decides: one of them pays, and the other keeps everything.
#[tokio::test]
async fn two_players_cannot_buy_the_same_house_at_once() {
    let settlement = Settlement::new();
    let (mut ari, own) = settlement.buyer("Ari", FRONT).await;
    let (mut bo, others) = settlement.buyer("Bo", FRONT).await;
    let (first, second) = tokio::join!(ari.buy(CRYSTAL, &own), bo.buy(CRYSTAL, &others));
    assert_ne!(bought(&first), bought(&second));
    let left = [ari.has(&settlement).await, bo.has(&settlement).await];
    let expected = if bought(&first) { [0, 14] } else { [14, 0] };
    assert_eq!(left, expected);
    assert_eq!(settlement.owned().await.len(), 1);
}

#[tokio::test]
async fn an_owner_abandons_a_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    bo.player.pushed();
    let received = ari.act(ABANDON, &[]).await;
    assert_eq!(texts(&received), ["You abandon your house!"]);
    let status = words(&[WeenieError::BadParam as u32]);
    assert_eq!(events(&received, STATUS), [status]);
    assert_eq!(settlement.owned().await, []);

    let seen = bo.player.pushed();
    let owners = all(&seen, OWNER);
    assert_eq!(owners.len(), 2);
    assert!(owners.iter().all(|it| word(it, 9) == 0));
    let name = &all(&seen, NAME)[0];
    assert!(name.ends_with(&string_bytes("Cottage")));
    let motions = all(&seen, MOTION);
    let motion = motions.iter().find(|it| word(it, 0) == CRYSTAL).unwrap();
    assert_eq!(motion[20], 0x0C);
    assert_eq!(all(&seen, RESTRICTIONS).len(), 1);

    let received = ari.act(ABANDON, &[]).await;
    let error = WeenieError::YouMustOwnHouseToUseCommand as u32;
    assert_eq!(errors(&received), [error]);
}

/// 30 days after the last purchase, not after losing the house.
#[tokio::test]
async fn the_next_house_has_to_wait() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    ari.act(ABANDON, &[]).await;
    ari.player.log_off().await;
    let items = settlement.give("Ari", &price()).await;
    settlement.server.wait(30 * DAY - 60);
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    let received = ari.buy(CRYSTAL, &items).await;
    assert_refused(&received, "a minute too early");
    let error = WeenieError::YouMustWaitToPurchaseHouse as u32;
    assert_eq!(errors(&received), [error]);
    settlement.server.wait(60);
    assert!(bought(&ari.buy(CRYSTAL, &items).await));
}

#[tokio::test]
async fn the_owners_other_characters_live_there_too() {
    let settlement = Settlement::new();
    let old = settlement.add("Ari", "Ari Two", 1, ROAD).await;
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", FRONT).await;
    ari.player.log_off().await;
    bo.player.pushed();

    let new = settlement.add("Ari", "Ari Three", 1, FRONT).await;
    let (mut three, received) = settlement.enter("Ari", new).await;
    let may_enter = |object: ItemCreateObject| {
        let rules = object.weenie_description.restrictions.unwrap();
        let mut table: Vec<_> = rules.permissions.table.iter().collect();
        table.sort_by_key(|(id, _)| id.0);
        let table: Vec<_> = table.iter().map(|(id, how)| (id.0, **how)).collect();
        table
    };
    let mut expected = vec![(old, 1), (new, 1)];
    expected.sort_unstable();
    assert_eq!(may_enter(shown(&received, HOUSE)), expected);
    // Those who are there already are told about the new one.
    assert_eq!(all(&bo.player.pushed(), RESTRICTIONS).len(), 1);

    let received = three.act(QUERY_HOUSE, &[]).await;
    assert_eq!(home(&received), Some(CRYSTAL_PLACE));
    // But only the owner can give it up.
    let received = three.act(ABANDON, &[]).await;
    let error = WeenieError::OnlyHouseOwnerCanUseCommand as u32;
    assert_eq!(errors(&received), [error]);
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
}

/// Where the client was told that this character is.
fn place_of(received: &[Received], id: u32) -> Option<(u32, [f32; 3])> {
    let positions = all(received, POSITION);
    let position = positions.iter().rfind(|it| word(it, 0) == id)?;
    let place = [12, 16, 20].map(|at| f32::from_bits(word(position, at)));
    Some((word(position, 8), place))
}

#[tokio::test]
async fn players_recall_to_their_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    ari.player.log_off().await;
    let far = "2847146009 84 7.1 94.005 1 0";
    settlement.place(ari.id, far).await;
    let settlement = settlement.restarted();
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    ari.act(LOADED, &[]).await;
    // As in retail, that takes 15 seconds, but no mana.
    let received = ari.act(RECALL, &[]).await;
    assert_eq!(place_of(&received, ari.id), None);
    let is_vital =
        |it: &&Received| it.0 == S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32;
    assert_eq!(received.iter().find(is_vital), None);
    let texts = all(&received, S2CMessage::CommunicationTextboxString as u32);
    let text: CommunicationTextboxString = read(&texts[0]);
    assert_eq!(
        (text.text.as_str(), text.type_),
        ("Ari is recalling home.", ChatFragmentType::Recall)
    );
    let motions = all(&received, S2CMessage::MovementSetObjectMovement as u32);
    let motion: MovementSetObjectMovement = read(motions.last().unwrap());
    let MovementData::Type0(data) = motion.movement_data else {
        panic!("not a motion");
    };
    assert_eq!(data.state.commands[0].command_id, Command::HouseRecall);
    let time = ari.player.conn.wakes_in().unwrap().as_secs_f64();
    assert!((time - 15.0).abs() < 0.001, "{time}");
    assert_eq!(
        place_of(&ari.player.wake().await, ari.id),
        Some((0xB2B3_001F, CRYSTAL_PLACE))
    );

    // Like other recalls, it has to wait for someone who's about to be a killer.
    ari.act(LOADED, &[]).await;
    ari.act(GameAction::CharacterEnterPKLite as u32, &[]).await;
    let received = ari.act(RECALL, &[]).await;
    assert_eq!(errors(&received), [WeenieError::YoureTooBusy as u32]);
    assert_eq!(place_of(&received, ari.id), None);

    let mut bo = settlement.visitor("Bo", FRONT).await;
    let received = bo.act(RECALL, &[]).await;
    let error = WeenieError::YouMustOwnHouseToUseCommand as u32;
    assert_eq!(errors(&received), [error]);
    assert_eq!(place_of(&received, bo.id), None);
    assert_eq!(bo.player.conn.wakes_in(), None);
}

#[tokio::test]
async fn a_removed_character_leaves_its_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.player.log_off().await;
    bo.player.pushed();
    let now = settlement.server.now();
    let deleted = settlement.store.delete_character("Ari", ari.id, now + 60.0);
    deleted.await.unwrap();
    settlement.server.log_in("Ari").await;
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
    settlement.server.wait(61);
    settlement.server.log_in("Ari").await;
    assert_eq!(settlement.owned().await, []);
    assert_eq!(all(&bo.player.pushed(), OWNER).len(), 2);
}

#[tokio::test]
async fn nothing_is_paid_while_the_store_fails() {
    let settlement = Settlement::new();
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    settlement.store.failing.store(true, Ordering::Relaxed);
    assert_refused(&ari.buy(CRYSTAL, &items).await, "the store fails");
    settlement.store.failing.store(false, Ordering::Relaxed);
    settlement.server.wait(5);
    let mut bo = settlement.visitor("Bo", ROAD).await;
    assert_eq!(ari.has(&settlement).await, items.len());
    assert!(bought(&ari.buy(CRYSTAL, &items).await));

    bo.player.pushed();
    settlement.store.failing.store(true, Ordering::Relaxed);
    let received = ari.act(ABANDON, &[]).await;
    assert_eq!(events(&received, STATUS).len(), 0);
    assert_eq!(all(&bo.player.pushed(), OWNER).len(), 0);
    settlement.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
}

/// The place in the settlement where retail put those who had to leave a house.
const EXIT: (u32, [f32; 3]) = (0xB2B3_001D, [76.5724, 118.478, 116.079]);

fn booted_from(owner: &str) -> String {
    format!("You have been booted out of {owner}'s house!")
}

/// Verdantine's captures have both sides of this: the buyer, and who was there.
#[tokio::test]
async fn strangers_have_to_leave_a_house_that_is_sold() {
    let settlement = Settlement::new();
    let mut inside = settlement
        .visitor("Bo", "2998075661 86.3 156 116.1 1 0")
        .await;
    let mut in_the_yard = settlement.visitor("Cy", FRONT).await;
    let mut on_the_road = settlement.visitor("Di", ROAD).await;
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    for visitor in [&mut inside, &mut in_the_yard, &mut on_the_road] {
        visitor.player.pushed();
    }
    let received = ari.buy(CRYSTAL, &items).await;
    let mut said = texts(&received);
    said.sort_unstable();
    assert_eq!(
        said,
        [
            "Booted Bo from your house.",
            "Booted Cy from your house.",
            CONGRATULATIONS
        ]
    );
    assert_eq!(place_of(&received, ari.id), None);
    for visitor in [&mut inside, &mut in_the_yard] {
        let received = visitor.player.pushed();
        assert_eq!(texts(&received), [booted_from("Ari")]);
        assert_eq!(place_of(&received, visitor.id), Some(EXIT));
        let order = [0xF7E0, 0xF751, POSITION, RESTRICTIONS];
        let order = order.map(|kind| received.iter().position(|(it, _)| *it == kind));
        assert!(order.is_sorted() && order[0].is_some(), "{order:?}");
    }
    let received = on_the_road.player.pushed();
    assert_eq!(texts(&received), [""; 0]);
    assert_eq!(place_of(&received, on_the_road.id), None);
}

/// The teleport ends the walk, and the client waits for an answer.
#[tokio::test]
async fn who_has_to_leave_a_house_does_not_walk_on() {
    let [greeter, ..] = npcs::temporary();
    let npc = npcs::NpcRecord {
        cell: 0xB2B3_001D, // The same as `ROAD`
        x: 84.0,
        y: 110.0,
        z: 116.0,
        ..greeter
    };
    let settlement = Settlement::with(|store| store.with_npcs(vec![npc.clone()]));
    let mut bo = settlement.visitor("Bo", FRONT).await;
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    bo.act(USE, &[npc.id]).await;
    assert!(bo.player.conn.wakes_in().is_some());
    ari.buy(CRYSTAL, &items).await;
    let received = bo.player.pushed();
    assert_eq!(place_of(&received, bo.id), Some(EXIT));
    assert_eq!(events(&received, USED).len(), 1);
    assert_eq!(bo.player.conn.wakes_in(), None);
}

/// Their client wouldn't show them anything there.
#[tokio::test]
async fn strangers_do_not_come_back_into_a_house_that_was_sold() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let bo = settlement.add("Bo", "Bo", 20, FRONT).await;
    let (_bo, received) = settlement.enter("Bo", bo).await;
    let own = shown(&received, bo).physics_description.position.unwrap();
    let place = own.frame.origin;
    assert_eq!((own.landcell.0, [place.x, place.y, place.z]), EXIT);

    // The owner and the account's other characters do.
    ari.player.log_off().await;
    let (mut ari, received) = settlement.enter("Ari", ari.id).await;
    let own = shown(&received, ari.id).physics_description.position;
    assert_eq!(own.unwrap().landcell.0, 0xB2B3_001F);
    ari.player.log_off().await;
    let two = settlement.add("Ari", "Ari Two", 1, FRONT).await;
    let (_two, received) = settlement.enter("Ari", two).await;
    let own = shown(&received, two).physics_description.position;
    assert_eq!(own.unwrap().landcell.0, 0xB2B3_001F);
}

/// Retail's client doesn't let them, but others could.
#[tokio::test]
async fn strangers_cannot_walk_into_a_house() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let edge = "2998075422 86 143 116 1 0";
    let mut bo = settlement.visitor("Bo", edge).await;
    settlement.server.wait(10);
    let received = bo
        .walk(&settlement, 0xB2B3_001F, [86.0, 145.0, 116.0])
        .await;
    assert_eq!(texts(&received), [booted_from("Ari")]);
    assert_eq!(place_of(&received, bo.id), Some(EXIT));

    // They can once nobody owns it.
    ari.act(ABANDON, &[]).await;
    let mut cy = settlement.visitor("Cy", edge).await;
    settlement.server.wait(10);
    let received = cy
        .walk(&settlement, 0xB2B3_001F, [86.0, 145.0, 116.0])
        .await;
    assert_eq!(texts(&received), [""; 0]);
}

/// The database did it, but its answer never came.
#[tokio::test]
async fn owners_are_right_again_after_an_answer_was_lost() {
    let settlement = Settlement::new();
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let (mut ari, items) = settlement.buyer("Ari", FRONT).await;
    bo.player.pushed();
    let lost = &settlement.store.lost_houses;
    lost.store(true, Ordering::Relaxed);
    assert_refused(&ari.buy(CRYSTAL, &items).await, "nobody knows");
    lost.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, [(NUMBER, ari.id)]);
    assert_eq!(all(&bo.player.pushed(), OWNER).len(), 2);
    let received = ari.act(QUERY_HOUSE, &[]).await;
    assert_eq!(home(&received), Some(CRYSTAL_PLACE));

    lost.store(true, Ordering::Relaxed);
    ari.act(ABANDON, &[]).await;
    lost.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, []);
    assert_free(&bo.player.pushed(), "right away");
    let received = ari.act(ABANDON, &[]).await;
    assert_eq!(
        errors(&received),
        [WeenieError::YouMustOwnHouseToUseCommand as u32]
    );
    let (mut cy, items) = settlement.buyer("Cy", FRONT).await;
    assert!(bought(&cy.buy(CRYSTAL, &items).await));
}

/// The client was told once that nobody owns the house anymore.
fn assert_free(received: &[Received], why: &str) {
    let owners = all(received, OWNER);
    let owners: Vec<u32> = owners.iter().map(|it| word(it, 9)).collect();
    assert_eq!(owners, [0, 0], "{why}");
}

#[tokio::test]
async fn a_house_is_free_after_its_owners_removal_was_not_heard_of() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.player.log_off().await;
    bo.player.pushed();
    let now = settlement.server.now();
    let deleted = settlement.store.delete_character("Ari", ari.id, now + 60.0);
    deleted.await.unwrap();
    settlement.server.wait(61);
    let lost = &settlement.store.lost_houses;
    lost.store(true, Ordering::Relaxed);
    settlement.server.log_in("Ari").await;
    lost.store(false, Ordering::Relaxed);
    assert_eq!(settlement.owned().await, []);
    let (mut cy, items) = settlement.buyer("Cy", FRONT).await;
    assert_free(&bo.player.pushed(), "once someone else logs in");
    assert!(bought(&cy.buy(CRYSTAL, &items).await));
}

#[tokio::test]
async fn a_house_is_free_if_its_owner_is_removed_while_the_first_player_enters() {
    for uses in 0.. {
        let settlement = Settlement::new();
        let mut ari = settlement.owner("Ari").await;
        ari.player.log_off().await;
        let bo = settlement.add("Bo", "Bo", 20, ROAD).await;
        let now = settlement.server.now();
        let deleted = settlement.store.delete_character("Ari", ari.id, now + 60.0);
        deleted.await.unwrap();
        let settlement = settlement.restarted();
        let mut first = settlement.server.log_in("Bo").await;
        settlement.server.wait(61);
        let Ok(entering) = settlement.store.pause_after(uses, first.enter(bo)) else {
            assert!(uses > 2, "it has to read the owners");
            break;
        };
        interrupt(entering, settlement.server.log_in("Dee")).await;
        assert_eq!(settlement.owned().await, []);
        let (mut cy, items) = settlement.buyer("Cy", FRONT).await;
        let received = cy.buy(CRYSTAL, &items).await;
        assert!(bought(&received), "after {uses} uses");
    }
}

/// Whatever the store said about a house before it was abandoned doesn't count anymore.
#[tokio::test]
async fn an_abandoned_house_stays_free_while_someone_reads_who_owned_it() {
    for uses in 0.. {
        let settlement = Settlement::new();
        let mut ari = settlement.owner("Ari").await;
        let mut bo = settlement.visitor("Bo", ROAD).await;
        // From now on, the world isn't sure who owns what.
        let lost = &settlement.store.lost_houses;
        lost.store(true, Ordering::Relaxed);
        settlement.server.log_in("Cy").await;
        lost.store(false, Ordering::Relaxed);
        bo.player.pushed();
        let login = settlement.server.log_in("Dee");
        let Ok(login) = settlement.store.pause_after(uses, login) else {
            assert!(uses > 2, "it has to read the owners");
            break;
        };
        interrupt(login, ari.act(ABANDON, &[])).await;
        assert_eq!(settlement.owned().await, []);
        let why = format!("after {uses} uses");
        assert_free(&bo.player.pushed(), &why);
    }
}

#[tokio::test]
async fn the_dead_buy_no_houses() {
    // It stands 1 m from the buyer, who is in `FRONT`.
    let [drudge, _] = monsters::temporary();
    let mut drudge = MonsterRecord {
        cell: 2_998_075_423,
        x: 87.0,
        y: 150.0,
        z: 116.0,
        melee_attack: 1000,
        ..drudge
    };
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    let settlement = Settlement::with(|store| store.with_monsters(vec![drudge]));
    let (mut buyer, items) = settlement.buyer("Ari", FRONT).await;
    buyer.act(LOADED, &[]).await;
    let died = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
    let falls = |buyer: &mut Visitor| {
        settlement.server.wait(1);
        settlement.server.world.expire(settlement.server.now());
        !events(&buyer.player.pushed(), died).is_empty()
    };
    assert!((0..10).any(|_| falls(&mut buyer)), "nobody died");
    let received = buyer.buy(CRYSTAL, &items).await;
    assert!(!bought(&received));
    assert_eq!(settlement.owned().await, []);
    assert_eq!(buyer.has(&settlement).await, items.len());
}
