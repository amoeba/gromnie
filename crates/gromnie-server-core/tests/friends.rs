//! Integration tests for friends lists: several `Connection`s, driven with
//! datagrams, that share one world.

use std::collections::HashMap;
use std::future::Future;
use std::io::Cursor;
use std::pin::{Pin, pin};
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use asheron_rs::gameevents::{LoginPlayerDescription, SocialFriendsUpdate};
use asheron_rs::readers::{ACDataType, read_string, read_u32};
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
use gromnie_server_core::passwords::Passwords;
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
use tokio::sync::Notify;

const REMOVE_FRIEND: u32 = 0x17;
const ADD_FRIEND: u32 = 0x18;
const CLEAR_FRIENDS: u32 = 0x25;
const SET_OPTION: u32 = 0x5;
const SET_OPTIONS: u32 = 0x1A1;
const LOGIN_COMPLETE: u32 = 0xA1;
const FRIENDS_COMMAND: u32 = 0xF7CD;

const APPEAR_OFFLINE: u32 = 0x27;
/// The same option, in the set of all options.
const APPEAR_OFFLINE_BIT: u32 = 0x1000;

const LIST_IS_FULL: u32 = 0x561;
const ALREADY_A_FRIEND: u32 = 0x562;
const NOT_A_FRIEND: u32 = 0x563;

/// The most friends in the retail game.
const MAX_FRIENDS: usize = 50;
/// How often at most a player's friends are told about them, in seconds.
const NOTICE_INTERVAL: u64 = 10;
/// How many changes a player can make at once.
const BURST: usize = 20;

// ---------- a store that counts and fails ----------

/// Add an account with the password that logins here use.
async fn register(store: &dyn Store, account: &str) {
    let hash = Passwords::inline().hash("pw").await.unwrap();
    store.create_account(account, &hash, 0.0).await.unwrap();
}

type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

#[derive(Default)]
struct TestStore {
    inner: MemoryStore,
    failing: AtomicBool,
    /// Whether only adding friends fails.
    add_fails: AtomicBool,
    /// How often someone was looked up, or a list was changed.
    uses: AtomicUsize,
    /// Whether changes and lookups have to wait, and what they wait for.
    paused: AtomicBool,
    resumed: Notify,
}

impl TestStore {
    async fn check(&self) -> Result<(), StoreError> {
        let resumed = self.resumed.notified();
        if self.paused.load(Ordering::Relaxed) {
            resumed.await;
        }
        self.uses.fetch_add(1, Ordering::Relaxed);
        if self.failing.load(Ordering::Relaxed) {
            return Err(StoreError::new("unavailable"));
        }
        Ok(())
    }
}

impl Store for TestStore {
    fn get_stats(&self, id: u32) -> StoreFuture<'_, Option<CharacterStats>> {
        self.inner.get_stats(id)
    }

    fn save_stats<'a>(&'a self, id: u32, stats: &'a CharacterStats) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            self.check().await?;
            self.inner.save_stats(id, stats).await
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
        Box::pin(async move {
            self.check().await?;
            self.inner.find_character(key).await
        })
    }

    fn list_items(&self, id: u32) -> StoreFuture<'_, Vec<ItemRecord>> {
        Box::pin(async move {
            if self.failing.load(Ordering::Relaxed) {
                return Err(StoreError::new("unavailable"));
            }
            self.inner.list_items(id).await
        })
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
        Box::pin(async move {
            if self.failing.load(Ordering::Relaxed) {
                return Err(StoreError::new("unavailable"));
            }
            self.inner.list_friends(id).await
        })
    }

    fn add_friend<'a>(
        &'a self,
        id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> StoreFuture<'a, AddFriend> {
        Box::pin(async move {
            self.check().await?;
            if self.add_fails.load(Ordering::Relaxed) {
                return Err(StoreError::new("unavailable"));
            }
            self.inner.add_friend(id, friend, limit).await
        })
    }

    fn remove_friend(&self, id: u32, friend: u32) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            self.check().await?;
            self.inner.remove_friend(id, friend).await
        })
    }

    fn clear_friends(&self, id: u32) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            self.check().await?;
            self.inner.clear_friends(id).await
        })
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

    fn replace_stats<'a>(
        &'a self,
        id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            self.check().await?;
            self.inner.replace_stats(id, old, new).await
        })
    }

    fn save_played(&self, id: u32, progress: Played) -> StoreFuture<'_, Played> {
        self.inner.save_played(id, progress)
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
}

// ---------- datagram constructors ----------

fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = (s.len() as i16).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = 2u32.to_le_bytes().to_vec(); // sequence
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&[0; 8]);
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

fn login_request(account: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    for value in [100u32, 2, 0, 0] {
        body.extend_from_slice(&value.to_le_bytes()); // length, auth type, flags, sequence
    }
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&0u32.to_le_bytes()); // account to log in as
    body.extend_from_slice(&3u32.to_le_bytes());
    body.extend_from_slice(b"\x02pw\0"); // packed length + password + padding
    packet(0x0001_0000, &body)
}

fn message(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let data = [&opcode.to_le_bytes(), payload].concat();
    assert!(data.len() <= 448, "fits in one fragment");
    let mut body = Vec::new();
    body.extend_from_slice(&1u32.to_le_bytes()); // fragment sequence
    body.extend_from_slice(&0u32.to_le_bytes()); // id
    for value in [1, (16 + data.len()) as u16, 0, 0xA] {
        body.extend_from_slice(&value.to_le_bytes()); // count, size, index, group
    }
    body.extend_from_slice(&data);
    packet(4, &body)
}

fn game_action(opcode: u32, data: &[u8]) -> Vec<u8> {
    let head = [0, opcode].map(u32::to_le_bytes).concat();
    message(0xF7B1, &[&head, data].concat())
}

// ---------- harness ----------

/// What a client is told about friends.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    /// The whole list: each friend's ID, name, and whether they're online.
    List(Vec<(u32, String, bool)>),
    Added(u32, String, bool),
    Removed(u32, String),
    Status(u32, String, bool),
    /// The options at login, which include whether to appear offline.
    AppearOffline(bool),
    Error(u32),
    ErrorAbout(u32, String),
    Text(String),
}

fn text(text: &str) -> Seen {
    Seen::Text(text.into())
}

fn came(player: &Player) -> Vec<Seen> {
    let name = &player.name;
    vec![
        Seen::Status(player.id, name.clone(), true),
        text(&format!("{name} has come online.")),
    ]
}

fn went(player: &Player) -> Vec<Seen> {
    let name = &player.name;
    vec![
        Seen::Status(player.id, name.clone(), false),
        text(&format!("{name} has gone offline.")),
    ]
}

fn too_quickly() -> Vec<Seen> {
    vec![text(
        "You're using your friends list too quickly. Try again in a moment.",
    )]
}

/// Reads the messages out of a client's datagrams.
#[derive(Default)]
struct Inbox {
    partial: HashMap<u32, Vec<u8>>,
}

impl Inbox {
    fn read(&mut self, datagrams: Vec<Vec<u8>>) -> Vec<Seen> {
        let mut seen = Vec::new();
        for datagram in datagrams {
            let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
            let mut rest = if flags & 4 == 0 { &[] } else { &datagram[20..] };
            while !rest.is_empty() {
                let u16_at = |at: usize| u16::from_le_bytes([rest[at], rest[at + 1]]);
                let sequence = u32::from_le_bytes(rest[..4].try_into().unwrap());
                let (count, size, index) = (u16_at(8), u16_at(10) as usize, u16_at(12));
                let data = self.partial.entry(sequence).or_default();
                data.extend_from_slice(&rest[16..size]); // The server sends them in order
                if index + 1 == count {
                    let data = self.partial.remove(&sequence).unwrap();
                    seen.extend(Self::event(&data));
                }
                rest = &rest[size..];
            }
        }
        seen
    }

    fn event(message: &[u8]) -> Option<Seen> {
        let mut reader = Cursor::new(message);
        match read_u32(&mut reader).unwrap() {
            0xF7B0 => {}
            0xF7E0 => return Some(Seen::Text(read_string(&mut reader).unwrap())),
            _ => return None,
        }
        reader.set_position(12); // recipient, sequence
        let seen = match read_u32(&mut reader).unwrap() {
            0x13 => {
                let login = LoginPlayerDescription::read(&mut reader).unwrap();
                let options = login.player_module.option_flags.unwrap();
                Seen::AppearOffline(options & APPEAR_OFFLINE_BIT != 0)
            }
            0x21 => {
                let update = SocialFriendsUpdate::read(&mut reader).unwrap();
                let friends = update.friends.list.into_iter().map(|friend| {
                    // Nobody is told that a friend hides, or whose friend they are.
                    assert!(!friend.appear_offline);
                    assert_eq!(friend.out_friends.count, 0);
                    assert_eq!(friend.in_friends.count, 0);
                    (friend.friend_id.0, friend.name, friend.online)
                });
                let mut friends: Vec<_> = friends.collect();
                if update.type_.bits() == 0 {
                    Seen::List(friends)
                } else {
                    assert_eq!(friends.len(), 1);
                    let (id, name, online) = friends.remove(0);
                    match update.type_.bits() {
                        1 => Seen::Added(id, name, online),
                        2 => Seen::Removed(id, name),
                        4 => Seen::Status(id, name, online),
                        other => panic!("unexpected type {other}"),
                    }
                }
            }
            0x28A => match read_u32(&mut reader).unwrap() {
                0x51D => return None, // Chat channels work
                code => Seen::Error(code),
            },
            0x28B => match read_u32(&mut reader).unwrap() {
                0x51B => return None, // Joined a channel
                code => Seen::ErrorAbout(code, read_string(&mut reader).unwrap()),
            },
            _ => return None,
        };
        assert_eq!(reader.position(), message.len() as u64, "{seen:?}");
        Some(seen)
    }
}

/// A server that several players can connect to.
struct Server {
    store: Arc<TestStore>,
    now: Arc<AtomicU64>,
    world: Arc<World>,
}

impl Server {
    fn new() -> Self {
        Self {
            store: Arc::default(),
            now: Arc::new(AtomicU64::new(1_700_000_000)),
            world: Arc::new(World::new()),
        }
    }

    /// Let time pass, and let the host do what it does now and then.
    fn wait(&self, seconds: u64) {
        let now = self.now.fetch_add(seconds, Ordering::Relaxed) + seconds;
        self.world.expire(now as f64);
    }

    fn fail(&self, failing: bool) {
        self.store.failing.store(failing, Ordering::Relaxed);
    }

    fn uses(&self) -> usize {
        self.store.uses.load(Ordering::Relaxed)
    }

    /// Add a character that isn't in the world.
    async fn create(&self, account: &str, name: &str) -> u32 {
        register(&*self.store, account).await;
        let setup = CharacterSetup::default();
        let added = self.store.add_character(account, name, setup, 0.0).await;
        let Ok(AddCharacter::Added(id)) = added else {
            panic!("{added:?}");
        };
        id
    }

    /// The IDs of the friends that are stored for a character.
    async fn stored(&self, id: u32) -> Vec<u32> {
        let friends = self.store.inner.list_friends(id).await.unwrap();
        friends.into_iter().map(|friend| friend.id).collect()
    }

    /// Log in without entering the world.
    async fn log_in(&self, account: &str, id: u32, name: &str) -> Player {
        let now = self.now.clone();
        let conn = Connection::new(
            move || now.load(Ordering::Relaxed) as f64,
            |_| {},
            self.store.clone(),
        );
        let mut player = Player {
            conn: conn.with_world(self.world.clone()),
            sealer: PacketSealer::default(),
            account: account.into(),
            id,
            name: name.into(),
            inbox: Inbox::default(),
        };
        player.send(login_request(account)).await;
        player.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
        player.send(message(0xF7E6, &[])).await;
        player.send(message(0xF7C8, &[])).await;
        player
    }

    /// Create a character with an account of its own, and enter the world.
    async fn enter(&self, name: &str) -> Player {
        let id = self.create(name, name).await;
        self.enter_again(name, id, name).await.0
    }

    /// Enter the world, and return what the client is told about friends.
    async fn enter_again(&self, account: &str, id: u32, name: &str) -> (Player, Vec<Seen>) {
        let mut player = self.log_in(account, id, name).await;
        let seen = player.enter_world().await;
        (player, seen)
    }

    /// Two players, where the second is a friend of the first.
    async fn friends(&self) -> [Player; 2] {
        let friend = self.enter("Friend").await;
        let mut player = self.enter("Player").await;
        player.add("Friend").await;
        assert_eq!(self.stored(player.id).await, [friend.id]);
        self.wait(NOTICE_INTERVAL);
        assert_eq!(player.pushed(), []);
        [player, friend]
    }
}

struct Player {
    conn: Connection,
    sealer: PacketSealer,
    account: String,
    id: u32,
    name: String,
    inbox: Inbox,
}

impl Player {
    async fn send(&mut self, datagram: Vec<u8>) -> Vec<Seen> {
        let datagram = self.sealer.seal(&datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        self.inbox.read(replies)
    }

    async fn enter_world(&mut self) -> Vec<Seen> {
        let data = [&self.id.to_le_bytes()[..], &string_bytes(&self.account)].concat();
        let mut seen = self.send(message(0xF657, &data)).await;
        seen.retain(|seen| *seen != text("Welcome to gromnie."));
        seen
    }

    /// Disconnect and come back at once.
    async fn relog(mut self, server: &Server) -> (Player, Vec<Seen>) {
        assert_eq!(self.send(packet(0x8000, &[])).await, []);
        let Player {
            account, id, name, ..
        } = self;
        server.enter_again(&account, id, &name).await
    }

    /// Disconnect, and wait until the character is gone.
    async fn leave(mut self, server: &Server) -> Self {
        assert_eq!(self.send(packet(0x8000, &[])).await, []);
        server.wait(5);
        self
    }

    async fn add(&mut self, name: &str) -> Vec<Seen> {
        self.send(game_action(ADD_FRIEND, &string_bytes(name)))
            .await
    }

    async fn remove(&mut self, id: u32) -> Vec<Seen> {
        self.send(game_action(REMOVE_FRIEND, &id.to_le_bytes()))
            .await
    }

    async fn clear(&mut self) -> Vec<Seen> {
        self.send(game_action(CLEAR_FRIENDS, &[])).await
    }

    /// Ask for the list with the old command.
    async fn list(&mut self) -> Vec<Seen> {
        let data = [&0u32.to_le_bytes()[..], &string_bytes("")].concat();
        self.send(message(FRIENDS_COMMAND, &data)).await
    }

    async fn appear_offline(&mut self, on: bool) -> Vec<Seen> {
        let data = [APPEAR_OFFLINE, on.into()].map(u32::to_le_bytes).concat();
        self.send(game_action(SET_OPTION, &data)).await
    }

    /// Send all options, with these in the second set.
    async fn set_options(&mut self, options: u32) -> Vec<Seen> {
        let mut data = vec![0x40 | 0x20 | 0x400, 0]; // What's there, and the first set
        data.extend([0; 8]); // Spell tabs
        data.extend([0x3FFF, options]); // Spellbook filters
        let data: Vec<u8> = data.into_iter().flat_map(u32::to_le_bytes).collect();
        self.send(game_action(SET_OPTIONS, &data)).await
    }

    /// What the server sends without being asked. Polls once and gives up.
    fn pushed(&mut self) -> Vec<Seen> {
        // Otherwise tokio makes tests that never wait do that at some point.
        let next = tokio::task::unconstrained(self.conn.next_push());
        let next = pin!(next);
        match next.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(datagrams) => self.inbox.read(datagrams),
            Poll::Pending => Vec::new(),
        }
    }
}

// ---------- the list ----------

#[tokio::test]
async fn a_player_can_add_friends_who_are_online_or_not() {
    let server = Server::new();
    let away = server.create("other", "Away Bob").await;
    let friend = server.enter("Friend").await;
    let mut player = server.enter("Player").await;
    assert_eq!(
        player.add(" away BOB ").await,
        [
            Seen::Added(away, "Away Bob".into(), false),
            text("Away Bob has been added to your friends list."),
        ]
    );
    assert_eq!(
        player.add("friend").await,
        [
            Seen::Added(friend.id, "Friend".into(), true),
            text("Friend has been added to your friends list."),
        ]
    );

    // The list is stored, and only for this player.
    let list = Seen::List(vec![
        (away, "Away Bob".into(), false),
        (friend.id, "Friend".into(), true),
    ]);
    let (mut player, seen) = player.relog(&server).await;
    assert!(seen.contains(&list), "{seen:?}");
    assert_eq!(player.list().await, [list]);
    let (_friend, seen) = friend.relog(&server).await;
    assert!(seen.contains(&Seen::List(vec![])), "{seen:?}");
}

#[tokio::test]
async fn a_player_can_remove_friends() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    let away = server.create("other", "Away").await;
    player.add("Away").await;
    assert_eq!(
        player.remove(friend.id).await,
        [
            Seen::Removed(friend.id, "Friend".into()),
            text("Friend has been removed from your friends list."),
        ]
    );
    assert_eq!(server.stored(player.id).await, [away]);
    assert_eq!(player.remove(friend.id).await, [Seen::Error(NOT_A_FRIEND)]);

    // There's no more news about them.
    drop(friend);
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed(), []);

    player.add("Friend").await;
    assert_eq!(player.clear().await, [Seen::List(vec![])]);
    assert!(server.stored(player.id).await.is_empty());
    assert_eq!(player.list().await, [Seen::List(vec![])]);
}

#[tokio::test]
async fn adding_friends_has_rules() {
    let server = Server::new();
    let [mut player, _friend] = server.friends().await;
    let uses = server.uses();
    let yourself = [text("Sorry, but you can't be friends with yourself.")];
    assert_eq!(player.add("PLAYER ").await, yourself);
    let nobody = [text("That character does not exist.")];
    assert_eq!(player.add(&"x".repeat(33)).await, nobody);
    assert_eq!(player.add(" ").await, nobody);
    for malformed in [&[][..], &[1], &[0xFF, 0xFF, 1], &[9, 0, 65]] {
        for action in [ADD_FRIEND, REMOVE_FRIEND] {
            assert_eq!(player.send(game_action(action, malformed)).await, []);
        }
    }
    assert_eq!(server.uses(), uses, "no need to look anyone up");

    server.wait(100);
    for name in ["Nobody", "Friend%", "' OR 1=1 --", "Zoë"] {
        assert_eq!(player.add(name).await, nobody, "{name}");
    }
    let already = [Seen::ErrorAbout(ALREADY_A_FRIEND, "Friend".into())];
    assert_eq!(player.add("Friend").await, already);
    assert_eq!(server.stored(player.id).await.len(), 1);
}

#[tokio::test]
async fn deleted_characters_can_be_added_until_they_are_gone() {
    let server = Server::new();
    let mut ann = server.enter("Ann").await;
    let bob = server.create("bob", "Bob").await;
    let cat = server.create("cat", "Cat").await;
    let now = server.now.load(Ordering::Relaxed) as f64;
    for (account, id, delete_at) in [("bob", bob, now), ("cat", cat, now + 100.0)] {
        let deleted = server.store.inner.delete_character(account, id, delete_at);
        assert!(deleted.await.unwrap());
    }
    assert_eq!(
        ann.add("Bob").await,
        [text("That character does not exist.")]
    );
    ann.add("Cat").await;
    assert_eq!(server.stored(ann.id).await, [cat]);
}

#[tokio::test]
async fn ids_that_are_not_on_the_list_cannot_be_removed() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    let uses = server.uses();
    for id in [0, player.id, friend.id + 100, u32::MAX] {
        assert_eq!(player.remove(id).await, [Seen::Error(NOT_A_FRIEND)]);
    }
    assert_eq!(server.uses(), uses);
    assert_eq!(server.stored(player.id).await, [friend.id]);
}

#[tokio::test]
async fn a_list_has_at_most_50_friends() {
    let server = Server::new();
    let mut player = server.enter("Player").await;
    for name in ["Bob", "Eve"] {
        server.create(name, name).await;
    }
    for id in 0..MAX_FRIENDS as u32 - 1 {
        let name = format!("Someone with a long name {id}");
        let friend = FriendRecord {
            id: 1000 + id,
            name,
        };
        server
            .store
            .add_friend(player.id, &friend, 99)
            .await
            .unwrap();
    }
    (player, _) = player.relog(&server).await;
    assert_eq!(player.add("Bob").await.len(), 2);
    assert_eq!(player.add("Eve").await, [Seen::Error(LIST_IS_FULL)]);
    assert_eq!(server.stored(player.id).await.len(), MAX_FRIENDS);
    // All of them reach the client, in more than one fragment.
    let (mut player, seen) = player.relog(&server).await;
    let list = seen.iter().find(|seen| matches!(seen, Seen::List(_)));
    assert!(matches!(list, Some(Seen::List(list)) if list.len() == MAX_FRIENDS));
    player.remove(1000).await;
    assert_eq!(player.add("Eve").await.len(), 2);
}

// ---------- who's online ----------

#[tokio::test]
async fn friends_are_told_who_comes_and_goes() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    let mut stranger = server.enter("Stranger").await;

    let friend = friend.leave(&server).await;
    assert_eq!(player.pushed(), went(&friend));
    server.wait(NOTICE_INTERVAL);
    let (friend, _) = friend.relog(&server).await;
    assert_eq!(player.pushed(), came(&friend));

    // Someone who just disappears is noticed too.
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed(), []);
    let expected = went(&friend);
    drop(friend);
    server.wait(1);
    assert_eq!(player.pushed(), expected);
    assert_eq!(stranger.pushed(), []);
}

#[tokio::test]
async fn reconnecting_quickly_does_not_flood_friends() {
    let server = Server::new();
    let [mut player, mut friend] = server.friends().await;
    let mut notices = 0;
    for i in 0..30 {
        // The world only lets an account in 5 times at once.
        if i < 4 {
            friend = friend.leave(&server).await;
            notices += player.pushed().len() / 2;
            (friend, _) = friend.relog(&server).await;
            notices += player.pushed().len() / 2;
        }
        friend.appear_offline(true).await;
        friend.appear_offline(false).await;
        notices += player.pushed().len() / 2;
        server.wait(1);
        notices += player.pushed().len() / 2;
    }
    assert!((1..=4).contains(&notices), "{notices}");

    // In the end, the player knows.
    server.wait(NOTICE_INTERVAL);
    player.pushed();
    let list = vec![(friend.id, friend.name.clone(), true)];
    assert_eq!(player.list().await, [Seen::List(list)]);
    friend.leave(&server).await;
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed().len(), 2);
}

#[tokio::test]
async fn a_quick_return_is_no_news() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    let friend = friend.leave(&server).await;
    assert_eq!(player.pushed(), went(&friend));
    let (friend, _) = friend.relog(&server).await;
    let friend = friend.leave(&server).await;
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed(), [], "{} is still away", friend.name);
}

#[tokio::test]
async fn a_friend_who_does_not_exist_anymore_stays_offline() {
    let server = Server::new();
    let mut player = server.enter("Player").await;
    // Someone else has the ID now.
    let other = server.enter("Other").await;
    let gone = FriendRecord {
        id: other.id,
        name: "Gone".into(),
    };
    server.store.add_friend(player.id, &gone, 50).await.unwrap();
    let list = Seen::List(vec![(gone.id, gone.name.clone(), false)]);
    let (again, seen) = player.relog(&server).await;
    player = again;
    assert!(seen.contains(&list), "{seen:?}");
    let other = other.leave(&server).await;
    server.wait(NOTICE_INTERVAL);
    let _other = other.relog(&server).await;
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed(), []);

    // Adding who has the ID now replaces whoever had it, or nothing changes.
    server.store.add_fails.store(true, Ordering::Relaxed);
    assert_eq!(
        player.add("Other").await,
        [text("Couldn't change your friends list. Try again.")]
    );
    assert_eq!(player.list().await, slice::from_ref(&list));
    assert_eq!(server.stored(player.id).await, [gone.id]);
    server.store.add_fails.store(false, Ordering::Relaxed);
    assert_eq!(
        player.add("Other").await,
        [
            Seen::Removed(gone.id, "Gone".into()),
            Seen::Added(gone.id, "Other".into(), true),
            text("Other has been added to your friends list."),
        ]
    );
    let list = Seen::List(vec![(gone.id, "Other".into(), true)]);
    let (_player, seen) = player.relog(&server).await;
    assert!(seen.contains(&list), "{seen:?}");
}

// ---------- players who hide ----------

#[tokio::test]
async fn players_can_appear_offline() {
    let server = Server::new();
    let [mut player, mut friend] = server.friends().await;
    assert_eq!(friend.appear_offline(true).await, []);
    assert_eq!(player.pushed(), went(&friend));
    assert_eq!(friend.appear_offline(true).await, []);
    server.wait(NOTICE_INTERVAL);
    assert_eq!(player.pushed(), []);
    assert_eq!(friend.appear_offline(false).await, []);
    assert_eq!(player.pushed(), came(&friend));

    // The option also comes with all the others, but not while loading.
    server.wait(NOTICE_INTERVAL);
    friend.set_options(APPEAR_OFFLINE_BIT).await;
    assert_eq!(player.pushed(), []);
    friend.send(game_action(LOGIN_COMPLETE, &[])).await;
    friend.set_options(APPEAR_OFFLINE_BIT).await;
    assert_eq!(player.pushed(), went(&friend));
    server.wait(NOTICE_INTERVAL);
    friend.set_options(0).await;
    assert_eq!(player.pushed(), came(&friend));
}

#[tokio::test]
async fn someone_who_hides_looks_like_someone_who_is_away() {
    let server = Server::new();
    let [mut player, mut friend] = server.friends().await;
    friend.appear_offline(true).await;
    player.pushed();
    let list = Seen::List(vec![(friend.id, "Friend".into(), false)]);

    // Not in the list, and not when they come and go or log in hidden.
    for _ in 0..3 {
        assert_eq!(player.list().await, slice::from_ref(&list));
        let seen;
        (player, seen) = player.relog(&server).await;
        assert!(seen.contains(&list), "{seen:?}");
        server.wait(NOTICE_INTERVAL);
        let seen;
        (friend, seen) = friend.relog(&server).await;
        assert!(seen.contains(&Seen::AppearOffline(true)), "{seen:?}");
        server.wait(NOTICE_INTERVAL);
        assert_eq!(player.pushed(), []);
    }

    // Not when they're added either, or removed.
    let hidden = player.remove(friend.id).await;
    let added = player.add("Friend").await;
    assert_eq!(added[0], Seen::Added(friend.id, "Friend".into(), false));
    let friend = friend.leave(&server).await;
    assert_eq!(player.remove(friend.id).await, hidden);
    assert_eq!(player.add("Friend").await, added);
}

#[tokio::test]
async fn someone_who_hides_still_sees_friends() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    player.appear_offline(true).await;
    let friend = friend.leave(&server).await;
    assert_eq!(player.pushed(), went(&friend));
}

#[tokio::test]
async fn a_player_is_told_if_hiding_was_not_saved() {
    let server = Server::new();
    let [mut player, mut friend] = server.friends().await;
    server.fail(true);
    let seen = friend.appear_offline(true).await;
    assert!(matches!(&seen[..], [Seen::Text(_)]), "{seen:?}");
    assert_eq!(player.pushed(), went(&friend), "it still works for now");
}

// ---------- abuse ----------

#[tokio::test]
async fn hiding_and_showing_does_not_flood_the_store() {
    let server = Server::new();
    let [mut player, mut friend] = server.friends().await;
    let uses = server.uses();
    for _ in 0..100 {
        friend.appear_offline(false).await;
        friend.appear_offline(true).await;
    }
    assert!(server.uses() - uses <= BURST);
    // Nobody is refused to hide, but they know that it's not saved.
    let seen = friend.appear_offline(false).await;
    assert!(matches!(&seen[..], [Seen::Text(_)]), "{seen:?}");
    friend.appear_offline(true).await;
    let list = vec![(friend.id, "Friend".into(), false)];
    assert_eq!(player.list().await, [Seen::List(list)]);
}

#[tokio::test]
async fn names_cannot_be_tried_quickly() {
    let server = Server::new();
    let alt = server.create("Player", "Alt").await;
    let id = server.create("Player", "Player").await;
    let (mut player, _) = server.enter_again("Player", id, "Player").await;
    let uses = server.uses();
    for _ in 0..BURST {
        assert_ne!(player.add("Guess").await, too_quickly());
    }
    for _ in 0..100 {
        assert_eq!(player.add("Guess").await, too_quickly());
    }
    assert_eq!(server.uses() - uses, BURST);
    assert_eq!(player.remove(1).await, too_quickly());
    // The client may have cleared its list already.
    let refused = [too_quickly(), vec![Seen::List(vec![])]].concat();
    assert_eq!(player.clear().await, refused);
    assert_eq!(player.list().await, too_quickly());

    // Neither another session nor another character of the account helps.
    let (mut player, _) = player.relog(&server).await;
    assert_eq!(player.add("Guess").await, too_quickly());
    let (mut alt, _) = server.enter_again("Player", alt, "Alt").await;
    assert_eq!(alt.add("Guess").await, too_quickly());
    // Others aren't affected.
    let mut other = server.enter("Other").await;
    assert_ne!(other.add("Guess").await, too_quickly());

    server.wait(2);
    assert_ne!(player.add("Guess").await, too_quickly());
    assert_eq!(player.add("Guess").await, too_quickly());
    server.wait(10_000);
    for _ in 0..BURST {
        assert_ne!(player.add("Guess").await, too_quickly());
    }
    assert_eq!(player.add("Guess").await, too_quickly());
}

#[tokio::test]
async fn a_failing_store_changes_nothing() {
    let server = Server::new();
    let [mut player, friend] = server.friends().await;
    server.create("other", "Away").await;
    let list = Seen::List(vec![(friend.id, "Friend".into(), true)]);
    server.fail(true);
    let failed = text("Couldn't change your friends list. Try again.");
    assert_eq!(player.add("Away").await, slice::from_ref(&failed));
    assert_eq!(player.remove(friend.id).await, slice::from_ref(&failed));
    // The client may have cleared its list already.
    assert_eq!(player.clear().await, [failed, list.clone()]);
    assert_eq!(player.list().await, slice::from_ref(&list));
    server.fail(false);
    assert_eq!(server.stored(player.id).await, [friend.id]);

    // An empty list would be wrong, so nobody gets in without theirs.
    let player = player.leave(&server).await;
    let mut player = server.log_in("Player", player.id, "Player").await;
    server.fail(true);
    assert_eq!(player.enter_world().await, []);
    server.fail(false);
    player.send(message(0xF7C8, &[])).await;
    assert!(player.enter_world().await.contains(&list));
}

#[tokio::test]
async fn a_replaced_session_cannot_change_the_list() {
    let server = Server::new();
    let [mut old, friend] = server.friends().await;
    let away = server.create("other", "Away").await;
    let (mut new, _) = server.enter_again("Player", old.id, "Player").await;
    let uses = server.uses();
    old.add("Away").await;
    old.remove(friend.id).await;
    old.clear().await;
    assert_eq!(server.uses(), uses);
    assert_eq!(server.stored(new.id).await, [friend.id]);

    assert_eq!(new.add("Away").await.len(), 2);
    assert_eq!(server.stored(new.id).await, [friend.id, away]);
}

/// Start `old`, then `new`, while the store is busy. Then let them finish.
async fn overlap<A, B>(
    server: &Server,
    old: impl Future<Output = A>,
    new: impl Future<Output = B>,
) -> (A, B) {
    let (mut old, mut new) = (pin!(old), pin!(new));
    let mut context = Context::from_waker(Waker::noop());
    server.store.paused.store(true, Ordering::Relaxed);
    assert!(old.as_mut().poll(&mut context).is_pending());
    assert!(new.as_mut().poll(&mut context).is_pending());
    server.store.paused.store(false, Ordering::Relaxed);
    server.store.resumed.notify_waiters();
    tokio::join!(old, new)
}

#[tokio::test]
async fn a_new_session_knows_what_the_old_one_did_last() {
    let server = Server::new();
    let [mut old, friend] = server.friends().await;
    let away = server.create("other", "Away").await;
    let id = old.id;
    let list = |ids: &[(u32, &str, bool)]| {
        Seen::List(
            ids.iter()
                .map(|(id, name, on)| (*id, name.to_string(), *on))
                .collect(),
        )
    };

    let mut new = server.log_in("Player", id, "Player").await;
    let (done, seen) = overlap(&server, old.add("Away"), new.enter_world()).await;
    assert_eq!(done[0], Seen::Added(away, "Away".into(), false));
    let both = list(&[(friend.id, "Friend", true), (away, "Away", false)]);
    assert!(seen.contains(&both), "{seen:?}");

    let mut newer = server.log_in("Player", id, "Player").await;
    let (done, seen) = overlap(&server, new.remove(friend.id), newer.enter_world()).await;
    assert_eq!(done[0], Seen::Removed(friend.id, "Friend".into()));
    assert!(seen.contains(&list(&[(away, "Away", false)])), "{seen:?}");

    let mut newest = server.log_in("Player", id, "Player").await;
    let (_, seen) = overlap(&server, newer.appear_offline(true), newest.enter_world()).await;
    assert!(seen.contains(&Seen::AppearOffline(true)), "{seen:?}");

    let mut last = server.log_in("Player", id, "Player").await;
    let (done, seen) = overlap(&server, newest.clear(), last.enter_world()).await;
    assert_eq!(done, [list(&[])]);
    assert!(seen.contains(&list(&[])), "{seen:?}");
}

#[tokio::test]
async fn nothing_works_outside_of_the_world() {
    let server = Server::new();
    let [player, friend] = server.friends().await;
    let mut player = player.leave(&server).await;
    let id = player.id;
    for mut player in [server.log_in("Player", id, "Player").await, {
        player.conn = Connection::new(|| 0.0, |_| {}, server.store.clone());
        player
    }] {
        assert_eq!(player.add("Friend").await, []);
        assert_eq!(player.remove(friend.id).await, []);
        assert_eq!(player.clear().await, []);
        assert_eq!(player.list().await, []);
    }
    let mut left = friend.leave(&server).await;
    assert_eq!(left.add("Player").await, []);
    assert_eq!(left.list().await, []);
    assert_eq!(server.stored(id).await, [left.id]);
}
