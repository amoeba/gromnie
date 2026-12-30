//! What the tests about owning houses share: the cottages of Evensong Settlement, and
//! players who can buy one.

use std::sync::Arc;

use asheron_rs::enums::{GameAction, GameEvent, PropertyString, S2CMessage, WeenieError};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::ItemCreateObject;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::{FixtureRecord, temporary};
use gromnie_server_core::items::Position;
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::store::{MemoryStore, Played, Store};

use super::allegiance::{events, texts, word, words};
use super::items::read;
use super::*;

pub const BUY_HOUSE: u32 = GameAction::HouseBuyHouse as u32;
pub const PAY_RENT: u32 = GameAction::HouseRentHouse as u32;
pub const ABANDON: u32 = GameAction::HouseAbandonHouse as u32;
pub const QUERY_HOUSE: u32 = GameAction::HouseQueryHouse as u32;
pub const LIST_AVAILABLE: u32 = GameAction::HouseListAvailableHouses as u32;
pub const QUERY_LORD: u32 = GameAction::HouseQueryLord as u32;
pub const RECALL: u32 = GameAction::HouseTeleToHouse as u32;
pub const LOADED: u32 = GameAction::CharacterLoginCompleteNotification as u32;
pub const EXAMINE: u32 = GameAction::ItemAppraise as u32;
pub const AVAILABLE: u32 = GameEvent::HouseAvailableHouses as u32;
pub const HOUSE_DATA: u32 = GameEvent::HouseHouseData as u32;
pub const PROFILE: u32 = GameEvent::HouseHouseProfile as u32;
pub const STATUS: u32 = GameEvent::HouseHouseStatus as u32;
pub const TRANSACTION: u32 = GameEvent::HouseHouseTransaction as u32;
pub const ERROR: u32 = GameEvent::CommunicationWeenieError as u32;
pub const ERROR_ABOUT: u32 = GameEvent::CommunicationWeenieErrorWithString as u32;
pub const USE: u32 = GameAction::InventoryUseEvent as u32;
pub const USED: u32 = GameEvent::ItemUseDone as u32;
pub const EXAMINED: u32 = GameEvent::ItemSetAppraiseInfo as u32;
pub const OWNER: u32 = S2CMessage::QualitiesUpdateInstanceId as u32;
pub const NAME: u32 = S2CMessage::QualitiesUpdateString as u32;
pub const RESTRICTIONS: u32 = S2CMessage::HouseUpdateRestrictions as u32;
pub const POSITION: u32 = 0xF748;

pub const DAY: u64 = 24 * 60 * 60;

/// The cottage in the north of Evensong Settlement: the chest in its cellar, its house
/// object and its crystal.
pub const CHEST: u32 = 0x7B2B_3027;
pub const HOUSE: u32 = 0x7B2B_309D;
pub const CRYSTAL: u32 = 0x7B2B_30A5;
pub const NUMBER: u32 = 130;
/// In front of its door, and too far away to use the crystal.
pub const FRONT: &str = "2998075423 86 150 116 1 0";
pub const ROAD: &str = "2998075421 84 110 116 1 0";
/// The place in the settlement where retail put those who had to leave a house.
pub const EXIT: (u32, [f32; 3]) = (0xB2B3_001D, [76.5724, 118.478, 116.079]);

/// The one to the west, and a place at its crystal.
pub const OTHER_CRYSTAL: u32 = 0x7B2B_30A4;
pub const OTHER_FRONT: &str = "2998075407 43 152 116 1 0";

pub const PYREAL: u32 = 273;
pub const WRIT: u32 = 11710;
pub const IRON_HEART: u32 = 3672;

pub const CONGRATULATIONS: &str = "Congratulations!  You now own this dwelling.";

pub fn bytes(hex: &str) -> Vec<u8> {
    let digits = (0..hex.len()).step_by(2);
    digits
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// What a buyer pays with: a full price in stacks of 25,000 pyreals.
pub fn price() -> Vec<(u32, u32)> {
    let coins = std::iter::repeat_n((PYREAL, 25_000), 12);
    coins.chain([(WRIT, 1), (IRON_HEART, 1)]).collect()
}

/// A monster 1 m from those who are in `FRONT`, which kills them with one hit.
pub fn killer() -> MonsterRecord {
    let [mut drudge, ..] = monsters::temporary();
    drudge.idles.clear();
    let mut drudge = MonsterRecord {
        cell: 2_998_075_423,
        x: 87.0,
        y: 150.0,
        z: 116.0,
        melee_attack: 1000,
        home_radius: 0.0,
        ..drudge
    };
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    drudge
}

pub fn without_hooks() -> Vec<FixtureRecord> {
    let mut fixtures = temporary();
    fixtures.retain(|it| !it.name.ends_with(" Hook"));
    fixtures
}

/// A server with the cottages.
pub struct Settlement {
    pub server: Server,
    pub store: Arc<FlakyStore>,
}

impl Settlement {
    /// Without the hooks, so that tests about other things don't have to wait for them.
    pub fn new() -> Self {
        Self::with(|store| store)
    }

    pub fn with_hooks() -> Self {
        Self::with(|store| store.with_fixtures(temporary()))
    }

    pub fn with(more: impl FnOnce(MemoryStore) -> MemoryStore) -> Self {
        let store = Arc::new(FlakyStore {
            inner: more(MemoryStore::new().with_fixtures(without_hooks())),
            ..FlakyStore::default()
        });
        let server = Server::with_store(store.clone());
        Self { server, store }
    }

    /// Add a character of this level at this place.
    pub async fn add(&self, account: &str, name: &str, level: u32, place: &str) -> u32 {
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

    pub async fn place(&self, id: u32, place: &str) {
        let place = Position::from_text(place).unwrap();
        let progress = Played {
            place: Some(place),
            ..Played::default()
        };
        let saved = self.store.save_played(id, progress).await;
        saved.unwrap();
    }

    pub async fn give(&self, name: &str, items: &[(u32, u32)]) -> Vec<u32> {
        let mut ids = Vec::new();
        for (class, amount) in items {
            ids.push(self.store.give(name, *class, *amount).await);
        }
        ids
    }

    pub async fn enter(&self, account: &str, id: u32) -> (Visitor, Vec<Received>) {
        let mut player = self.server.log_in(account).await;
        let received = player.enter(id).await;
        let sequence = 0;
        let visitor = Visitor {
            player,
            sequence,
            id,
            teleports: 0,
        };
        (visitor, received)
    }

    /// Someone at this place, with nothing.
    pub async fn visitor(&self, name: &str, place: &str) -> Visitor {
        let id = self.add(name, name, 20, place).await;
        self.enter(name, id).await.0
    }

    /// Someone who can buy a house, and what they have for that.
    pub async fn buyer(&self, name: &str, place: &str) -> (Visitor, Vec<u32>) {
        let id = self.add(name, name, 20, place).await;
        let items = self.give(name, &price()).await;
        (self.enter(name, id).await.0, items)
    }

    /// Someone who has just bought the cottage.
    pub async fn owner(&self, name: &str) -> Visitor {
        let (mut owner, items) = self.buyer(name, FRONT).await;
        let received = owner.buy(CRYSTAL, &items).await;
        assert!(bought(&received), "{:?}", texts(&received));
        owner
    }

    /// Wait until the `killer` has killed them. They haven't come back yet.
    pub async fn kill(&self, visitor: &mut Visitor) {
        visitor.act(LOADED, &[]).await;
        let died = GameEvent::CombatHandleVictimNotificationEventSelf as u32;
        let dies = |_| {
            self.server.wait(1);
            self.server.world.expire(self.server.now());
            !events(&visitor.player.pushed(), died).is_empty()
        };
        assert!((0..10).any(dies), "nobody died");
    }

    /// The numbers of the houses that somebody owns, and their owners.
    pub async fn owned(&self) -> Vec<(u32, u32)> {
        let houses = self.store.owned_houses().await.unwrap();
        houses.iter().map(|it| (it.house, it.owner)).collect()
    }

    /// The same data after a restart.
    pub fn restarted(self) -> Self {
        let store = self.store;
        let mut server = Server::with_store(store.clone());
        server.world = Arc::new(gromnie_server_core::world::World::new());
        server.wait(self.server.now() as u64 - server.now() as u64);
        Self { server, store }
    }
}

pub struct Visitor {
    pub player: Player,
    pub sequence: u32,
    pub id: u32,
    /// The number of the last teleport that `pushed` or `walk` saw. The server ignores
    /// where a client says that it is until it knows that.
    pub teleports: u16,
}

impl Visitor {
    pub async fn act(&mut self, opcode: u32, data: &[u32]) -> Vec<Received> {
        self.sequence += 1;
        let data = words(&[&[self.sequence, opcode], data].concat());
        self.player.send(message(0xF7B1, &data)).await
    }

    /// Do something that only takes a name.
    pub async fn act_on(&mut self, opcode: u32, name: &str) -> Vec<Received> {
        self.sequence += 1;
        let mut data = words(&[self.sequence, opcode]);
        data.extend(string_bytes(name));
        self.player.send(message(0xF7B1, &data)).await
    }

    pub async fn buy(&mut self, crystal: u32, items: &[u32]) -> Vec<Received> {
        let count = u32::try_from(items.len()).unwrap();
        self.act(BUY_HOUSE, &[&[crystal, count], items].concat())
            .await
    }

    pub async fn pay_rent(&mut self, crystal: u32, items: &[u32]) -> Vec<Received> {
        let count = u32::try_from(items.len()).unwrap();
        self.act(PAY_RENT, &[&[crystal, count], items].concat())
            .await
    }

    /// What they read when they examine a crystal.
    pub async fn examine(&mut self, crystal: u32) -> String {
        let received = self.act(EXAMINE, &[crystal]).await;
        let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
        let mut texts = info.string_properties.unwrap().table;
        texts.remove(&PropertyString::LongDesc).unwrap()
    }

    /// Say that the character is at this place now.
    pub async fn walk(
        &mut self,
        settlement: &Settlement,
        cell: u32,
        at: [f32; 3],
    ) -> Vec<Received> {
        const AUTONOMOUS_POSITION: u32 = GameAction::MovementAutonomousPosition as u32;
        settlement.server.wait(1);
        self.sequence += 1;
        let mut data = words(&[self.sequence, AUTONOMOUS_POSITION, cell]);
        let [x, y, z] = at;
        let place = [x, y, z, 1.0, 0.0, 0.0, 0.0];
        data.extend(place.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1u16, 0, self.teleports, 0, 1, 0]; // The last two are the contact.
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        let received = self.player.send(message(0xF7B1, &data)).await;
        self.follow(&received);
        received
    }

    /// What the server sent by itself since the last time.
    pub fn pushed(&mut self) -> Vec<Received> {
        let received = self.player.pushed();
        self.follow(&received);
        received
    }

    fn follow(&mut self, received: &[Received]) {
        let mut positions = all(received, POSITION).into_iter();
        if let Some(last) = positions.rfind(|it| word(it, 0) == self.id) {
            // Behind it, there's only the number of forced positions.
            let number = &last[last.len() - 4..last.len() - 2];
            self.teleports = u16::from_le_bytes(number.try_into().unwrap());
        }
    }

    /// How many pyreals they have.
    pub async fn coins(&self, settlement: &Settlement) -> u32 {
        let items = settlement.store.list_items(self.id).await.unwrap();
        let coins = items.iter().filter(|it| it.class == PYREAL);
        coins.map(|it| it.amount).sum()
    }

    pub async fn has(&self, settlement: &Settlement) -> usize {
        let items = settlement.store.list_items(self.id).await;
        items.unwrap().len()
    }
}

pub fn bought(received: &[Received]) -> bool {
    texts(received).iter().any(|it| it == CONGRATULATIONS)
}

pub fn all(received: &[Received], kind: u32) -> Vec<Vec<u8>> {
    let all = received.iter().filter(|(opcode, _)| *opcode == kind);
    all.map(|(_, payload)| payload.clone()).collect()
}

/// The object as this client sees it.
pub fn shown(received: &[Received], id: u32) -> ItemCreateObject {
    let objects = all(received, CREATE_OBJECT);
    let mut objects = objects.iter().filter(|it| word(it, 0) == id);
    read(objects.next().expect("the object isn't there"))
}

/// Which house the client was told that it has: where its crystal is.
pub fn home(received: &[Received]) -> Option<[f32; 3]> {
    let data = events(received, HOUSE_DATA);
    let data: asheron_rs::gameevents::HouseHouseData = read(data.first()?);
    let place = data.data.position.frame.origin;
    Some([place.x, place.y, place.z])
}

pub const CRYSTAL_PLACE: [f32; 3] = [82.938, 152.199, 116.065];

/// The error that a refused buyer sees.
pub fn errors(received: &[Received]) -> Vec<u32> {
    let errors = [ERROR, ERROR_ABOUT].map(|kind| events(received, kind));
    errors.concat().iter().map(|it| word(it, 0)).collect()
}

/// Nothing happened but a refusal.
pub fn assert_refused(received: &[Received], why: &str) {
    let failed = words(&[WeenieError::HouseBuyFailed as u32]);
    assert_eq!(events(received, TRANSACTION), [failed], "{why}");
    assert!(!bought(received), "{why}");
    assert_eq!(events(received, HOUSE_DATA).len(), 0, "{why}");
}
