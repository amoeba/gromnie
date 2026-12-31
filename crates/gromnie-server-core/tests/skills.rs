//! Integration tests for skills: `Connection`s driven with datagrams.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Barrier;

use gromnie_server_core::Connection;
use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::client_packets::PacketSealer;
use gromnie_server_core::contracts::{ContractRecord, Tracked};
use gromnie_server_core::corpses::CorpseRecord;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures::FixtureRecord;
use gromnie_server_core::hand_ins::HandIn;
use gromnie_server_core::items::books::{Page, PageChange};
use gromnie_server_core::items::deals::Deal;
use gromnie_server_core::items::inscriptions::Inscription;
use gromnie_server_core::items::placements::PlacementRecord;
use gromnie_server_core::items::store::Moved;
use gromnie_server_core::items::{Definition, GroundRow, ItemRecord, Move, NewItem};
use gromnie_server_core::looks::clothing::ClothingTables;
use gromnie_server_core::looks::tables::LookTable;
use gromnie_server_core::moderation::{Record, Report, Role, Sanctions};
use gromnie_server_core::monsters::MonsterRecord;
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::ownership::{Access, OwnedHouse, Purchase, Rent, RentPayment};
use gromnie_server_core::portals::PortalRecord;
use gromnie_server_core::recipes::RecipeRecord;
use gromnie_server_core::rooms::Rooms;
use gromnie_server_core::spells::SpellRecord;
use gromnie_server_core::stamps::Stamp;
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, Charter, FriendRecord,
    MemberRecord, MemoryStore, Oath, PassedUp, Played, Store, StoreError, WorldInfo,
};
use gromnie_server_core::treasure::DetailsRecord;
use gromnie_server_core::world::World;

#[path = "common/messages.rs"]
mod messages;
use messages::messages;

const CREATE_CHARACTER: u32 = 0xF656;
const RAISE_SKILL: u32 = 0x46;
const TRAIN_SKILL: u32 = 0x47;
const TRAIN_VITAL: u32 = 0x44;
const TRAIN_ATTRIBUTE: u32 = 0x45;

/// The ID of the first character on a new server.
const FIRST_ID: u32 = 0x5000_0001;
const CREATED: u32 = 1;
const CORRUPT: u32 = 5;
const DATABASE_DOWN: u32 = 6;

const REPLACED: &str = "Your character has entered the world from somewhere else.";

const UNTRAINED: u32 = 1;
const TRAINED: u32 = 2;
const SPECIALIZED: u32 = 3;

const SWORD: u32 = 11; // Retired
const ARCANE_LORE: u32 = 14;
const ITEM_TINKERING: u32 = 18;
const HEALING: u32 = 21;
const RUN: u32 = 24;
const LIFE_MAGIC: u32 = 33;
const WAR_MAGIC: u32 = 34;
const COOKING: u32 = 39;
const SALVAGING: u32 = 40;
const VOID_MAGIC: u32 = 43;
const SHIELD: u32 = 48;

// ---------- datagram constructors ----------

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = (s.len() as i16).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = words(&[2, flags, 0, 0]); // sequence, flags, checksum, id, time
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

fn login_request(account: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    body.extend(words(&[100, 2, 0, 0])); // length, auth type, flags, sequence
    body.extend(string_bytes(account));
    body.extend(words(&[0, 3])); // account to log in as, size of the password
    body.extend_from_slice(b"\x02pw\0"); // packed length + password + padding
    packet(0x0001_0000, &body)
}

fn message(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let data = [&opcode.to_le_bytes(), payload].concat();
    let fragments = data.chunks(448);
    let count = fragments.len() as u16;
    let mut body = Vec::new();
    for (index, data) in fragments.enumerate() {
        body.extend(words(&[1, 0])); // fragment sequence, id
        for value in [count, 16 + data.len() as u16, index as u16, 0xA] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        body.extend_from_slice(data);
    }
    packet(4, &body)
}

fn game_action(opcode: u32, values: &[u32]) -> Vec<u8> {
    message(0xF7B1, &[words(&[0, opcode]), words(values)].concat())
}

/// What a client sends to create a character with one class for each skill.
fn creation(account: &str, name: &str, heritage: u32, classes: &[u32]) -> Vec<u8> {
    let mut payload = string_bytes(account);
    payload.extend(words(&[1, heritage, 1]));
    payload.extend([0; 14 * 4 + 6 * 8 + 4]); // Looks and template
    payload.extend([10u32; 6].map(u32::to_le_bytes).concat()); // Attributes
    payload.extend([0; 2 * 4]); // Slot and class
    payload.extend(words(&[classes.len() as u32]));
    payload.extend(words(classes));
    payload.extend(string_bytes(name));
    payload.extend(words(&[0, 0, 0, 0]));
    message(CREATE_CHARACTER, &payload)
}

/// The classes that the retail client sends if the player chooses these.
fn choose(choices: &[(u32, u32)]) -> Vec<u32> {
    let real = [
        6, 7, 14, 15, 16, 18, 19, 20, 21, 22, 23, 24, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37,
        38, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 54,
    ];
    let mut classes = vec![0; 55];
    for id in real {
        classes[id] = UNTRAINED;
    }
    for id in [14, 15, 22, 24, 36, 40] {
        classes[id] = TRAINED; // Free
    }
    for (id, class) in choices {
        classes[*id as usize] = *class;
    }
    classes
}

// ---------- harness ----------

type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

/// A store where writing can fail, or where another server gets in first.
#[derive(Default)]
struct TestStore {
    inner: MemoryStore,
    read_only: AtomicBool,
    /// What someone else writes just before the next write.
    rival: Mutex<Option<CharacterStats>>,
    /// Makes the next write wait here twice.
    pause: Mutex<Option<Arc<Barrier>>>,
    writes: AtomicU64,
}

impl TestStore {
    async fn stats(&self) -> CharacterStats {
        self.inner.get_stats(FIRST_ID).await.unwrap().unwrap()
    }
}

impl Store for TestStore {
    fn get_stats(&self, id: u32) -> StoreFuture<'_, Option<CharacterStats>> {
        self.inner.get_stats(id)
    }

    fn save_stats<'a>(&'a self, id: u32, stats: &'a CharacterStats) -> StoreFuture<'a, ()> {
        self.inner.save_stats(id, stats)
    }

    fn replace_stats<'a>(
        &'a self,
        id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            self.writes.fetch_add(1, Ordering::Relaxed);
            if self.read_only.load(Ordering::Relaxed) {
                return Err(StoreError::new("read-only"));
            }
            let pause = self.pause.lock().unwrap().take();
            if let Some(barrier) = pause {
                barrier.wait().await;
                barrier.wait().await;
            }
            let rival = self.rival.lock().unwrap().take();
            if let Some(stats) = rival {
                self.inner.save_stats(id, &stats).await?;
            }
            self.inner.replace_stats(id, old, new).await
        })
    }

    fn get_account<'a>(&'a self, name: &'a str) -> StoreFuture<'a, Option<AccountRecord>> {
        self.inner.get_account(name)
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        hash: &'a str,
        created_at: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.create_account(name, hash, created_at)
    }

    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> StoreFuture<'a, bool> {
        self.inner
            .create_linked_account(name, hash, created_at, did)
    }

    fn get_did<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Option<String>> {
        self.inner.get_did(account)
    }

    fn use_ticket<'a>(&'a self, id: &'a str, expires: f64, forget: f64) -> StoreFuture<'a, bool> {
        self.inner.use_ticket(id, expires, forget)
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> StoreFuture<'a, AddCharacter> {
        if self.read_only.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("read-only")) });
        }
        self.inner
            .create_character(account, name, setup, created_at, stats, items)
    }

    fn list_characters<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Vec<CharacterRecord>> {
        self.inner.list_characters(account)
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> StoreFuture<'a, Option<CharacterRecord>> {
        self.inner.find_character(key)
    }

    fn recipes(&self) -> StoreFuture<'_, Vec<RecipeRecord>> {
        self.inner.recipes()
    }

    fn spells(&self) -> StoreFuture<'_, Vec<SpellRecord>> {
        self.inner.spells()
    }

    fn npcs(&self) -> StoreFuture<'_, Vec<NpcRecord>> {
        self.inner.npcs()
    }

    fn monsters(&self) -> StoreFuture<'_, Vec<MonsterRecord>> {
        self.inner.monsters()
    }

    fn treasure_details(&self) -> StoreFuture<'_, Vec<DetailsRecord>> {
        self.inner.treasure_details()
    }

    fn fixtures(&self) -> StoreFuture<'_, Vec<FixtureRecord>> {
        self.inner.fixtures()
    }

    fn owned_houses(&self) -> StoreFuture<'_, Vec<OwnedHouse>> {
        self.inner.owned_houses()
    }

    fn last_house_purchase<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Option<u32>> {
        self.inner.last_house_purchase(account)
    }

    fn buy_house<'a>(&'a self, id: u32, purchase: &'a Purchase) -> StoreFuture<'a, bool> {
        self.inner.buy_house(id, purchase)
    }

    fn abandon_house(&self, id: u32) -> StoreFuture<'_, Option<u32>> {
        self.inner.abandon_house(id)
    }

    fn pay_rent<'a>(&'a self, payer: u32, payment: &'a RentPayment) -> StoreFuture<'a, bool> {
        self.inner.pay_rent(payer, payment)
    }

    fn collect_rent<'a>(&'a self, rent: &'a Rent, next: u32) -> StoreFuture<'a, bool> {
        self.inner.collect_rent(rent, next)
    }

    fn lose_house<'a>(&'a self, rent: &'a Rent) -> StoreFuture<'a, bool> {
        self.inner.lose_house(rent)
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> StoreFuture<'a, bool> {
        self.inner.set_house_access(house, owner, before, after)
    }

    fn forget_loss(&self, id: u32) -> StoreFuture<'_, bool> {
        self.inner.forget_loss(id)
    }

    fn corpses(&self) -> StoreFuture<'_, Vec<CorpseRecord>> {
        self.inner.corpses()
    }

    fn add_corpse<'a>(&'a self, corpse: &'a CorpseRecord) -> StoreFuture<'a, ()> {
        self.inner.add_corpse(corpse)
    }

    fn remove_corpse(&self, id: u32) -> StoreFuture<'_, ()> {
        self.inner.remove_corpse(id)
    }

    fn portals(&self) -> StoreFuture<'_, Vec<PortalRecord>> {
        self.inner.portals()
    }

    fn clothing(&self, ids: Vec<u32>) -> StoreFuture<'_, ClothingTables> {
        self.inner.clothing(ids)
    }

    fn look_table(&self, heritage: u32, gender: u32) -> StoreFuture<'_, Option<LookTable>> {
        self.inner.look_table(heritage, gender)
    }

    fn rooms(&self, landblock: u16) -> StoreFuture<'_, Option<Rooms>> {
        self.inner.rooms(landblock)
    }

    fn has_rooms(&self) -> StoreFuture<'_, bool> {
        self.inner.has_rooms()
    }

    fn world_info(&self) -> StoreFuture<'_, WorldInfo> {
        self.inner.world_info()
    }

    fn save_played(&self, id: u32, progress: Played) -> StoreFuture<'_, Played> {
        self.inner.save_played(id, progress)
    }

    fn get_role<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Role> {
        self.inner.get_role(account)
    }

    fn get_sanctions<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Sanctions> {
        self.inner.get_sanctions(account)
    }

    fn moderate<'a>(&'a self, role: Role, record: &'a Record) -> StoreFuture<'a, bool> {
        self.inner.moderate(role, record)
    }

    fn add_report<'a>(&'a self, report: &'a Report) -> StoreFuture<'a, ()> {
        self.inner.add_report(report)
    }

    fn recent_reports(&self) -> StoreFuture<'_, Vec<Report>> {
        self.inner.recent_reports()
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        delete_at: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.delete_character(account, id, delete_at)
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        now: f64,
    ) -> StoreFuture<'a, bool> {
        self.inner.restore_character(account, id, now)
    }

    fn remove_deleted(&self, now: f64) -> StoreFuture<'_, Vec<u32>> {
        self.inner.remove_deleted(now)
    }

    fn allegiance_members(&self) -> StoreFuture<'_, Vec<MemberRecord>> {
        self.inner.allegiance_members()
    }

    fn swear(&self, vassal: u32, oath: Oath) -> StoreFuture<'_, Option<u32>> {
        self.inner.swear(vassal, oath)
    }

    fn waiting_experience(&self, id: u32) -> StoreFuture<'_, u32> {
        self.inner.waiting_experience(id)
    }

    fn collect_experience<'a>(
        &'a self,
        id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> StoreFuture<'a, bool> {
        self.inner.collect_experience(id, old, new, experience)
    }

    fn pass_up<'a>(&'a self, passed: &'a [PassedUp]) -> StoreFuture<'a, ()> {
        self.inner.pass_up(passed)
    }

    fn allegiance_charters(&self) -> StoreFuture<'_, Vec<(u32, Charter)>> {
        self.inner.allegiance_charters()
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> StoreFuture<'a, bool> {
        self.inner.change_allegiance(monarch, charter, ended)
    }

    fn break_oath(&self, vassal: u32, patron: u32) -> StoreFuture<'_, bool> {
        self.inner.break_oath(vassal, patron)
    }

    fn list_items(&self, id: u32) -> StoreFuture<'_, Vec<ItemRecord>> {
        self.inner.list_items(id)
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> StoreFuture<'a, Vec<(u32, ItemRecord)>> {
        self.inner.list_items_of(containers)
    }

    fn item_definitions<'a>(&'a self, classes: &'a [u32]) -> StoreFuture<'a, Vec<Definition>> {
        self.inner.item_definitions(classes)
    }

    fn book_pages(&self, class: u32) -> StoreFuture<'_, Vec<Page>> {
        self.inner.book_pages(class)
    }

    fn ground_items(&self) -> StoreFuture<'_, Vec<GroundRow>> {
        self.inner.ground_items()
    }

    fn remove_ground_items<'a>(&'a self, ids: &'a [u32]) -> StoreFuture<'a, ()> {
        self.inner.remove_ground_items(ids)
    }

    fn inscription(&self, item: u32) -> StoreFuture<'_, Option<Inscription>> {
        self.inner.inscription(item)
    }

    fn written_items<'a>(&'a self, owners: &'a [u32]) -> StoreFuture<'a, Vec<u32>> {
        self.inner.written_items(owners)
    }

    fn inscribe<'a>(&'a self, item: u32, inscription: &'a Inscription) -> StoreFuture<'a, bool> {
        self.inner.inscribe(item, inscription)
    }

    fn item_pages(&self, item: u32) -> StoreFuture<'_, Vec<Page>> {
        self.inner.item_pages(item)
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> StoreFuture<'a, bool> {
        self.inner.change_page(owner, item, page, change)
    }

    fn move_items<'a>(&'a self, id: u32, planned: &'a Move) -> StoreFuture<'a, Option<Moved>> {
        self.inner.move_items(id, planned)
    }

    fn make_deal<'a>(&'a self, id: u32, deal: &'a Deal) -> StoreFuture<'a, Option<Moved>> {
        self.inner.make_deal(id, deal)
    }

    fn item_placements(&self) -> StoreFuture<'_, Vec<PlacementRecord>> {
        self.inner.item_placements()
    }

    fn contracts(&self) -> StoreFuture<'_, Vec<ContractRecord>> {
        self.inner.contracts()
    }
    fn tracked(&self, id: u32) -> StoreFuture<'_, Tracked> {
        self.inner.tracked(id)
    }
    fn abandon_contract(&self, id: u32, contract: u32) -> StoreFuture<'_, ()> {
        self.inner.abandon_contract(id, contract)
    }
    fn stamp<'a>(&'a self, id: u32, quest: &'a str) -> StoreFuture<'a, Option<Stamp>> {
        self.inner.stamp(id, quest)
    }

    fn count_kill<'a>(
        &'a self,
        id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> StoreFuture<'a, Option<u32>> {
        self.inner.count_kill(id, quest, goal, begins, now)
    }

    fn hand_in<'a>(&'a self, id: u32, hand_in: &'a HandIn) -> StoreFuture<'a, Option<Moved>> {
        self.inner.hand_in(id, hand_in)
    }

    fn list_friends(&self, id: u32) -> StoreFuture<'_, Vec<FriendRecord>> {
        self.inner.list_friends(id)
    }

    fn add_friend<'a>(
        &'a self,
        id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> StoreFuture<'a, AddFriend> {
        self.inner.add_friend(id, friend, limit)
    }

    fn remove_friend(&self, id: u32, friend: u32) -> StoreFuture<'_, ()> {
        self.inner.remove_friend(id, friend)
    }

    fn clear_friends(&self, id: u32) -> StoreFuture<'_, ()> {
        self.inner.clear_friends(id)
    }
}

/// A skill as the client is told about it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Skill {
    id: u32,
    ranks: u16,
    class: u32,
    experience: u32,
    innate: u32,
}

impl Skill {
    fn read(bytes: &[u8]) -> Self {
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let u16_at = |at: usize| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
        assert_eq!(u16_at(6), 1);
        assert_eq!(bytes[20..32], [0; 12], "last use");
        Self {
            id: u32_at(0),
            ranks: u16_at(4),
            class: u32_at(8),
            experience: u32_at(12),
            innate: u32_at(16),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// An update's number, and the skill.
    Skill(u8, Skill),
    Credits(u8, u32),
    Experience(i64),
    Text(String),
    /// The answer to a request for a character.
    Creation(u32),
    /// Login_PlayerDescription: all credits, those left, and the skills.
    Description(u32, u32, Vec<Skill>),
}

fn read(datagrams: &[Vec<u8>]) -> Vec<Seen> {
    let read = |(opcode, payload): (u32, Vec<u8>)| {
        let u32_at = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
        Some(match opcode {
            0x2DD => {
                assert_eq!(payload.len(), 33);
                Seen::Skill(payload[0], Skill::read(&payload[1..]))
            }
            0x2CD if u32_at(1) == 24 => Seen::Credits(payload[0], u32_at(5)),
            0x2CF if u32_at(1) == 2 => {
                Seen::Experience(i64::from_le_bytes(payload[5..13].try_into().unwrap()))
            }
            0xF7E0 => {
                let length = usize::from(u16::from_le_bytes([payload[0], payload[1]]));
                Seen::Text(String::from_utf8(payload[2..2 + length].to_vec()).unwrap())
            }
            0xF643 => Seen::Creation(u32_at(0)),
            0xF7B0 if u32_at(8) == 0x13 => {
                let property = |id: u32| {
                    // The table of integers comes first, after 12 bytes of
                    // header, the event's flags and the type.
                    let count = u32_at(20) & 0xFFFF;
                    let entries = (0..count as usize).map(|i| 24 + i * 8);
                    entries
                        .clone()
                        .find(|at| u32_at(*at) == id)
                        .map(|at| u32_at(at + 4))
                        .unwrap()
                };
                // The table of skills starts with how many there are, and 32.
                let start = payload.windows(4).position(|w| w == [38, 0, 32, 0]);
                let (skills, _) = payload[start.unwrap() + 4..][..38 * 32].as_chunks::<32>();
                Seen::Description(
                    property(23),
                    property(24),
                    skills.iter().map(|skill| Skill::read(skill)).collect(),
                )
            }
            _ => return None,
        })
    };
    messages(datagrams).into_iter().filter_map(read).collect()
}

struct Player {
    conn: Connection,
    sealer: PacketSealer,
    store: Arc<TestStore>,
    clock: Arc<AtomicU64>,
    logs: Arc<Mutex<Vec<String>>>,
}

impl Player {
    /// Someone who has logged in to an account called "player".
    async fn connect(store: &Arc<TestStore>, world: &Arc<World>) -> Self {
        let clock = Arc::new(AtomicU64::new(1000));
        let now = clock.clone();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let log = logs.clone();
        let conn = Connection::new(
            move || now.load(Ordering::Relaxed) as f64,
            move |line| log.lock().unwrap().push(line.to_string()),
            store.clone(),
        );
        let mut player = Self {
            conn: conn.with_world(world.clone()),
            sealer: PacketSealer::default(),
            store: store.clone(),
            clock,
            logs,
        };
        player.send(login_request("player")).await;
        player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
        player.send(message(0xF7E6, &[])).await;
        player
    }

    async fn new() -> Self {
        Self::connect(&Arc::default(), &Arc::default()).await
    }

    /// Someone in the world as a new character with these skills.
    async fn with_skills(choices: &[(u32, u32)]) -> (Self, Vec<Seen>) {
        let mut player = Self::new().await;
        assert_eq!(player.create(1, &choose(choices)).await, CREATED);
        let seen = player.enter().await;
        (player, seen)
    }

    async fn send(&mut self, datagram: Vec<u8>) -> Vec<Seen> {
        let datagram = self.sealer.seal(&datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        read(&replies)
    }

    async fn act(&mut self, opcode: u32, skill: u32, amount: u32) -> Vec<Seen> {
        self.send(game_action(opcode, &[skill, amount])).await
    }

    async fn create(&mut self, heritage: u32, classes: &[u32]) -> u32 {
        let seen = self
            .send(creation("player", "Hero", heritage, classes))
            .await;
        match seen[..] {
            [Seen::Creation(answer)] => answer,
            _ => panic!("{seen:?}"),
        }
    }

    async fn enter(&mut self) -> Vec<Seen> {
        self.send(message(0xF7C8, &[])).await;
        let mut payload = words(&[FIRST_ID]);
        payload.extend(string_bytes("player"));
        self.send(message(0xF657, &payload)).await
    }

    fn logged(&self, text: &str) -> bool {
        self.logs
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(text))
    }
}

fn description(seen: &[Seen]) -> (u32, u32, &[Skill]) {
    let found = seen.iter().find_map(|seen| match seen {
        Seen::Description(total, left, skills) => Some((*total, *left, &skills[..])),
        _ => None,
    });
    found.unwrap()
}

fn skill(seen: &[Seen], id: u32) -> Skill {
    let (_, _, skills) = description(seen);
    *skills.iter().find(|skill| skill.id == id).unwrap()
}

fn text(text: &str) -> Seen {
    Seen::Text(text.to_string())
}

const fn untrained(id: u32) -> Skill {
    Skill {
        id,
        ranks: 0,
        class: UNTRAINED,
        experience: 0,
        innate: 0,
    }
}

// ---------- tests ----------

#[tokio::test]
async fn new_characters_have_the_skills_that_they_chose() {
    let (_, seen) = Player::with_skills(&[(HEALING, TRAINED), (LIFE_MAGIC, SPECIALIZED)]).await;

    // Everyone starts with 52. Healing is 6 and Life Magic is 20. Entering
    // the world for the first time gives level 2, and with it a credit.
    let (total, left, skills) = description(&seen);
    assert_eq!((total, left), (53, 53 - 26));
    assert_eq!(skills.len(), 38, "every skill that isn't retired");
    let order: Vec<_> = skills.iter().map(|s| (s.id % 32, s.id)).collect();
    assert!(order.is_sorted(), "in buckets: {order:?}");

    let trained = |id| Skill {
        id,
        ranks: 5,
        class: TRAINED,
        experience: 526,
        innate: 0,
    };
    assert_eq!(skill(&seen, HEALING), trained(HEALING));
    assert_eq!(skill(&seen, RUN), trained(RUN), "it's free");
    assert_eq!(skill(&seen, SHIELD), untrained(SHIELD));
    let life_magic = Skill {
        id: LIFE_MAGIC,
        ranks: 0,
        class: SPECIALIZED,
        experience: 0,
        innate: 10,
    };
    assert_eq!(skill(&seen, LIFE_MAGIC), life_magic);
}

#[tokio::test]
async fn players_train_skills_and_put_experience_into_them() {
    let (mut player, _) = Player::with_skills(&[]).await;

    let mut cooking = Skill {
        class: TRAINED,
        ..untrained(COOKING)
    };
    assert_eq!(
        player.act(TRAIN_SKILL, COOKING, 4).await,
        [
            Seen::Skill(1, cooking),
            Seen::Credits(1, 49),
            text("Cooking trained. You now have 49 credits available."),
        ]
    );

    // The first rank takes 58 and the second another 80. Coordination and
    // Focus are 10 each, so they add 20 / 3 = 7.
    (cooking.ranks, cooking.experience) = (1, 58);
    assert_eq!(
        player.act(RAISE_SKILL, COOKING, 58).await,
        [
            Seen::Experience(942),
            Seen::Skill(2, cooking),
            text("Your base Cooking skill is now 8!"),
        ]
    );
    // Experience that doesn't make a rank counts towards it.
    cooking.experience = 137;
    assert_eq!(
        player.act(RAISE_SKILL, COOKING, 79).await,
        [Seen::Experience(863), Seen::Skill(3, cooking)]
    );
    (cooking.ranks, cooking.experience) = (2, 138);
    let seen = player.act(RAISE_SKILL, COOKING, 1).await;
    assert_eq!(seen[1], Seen::Skill(4, cooking));

    // It's all still there the next time.
    let mut again = Player::connect(&player.store, &Arc::default()).await;
    let seen = again.enter().await;
    assert_eq!(skill(&seen, COOKING), cooking);
    assert_eq!(description(&seen).1, 49);
}

#[tokio::test]
async fn shield_can_be_trained() {
    let (mut player, _) = Player::with_skills(&[]).await;
    let seen = player.act(TRAIN_SKILL, SHIELD, 2).await;
    assert!(matches!(
        seen[0],
        Seen::Skill(
            1,
            Skill {
                id: SHIELD,
                class: TRAINED,
                ..
            }
        )
    ));
}

#[tokio::test]
async fn impossible_characters_are_refused() {
    let mut player = Player::new().await;
    // 28 + 28 + 0
    let too_expensive = choose(&[(WAR_MAGIC, SPECIALIZED), (VOID_MAGIC, SPECIALIZED)]);
    let mut too_few = choose(&[]);
    too_few.pop();
    let mut too_many = choose(&[]);
    too_many.push(0);
    for (classes, why) in [
        (too_expensive.clone(), "TooExpensive(56)"),
        (vec![SPECIALIZED; 55], "NoSuchSkill(0)"),
        (vec![TRAINED], "WrongNumber(1)"),
        (too_few, "WrongNumber(54)"),
        (too_many, "WrongNumber(56)"),
        (choose(&[(0, TRAINED)]), "NoSuchSkill(0)"),
        (choose(&[(SWORD, TRAINED)]), "NoSuchSkill(11)"),
        (
            choose(&[(HEALING, 4)]),
            "NoSuchClass { skill: 21, class: 4 }",
        ),
        (choose(&[(RUN, u32::MAX)]), "NoSuchClass"),
        (
            choose(&[(ITEM_TINKERING, SPECIALIZED)]),
            "CannotSpecialize(18)",
        ),
        (choose(&[(SALVAGING, SPECIALIZED)]), "CannotSpecialize(40)"),
    ] {
        assert_eq!(player.create(1, &classes).await, CORRUPT, "{why}");
        assert!(player.logged(why), "{why}");
    }
    let characters = player.store.list_characters("player").await.unwrap();
    assert_eq!(characters, [], "none of them exist");

    // Olthoi start with 68 credits. An unknown heritage doesn't get more
    // than others.
    assert_eq!(player.create(999, &too_expensive).await, CORRUPT);
    assert_eq!(player.create(12, &too_expensive).await, CREATED);
    let seen = player.enter().await;
    let (total, left, _) = description(&seen);
    assert_eq!((total, left), (69, 69 - 56));
}

#[tokio::test]
async fn all_credits_can_be_spent_but_not_more() {
    // 28 + 20 + 4 = 52
    let exactly = [
        (WAR_MAGIC, SPECIALIZED),
        (LIFE_MAGIC, SPECIALIZED),
        (COOKING, TRAINED),
    ];
    let (mut player, seen) = Player::with_skills(&exactly).await;
    assert_eq!(description(&seen).1, 1, "from level 2");

    let before = player.store.stats().await;
    assert_eq!(
        player.act(TRAIN_SKILL, SHIELD, 2).await,
        [
            Seen::Skill(1, untrained(SHIELD)),
            Seen::Credits(1, 1),
            text("Failed to train Shield! You now have 1 credits available."),
        ]
    );
    assert_eq!(player.store.stats().await, before);
}

#[tokio::test]
async fn the_server_decides_what_can_be_trained_and_for_how_much() {
    let (mut player, _) = Player::with_skills(&[(LIFE_MAGIC, SPECIALIZED)]).await;
    let before = player.store.stats().await;

    for (id, credits) in [
        (COOKING, 0),
        (COOKING, 3),
        (COOKING, 5),
        (COOKING, u32::MAX),
        (COOKING, -4i32 as u32),
        (RUN, 0),         // Everyone has it already
        (ARCANE_LORE, 4), // This too, whatever the client's data files say
        (LIFE_MAGIC, 12), // Specialized
    ] {
        let seen = player.act(TRAIN_SKILL, id, credits).await;
        assert!(matches!(seen[0], Seen::Skill(_, Skill { id: about, .. }) if about == id));
        assert!(matches!(&seen[2], Seen::Text(text) if text.starts_with("Failed to train")));
    }
    // Numbers that aren't a skill, or not anymore
    for id in [0, SWORD, 17, 42, 53, 55, 256 + COOKING, u32::MAX] {
        for action in [TRAIN_SKILL, RAISE_SKILL] {
            assert_eq!(player.act(action, id, 4).await, [], "{id}");
        }
        player.clock.fetch_add(1, Ordering::Relaxed);
    }
    // Too short
    assert_eq!(player.send(game_action(TRAIN_SKILL, &[COOKING])).await, []);
    assert_eq!(player.send(game_action(RAISE_SKILL, &[])).await, []);

    assert_eq!(player.store.stats().await, before);
}

#[tokio::test]
async fn replaying_a_request_does_not_repeat_it() {
    let (mut player, _) = Player::with_skills(&[]).await;
    player.act(TRAIN_SKILL, COOKING, 4).await;
    let trained = player.store.stats().await;
    let seen = player.act(TRAIN_SKILL, COOKING, 4).await;
    assert_eq!(seen[1], Seen::Credits(2, 49), "still");
    assert_eq!(player.store.stats().await, trained);

    // Each of these is paid for, until there's too little left.
    for left in [400, 400, 400] {
        let seen = player.act(RAISE_SKILL, COOKING, 600).await;
        assert_eq!(seen[0], Seen::Experience(left));
    }
    let skill = player.store.stats().await.skills.get(COOKING).cloned();
    assert_eq!(skill.unwrap().experience_spent, 600);
}

#[tokio::test]
async fn experience_only_goes_where_it_can() {
    let (mut player, _) = Player::with_skills(&[(HEALING, TRAINED)]).await;
    let before = player.store.stats().await;
    for (id, amount) in [
        (HEALING, 0),
        (HEALING, 1001),
        (HEALING, u32::MAX),
        (COOKING, 58), // Untrained
    ] {
        let seen = player.act(RAISE_SKILL, id, amount).await;
        assert_eq!(seen[0], Seen::Experience(1000), "{id} {amount}");
        assert_eq!(seen.len(), 2, "no praise: {seen:?}");
        assert_eq!(player.store.stats().await, before);
    }
}

#[tokio::test]
async fn skills_have_a_highest_rank() {
    let (mut player, _) = Player::with_skills(&[(LIFE_MAGIC, SPECIALIZED)]).await;
    let mut stats = player.store.stats().await;
    stats.available_experience = 10_000_000_000;
    player.store.save_stats(FIRST_ID, &stats).await.unwrap();

    for (id, most, ranks, already, name, level) in [
        // Quickness, and then (Focus + Self) / 4
        (RUN, 4_203_819_496, 208, 526, "Run", 10 + 208),
        (
            LIFE_MAGIC,
            4_100_490_438,
            226,
            0,
            "Life Magic",
            5 + 226 + 10,
        ),
    ] {
        let before = player.store.stats().await;
        player.act(RAISE_SKILL, id, most - already + 1).await;
        assert_eq!(player.store.stats().await, before, "too much for {name}");

        let seen = player.act(RAISE_SKILL, id, most - already).await;
        assert!(
            matches!(seen[1], Seen::Skill(_, skill) if skill.ranks == ranks && skill.experience == most),
            "{seen:?}"
        );
        let reached =
            format!("Your base {name} skill is now {level} and has reached its upper limit!");
        assert_eq!(seen[2], Seen::Text(reached));

        let before = player.store.stats().await;
        player.act(RAISE_SKILL, id, 1).await;
        assert_eq!(player.store.stats().await, before);
    }
}

#[tokio::test]
async fn nothing_is_spent_or_gained_if_saving_fails() {
    let (mut player, _) = Player::with_skills(&[]).await;
    let before = player.store.stats().await;
    player.store.read_only.store(true, Ordering::Relaxed);
    for (action, amount) in [(TRAIN_SKILL, 4), (RAISE_SKILL, 58)] {
        let id = if action == TRAIN_SKILL { COOKING } else { RUN };
        assert_eq!(
            player.act(action, id, amount).await,
            [text("Your training couldn't be saved. Try again.")]
        );
    }
    let seen = player.act(TRAIN_ATTRIBUTE, 1, 100).await;
    assert_eq!(seen, [], "attributes neither");
    assert_eq!(player.store.stats().await, before);

    // It works again when the store does.
    player.store.read_only.store(false, Ordering::Relaxed);
    let seen = player.act(RAISE_SKILL, RUN, 178).await;
    assert_eq!(seen[0], Seen::Experience(822));
}

#[tokio::test]
async fn characters_are_not_created_without_their_skills() {
    let mut player = Player::new().await;
    player.store.read_only.store(true, Ordering::Relaxed);
    let answer = player.create(1, &choose(&[(HEALING, TRAINED)])).await;
    assert_eq!(answer, DATABASE_DOWN);
    assert_eq!(player.store.list_characters("player").await.unwrap(), []);
}

#[tokio::test]
async fn new_characters_are_stored_with_their_title_at_once() {
    let mut player = Player::new().await;
    assert_eq!(player.create(1, &choose(&[])).await, CREATED);
    let titles = serde_json::to_value(player.store.stats().await.titles).unwrap();
    assert!(!titles["earned"].as_array().unwrap().is_empty());
    assert_eq!(player.store.writes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn servers_that_share_a_store_cannot_spend_the_same_experience() {
    let (mut player, _) = Player::with_skills(&[]).await;

    // Someone else spends 900 of the 1000 after this connection has looked.
    let mut rival = player.store.stats().await;
    rival.train_attribute(0, 600).unwrap();
    rival.train_attribute(1, 300).unwrap();
    assert_eq!(rival.available_experience, 100);
    *player.store.rival.lock().unwrap() = Some(rival.clone());
    let seen = player.act(RAISE_SKILL, RUN, 178).await;
    assert_eq!(seen[0], Seen::Experience(100));
    assert_eq!(player.store.stats().await, rival, "nothing is lost either");

    // The same for credits, and for training an attribute.
    let healing = gromnie_server_core::skills::info(HEALING).unwrap();
    rival.train_skill(healing, 6, 1).unwrap();
    *player.store.rival.lock().unwrap() = Some(rival.clone());
    let seen = player.act(TRAIN_SKILL, HEALING, 6).await;
    assert_eq!(seen[1], Seen::Credits(1, 47), "paid once");
    assert_eq!(player.store.stats().await, rival);

    let cooking = gromnie_server_core::skills::info(COOKING).unwrap();
    rival.train_skill(cooking, 4, 1).unwrap();
    *player.store.rival.lock().unwrap() = Some(rival.clone());
    player.act(TRAIN_ATTRIBUTE, 3, 100).await;
    let stats = player.store.stats().await;
    assert!(stats.skills.get(COOKING).is_some(), "still trained");
    assert_eq!(stats.available_experience, 0);
}

#[tokio::test]
async fn only_whoever_plays_the_character_now_can_train() {
    let store = Arc::default();
    let world = Arc::default();
    let mut first = Player::connect(&store, &world).await;
    assert_eq!(first.act(TRAIN_SKILL, COOKING, 4).await, [], "too early");
    assert_eq!(first.create(1, &choose(&[])).await, CREATED);
    first.enter().await;

    let mut second = Player::connect(&store, &world).await;
    second.enter().await;
    let before = store.stats().await;
    assert_eq!(first.send(message(0xF7E6, &[])).await, [text(REPLACED)]);
    // The same goes for a client that has left.
    second.send(packet(0x8000, &[])).await;
    for player in [&mut first, &mut second] {
        for (action, id, amount) in [
            (TRAIN_SKILL, COOKING, 4),
            (RAISE_SKILL, RUN, 100),
            (TRAIN_ATTRIBUTE, 1, 100),
            (TRAIN_VITAL, 1, 100),
        ] {
            assert_eq!(player.act(action, id, amount).await, []);
            assert_eq!(store.stats().await, before, "{action:#x}");
        }
    }
}

#[tokio::test]
async fn whoever_is_replaced_while_the_store_is_busy_trains_first() {
    let store: Arc<TestStore> = Arc::default();
    let world = Arc::default();
    let mut first = Player::connect(&store, &world).await;
    assert_eq!(first.create(1, &choose(&[])).await, CREATED);
    first.enter().await;

    for (action, id, amount) in [
        (TRAIN_SKILL, COOKING, 4),
        (RAISE_SKILL, RUN, 100),
        (TRAIN_ATTRIBUTE, 1, 100),
        (TRAIN_VITAL, 1, 100),
    ] {
        let mut second = Player::connect(&store, &world).await;
        let barrier = Arc::new(Barrier::new(2));
        *store.pause.lock().unwrap() = Some(barrier.clone());
        let replace = async {
            barrier.wait().await;
            // It has to wait until that's stored.
            tokio::join!(second.enter(), barrier.wait()).0
        };
        let (seen, entered) = tokio::join!(first.act(action, id, amount), replace);
        assert_ne!(seen, [], "{action:#x}");
        let stats = store.stats().await;
        let left = Seen::Experience(stats.available_experience as i64);
        assert!(entered.contains(&left), "{action:#x}");
        first.act(action, id, amount).await;
        assert_eq!(store.stats().await, stats, "{action:#x}");
        first = second;
    }
}

#[tokio::test]
async fn training_too_fast_does_not_reach_the_store() {
    let (mut player, _) = Player::with_skills(&[]).await;
    let writes = |player: &Player| player.store.writes.load(Ordering::Relaxed);
    let before = writes(&player);
    for _ in 0..100 {
        player.act(RAISE_SKILL, RUN, 1).await;
    }
    assert_eq!(writes(&player) - before, 20);
    assert_eq!(player.store.stats().await.available_experience, 980);
    assert_eq!(
        player.act(TRAIN_SKILL, COOKING, 4).await,
        [text("You're training too fast. Wait a moment.")]
    );

    player.clock.fetch_add(1, Ordering::Relaxed);
    assert_eq!(player.act(TRAIN_SKILL, COOKING, 4).await.len(), 3);
}

#[tokio::test]
async fn older_characters_get_the_free_skills_and_all_credits() {
    let store: Arc<TestStore> = Arc::default();
    let mut player = Player::connect(&store, &Arc::default()).await;
    let setup = CharacterSetup::default();
    store
        .inner
        .add_character("player", "Hero", setup, 0.0)
        .await
        .unwrap();
    // Level 6, and what it gets for having no skills stored. The tests of the
    // SQLite store check that it does.
    let mut old = CharacterStats::new();
    old.gain_experience(17_031);
    store.save_stats(FIRST_ID, &old).await.unwrap();

    let seen = player.enter().await;
    // The same as a new character that chose nothing and got this far
    let (total, left, skills) = description(&seen);
    assert_eq!((total, left), (57, 57));
    let trained = skills.iter().filter(|skill| skill.class != UNTRAINED);
    let mut trained: Vec<_> = trained.map(|skill| skill.id).collect();
    trained.sort();
    assert_eq!(trained, [14, 15, 22, 24, 36, 40]);
    assert_eq!(
        player.act(TRAIN_SKILL, COOKING, 4).await[1],
        Seen::Credits(1, 53)
    );

    // Coming back doesn't give any of it again.
    let mut again = Player::connect(&store, &Arc::default()).await;
    let seen = again.enter().await;
    let (total, left, _) = description(&seen);
    assert_eq!((total, left), (57, 53));
}

/// Level 20 used to take 190,000 experience, which is level 12 in retail.
#[tokio::test]
async fn characters_from_before_retail_levels_keep_them_and_their_credits() {
    let (player, _) = Player::with_skills(&[(LIFE_MAGIC, SPECIALIZED)]).await;
    let mut old = player.store.stats().await;
    old.total_experience = 190_000;
    old.available_experience = 0;
    old.level = 20;
    player.store.save_stats(FIRST_ID, &old).await.unwrap();

    let mut again = Player::connect(&player.store, &Arc::default()).await;
    let seen = again.enter().await;
    let (total, left, _) = description(&seen);
    assert_eq!((total, left), (52 + 14, 52 + 14 - 20));
    assert_eq!(player.store.stats().await, old);
}

#[tokio::test]
async fn the_highest_level_has_all_credits_and_experience() {
    let (player, _) = Player::with_skills(&[]).await;
    let mut stats = player.store.stats().await;
    stats.gain_experience(u64::MAX - 1000);
    player.store.save_stats(FIRST_ID, &stats).await.unwrap();

    let mut again = Player::connect(&player.store, &Arc::default()).await;
    let seen = again.enter().await;
    let (total, left, _) = description(&seen);
    assert_eq!((total, left), (52 + 46, 52 + 46));
    assert!(seen.contains(&Seen::Experience(191_226_310_247)));
}

/// Every rank used to cost 100 more than the last, whatever it was for.
#[tokio::test]
async fn characters_from_before_retail_costs_keep_their_ranks_and_experience() {
    let (player, _) = Player::with_skills(&[]).await;
    let mut old = player.store.stats().await;
    old.available_experience = 300;
    old.attributes[0].ranks = 1;
    old.attributes[0].experience_spent = 100;
    old.vitals[0].ranks = 3;
    old.vitals[0].experience_spent = 600;
    player.store.save_stats(FIRST_ID, &old).await.unwrap();

    let mut again = Player::connect(&player.store, &Arc::default()).await;
    again.enter().await;
    let stats = player.store.stats().await;
    assert_eq!(stats.available_experience, 300);
    assert_eq!(stats.attributes, old.attributes);
    // It's enough for another one now.
    assert_eq!(stats.vitals[0].ranks, 4);
    assert_eq!(stats.vitals[0].experience_spent, 600);
}
