//! A server whose clock, store and world tests control, and players who
//! connect to it.

pub mod allegiance;
pub mod contracts;
pub mod examining;
pub mod fellows;
pub mod houses;
pub mod items;
pub mod looks;
mod messages;
pub mod running;
pub mod scripts;
pub mod trading;
pub mod vendors;

use std::collections::HashMap;
use std::future::Future;
use std::io::Cursor;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use asheron_rs::messages::s2c::LoginLoginCharacterSet;
use asheron_rs::readers::ACDataType;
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
use messages::queue_of;

pub const CREATE_OBJECT: u32 = 0xF745;
pub const DELETE_OBJECT: u32 = 0xF747;
pub const ENTER_WORLD: u32 = 0xF657;
pub const ENTER_WORLD_REQUEST: u32 = 0xF7C8;
/// Both ways.
pub const LOG_OFF: u32 = 0xF653;
pub const CHARACTER_LIST: u32 = 0xF658;
pub const CHARACTER_ERROR: u32 = 0xF659;
pub const WORLD_INFO: u32 = 0xF7E1;
pub const GAME_EVENT: u32 = 0xF7B0;
pub const HEAR_SPEECH: u32 = 0x2BB;
pub const MOTION: u32 = 0xF74C;

pub const TALK: u32 = 0x15;
pub const TRAIN_ATTRIBUTE: u32 = 0x45;

pub fn string_bytes(s: &str) -> Vec<u8> {
    let mut v = (s.len() as i16).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

pub fn packet(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = 2u32.to_le_bytes().to_vec(); // sequence
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&[0; 8]);
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // iteration
    v.extend_from_slice(body);
    v
}

pub fn login_request(account: &str) -> Vec<u8> {
    login_request_with(account, "pw")
}

pub fn login_request_with(account: &str, password: &str) -> Vec<u8> {
    let mut body = string_bytes("1.0");
    for value in [100u32, 2, 0, 0] {
        body.extend_from_slice(&value.to_le_bytes()); // length, auth type, flags, sequence
    }
    body.extend_from_slice(&string_bytes(account));
    body.extend_from_slice(&0u32.to_le_bytes()); // account to log in as
    let length = password.len() as u8; // As packed, if it's below 128
    body.extend_from_slice(&(u32::from(length) + 1).to_le_bytes());
    body.push(length);
    body.extend_from_slice(password.as_bytes());
    body.resize(body.len().next_multiple_of(4), 0);
    packet(0x0001_0000, &body)
}

/// Fragment `index` of `count`, header included.
pub fn fragment(count: u16, index: u16, data: &[u8]) -> Vec<u8> {
    let mut v = 1u32.to_le_bytes().to_vec(); // fragment sequence
    v.extend_from_slice(&0u32.to_le_bytes()); // id
    v.extend_from_slice(&count.to_le_bytes());
    v.extend_from_slice(&((16 + data.len()) as u16).to_le_bytes());
    v.extend_from_slice(&index.to_le_bytes());
    v.extend_from_slice(&0xAu16.to_le_bytes()); // group
    v.extend_from_slice(data);
    v
}

pub fn message(opcode: u32, payload: &[u8]) -> Vec<u8> {
    let data = [&opcode.to_le_bytes(), payload].concat();
    packet(4, &fragment(1, 0, &data))
}

pub fn game_action(opcode: u32, data: &[u8]) -> Vec<u8> {
    let payload = [&[0; 4], &opcode.to_le_bytes()[..], data].concat();
    message(0xF7B1, &payload)
}

pub fn talk(text: &str) -> Vec<u8> {
    game_action(TALK, &string_bytes(text))
}

/// Spend 100 experience on strength.
pub fn train() -> Vec<u8> {
    game_action(TRAIN_ATTRIBUTE, &[1u32, 100].map(u32::to_le_bytes).concat())
}

type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

/// A store that can be made to fail, or to take its time.
#[derive(Default)]
pub struct FlakyStore {
    pub inner: MemoryStore,
    pub failing: AtomicBool,
    /// Whether to wait before reading stats.
    pub hanging_reads: AtomicBool,
    /// The next answer with stats waits until this isn't true anymore, so it can be outdated.
    pub held_read: Mutex<Option<Arc<AtomicBool>>>,
    /// Only for reading stats.
    pub failing_reads: AtomicBool,
    /// Whether to wait before replacing stats.
    pub hanging_stats: AtomicBool,
    /// Only for replacing stats.
    pub failing_saves: AtomicBool,
    /// Only what vassals pass up can't be stored.
    pub failing_pass_up: AtomicBool,
    /// Whether to wait before storing that.
    pub hanging_pass_up: AtomicBool,
    /// Only for changed stats
    pub failing_stats: AtomicBool,
    /// Whether to wait before storing time played.
    pub hanging: AtomicBool,
    /// Only for reading who swore allegiance to whom.
    pub failing_oaths: AtomicBool,
    /// Only for reading what characters can look like.
    pub failing_looks: AtomicBool,
    /// Only for reading what clothes look like.
    pub failing_clothing: AtomicBool,
    /// Only for reading what characters have.
    pub failing_items: AtomicBool,
    /// Whether reading them only works on the third try.
    pub slow_items: AtomicBool,
    /// Only for reading the NPCs.
    pub failing_npcs: AtomicBool,
    /// Only for reading the monsters.
    pub failing_monsters: AtomicBool,
    /// Only for reading the recipes.
    pub failing_recipes: AtomicBool,
    /// Only for reading which contracts characters have.
    pub failing_contracts: AtomicBool,
    /// Only for reading the spells.
    pub failing_spells: AtomicBool,
    /// Only for reading the fixtures.
    pub failing_fixtures: AtomicBool,
    /// Only for reading the portals.
    pub failing_portals: AtomicBool,
    /// Only for reading which rooms can be seen from which.
    pub failing_rooms: AtomicBool,
    /// How often someone read that.
    pub rooms_read: AtomicUsize,
    /// Only for moving items.
    pub failing_moves: AtomicBool,
    /// Only for what's in books.
    pub failing_books: AtomicBool,
    /// Whether the quests of all items are missing.
    pub without_quests: AtomicBool,
    /// The skill that items which need one need instead
    pub use_skill: Mutex<Option<u32>>,
    /// How likely mana stones break, if it isn't as in retail
    pub break_chance: Mutex<Option<f64>>,
    /// What's different about the definitions of items
    pub other_definitions: Mutex<Option<fn(&mut Definition)>>,
    /// Whether the definitions of mana stones don't say how much they take and how likely they break
    pub vague_mana_stones: AtomicBool,
    /// Only for handing items to NPCs.
    pub failing_hand_ins: AtomicBool,
    /// Only for counting kills.
    pub failing_counts: AtomicBool,
    /// Whether moves are made, but nobody hears about it.
    pub lost_moves: AtomicBool,
    /// The same for deals.
    pub lost_deals: AtomicBool,
    /// The same for buying and abandoning houses, and for removing characters.
    pub lost_houses: AtomicBool,
    /// Only for inscriptions.
    pub failing_inscriptions: AtomicBool,
    pub failing_page_changes: AtomicBool,
    /// Only for reading what players wrote in them.
    pub failing_item_pages: AtomicBool,
    /// What a character does right before the next move.
    pub earlier_move: Mutex<Option<(u32, Move)>>,
    /// What everyone has besides their own items.
    pub stray_items: Mutex<Vec<ItemRecord>>,
    /// Classes without a definition.
    pub missing_definitions: Mutex<Vec<u32>>,
    stuck: AtomicBool,
    /// How many uses still work while it's stuck.
    uses_left: AtomicUsize,
}

impl FlakyStore {
    /// The ID of the character with this name.
    pub async fn find(&self, name: &str) -> u32 {
        let found = self.inner.find_character(CharacterKey::Name(name)).await;
        found.unwrap().unwrap().id
    }

    fn unless_lost<'a, T: Send + 'a>(&'a self, change: StoreFuture<'a, T>) -> StoreFuture<'a, T> {
        Box::pin(async move {
            let changed = change.await?;
            if self.lost_houses.load(Ordering::Relaxed) {
                return Err(StoreError::new("connection lost"));
            }
            Ok(changed)
        })
    }

    fn unless_failing<'a, T: 'a>(&'a self, result: StoreFuture<'a, T>) -> StoreFuture<'a, T> {
        Box::pin(async move {
            let use_one = |left: usize| left.checked_sub(1);
            while self.stuck.load(Ordering::Relaxed)
                && self
                    .uses_left
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, use_one)
                    .is_err()
            {
                tokio::task::yield_now().await;
            }
            if self.failing.load(Ordering::Relaxed) {
                return Err(StoreError::new("unavailable"));
            }
            result.await
        })
    }

    /// It can also get stuck right after a move is stored, or pages are read.
    async fn unless_stuck(&self) {
        while self.stuck.load(Ordering::Relaxed) && self.uses_left.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    }

    /// Run `future` until it waits for this store, and return the rest of it.
    pub fn start<'a, T>(
        &self,
        future: impl Future<Output = T> + 'a,
    ) -> Pin<Box<dyn Future<Output = T> + 'a>> {
        self.start_after(0, future)
    }

    /// The same, but it only waits after it used this store `uses` times.
    pub fn start_after<'a, T>(
        &self,
        uses: usize,
        future: impl Future<Output = T> + 'a,
    ) -> Pin<Box<dyn Future<Output = T> + 'a>> {
        match self.pause_after(uses, future) {
            Ok(future) => future,
            Err(_) => panic!("it doesn't wait"),
        }
    }

    /// The same, or what came of it if it didn't have to wait.
    pub fn pause_after<'a, T>(
        &self,
        uses: usize,
        future: impl Future<Output = T> + 'a,
    ) -> Result<Pin<Box<dyn Future<Output = T> + 'a>>, T> {
        self.pause_after_polls(uses, 1, future)
    }

    /// The same, for a future that has to be polled a few times until it's stuck, such as
    /// one from `while_hosted`.
    pub fn pause_after_polls<'a, T>(
        &self,
        uses: usize,
        polls: usize,
        future: impl Future<Output = T> + 'a,
    ) -> Result<Pin<Box<dyn Future<Output = T> + 'a>>, T> {
        let mut future = Box::pin(future);
        self.uses_left.store(uses, Ordering::Relaxed);
        self.stuck.store(true, Ordering::Relaxed);
        let mut context = Context::from_waker(Waker::noop());
        let mut polled = Poll::Pending;
        for _ in 0..polls {
            polled = future.as_mut().poll(&mut context);
            if polled.is_ready() {
                break;
            }
        }
        self.stuck.store(false, Ordering::Relaxed);
        match polled {
            Poll::Ready(output) => Err(output),
            Poll::Pending => Ok(future),
        }
    }
}

pub type Later<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What it returns if that takes no waiting.
pub fn poll_once<T>(future: &mut Later<'_, T>) -> Option<T> {
    let mut context = Context::from_waker(Waker::noop());
    // Otherwise tokio makes tests that never wait do that at some point.
    match pin!(tokio::task::unconstrained(future)).poll(&mut context) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}

/// Do something else in the middle of `first`, which `FlakyStore::start` returned. If
/// that has to wait for `first`, it's done after it. Returns what came of both, and
/// whether it had to wait.
pub async fn interrupt<T, U>(first: Later<'_, T>, then: impl Future<Output = U>) -> (T, U, bool) {
    let mut then: Later<U> = Box::pin(then);
    match poll_once(&mut then) {
        Some(done) => (first.await, done, false),
        None => {
            let (first, then) = tokio::join!(first, then);
            (first, then, true)
        }
    }
}

impl Store for FlakyStore {
    fn get_stats(&self, id: u32) -> StoreFuture<'_, Option<CharacterStats>> {
        if self.failing_reads.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let result = self.unless_failing(self.inner.get_stats(id));
        let held = self.held_read.lock().unwrap().take();
        Box::pin(async move {
            while self.hanging_reads.load(Ordering::Relaxed) {
                tokio::task::yield_now().await;
            }
            let result = result.await;
            while held.as_ref().is_some_and(|it| it.load(Ordering::Relaxed)) {
                tokio::task::yield_now().await;
            }
            result
        })
    }

    fn save_stats<'a>(&'a self, id: u32, stats: &'a CharacterStats) -> StoreFuture<'a, ()> {
        self.unless_failing(self.inner.save_stats(id, stats))
    }

    fn replace_stats<'a>(
        &'a self,
        id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> StoreFuture<'a, bool> {
        if self.failing_stats.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let result = self.unless_failing(self.inner.replace_stats(id, old, new));
        Box::pin(async move {
            std::future::poll_fn(|_| match self.hanging_stats.load(Ordering::Relaxed) {
                true => Poll::Pending,
                false => Poll::Ready(()),
            })
            .await;
            if self.failing_saves.load(Ordering::Relaxed) {
                return Err(StoreError::new("unavailable"));
            }
            result.await
        })
    }

    fn get_account<'a>(&'a self, name: &'a str) -> StoreFuture<'a, Option<AccountRecord>> {
        self.unless_failing(self.inner.get_account(name))
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        hash: &'a str,
        now: f64,
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.create_account(name, hash, now))
    }

    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(
            self.inner
                .create_linked_account(name, hash, created_at, did),
        )
    }

    fn get_did<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Option<String>> {
        self.unless_failing(self.inner.get_did(account))
    }

    fn use_ticket<'a>(&'a self, id: &'a str, expires: f64, forget: f64) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.use_ticket(id, expires, forget))
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        now: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> StoreFuture<'a, AddCharacter> {
        self.unless_failing(
            self.inner
                .create_character(account, name, setup, now, stats, items),
        )
    }

    fn list_characters<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Vec<CharacterRecord>> {
        self.unless_failing(self.inner.list_characters(account))
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> StoreFuture<'a, Option<CharacterRecord>> {
        self.unless_failing(self.inner.find_character(key))
    }

    fn save_played(&self, id: u32, progress: Played) -> StoreFuture<'_, Played> {
        let result = self.unless_failing(self.inner.save_played(id, progress));
        Box::pin(async move {
            std::future::poll_fn(|_| match self.hanging.load(Ordering::Relaxed) {
                true => Poll::Pending,
                false => Poll::Ready(()),
            })
            .await;
            result.await
        })
    }

    fn get_role<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Role> {
        self.unless_failing(self.inner.get_role(account))
    }

    fn get_sanctions<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Sanctions> {
        self.unless_failing(self.inner.get_sanctions(account))
    }

    fn moderate<'a>(&'a self, role: Role, record: &'a Record) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.moderate(role, record))
    }

    fn add_report<'a>(&'a self, report: &'a Report) -> StoreFuture<'a, ()> {
        self.unless_failing(self.inner.add_report(report))
    }

    fn recent_reports(&self) -> StoreFuture<'_, Vec<Report>> {
        self.unless_failing(self.inner.recent_reports())
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        delete_at: f64,
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.delete_character(account, id, delete_at))
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        id: u32,
        now: f64,
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.restore_character(account, id, now))
    }

    fn remove_deleted(&self, now: f64) -> StoreFuture<'_, Vec<u32>> {
        self.unless_failing(self.unless_lost(self.inner.remove_deleted(now)))
    }

    fn allegiance_members(&self) -> StoreFuture<'_, Vec<MemberRecord>> {
        if self.failing_oaths.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.allegiance_members())
    }

    fn swear(&self, vassal: u32, oath: Oath) -> StoreFuture<'_, Option<u32>> {
        self.unless_failing(self.inner.swear(vassal, oath))
    }

    fn waiting_experience(&self, id: u32) -> StoreFuture<'_, u32> {
        self.unless_failing(self.inner.waiting_experience(id))
    }

    fn collect_experience<'a>(
        &'a self,
        id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> StoreFuture<'a, bool> {
        if self.failing_saves.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.collect_experience(id, old, new, experience))
    }

    fn pass_up<'a>(&'a self, passed: &'a [PassedUp]) -> StoreFuture<'a, ()> {
        if self.failing_pass_up.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let result = self.unless_failing(self.inner.pass_up(passed));
        Box::pin(async move {
            std::future::poll_fn(|_| match self.hanging_pass_up.load(Ordering::Relaxed) {
                true => Poll::Pending,
                false => Poll::Ready(()),
            })
            .await;
            result.await
        })
    }

    fn allegiance_charters(&self) -> StoreFuture<'_, Vec<(u32, Charter)>> {
        self.unless_failing(self.inner.allegiance_charters())
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(self.inner.change_allegiance(monarch, charter, ended))
    }

    fn break_oath(&self, vassal: u32, patron: u32) -> StoreFuture<'_, bool> {
        self.unless_failing(self.inner.break_oath(vassal, patron))
    }

    fn list_items(&self, id: u32) -> StoreFuture<'_, Vec<ItemRecord>> {
        if self.failing_items.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let strays = self.stray_items.lock().unwrap().clone();
        let items = self.unless_failing(self.inner.list_items(id));
        let tries = 3 * usize::from(self.slow_items.load(Ordering::Relaxed));
        Box::pin(async move {
            for _ in 1..tries {
                tokio::task::yield_now().await;
            }
            Ok([items.await?, strays].concat())
        })
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> StoreFuture<'a, Vec<(u32, ItemRecord)>> {
        self.unless_failing(self.inner.list_items_of(containers))
    }

    fn item_definitions<'a>(&'a self, classes: &'a [u32]) -> StoreFuture<'a, Vec<Definition>> {
        let other_skill = *self.use_skill.lock().unwrap();
        let break_chance = *self.break_chance.lock().unwrap();
        let missing = self.missing_definitions.lock().unwrap().clone();
        let change = *self.other_definitions.lock().unwrap();
        let found = self.unless_failing(self.inner.item_definitions(classes));
        Box::pin(async move {
            let mut found = found.await?;
            found.retain(|definition| !missing.contains(&definition.class));
            if self.without_quests.load(Ordering::Relaxed) {
                found.iter_mut().for_each(|it| it.quest_wait = None);
            }
            if let Some(change) = change {
                found.iter_mut().for_each(change);
            }
            if let Some(skill) = other_skill {
                let skills = found.iter_mut().filter_map(|it| it.use_skill.as_mut());
                skills.for_each(|it| *it = skill);
            }
            if let Some(chance) = break_chance {
                let chances = found.iter_mut().filter_map(|it| it.break_chance.as_mut());
                chances.for_each(|it| *it = chance);
            }
            if self.vague_mana_stones.load(Ordering::Relaxed) {
                for definition in &mut found {
                    (definition.efficiency, definition.break_chance) = (None, None);
                }
            }
            Ok(found)
        })
    }

    fn book_pages(&self, class: u32) -> StoreFuture<'_, Vec<Page>> {
        if self.failing_books.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.book_pages(class))
    }

    fn ground_items(&self) -> StoreFuture<'_, Vec<GroundRow>> {
        self.unless_failing(self.inner.ground_items())
    }

    fn remove_ground_items<'a>(&'a self, ids: &'a [u32]) -> StoreFuture<'a, ()> {
        self.unless_failing(self.inner.remove_ground_items(ids))
    }

    fn inscription(&self, item: u32) -> StoreFuture<'_, Option<Inscription>> {
        if self.failing_inscriptions.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.inscription(item))
    }

    fn written_items<'a>(&'a self, owners: &'a [u32]) -> StoreFuture<'a, Vec<u32>> {
        if self.failing_inscriptions.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.written_items(owners))
    }

    fn inscribe<'a>(&'a self, item: u32, inscription: &'a Inscription) -> StoreFuture<'a, bool> {
        if self.failing_inscriptions.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.inscribe(item, inscription))
    }

    fn item_pages(&self, item: u32) -> StoreFuture<'_, Vec<Page>> {
        if self.failing_item_pages.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        Box::pin(async move {
            let pages = self.unless_failing(self.inner.item_pages(item)).await?;
            self.unless_stuck().await;
            Ok(pages)
        })
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> StoreFuture<'a, bool> {
        if self.failing_page_changes.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.change_page(owner, item, page, change))
    }

    fn move_items<'a>(&'a self, id: u32, planned: &'a Move) -> StoreFuture<'a, Option<Moved>> {
        if self.failing_moves.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let earlier = self.earlier_move.lock().unwrap().take();
        Box::pin(async move {
            if let Some((owner, earlier)) = earlier {
                assert!(self.inner.move_items(owner, &earlier).await?.is_some());
            }
            let moved = self.unless_failing(self.inner.move_items(id, planned));
            let moved = moved.await?;
            self.unless_stuck().await;
            if self.lost_moves.load(Ordering::Relaxed) {
                return Err(StoreError::new("connection lost"));
            }
            Ok(moved)
        })
    }

    fn make_deal<'a>(&'a self, id: u32, deal: &'a Deal) -> StoreFuture<'a, Option<Moved>> {
        if self.failing_moves.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let earlier = self.earlier_move.lock().unwrap().take();
        Box::pin(async move {
            if let Some((owner, earlier)) = earlier {
                assert!(self.inner.move_items(owner, &earlier).await?.is_some());
            }
            let moved = self.unless_failing(self.inner.make_deal(id, deal)).await?;
            self.unless_stuck().await;
            if self.lost_deals.load(Ordering::Relaxed) {
                return Err(StoreError::new("connection lost"));
            }
            Ok(moved)
        })
    }

    fn hand_in<'a>(&'a self, id: u32, hand_in: &'a HandIn) -> StoreFuture<'a, Option<Moved>> {
        if self.failing_hand_ins.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        let earlier = self.earlier_move.lock().unwrap().take();
        Box::pin(async move {
            if let Some((owner, earlier)) = earlier {
                assert!(self.inner.move_items(owner, &earlier).await?.is_some());
            }
            let moved = self.unless_failing(self.inner.hand_in(id, hand_in));
            let moved = moved.await?;
            self.unless_stuck().await;
            Ok(moved)
        })
    }

    fn list_friends(&self, id: u32) -> StoreFuture<'_, Vec<FriendRecord>> {
        self.unless_failing(self.inner.list_friends(id))
    }

    fn add_friend<'a>(
        &'a self,
        id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> StoreFuture<'a, AddFriend> {
        self.unless_failing(self.inner.add_friend(id, friend, limit))
    }

    fn remove_friend(&self, id: u32, friend: u32) -> StoreFuture<'_, ()> {
        self.unless_failing(self.inner.remove_friend(id, friend))
    }

    fn clear_friends(&self, id: u32) -> StoreFuture<'_, ()> {
        self.unless_failing(self.inner.clear_friends(id))
    }

    fn recipes(&self) -> StoreFuture<'_, Vec<RecipeRecord>> {
        if self.failing_recipes.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.recipes())
    }

    fn spells(&self) -> StoreFuture<'_, Vec<SpellRecord>> {
        if self.failing_spells.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.spells())
    }

    fn npcs(&self) -> StoreFuture<'_, Vec<NpcRecord>> {
        if self.failing_npcs.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.npcs())
    }

    fn item_placements(&self) -> StoreFuture<'_, Vec<PlacementRecord>> {
        self.unless_failing(self.inner.item_placements())
    }
    fn contracts(&self) -> StoreFuture<'_, Vec<ContractRecord>> {
        self.unless_failing(self.inner.contracts())
    }
    fn tracked(&self, id: u32) -> StoreFuture<'_, Tracked> {
        if self.failing_contracts.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.tracked(id))
    }
    fn abandon_contract(&self, id: u32, contract: u32) -> StoreFuture<'_, ()> {
        self.unless_failing(self.inner.abandon_contract(id, contract))
    }
    fn stamp<'a>(&'a self, id: u32, quest: &'a str) -> StoreFuture<'a, Option<Stamp>> {
        self.unless_failing(self.inner.stamp(id, quest))
    }
    fn count_kill<'a>(
        &'a self,
        id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> StoreFuture<'a, Option<u32>> {
        if self.failing_counts.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.count_kill(id, quest, goal, begins, now))
    }
    fn monsters(&self) -> StoreFuture<'_, Vec<MonsterRecord>> {
        if self.failing_monsters.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.monsters())
    }

    fn treasure_details(&self) -> StoreFuture<'_, Vec<DetailsRecord>> {
        self.unless_failing(self.inner.treasure_details())
    }

    fn fixtures(&self) -> StoreFuture<'_, Vec<FixtureRecord>> {
        if self.failing_fixtures.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.fixtures())
    }

    fn owned_houses(&self) -> StoreFuture<'_, Vec<OwnedHouse>> {
        self.unless_failing(self.inner.owned_houses())
    }

    fn last_house_purchase<'a>(&'a self, account: &'a str) -> StoreFuture<'a, Option<u32>> {
        self.unless_failing(self.inner.last_house_purchase(account))
    }

    fn buy_house<'a>(&'a self, id: u32, purchase: &'a Purchase) -> StoreFuture<'a, bool> {
        self.unless_failing(self.unless_lost(self.inner.buy_house(id, purchase)))
    }

    fn abandon_house(&self, id: u32) -> StoreFuture<'_, Option<u32>> {
        self.unless_failing(self.unless_lost(self.inner.abandon_house(id)))
    }

    fn pay_rent<'a>(&'a self, payer: u32, payment: &'a RentPayment) -> StoreFuture<'a, bool> {
        self.unless_failing(self.unless_lost(self.inner.pay_rent(payer, payment)))
    }

    fn collect_rent<'a>(&'a self, rent: &'a Rent, next: u32) -> StoreFuture<'a, bool> {
        self.unless_failing(self.unless_lost(self.inner.collect_rent(rent, next)))
    }

    fn lose_house<'a>(&'a self, rent: &'a Rent) -> StoreFuture<'a, bool> {
        self.unless_failing(self.unless_lost(self.inner.lose_house(rent)))
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> StoreFuture<'a, bool> {
        self.unless_failing(
            self.unless_lost(self.inner.set_house_access(house, owner, before, after)),
        )
    }

    fn forget_loss(&self, id: u32) -> StoreFuture<'_, bool> {
        self.unless_failing(self.inner.forget_loss(id))
    }

    fn corpses(&self) -> StoreFuture<'_, Vec<CorpseRecord>> {
        self.unless_failing(self.inner.corpses())
    }

    fn add_corpse<'a>(&'a self, corpse: &'a CorpseRecord) -> StoreFuture<'a, ()> {
        self.unless_failing(self.inner.add_corpse(corpse))
    }

    fn remove_corpse(&self, id: u32) -> StoreFuture<'_, ()> {
        self.unless_failing(self.inner.remove_corpse(id))
    }

    fn portals(&self) -> StoreFuture<'_, Vec<PortalRecord>> {
        if self.failing_portals.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.portals())
    }

    fn clothing(&self, ids: Vec<u32>) -> StoreFuture<'_, ClothingTables> {
        if self.failing_clothing.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.clothing(ids))
    }

    fn look_table(&self, heritage: u32, gender: u32) -> StoreFuture<'_, Option<LookTable>> {
        if self.failing_looks.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.look_table(heritage, gender))
    }

    fn rooms(&self, landblock: u16) -> StoreFuture<'_, Option<Rooms>> {
        self.rooms_read.fetch_add(1, Ordering::Relaxed);
        if self.failing_rooms.load(Ordering::Relaxed) {
            return Box::pin(async { Err(StoreError::new("unavailable")) });
        }
        self.unless_failing(self.inner.rooms(landblock))
    }

    fn has_rooms(&self) -> StoreFuture<'_, bool> {
        self.unless_failing(self.inner.has_rooms())
    }

    fn world_info(&self) -> StoreFuture<'_, WorldInfo> {
        self.unless_failing(self.inner.world_info())
    }
}

/// Add an account with the password that `login_request` uses.
pub async fn register(store: &dyn Store, account: &str) {
    let hash = Passwords::inline().hash("pw").await.unwrap();
    store.create_account(account, &hash, 0.0).await.unwrap();
}

pub struct Server {
    pub store: Arc<dyn Store>,
    /// In milliseconds
    now: Arc<AtomicU64>,
    pub world: Arc<World>,
}

impl Server {
    pub fn new() -> Self {
        Self::with_store(Arc::new(MemoryStore::new()))
    }

    pub fn with_store(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            now: Arc::new(AtomicU64::new(1_700_000_000_000)),
            world: Arc::new(World::new()),
        }
    }

    /// Start again with the same store and the same clock. What the world knew is gone.
    pub fn restart(&mut self) {
        self.world = Arc::new(World::new());
    }

    pub fn now(&self) -> f64 {
        self.now.load(Ordering::Relaxed) as f64 / 1000.0
    }

    pub fn wait(&self, seconds: u64) {
        self.now.fetch_add(seconds * 1000, Ordering::Relaxed);
    }

    pub fn wait_millis(&self, milliseconds: u64) {
        self.now.fetch_add(milliseconds, Ordering::Relaxed);
    }

    /// Set the clock back, as hosts can.
    pub fn set_back(&self, seconds: u64) {
        self.now.fetch_sub(seconds * 1000, Ordering::Relaxed);
    }

    /// Give `account` a character, and return its ID.
    pub async fn add(&self, account: &str, name: &str) -> u32 {
        register(&*self.store, account).await;
        let setup = CharacterSetup::default();
        let added = self.store.add_character(account, name, setup, self.now());
        match added.await {
            Ok(AddCharacter::Added(id)) => id,
            other => panic!("couldn't add {name}: {other:?}"),
        }
    }

    /// Log in, up to character select.
    pub async fn log_in(&self, account: &str) -> Player {
        let mut player = self.connect(account);
        player.log_in().await;
        player.start().await;
        player
    }

    /// Connect without logging in.
    pub fn connect(&self, account: &str) -> Player {
        let now = self.now.clone();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let log = logs.clone();
        let conn = Connection::new(
            move || now.load(Ordering::Relaxed) as f64 / 1000.0,
            move |line| log.lock().unwrap().push(line.to_string()),
            self.store.clone(),
        );
        Player {
            conn: Box::new(conn.with_world(self.world.clone())),
            sealer: PacketSealer::default(),
            account: account.to_string(),
            partial: HashMap::new(),
            logs,
            now: self.now.clone(),
            world: self.world.clone(),
        }
    }

    /// Log in and enter the world.
    pub async fn enter(&self, account: &str, id: u32) -> Player {
        let mut player = self.log_in(account).await;
        assert!(entered(&player.enter(id).await));
        player
    }
}

/// Do something while a host looks after another player's connection. The clock stands
/// still, so this only does what's due now.
pub async fn while_hosted<T>(player: &mut Player, act: impl Future<Output = T>) -> T {
    let hosting = async {
        loop {
            if player.conn.wakes_in().is_some_and(|left| left.is_zero()) {
                player.conn.wake().await;
            } else {
                player.conn.next_push().await;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        done = act => done,
        () = hosting => unreachable!("a host never stops by itself"),
    }
}

/// Something that the server sent: its opcode and payload.
pub type Received = (u32, Vec<u8>);

pub fn opcodes(received: &[Received]) -> Vec<u32> {
    received.iter().map(|(opcode, _)| *opcode).collect()
}

/// The payload of the only message with this opcode.
pub fn only(received: &[Received], opcode: u32) -> &[u8] {
    let mut found = received.iter().filter(|(other, _)| *other == opcode);
    match (found.next(), found.next()) {
        (Some((_, payload)), None) => payload,
        _ => panic!("not one 0x{opcode:04x}: {:04x?}", opcodes(received)),
    }
}

pub fn roster(received: &[Received]) -> LoginLoginCharacterSet {
    let payload = only(received, CHARACTER_LIST);
    let mut cursor = Cursor::new(payload);
    let list = LoginLoginCharacterSet::read(&mut cursor).unwrap();
    assert_eq!(cursor.position(), payload.len() as u64);
    list
}

pub fn names(list: &LoginLoginCharacterSet) -> Vec<&str> {
    let characters = list.characters.list.iter();
    characters.map(|c| c.name.as_str()).collect()
}

pub fn entered(received: &[Received]) -> bool {
    received.iter().any(|(opcode, _)| *opcode == CREATE_OBJECT)
}

/// The reason in the only message, if that's a Character_CharacterError.
pub fn error(received: &[Received]) -> u32 {
    assert_eq!(opcodes(received), [CHARACTER_ERROR]);
    u32::from_le_bytes(received[0].1[..].try_into().unwrap())
}

pub struct Player {
    /// In a box, as tests move players around, and this takes 7 KB.
    pub conn: Box<Connection>,
    pub sealer: PacketSealer,
    pub account: String,
    partial: HashMap<u32, Vec<u8>>,
    logs: Arc<Mutex<Vec<String>>>,
    now: Arc<AtomicU64>,
    world: Arc<World>,
}

impl Player {
    pub async fn send(&mut self, datagram: Vec<u8>) -> Vec<Received> {
        let datagram = self.sealer.seal(&datagram);
        let replies = self.conn.handle_datagram(&datagram).await;
        replies.iter().for_each(|reply| self.sealer.receive(reply));
        self.read(replies)
    }

    pub async fn log_in(&mut self) -> Vec<Received> {
        self.send(login_request(&self.account)).await
    }

    /// Go from the login to character select.
    pub async fn start(&mut self) {
        self.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
        let received = self.send(message(0xF7E6, &[])).await;
        roster(&received);
    }

    pub async fn enter(&mut self, id: u32) -> Vec<Received> {
        self.send(message(ENTER_WORLD_REQUEST, &[])).await;
        let data = [&id.to_le_bytes()[..], &string_bytes(&self.account)].concat();
        self.send(message(ENTER_WORLD, &data)).await
    }

    /// What the server sends once it's time for what this character does, which a
    /// host waits for. That's now if nothing takes any time.
    pub async fn wake(&mut self) -> Vec<Received> {
        if let Some(time) = self.conn.wakes_in() {
            let milliseconds = time.as_nanos().div_ceil(1_000_000) as u64;
            self.now.fetch_add(milliseconds, Ordering::Relaxed);
        }
        self.woken().await
    }

    /// The same, but without waiting for that time.
    pub async fn woken(&mut self) -> Vec<Received> {
        let pushes = self.conn.wake().await;
        self.read(pushes)
    }

    /// Ask to log off, and wait until that's done.
    pub async fn log_off(&mut self) -> Vec<Received> {
        let received = self.start_log_off().await;
        if !opcodes(&received).contains(&MOTION) {
            return received; // It's no character, or not this player's.
        }
        let now = self.now.fetch_add(5000, Ordering::Relaxed) + 5000;
        self.world.expire(now as f64 / 1000.0);
        self.pushed()
    }

    /// Ask to log off. The character stays for 5 seconds.
    pub async fn start_log_off(&mut self) -> Vec<Received> {
        self.send(message(LOG_OFF, &[])).await
    }

    /// What the server sends without being asked, until it would have to wait.
    pub fn pushed(&mut self) -> Vec<Received> {
        let mut context = Context::from_waker(Waker::noop());
        let mut received = Vec::new();
        loop {
            // Otherwise tokio makes tests that never wait do that at some point.
            let next = tokio::task::unconstrained(self.conn.next_push());
            let next = pin!(next).poll(&mut context);
            match next {
                Poll::Ready(datagrams) => received.extend(self.read(datagrams)),
                Poll::Pending => return received,
            }
        }
    }

    /// The same, but without what comes every few seconds: how much health, stamina and
    /// mana the character got back.
    pub fn news(&mut self) -> Vec<Received> {
        const LEVEL: u32 = 0x02E9;
        let received = self.pushed().into_iter();
        received.filter(|(opcode, _)| *opcode != LEVEL).collect()
    }

    pub fn log(&self) -> String {
        self.logs.lock().unwrap().join("\n")
    }

    fn read(&mut self, datagrams: Vec<Vec<u8>>) -> Vec<Received> {
        let mut received = Vec::new();
        let mut last = 0;
        for datagram in datagrams {
            let flags = u32::from_le_bytes(datagram[4..8].try_into().unwrap());
            if flags & 4 != 0 {
                let sequence = u32::from_le_bytes(datagram[..4].try_into().unwrap());
                // Clients read them in this order.
                assert!(last < sequence, "packet {sequence} comes after {last}");
                last = sequence;
            }
            let mut rest = if flags & 4 == 0 { &[] } else { &datagram[20..] };
            while !rest.is_empty() {
                let u16_at = |at: usize| u16::from_le_bytes([rest[at], rest[at + 1]]);
                let sequence = u32::from_le_bytes(rest[..4].try_into().unwrap());
                let (count, size, index) = (u16_at(8), u16_at(10) as usize, u16_at(12));
                let data = self.partial.entry(sequence).or_default();
                data.extend_from_slice(&rest[16..size]); // The server sends them in order
                if index + 1 == count {
                    let data = self.partial.remove(&sequence).unwrap();
                    let opcode = u32::from_le_bytes(data[..4].try_into().unwrap());
                    assert_eq!(u16_at(14), queue_of(opcode), "queue of 0x{opcode:04X}");
                    received.push((opcode, data[4..].to_vec()));
                }
                rest = &rest[size..];
            }
        }
        received
    }
}

/// What comes of `future`. Panics if it waits for more than 5 seconds, such as for something
/// that `FlakyStore::start` paused.
pub fn finish_soon<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(tokio::task::unconstrained(future));
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..5000 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("it still waits");
}

/// What a client is told about where someone is, and whether they're there and hidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Whereabouts {
    Appears,
    Gone,
    Hidden(bool),
    /// The cell, the place in it, and how often they were teleported.
    At(u32, [f32; 3], u16),
}

pub fn whereabouts(received: &[Received], id: u32) -> Vec<Whereabouts> {
    let about = |(_, payload): &&Received| payload.starts_with(&id.to_le_bytes());
    let one = |(opcode, payload): &Received| {
        let word = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
        Some(match *opcode {
            CREATE_OBJECT => Whereabouts::Appears,
            DELETE_OBJECT => Whereabouts::Gone,
            // SetState, with PhysicsState::HIDDEN
            0xF74B => Whereabouts::Hidden(word(4) & 0x4000 != 0),
            // PositionEvent: the ID, the flags, the cell, the place, the rotation, and the
            // numbers of the instance, the position and the teleport
            0xF748 => {
                let place = [12, 16, 20].map(|at| f32::from_bits(word(at)));
                Whereabouts::At(word(8), place, word(44) as u16)
            }
            _ => return None,
        })
    };
    received.iter().filter(about).filter_map(one).collect()
}
