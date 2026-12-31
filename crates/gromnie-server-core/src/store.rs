//! Pluggable persistence for the server core.
//!
//! Three databases (mirroring ACE deployments), backed by whichever adapter
//! the driver chooses:
//!   - **auth**  — accounts (name, hashed password, created_at)
//!   - **shard** — characters (id, account, name, created_at)
//!   - **world** — world info (key/value rows: name, max_connections)
//!
//! Adapters:
//!   - `gromnie-server-storage` (local): three SQLite files (or `:memory:`
//!     for ephemeral runs) — see its README/docs.
//!   - `worker` (Cloudflare): three D1 databases — see `worker/src/d1_store.rs`.
//!   - `memory` (built in): process-lifetime HashMaps — used as the worker
//!     fallback when no D1 bindings are configured, and in tests.
//!
//! The trait is `async` because Cloudflare D1 is async; SQLite adapters just
//! wrap their synchronous calls in a trivially-polled future. The boxed
//! futures are `Send`-bounded so drivers can run each connection on a
//! spawned task (`tokio::spawn`); the worker bridges its `!Send` D1 futures
//! via `worker::send::SendFuture`. Adapters themselves stay `Send + Sync`.
//!
//! What the store deliberately does **NOT** own:
//!
//! - **Game rules** — leveling/training math lives in `crate::experience`;
//!   the store only persists the resulting stats and returns them.
//! - **Protocol** — no wire/packet types here; the core owns flow state and
//!   asheron-rs owns packet parsing.
//! - **Leveling math** — levels are derived from experience by
//!   `crate::experience`, never recomputed here.
//!
//! The store's contract is dumb persistence: it stores the JSON/rows it is
//! handed and returns them unchanged. Any interpretation of that data is the
//! caller's job.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::allegiance::{MAX_DEPTH, MAX_VASSALS};
use crate::appearance::CharacterSetup;
pub use crate::charter::Charter;
use crate::contracts::{self, ContractRecord, Tracked};
use crate::corpses::CorpseRecord;
use crate::enchantments::Enchantments;
use crate::experience::{CharacterStats, VITALS_COUNT};
use crate::fixtures::{self, FixtureRecord};
use crate::hand_ins::HandIn;
use crate::items::books::{self, Page, PageChange};
use crate::items::deals::Deal;
use crate::items::inscriptions::{self, Inscription};
use crate::items::placements::{self, PlacementRecord};
use crate::items::store::{ContainedItem, Items, Moved, has_all};
use crate::items::{
    Definition, GiveItem, GroundRow, ItemRecord, Move, NewItem, Stack, definitions,
};
use crate::links;
use crate::looks::clothing::ClothingTables;
use crate::looks::tables::{LookTable, Tables as ImportedLooks};
use crate::moderation::store::{self as moderation_store, Tables};
use crate::moderation::{Record, Report, Role, Sanctions};
use crate::monsters::{self, MonsterRecord};
use crate::movement::Position;
use crate::npcs::{self, NpcRecord};
use crate::ownership::{Access, OwnedHouse, Purchase, Rent, RentPayment, WAIT};
use crate::passing_up::{Merits, Service};
use crate::portals::{self, PortalRecord};
use crate::recipes::{self, RecipeRecord};
use crate::rooms::{AllRooms, Rooms};
use crate::skills::Skills;
use crate::spells::{self, SpellRecord};
use crate::stamps::{self, Stamp, StampChange};
use crate::ties::Ties;
use crate::treasure::{self, DetailsRecord};

/// How many characters an account can have, as in retail. Deleted ones count
/// until they're removed.
pub const MAX_CHARACTERS: usize = 11;

/// The IDs that characters can have, which is the range of ACE's player GUIDs.
/// The client only takes someone for a player if their ID is from 0x5000_0001 to
/// 0x6FFF_FFFF. Otherwise it doesn't let the player reply to their tells, for
/// example.
pub const FIRST_CHARACTER_ID: u32 = 0x5000_0001;
pub const LAST_CHARACTER_ID: u32 = 0x5FFF_FFFF;

/// Any error surfaced by a storage adapter.
#[derive(Debug, Clone)]
pub struct StoreError {
    message: String,
}

impl StoreError {
    pub fn new<M: Into<String>>(message: M) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub(crate) fn no_ids_left() -> Self {
        Self::new("no character IDs are left")
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StoreError {}

/// An account row (auth database).
#[derive(Clone, PartialEq)]
pub struct AccountRecord {
    pub name: String,
    /// By `Passwords::hash`
    pub password_hash: String,
    pub created_at: f64,
}

/// The hash mustn't end up in a log.
impl std::fmt::Debug for AccountRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountRecord")
            .field("name", &self.name)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// A character row (shard database).
#[derive(Clone, Debug, PartialEq)]
pub struct CharacterRecord {
    pub id: u32,
    pub account: String,
    pub name: String,
    pub created_at: f64,
    /// Appearance setup established by character creation.
    pub setup_id: u32,
    pub heritage_group: u32,
    pub gender: u32,
    /// When it's removed for good, in seconds, if the player deleted it.
    pub delete_at: Option<f64>,
}

impl CharacterRecord {
    pub fn setup(&self) -> CharacterSetup {
        CharacterSetup {
            setup_id: self.setup_id,
            heritage_group: self.heritage_group,
            gender: self.gender,
        }
    }
}

/// A character in an allegiance.
#[derive(Clone, Debug, PartialEq)]
pub struct MemberRecord {
    pub id: u32,
    pub account: String,
    pub name: String,
    pub level: u32,
    pub heritage_group: u32,
    pub gender: u32,
    /// `None` for the monarch.
    pub oath: Option<Oath>,
    pub merits: Merits,
    /// Experience from vassals that the character gets when it enters the world.
    pub waiting: u32,
}

/// What `shard_sql::allegiance_members` selects, in this order.
#[derive(Deserialize)]
pub struct MemberRow {
    pub id: u32,
    pub account: String,
    pub name: String,
    pub heritage_group: u32,
    pub gender: u32,
    pub stats: Option<String>,
    pub played: Option<u32>,
    pub patron_id: Option<u32>,
    pub sworn_at: Option<f64>,
    pub played_at: Option<u32>,
    pub passes_up: Option<u32>,
    pub passed_up: Option<u32>,
    pub waiting: Option<u32>,
}

/// The part of `CharacterStats` that matters in an allegiance.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct MemberStats {
    level: Option<u32>,
    skills: Option<Skills>,
    enchantments: Option<Enchantments>,
}

impl MemberRow {
    /// `read` parses the stats from JSON. If they can't be read, that must not hide
    /// everyone else, so then it's as if the character were new.
    pub fn into_record(self, read: impl Fn(&str) -> Option<MemberStats>) -> MemberRecord {
        let row = self;
        let stats = row.stats.as_deref().and_then(read).unwrap_or_default();
        let stats = CharacterStats {
            level: stats.level.unwrap_or(1),
            skills: stats.skills.unwrap_or_default(),
            enchantments: stats.enchantments.unwrap_or_default(),
            ..CharacterStats::default()
        };
        MemberRecord {
            id: row.id,
            account: row.account,
            name: row.name,
            level: stats.level,
            heritage_group: row.heritage_group,
            gender: row.gender,
            oath: row.patron_id.map(|patron| Oath {
                patron,
                sworn_at: row.sworn_at.unwrap_or_default(),
                played_at: row.played_at.unwrap_or_default(),
                passes_up: row.passes_up.is_some_and(|it| it != 0),
                passed_up: row.passed_up.unwrap_or_default(),
            }),
            merits: Merits::of(&stats, row.played.unwrap_or_default()),
            waiting: row.waiting.unwrap_or_default(),
        }
    }
}

/// An oath of allegiance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oath {
    /// The character that it was sworn to.
    pub patron: u32,
    /// When, in seconds.
    pub sworn_at: f64,
    /// How many seconds the vassal had been played by then.
    pub played_at: u32,
    /// Whether the patron gets any of the vassal's experience.
    pub passes_up: bool,
    /// How much of it the vassal has generated for this patron. It's kept if the vassal
    /// breaks the oath and swears to the same patron again.
    pub passed_up: u32,
}

impl Oath {
    /// How long ago that was, for a vassal that has been played for so many seconds.
    pub(crate) fn service(&self, played: u32, now: f64) -> Service {
        Service {
            // An oath can't be from the future, but clocks can change.
            sworn_for: (now - self.sworn_at).max(0.0),
            played: played.saturating_sub(self.played_at).into(),
        }
    }
}

/// Experience that a vassal generated for its patron.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PassedUp {
    pub vassal: u32,
    pub patron: u32,
    pub generated: u64,
    /// What the patron gets of that when it enters the world. 0 if it's there.
    pub waits: u64,
}

/// Charters of allegiances, by monarch.
pub type Charters = Vec<(u32, Charter)>;

/// What to find a character by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CharacterKey<'a> {
    Id(u32),
    /// Case doesn't matter.
    Name(&'a str),
}

/// What came of adding a character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AddCharacter {
    /// It was added with this ID.
    Added(u32),
    NameInUse,
    NoAccount,
    /// It has `MAX_CHARACTERS` already.
    AccountFull,
}

/// A friend on a character's list, as they were when they were added. They may
/// not exist anymore, and then another character can have the same ID.
#[derive(Clone, Debug, PartialEq)]
pub struct FriendRecord {
    pub id: u32,
    pub name: String,
}

/// What came of adding a friend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AddFriend {
    Added,
    AlreadyAdded,
    /// The list already has as many friends as it can.
    Full,
}

/// The most seconds that a character can have played: as many as fit in the
/// client's property, which is 68 years.
pub const MAX_TIME_PLAYED: u32 = i32::MAX as u32;

/// World metadata (world database).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldInfo {
    pub name: String,
    pub max_connections: u32,
}

/// Storage adapter for the three databases. `Connection::handle_datagram`
/// calls these; implementations return `Err(StoreError)` on failure so the
/// core can log it and keep the flow moving.
pub trait Store: Send + Sync + 'static {
    /// Load a character's experience/attribute/vital state; `None` when the
    /// character has no stored stats yet (e.g. just created).
    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>>;

    /// Persist a character's experience/attribute/vital state (upsert).
    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// Persist `new` if the stored state is still `old`, where `None` means
    /// that there isn't any. Returns whether it was. The check and the write
    /// have to be atomic, so that two connections can't spend the same
    /// experience.
    fn replace_stats<'a>(
        &'a self,
        character_id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>>;

    /// Add an account, unless there's one with this name. Returns whether it was
    /// added. The check and the insertion have to be atomic, or two connections
    /// could register the same name. `password_hash` is by `Passwords::hash`.
    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// The same for an account that's linked to `did` from the start. Nobody else may get to
    /// see the account without its link.
    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Whose tickets are good for `account`, if anyone's.
    fn get_did<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, StoreError>> + Send + 'a>>;

    /// Use a login ticket up. Returns whether it wasn't used before, which has to be atomic,
    /// or two connections could use the same one. Tickets that expired by `forget` can be
    /// forgotten. Both times are in seconds since 1970.
    fn use_ticket<'a>(
        &'a self,
        id: &'a str,
        expires: f64,
        forget: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Add a character with its stats and `items` to `account`, unless any account has one
    /// with this name. Case doesn't matter. An account can have
    /// `MAX_CHARACTERS`. The checks and all insertions have to be atomic. IDs
    /// are from `FIRST_CHARACTER_ID` to `LAST_CHARACTER_ID`, and never used
    /// again. It's an error if none are left.
    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>>;

    /// Add a character that doesn't have stats or items yet.
    fn add_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        self.create_character(account, name, setup, created_at, None, &[])
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>>;

    /// Find a character of any account. Older databases can have the same name
    /// more than once; the first of them counts.
    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>;

    /// Add to how long a character has been played, up to `MAX_TIME_PLAYED`, and
    /// store where and how it is. `None` leaves that as it was. Returns what's stored
    /// then. This has to be atomic, so that no two connections can lose each
    /// other's time.
    fn save_played(
        &self,
        character_id: u32,
        progress: Played,
    ) -> Pin<Box<dyn Future<Output = Result<Played, StoreError>> + Send + '_>>;

    /// List the items that a character has, in the order of their IDs. Apart
    /// from `create_character`, there's no way to give them more here, as only the
    /// operator can, outside of the game.
    fn list_items(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ItemRecord>, StoreError>> + Send + '_>>;

    /// The same for several containers that aren't characters, each with the container
    /// that it's in.
    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContainedItem>, StoreError>> + Send + 'a>>;

    /// The definitions of these classes of items, in any order, without those
    /// that there aren't any of.
    fn item_definitions<'a>(
        &'a self,
        classes: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Definition>, StoreError>> + Send + 'a>>;

    /// What's in books of this class, page by page.
    fn book_pages(
        &self,
        class: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>>;

    /// List what lies on the ground, in the order of the IDs.
    fn ground_items(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GroundRow>, StoreError>> + Send + '_>>;

    /// Remove these items for good, except for those that aren't on the ground
    /// anymore.
    fn remove_ground_items<'a>(
        &'a self,
        ids: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// What's written on this item, if anything.
    fn inscription(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Inscription>, StoreError>> + Send + '_>>;

    /// Which items of these characters and vendors a player wrote something on or in: an
    /// inscription, or pages of a book, also empty ones. In the order of their IDs.
    fn written_items<'a>(
        &'a self,
        owners: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + 'a>>;

    /// Write on an item, or remove what's there if the text is empty. Returns
    /// whether anything changed: the scribe has to have the item, and nobody
    /// else's inscription can be on it. This has to be atomic.
    fn inscribe<'a>(
        &'a self,
        item: u32,
        inscription: &'a Inscription,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// What players wrote in this book, page by page.
    fn item_pages(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>>;

    /// Change one page of a book. Returns whether that was possible: only who has
    /// the book can, only a page's author can change it, and a new page has to
    /// come right after the last one. This has to be atomic.
    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Move, merge, split, drop or pick up items, completely or not at all, and
    /// with the stamp that comes with it. The world also puts items on the ground
    /// like this, as character 0.
    /// Returns `None` without doing anything if what the character has, or the
    /// item on the ground or the stamp, isn't exactly what the move was planned with. This has
    /// to be atomic, so that no two connections can lose or double an item.
    fn move_items<'a>(
        &'a self,
        character_id: u32,
        planned: &'a Move,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>>;

    /// Buy, make or use up items, in the same way: completely or not at all, and only if
    /// the character has exactly what the deal was planned with. That includes the
    /// character's vitals, if the deal has any.
    fn make_deal<'a>(
        &'a self,
        character_id: u32,
        deal: &'a Deal,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>>;

    /// The items that the world has in certain places, in the order of their IDs.
    fn item_placements(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PlacementRecord>, StoreError>> + Send + '_>>;

    /// The stamp that a character has for a quest, if there's one. A move can
    /// change it.
    fn stamp<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Stamp>, StoreError>> + Send + 'a>>;

    /// Count one more kill for a quest that asks for `goal` of them. Returns how many there
    /// are now, which is never more than that. If the character doesn't have a stamp for
    /// the quest, this kill is the first one if it `begins` the quest. Otherwise it doesn't
    /// count, and this returns `None`.
    fn count_kill<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>>;

    /// The contracts that a character has and the quests that they did, both in order. A
    /// hand-in can add to them.
    fn tracked(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Tracked, StoreError>> + Send + '_>>;

    /// Take a contract from a character, if they have it. Their stamps stay.
    fn abandon_contract(
        &self,
        character_id: u32,
        contract: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>>;

    /// Hand an item to an NPC, or get something from one: take the item, add those that
    /// the NPC gives, with a contract if there's one, stamp the character, and replace the stats with those that have the
    /// reward. All of that has to be atomic, and only happens if the character's items,
    /// stats and stamp are exactly what it was planned with. Otherwise it returns `None`.
    fn hand_in<'a>(
        &'a self,
        character_id: u32,
        hand_in: &'a HandIn,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>>;

    /// List a character's friends in the order of their IDs.
    fn list_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FriendRecord>, StoreError>> + Send + 'a>>;

    /// Add a friend, unless the character has `limit` others or more. If a
    /// friend with another name had this ID, this one takes their place. All of
    /// that has to be atomic.
    fn add_friend<'a>(
        &'a self,
        character_id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<AddFriend, StoreError>> + Send + 'a>>;

    /// Remove a friend, if they're on the list.
    fn remove_friend<'a>(
        &'a self,
        character_id: u32,
        friend_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    fn clear_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// Have a character of `account` removed at `delete_at`. Returns whether it
    /// did: not if it's someone else's, or deleted already.
    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        delete_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Keep a deleted character of `account`, unless it should have been
    /// removed by now. Returns whether it did.
    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Remove the deleted characters whose time has come, and all that's stored
    /// about them, completely or not at all. That includes oaths from and to
    /// them, their charters, and that they're approved in others. Returns their
    /// IDs.
    fn remove_deleted(
        &self,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + '_>>;

    /// Everyone who swore allegiance to someone, or was sworn to.
    fn allegiance_members(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MemberRecord>, StoreError>> + Send + '_>>;

    /// Have the character `vassal` swear this oath of allegiance. Its `passed_up` doesn't
    /// count: this returns what's stored about that from an earlier oath to the same patron.
    /// Returns `None` if it didn't swear: if either is deleted, both are of one account, the
    /// vassal has a patron already, the patron has `MAX_VASSALS`, or the patron
    /// is below the vassal. The vassal's own followers come along, and there
    /// can't be more than `MAX_DEPTH` members between the monarch and the lowest
    /// of them, both included. The checks and the change have to be atomic.
    fn swear(
        &self,
        vassal: u32,
        oath: Oath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>>;

    /// Add to what vassals passed up to their patrons and to what waits for these, all at
    /// once. From then on, their oaths say that they do. The former doesn't count for
    /// vassals that swore to another patron in the meantime.
    fn pass_up<'a>(
        &'a self,
        passed: &'a [PassedUp],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// How much experience from vassals waits for a character.
    fn waiting_experience(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<u32, StoreError>> + Send + '_>>;

    /// Replace a character's stats with those that have the experience that waited, which
    /// doesn't wait anymore then. Returns whether it did: not if the old stats or the
    /// experience are different by now. Then nothing changes.
    fn collect_experience<'a>(
        &'a self,
        character_id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// The charters of allegiances, by monarch. One that can't be read has to be
    /// `Charter::unreadable()`.
    fn allegiance_charters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Charters, StoreError>> + Send + '_>>;

    /// Replace the charter of `monarch`, and end the oaths of these vassals to
    /// these patrons, all at once. Returns whether it did: not if one of the
    /// oaths doesn't exist, or if another charter has the same name, in any
    /// case. Then nothing changes.
    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// End the oath of `vassal` to `patron`. Returns whether there was one.
    fn break_oath(
        &self,
        vassal: u32,
        patron: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>>;

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>>;

    /// All NPCs, in the order of their IDs.
    fn npcs(&self)
    -> Pin<Box<dyn Future<Output = Result<Vec<NpcRecord>, StoreError>> + Send + '_>>;

    /// All contracts, in the order of their numbers.
    fn contracts(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContractRecord>, StoreError>> + Send + '_>>;

    /// All recipes for crafting.
    fn recipes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecipeRecord>, StoreError>> + Send + '_>>;

    /// All spells that players can know, in the order of their numbers.
    fn spells(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SpellRecord>, StoreError>> + Send + '_>>;

    /// All monsters, in the order of their IDs, and pets, which all have the ID 0, in the order of
    /// their classes.
    fn monsters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MonsterRecord>, StoreError>> + Send + '_>>;

    /// What's different about each item that treasure can be, in the order of the tiers and
    /// classes.
    fn treasure_details(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DetailsRecord>, StoreError>> + Send + '_>>;

    /// All portals, in the order of their IDs.
    fn portals(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PortalRecord>, StoreError>> + Send + '_>>;

    /// All fixtures, in the order of their IDs.
    fn fixtures(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FixtureRecord>, StoreError>> + Send + '_>>;

    /// All houses that somebody owns, in the order of their numbers.
    fn owned_houses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<OwnedHouse>, StoreError>> + Send + '_>>;

    /// When this account last bought a house, in seconds, also if it doesn't have it
    /// anymore.
    fn last_house_purchase<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>>;

    /// Give a character a house for what it costs, completely or not at all. Returns
    /// whether it did: not if somebody owns it, if the account has a house already or
    /// has to wait, or if the character's items aren't exactly what this was planned
    /// with. All of that has to be atomic.
    fn buy_house<'a>(
        &'a self,
        character_id: u32,
        purchase: &'a Purchase,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// The corpses of players.
    fn corpses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CorpseRecord>, StoreError>> + Send + '_>>;

    /// Add the corpse of a player. This doesn't put anything in it.
    fn add_corpse<'a>(
        &'a self,
        corpse: &'a CorpseRecord,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// Remove the corpse of a player, but not what's in it.
    fn remove_corpse(
        &self,
        id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>>;

    /// Take the house of a character away. Returns which it was, if it had one.
    fn abandon_house(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>>;

    /// Pay rent, completely or not at all. Returns whether it did: not if the rent isn't
    /// as it was planned with anymore, or the payer's items aren't. All of that has to be
    /// atomic. Whoever pays doesn't have to own the house.
    fn pay_rent<'a>(
        &'a self,
        payer: u32,
        payment: &'a RentPayment,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Start the next period of a house's rent at this time, in seconds. Returns whether
    /// it did: not if the rent isn't like this anymore.
    fn collect_rent<'a>(
        &'a self,
        rent: &'a Rent,
        next: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Take a house away. Returns whether it did: not if the rent isn't like this
    /// anymore. `forget_loss` finds it once.
    fn lose_house<'a>(
        &'a self,
        rent: &'a Rent,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Change who can go into a house. Returns whether it did: not if `owner` doesn't own
    /// it, or if that isn't as it was `before`.
    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Whether a character lost its house and wasn't told yet. After this, it was.
    fn forget_loss(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>>;

    /// What characters of a heritage and gender can look like. `None` if the
    /// operator didn't import that, which only they can.
    fn look_table(
        &self,
        heritage: u32,
        gender: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LookTable>, StoreError>> + Send + '_>>;

    /// The clothing with these IDs. It leaves out what wasn't imported.
    fn clothing(
        &self,
        ids: Vec<u32>,
    ) -> Pin<Box<dyn Future<Output = Result<ClothingTables, StoreError>> + Send + '_>>;

    /// Which rooms of a landblock can be seen from which. `None` if the operator
    /// didn't import any for it, which only they can.
    fn rooms(
        &self,
        landblock: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Rooms>, StoreError>> + Send + '_>>;

    /// Whether the operator imported any rooms.
    fn has_rooms(&self) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>>;

    /// What an account may do. There's no way to change this here, as only the
    /// operator can, outside of the game. A role that the store doesn't know is
    /// an error.
    fn get_role<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Role, StoreError>> + Send + 'a>>;

    fn get_sanctions<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Sanctions, StoreError>> + Send + 'a>>;

    /// Change an account's sanctions as `record` says and log that, completely
    /// or not at all. Only the latest records are kept.
    ///
    /// Returns `false`, and changes nothing, unless the moderator's account has
    /// at least `role`, the other account has less, and the moderator is neither
    /// banned nor gagged at that time. This has to be checked in the same
    /// transaction. `role` is `Moderator` or `Admin`.
    fn moderate<'a>(
        &'a self,
        role: Role,
        record: &'a Record,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>>;

    /// Keep a report. Only the latest are kept, and even fewer by one account.
    fn add_report<'a>(
        &'a self,
        report: &'a Report,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>>;

    /// The latest reports, newest first.
    fn recent_reports(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Report>, StoreError>> + Send + '_>>;
}

/// Canonical schema for the auth database (accounts, whom they're linked to, login
/// tickets that were used, and what moderators do).
///
/// `prefix` is the SQLite attach alias ("auth"); pass `None` for a bare
/// database (Cloudflare D1 has no alias).
pub fn auth_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.accounts"),
        None => "accounts".to_string(),
    };
    let tickets = match prefix {
        Some(p) => format!("{p}.used_tickets"),
        None => "used_tickets".to_string(),
    };
    let moderation = moderation_store::schema(prefix);
    let links = links::schema(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (name TEXT PRIMARY KEY, password_hash TEXT NOT NULL, created_at REAL NOT NULL); CREATE TABLE IF NOT EXISTS {tickets} (id TEXT PRIMARY KEY, expires REAL NOT NULL); {links} {moderation}"
    )
}

/// Returns a row if the auth database is from an older version. Those stored
/// passwords as plain text, in a column with another name. Check this before
/// changing anything in the databases, and fail with `OLD_ACCOUNTS`.
pub fn old_accounts_sql(prefix: Option<&str>) -> String {
    let schema = prefix.map_or(String::new(), |prefix| format!(", '{prefix}'"));
    format!("SELECT name FROM pragma_table_info('accounts'{schema}) WHERE name = 'password'")
}

pub const OLD_ACCOUNTS: &str = "this auth database is from an older version, which stored passwords as plain text. Delete it to start over. Delete the shard database too, or whoever registers the name of an old account first gets its characters";

/// What changes while a character is played.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Played {
    /// How long it has been played.
    pub seconds: u32,
    /// Where it was last on the ground. `None` if it never entered the world.
    pub place: Option<Position>,
    /// What its vitals were last. `None` if it never entered the world: then it still
    /// has those that it was created with.
    pub vitals: Option<[u32; VITALS_COUNT]>,
    /// Where it was when it used a lifestone last. `None` if it never did.
    pub lifestone: Option<Position>,
    /// What spells tied it to. `None` if none ever did.
    pub ties: Option<Ties>,
}

impl Played {
    /// Only that it has been played for so long.
    pub fn for_seconds(seconds: u32) -> Self {
        Self {
            seconds,
            ..Self::default()
        }
    }

    /// The vitals as they're stored.
    pub fn vitals_text(&self) -> Option<String> {
        self.vitals.map(vitals_text)
    }

    /// A stored place that makes no sense counts as none. So do such vitals and ties.
    pub fn from_row(
        seconds: u32,
        place: Option<&str>,
        vitals: Option<&str>,
        lifestone: Option<&str>,
        ties: Option<&str>,
    ) -> Self {
        let vitals = vitals.and_then(|text| {
            let vitals = text.split(' ').map(str::parse);
            let vitals: Result<Vec<u32>, _> = vitals.collect();
            vitals.ok()?.try_into().ok()
        });
        Self {
            seconds,
            place: place.and_then(Position::from_text),
            vitals,
            lifestone: lifestone.and_then(Position::from_text),
            ties: ties.and_then(Ties::from_text),
        }
    }
}

/// Vitals as they're stored.
pub fn vitals_text(vitals: [u32; VITALS_COUNT]) -> String {
    vitals.map(|vital| vital.to_string()).join(" ")
}

/// Canonical schema for the shard database (characters, their friends and items).
/// Indexes are intentionally omitted: SQLite rejects schema-qualified table
/// names in CREATE INDEX, and the prototype queries are small enough.
pub fn shard_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.characters"),
        None => "characters".to_string(),
    };
    let stats_table = match prefix {
        Some(p) => format!("{p}.character_stats"),
        None => "character_stats".to_string(),
    };
    let friends_table = match prefix {
        Some(p) => format!("{p}.character_friends"),
        None => "character_friends".to_string(),
    };
    let played_table = played_table(prefix);
    let deletion = crate::shard_sql::deletion_schema(prefix);
    let oaths = crate::shard_sql::oath_schema(prefix);
    let items = crate::items::store::schema(prefix);
    let inscriptions = inscriptions::schema(prefix);
    let pages = books::item_schema(prefix);
    let stamps = stamps::shard_schema(prefix);
    let houses = crate::ownership::schema(prefix);
    let corpses = crate::corpses::schema(prefix);
    let contracts = contracts::shard_schema(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (id INTEGER PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL, created_at REAL NOT NULL, setup_id INTEGER NOT NULL DEFAULT 33554433, heritage_group INTEGER NOT NULL DEFAULT 1, gender INTEGER NOT NULL DEFAULT 1); CREATE TABLE IF NOT EXISTS {stats_table} (character_id INTEGER PRIMARY KEY, stats TEXT NOT NULL); CREATE TABLE IF NOT EXISTS {friends_table} (character_id INTEGER NOT NULL, friend_id INTEGER NOT NULL, name TEXT NOT NULL, PRIMARY KEY (character_id, friend_id)); CREATE TABLE IF NOT EXISTS {played_table} (character_id INTEGER PRIMARY KEY, seconds INTEGER NOT NULL, place TEXT, vitals TEXT, lifestone TEXT, ties TEXT); {deletion} {oaths} {items} {inscriptions} {pages} {stamps} {contracts} {houses} {corpses}"
    )
}

fn played_table(prefix: Option<&str>) -> String {
    prefix.map_or_else(String::new, |p| format!("{p}.")) + "character_played"
}

/// The statement for `Store::save_played`. It takes the character's ID, the
/// seconds to add, the place from `Position::to_text` or NULL, `Played::vitals_text` or
/// NULL, the place of the lifestone like the other, and the ties as text or NULL. It returns
/// the new `seconds`, `place`, `vitals`, `lifestone` and `ties`, for `Played::from_row`.
pub fn save_played_sql(prefix: Option<&str>) -> String {
    let table = played_table(prefix);
    format!(
        "INSERT INTO {table} (character_id, seconds, place, vitals, lifestone, ties) VALUES (?1, MIN(?2, {MAX_TIME_PLAYED}), ?3, ?4, ?5, ?6) ON CONFLICT (character_id) DO UPDATE SET seconds = MIN(seconds + excluded.seconds, {MAX_TIME_PLAYED}), place = COALESCE(excluded.place, place), vitals = COALESCE(excluded.vitals, vitals), lifestone = COALESCE(excluded.lifestone, lifestone), ties = COALESCE(excluded.ties, ties) RETURNING seconds, place, vitals, lifestone, ties"
    )
}

/// The statement for the vitals of a deal: see `Store::make_deal`. It has to run in one
/// transaction with those of `items::store::move_items`, before them, and does something
/// in the same cases. It takes the character's ID, `vitals_text`, and the first
/// two of `items::store::move_parameters`.
pub fn save_vitals_sql(prefix: Option<&str>) -> String {
    let table = played_table(prefix);
    let had_all = has_all(prefix, "?3", "?4");
    format!(
        "INSERT INTO {table} (character_id, seconds, vitals) SELECT ?1, 0, ?2 WHERE {had_all} ON CONFLICT (character_id) DO UPDATE SET vitals = excluded.vitals"
    )
}

/// Canonical schema for the world database (world info, looks, what kinds of items
/// there are, recipes, spells, NPCs, monsters, portals, fixtures, houses, quests,
/// contracts, and items that lie in a place). The default rows are inserted by the
/// schema migration; customize by updating them afterwards. See `items::definitions`,
/// `items::placements`, `npcs`, `monsters`, `portals`, `fixtures`, `houses`, `recipes`,
/// `spells`, `stamps` and `contracts`.
pub fn world_schema(prefix: Option<&str>) -> String {
    let table = match prefix {
        Some(p) => format!("{p}.world_info"),
        None => "world_info".to_string(),
    };
    let items = definitions::schema(prefix);
    let books = books::schema(prefix);
    let looks = crate::looks::store::schema(prefix);
    let rooms = crate::rooms::store::schema(prefix);
    let recipes = recipes::schema(prefix);
    let spells = spells::schema(prefix);
    let npcs = npcs::schema(prefix);
    let monsters = monsters::schema(prefix);
    let portals = portals::schema(prefix);
    let fixtures = fixtures::schema(prefix);
    let quests = stamps::world_schema(prefix);
    let contracts = contracts::world_schema(prefix);
    let placements = placements::schema(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT OR IGNORE INTO {table} (key, value) VALUES ('name', 'gromnie'), ('max_connections', '1'); {items} {books} {looks} {rooms} {recipes} {spells} {npcs} {monsters} {portals} {fixtures} {quests} {contracts} {placements}"
    )
}

/// Process-lifetime in-memory storage. Used by the worker as a fallback when
/// no D1 bindings are configured, and by the core test suite. NOT durable:
/// restarting the driver wipes everything.
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    inner: Arc<Mutex<HashMap<String, StoredAccount>>>,
    stats: Arc<Mutex<HashMap<u32, CharacterStats>>>,
    progress: Arc<Mutex<HashMap<u32, Played>>>,
    friends: Arc<Mutex<HashMap<u32, BTreeMap<u32, String>>>>,
    moderation: Arc<Mutex<Tables>>,
    /// DIDs, by account. Lock `inner` first.
    links: Arc<Mutex<HashMap<String, String>>>,
    /// When each login ticket that was used expires.
    used_tickets: Arc<Mutex<HashMap<String, f64>>>,
    /// The highest ID that a removed character had. Lock `inner` first.
    last_removed: Arc<Mutex<u32>>,
    /// By vassal. Lock the others first.
    oaths: Arc<Mutex<HashMap<u32, Oath>>>,
    /// By vassal: the patron and the experience.
    passed_up: Arc<Mutex<HashMap<u32, (u32, u32)>>>,
    /// Experience, by character.
    waiting: Arc<Mutex<HashMap<u32, u32>>>,
    /// By monarch. Lock the others first.
    charters: Arc<Mutex<HashMap<u32, Charter>>>,
    looks: Arc<Mutex<ImportedLooks>>,
    rooms: Arc<Mutex<AllRooms>>,
    /// Lock the others first.
    items: Arc<Mutex<Items>>,
    /// By ID.
    npcs: Arc<Vec<NpcRecord>>,
    monsters: Arc<Vec<MonsterRecord>>,
    /// Those from `treasure::details`, unless there are others.
    treasure_details: Option<Arc<Vec<DetailsRecord>>>,
    /// Those from `recipes::temporary`, unless there are others.
    recipes: Option<Arc<Vec<RecipeRecord>>>,
    /// Those from `spells::temporary`, unless there are others.
    spells: Option<Arc<Vec<SpellRecord>>>,
    placements: Arc<Vec<PlacementRecord>>,
    portals: Arc<Vec<PortalRecord>>,
    fixtures: Arc<Vec<FixtureRecord>>,
    /// Lock the others first.
    houses: Arc<Mutex<Houses>>,
    corpses: Arc<Mutex<BTreeMap<u32, CorpseRecord>>>,
}

#[derive(Debug, Default)]
struct Houses {
    /// By number.
    owned: BTreeMap<u32, OwnedHouse>,
    /// When each account last bought one.
    purchases: HashMap<String, u32>,
    /// Who lost theirs and doesn't know yet.
    lost: HashSet<u32>,
}

impl Houses {
    /// The house with this rent, unless something changed.
    fn current(&mut self, rent: &Rent) -> Option<&mut OwnedHouse> {
        let house = self.owned.get_mut(&rent.house)?;
        (house.rent() == *rent).then_some(house)
    }
}

#[derive(Clone, Debug)]
struct StoredAccount {
    account: AccountRecord,
    characters: Vec<CharacterRecord>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Have these NPCs. Without this, there are none.
    pub fn with_npcs(mut self, mut npcs: Vec<NpcRecord>) -> Self {
        npcs.sort_by_key(|npc| npc.id);
        self.npcs = Arc::new(npcs);
        self
    }

    /// Have these recipes instead of the temporary ones.
    pub fn with_recipes(mut self, recipes: Vec<RecipeRecord>) -> Self {
        self.recipes = Some(Arc::new(recipes));
        self
    }

    /// Have these spells instead of the temporary ones.
    pub fn with_spells(mut self, spells: Vec<SpellRecord>) -> Self {
        self.spells = Some(Arc::new(spells));
        self
    }

    /// Have these monsters. Without this, there are none.
    pub fn with_monsters(mut self, mut monsters: Vec<MonsterRecord>) -> Self {
        // Pets all have the ID 0.
        monsters.sort_by_key(|monster| (monster.id, monster.class));
        self.monsters = Arc::new(monsters);
        self
    }

    /// Have these instead of those that come with the server.
    pub fn with_treasure_details(mut self, details: Vec<DetailsRecord>) -> Self {
        self.treasure_details = Some(Arc::new(details));
        self
    }

    /// Have these items in the world. Without this, there are none.
    pub fn with_placements(mut self, mut placements: Vec<PlacementRecord>) -> Self {
        placements.sort_by_key(|placement| placement.id);
        self.placements = Arc::new(placements);
        self
    }

    /// Have these fixtures. Without this, there are none.
    pub fn with_fixtures(mut self, mut fixtures: Vec<FixtureRecord>) -> Self {
        fixtures.sort_by_key(|fixture| fixture.id);
        self.fixtures = Arc::new(fixtures);
        self
    }

    /// Have these portals. Without this, there are none.
    pub fn with_portals(mut self, mut portals: Vec<PortalRecord>) -> Self {
        portals.sort_by_key(|portal| portal.id);
        self.portals = Arc::new(portals);
        self
    }

    /// Give `account` a role, for the operator. Returns whether there's such an
    /// account.
    pub fn set_role(&self, account: &str, role: Role) -> Result<bool, StoreError> {
        if !lock(&self.inner)?.contains_key(account) {
            return Ok(false);
        }
        lock(&self.moderation)?.roles.insert(account.into(), role);
        Ok(true)
    }

    /// Link `account` to `did`, for the operator. Returns whether there's such an account.
    pub fn link_account(&self, account: &str, did: &str) -> Result<bool, StoreError> {
        let accounts = lock(&self.inner)?;
        if !accounts.contains_key(account) {
            return Ok(false);
        }
        lock(&self.links)?.insert(account.into(), did.into());
        Ok(true)
    }

    /// Undo that. Returns whether `account` was linked.
    pub fn unlink_account(&self, account: &str) -> Result<bool, StoreError> {
        Ok(lock(&self.links)?.remove(account).is_some())
    }

    /// Replace what characters can look like, for the operator.
    pub fn set_look_tables(&self, tables: ImportedLooks) -> Result<(), StoreError> {
        *lock(&self.looks)? = tables;
        Ok(())
    }

    /// Replace which rooms can be seen from which, for the operator.
    pub fn set_rooms(&self, rooms: AllRooms) -> Result<(), StoreError> {
        *lock(&self.rooms)? = rooms;
        Ok(())
    }

    /// Give the character called `name`, in any case, a new item, for the
    /// operator. They see it the next time they enter the world.
    pub fn give_item(&self, name: &str, stack: Stack) -> Result<GiveItem, StoreError> {
        let guard = lock(&self.inner)?;
        let characters = guard.values().flat_map(|s| &s.characters);
        let named = characters.filter(|c| c.name.eq_ignore_ascii_case(name));
        let Some(owner) = named.map(|c| c.id).min() else {
            return Ok(GiveItem::NoCharacter);
        };
        lock(&self.items)?.give(owner, stack)
    }

    /// What moderators did, oldest first.
    pub fn moderation_log(&self) -> Result<Vec<Record>, StoreError> {
        Ok(lock(&self.moderation)?.log.iter().cloned().collect())
    }
}

/// How many levels of members there are from the monarch down to `member`. More
/// than `MAX_DEPTH` are too many to count.
fn levels_above(oaths: &HashMap<u32, Oath>, member: u32) -> usize {
    let above = |id: &u32| oaths.get(id).map(|oath| oath.patron);
    std::iter::successors(Some(member), above)
        .take(MAX_DEPTH + 1)
        .count()
}

/// The same from `member` down to the lowest of its followers. Returns the
/// followers too.
fn levels_below(oaths: &HashMap<u32, Oath>, member: u32) -> (usize, HashSet<u32>) {
    let mut found = HashSet::from([member]);
    let mut level = found.clone();
    let mut levels = 0;
    while !level.is_empty() && levels <= MAX_DEPTH {
        levels += 1;
        let vassals = oaths
            .iter()
            .filter(|(_, oath)| level.contains(&oath.patron));
        level = vassals.map(|(vassal, _)| *vassal).collect();
        found.extend(&level);
    }
    (levels, found)
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, StoreError> {
    mutex
        .lock()
        .map_err(|_| StoreError::new("a panic interrupted an earlier use of the memory store"))
}

/// Returns whether the name was free.
fn add_account(
    accounts: &mut HashMap<String, StoredAccount>,
    name: &str,
    password_hash: &str,
    created_at: f64,
) -> bool {
    if accounts.contains_key(name) {
        return false;
    }
    let account = AccountRecord {
        name: name.to_string(),
        password_hash: password_hash.to_string(),
        created_at,
    };
    let characters = Vec::new();
    let account = StoredAccount {
        account,
        characters,
    };
    accounts.insert(name.to_string(), account);
    true
}

impl Store for MemoryStore {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.inner)?;
            Ok(guard.get(name).map(|s| s.account.clone()))
        })
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            Ok(add_account(&mut guard, name, password_hash, created_at))
        })
    }

    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            let mut links = lock(&self.links)?;
            let is_new = add_account(&mut guard, name, password_hash, created_at);
            if is_new {
                links.insert(name.into(), did.into());
            }
            Ok(is_new)
        })
    }

    fn get_did<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.links)?.get(account).cloned()) })
    }

    fn use_ticket<'a>(
        &'a self,
        id: &'a str,
        expires: f64,
        forget: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut used = lock(&self.used_tickets)?;
            used.retain(|_, expires| *expires > forget);
            Ok(used.insert(id.to_string(), expires).is_none())
        })
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            let mut all_stats = lock(&self.stats)?;
            // Stats are stored by character ID alone, so IDs can't repeat
            // between accounts.
            let characters = guard.values().flat_map(|s| &s.characters);
            let highest = characters.clone().map(|c| c.id).max().unwrap_or(0);
            let highest = highest.max(*lock(&self.last_removed)?);
            let id = FIRST_CHARACTER_ID.max(highest + 1);
            let name_in_use = { characters }.any(|c| c.name.eq_ignore_ascii_case(name));
            let Some(stored) = guard.get_mut(account) else {
                return Ok(AddCharacter::NoAccount);
            };
            if stored.characters.len() >= MAX_CHARACTERS {
                return Ok(AddCharacter::AccountFull);
            }
            if name_in_use {
                return Ok(AddCharacter::NameInUse);
            }
            if id > LAST_CHARACTER_ID {
                return Err(StoreError::no_ids_left());
            }
            lock(&self.items)?.add(id, items)?;
            stored.characters.push(CharacterRecord {
                id,
                account: account.to_string(),
                name: name.to_string(),
                created_at,
                setup_id: setup.setup_id,
                heritage_group: setup.heritage_group,
                gender: setup.gender,
                delete_at: None,
            });
            if let Some(stats) = stats {
                all_stats.insert(id, stats.clone());
            }
            Ok(AddCharacter::Added(id))
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.inner)?;
            Ok(guard
                .get(account)
                .map(|s| s.characters.clone())
                .unwrap_or_default())
        })
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            let guard = lock(&self.inner)?;
            let matches = |character: &&CharacterRecord| match key {
                CharacterKey::Id(id) => character.id == id,
                CharacterKey::Name(name) => character.name.eq_ignore_ascii_case(name),
            };
            let characters = guard.values().flat_map(|s| &s.characters);
            Ok(characters.filter(matches).min_by_key(|c| c.id).cloned())
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.stats)?;
            Ok(guard.get(&character_id).cloned())
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.stats)?;
            guard.insert(character_id, stats.clone());
            Ok(())
        })
    }

    fn replace_stats<'a>(
        &'a self,
        character_id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.stats)?;
            if guard.get(&character_id) != old {
                return Ok(false);
            }
            guard.insert(character_id, new.clone());
            Ok(true)
        })
    }

    fn save_played(
        &self,
        character_id: u32,
        progress: Played,
    ) -> Pin<Box<dyn Future<Output = Result<Played, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let mut guard = lock(&self.progress)?;
            let stored = guard.entry(character_id).or_default();
            let total = stored.seconds.saturating_add(progress.seconds);
            stored.seconds = total.min(MAX_TIME_PLAYED);
            stored.place = progress.place.or(stored.place);
            stored.vitals = progress.vitals.or(stored.vitals);
            stored.lifestone = progress.lifestone.or(stored.lifestone);
            stored.ties = progress.ties.or(stored.ties);
            Ok(*stored)
        })
    }

    fn list_items(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ItemRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.items)?.list(character_id)) })
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContainedItem>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let items = lock(&self.items)?;
            let of = |id: &u32| {
                items
                    .list(*id)
                    .into_iter()
                    .map(|item| (*id, item))
                    .collect()
            };
            Ok(containers
                .iter()
                .flat_map(|id| -> Vec<_> { of(id) })
                .collect())
        })
    }

    fn item_definitions<'a>(
        &'a self,
        classes: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Definition>, StoreError>> + Send + 'a>> {
        let all = definitions::temporary().into_iter();
        let wanted = all.filter(|definition| classes.contains(&definition.class));
        Box::pin(std::future::ready(Ok(wanted.collect())))
    }

    fn book_pages(
        &self,
        class: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(std::future::ready(Ok(books::temporary(class))))
    }

    fn ground_items(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GroundRow>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.items)?.on_ground()) })
    }

    fn remove_ground_items<'a>(
        &'a self,
        ids: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            lock(&self.items)?.remove_from_ground(ids);
            Ok(())
        })
    }

    fn inscription(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Inscription>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.items)?.inscription(item)) })
    }

    fn written_items<'a>(
        &'a self,
        owners: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.items)?.written(owners)) })
    }

    fn inscribe<'a>(
        &'a self,
        item: u32,
        inscription: &'a Inscription,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.items)?.inscribe(item, inscription)) })
    }

    fn item_pages(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.items)?.pages(item)) })
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.items)?.change_page(owner, item, page, change)) })
    }

    fn move_items<'a>(
        &'a self,
        character_id: u32,
        planned: &'a Move,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // Like the others
            planned.stamp().map(StampChange::given).transpose()?;
            lock(&self.items)?.change(character_id, planned)
        })
    }

    fn make_deal<'a>(
        &'a self,
        character_id: u32,
        deal: &'a Deal,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // The other way around, something could fail in between.
            let mut progress = lock(&self.progress)?;
            let moved = lock(&self.items)?.change(character_id, deal.change())?;
            if moved.is_some() && deal.vitals().is_some() {
                progress.entry(character_id).or_default().vitals = deal.vitals();
            }
            Ok(moved)
        })
    }

    fn item_placements(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PlacementRecord>, StoreError>> + Send + '_>> {
        Box::pin(std::future::ready(Ok(self.placements.to_vec())))
    }

    fn stamp<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Stamp>, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.items)?.stamp(character_id, quest)) })
    }

    fn count_kill<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            Ok(lock(&self.items)?.count_kill(character_id, quest, goal, begins, now))
        })
    }

    fn tracked(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Tracked, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.items)?.tracked(character_id)) })
    }

    fn abandon_contract(
        &self,
        character_id: u32,
        contract: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(async move {
            lock(&self.items)?.abandon_contract(character_id, contract);
            Ok(())
        })
    }

    fn hand_in<'a>(
        &'a self,
        character_id: u32,
        hand_in: &'a HandIn,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut stats = lock(&self.stats)?;
            if stats.get(&character_id) != Some(&hand_in.old_stats) {
                return Ok(None);
            }
            let mut items = lock(&self.items)?;
            let second = hand_in.second_stamp.as_ref();
            if second.is_some_and(|it| items.stamp(character_id, &it.quest) != it.before) {
                return Ok(None);
            }
            let moved = items.change(character_id, hand_in.deal.change())?;
            if moved.is_some() {
                if let Some(stamp) = second {
                    items.add_stamp(character_id, stamp);
                }
                stats.insert(character_id, hand_in.stats.clone());
                if let Some(contract) = hand_in.contract {
                    items.give_contract(character_id, contract);
                }
            }
            Ok(moved)
        })
    }

    fn list_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FriendRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.friends)?;
            let friends = guard.get(&character_id).into_iter().flatten();
            Ok(friends
                .map(|(id, name)| FriendRecord {
                    id: *id,
                    name: name.clone(),
                })
                .collect())
        })
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        delete_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            let mut characters = guard
                .get_mut(account)
                .into_iter()
                .flat_map(|s| &mut s.characters);
            let character = characters.find(|c| c.id == character_id && c.delete_at.is_none());
            Ok(character
                .map(|character| character.delete_at = Some(delete_at))
                .is_some())
        })
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            let mut characters = guard
                .get_mut(account)
                .into_iter()
                .flat_map(|s| &mut s.characters);
            let character =
                characters.find(|c| c.id == character_id && c.delete_at.is_some_and(|at| at > now));
            Ok(character
                .map(|character| character.delete_at = None)
                .is_some())
        })
    }

    fn remove_deleted(
        &self,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let mut guard = lock(&self.inner)?;
            let mut last_removed = lock(&self.last_removed)?;
            let mut stats = lock(&self.stats)?;
            let mut oaths = lock(&self.oaths)?;
            let mut charters = lock(&self.charters)?;
            let mut removed = Vec::new();
            for account in guard.values_mut() {
                account.characters.retain(|character| {
                    let stays = character.delete_at.is_none_or(|at| at > now);
                    if !stays {
                        removed.push(character.id);
                        stats.remove(&character.id);
                        *last_removed = character.id.max(*last_removed);
                    }
                    stays
                });
            }
            oaths.retain(|vassal, oath| {
                !removed.contains(vassal) && !removed.contains(&oath.patron)
            });
            charters.retain(|monarch, _| !removed.contains(monarch));
            lock(&self.passed_up)?
                .retain(|vassal, it| !removed.contains(vassal) && !removed.contains(&it.0));
            lock(&self.waiting)?.retain(|character, _| !removed.contains(character));
            lock(&self.friends)?.retain(|character, _| !removed.contains(character));
            lock(&self.progress)?.retain(|character, _| !removed.contains(character));
            lock(&self.items)?.remove_owners(&removed);
            let mut houses = lock(&self.houses)?;
            houses.owned.retain(|_, it| !removed.contains(&it.owner));
            houses.lost.retain(|owner| !removed.contains(owner));
            for charter in charters.values_mut() {
                removed.iter().for_each(|id| charter.forget(*id));
            }
            Ok(removed)
        })
    }

    fn allegiance_members(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MemberRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let guard = lock(&self.inner)?;
            let stats = lock(&self.stats)?;
            let oaths = lock(&self.oaths)?;
            let passed_up = lock(&self.passed_up)?;
            let waiting = lock(&self.waiting)?;
            let played = lock(&self.progress)?;
            let patrons: HashSet<u32> = oaths.values().map(|oath| oath.patron).collect();
            let characters = guard.values().flat_map(|s| &s.characters);
            let members =
                characters.filter(|c| oaths.contains_key(&c.id) || patrons.contains(&c.id));
            let oath_of = |id: u32| {
                let oath = *oaths.get(&id)?;
                let known = passed_up.get(&id).filter(|it| it.0 == oath.patron);
                Some(Oath {
                    passed_up: known.map_or(0, |it| it.1),
                    ..oath
                })
            };
            Ok(members
                .map(|character| {
                    let stats = stats.get(&character.id);
                    let played = played.get(&character.id).map_or(0, |it| it.seconds);
                    MemberRecord {
                        id: character.id,
                        account: character.account.clone(),
                        name: character.name.clone(),
                        level: stats.map_or(1, |stats| stats.level),
                        heritage_group: character.heritage_group,
                        gender: character.gender,
                        oath: oath_of(character.id),
                        waiting: waiting.get(&character.id).copied().unwrap_or(0),
                        merits: stats.map_or_else(
                            || Merits::of(&CharacterStats::default(), played),
                            |stats| Merits::of(stats, played),
                        ),
                    }
                })
                .collect())
        })
    }

    fn add_friend<'a>(
        &'a self,
        character_id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<AddFriend, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = lock(&self.friends)?;
            let friends = guard.entry(character_id).or_default();
            let known = friends.get(&friend.id);
            if known == Some(&friend.name) {
                return Ok(AddFriend::AlreadyAdded);
            }
            if known.is_none() && friends.len() >= limit as usize {
                return Ok(AddFriend::Full);
            }
            friends.insert(friend.id, friend.name.clone());
            Ok(AddFriend::Added)
        })
    }

    fn remove_friend<'a>(
        &'a self,
        character_id: u32,
        friend_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(friends) = lock(&self.friends)?.get_mut(&character_id) {
                friends.remove(&friend_id);
            }
            Ok(())
        })
    }

    fn clear_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            lock(&self.friends)?.remove(&character_id);
            Ok(())
        })
    }

    fn swear(
        &self,
        vassal: u32,
        oath: Oath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let patron = oath.patron;
            let guard = lock(&self.inner)?;
            let mut oaths = lock(&self.oaths)?;
            let account = |id| {
                let mut characters = guard.values().flat_map(|s| &s.characters);
                let character = characters.find(|c| c.id == id && c.delete_at.is_none());
                character.map(|c| &c.account)
            };
            let (Some(from), Some(to)) = (account(vassal), account(patron)) else {
                return Ok(None);
            };
            let vassals = oaths.values().filter(|oath| oath.patron == patron).count();
            let (levels, followers) = levels_below(&oaths, vassal);
            let allowed = from != to
                && !oaths.contains_key(&vassal)
                && vassals < MAX_VASSALS
                && !followers.contains(&patron)
                && levels + levels_above(&oaths, patron) <= MAX_DEPTH;
            if !allowed {
                return Ok(None);
            }
            oaths.insert(vassal, oath);
            let mut passed_up = lock(&self.passed_up)?;
            let service = passed_up.entry(vassal).or_insert((patron, 0));
            if service.0 != patron {
                *service = (patron, 0);
            }
            Ok(Some(service.1))
        })
    }

    fn pass_up<'a>(
        &'a self,
        passed: &'a [PassedUp],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut oaths = lock(&self.oaths)?;
            let mut all = lock(&self.passed_up)?;
            let mut waiting = lock(&self.waiting)?;
            for it in passed {
                if it.waits > 0 {
                    let waits = u32::try_from(it.waits).unwrap_or(u32::MAX);
                    let entry = waiting.entry(it.patron).or_default();
                    *entry = entry.saturating_add(waits);
                }
                let entry = all.entry(it.vassal).or_insert((it.patron, 0));
                if entry.0 != it.patron {
                    continue;
                }
                let generated = u32::try_from(it.generated).unwrap_or(u32::MAX);
                entry.1 = entry.1.saturating_add(generated);
                let oath = oaths.get_mut(&it.vassal);
                if let Some(oath) = oath.filter(|oath| oath.patron == it.patron) {
                    oath.passes_up = true;
                }
            }
            Ok(())
        })
    }

    fn waiting_experience(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<u32, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let waiting = lock(&self.waiting)?;
            Ok(waiting.get(&character_id).copied().unwrap_or(0))
        })
    }

    fn collect_experience<'a>(
        &'a self,
        character_id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut stats = lock(&self.stats)?;
            let mut waiting = lock(&self.waiting)?;
            let is_same = stats.get(&character_id) == Some(old)
                && waiting.get(&character_id) == Some(&experience);
            if is_same {
                stats.insert(character_id, new.clone());
                waiting.remove(&character_id);
            }
            Ok(is_same)
        })
    }

    fn allegiance_charters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Charters, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let charters = lock(&self.charters)?;
            Ok(charters.iter().map(|(id, c)| (*id, c.clone())).collect())
        })
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut oaths = lock(&self.oaths)?;
            let mut charters = lock(&self.charters)?;
            let exists = |(vassal, patron): &(u32, u32)| {
                oaths.get(vassal).is_some_and(|oath| oath.patron == *patron)
            };
            let name = charter.name();
            let is_taken = |(id, other): (&u32, &Charter)| {
                *id != monarch && !name.is_empty() && other.name().eq_ignore_ascii_case(name)
            };
            if !ended.iter().all(exists) || charters.iter().any(is_taken) {
                return Ok(false);
            }
            for (vassal, _) in ended {
                oaths.remove(vassal);
            }
            charters.insert(monarch, charter.clone());
            Ok(true)
        })
    }

    fn break_oath(
        &self,
        vassal: u32,
        patron: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let mut oaths = lock(&self.oaths)?;
            let broken = oaths.get(&vassal).is_some_and(|oath| oath.patron == patron);
            if broken {
                oaths.remove(&vassal);
            }
            Ok(broken)
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async {
            Ok(WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            })
        })
    }

    fn npcs(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<NpcRecord>, StoreError>> + Send + '_>> {
        Box::pin(async { Ok(self.npcs.to_vec()) })
    }

    fn contracts(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContractRecord>, StoreError>> + Send + '_>> {
        Box::pin(std::future::ready(Ok(contracts::temporary().into())))
    }

    fn recipes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecipeRecord>, StoreError>> + Send + '_>> {
        let recipes = match &self.recipes {
            Some(recipes) => recipes.to_vec(),
            None => recipes::temporary().into(),
        };
        Box::pin(std::future::ready(Ok(recipes)))
    }

    fn spells(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SpellRecord>, StoreError>> + Send + '_>> {
        let spells = match &self.spells {
            Some(spells) => spells.to_vec(),
            None => spells::temporary().into(),
        };
        Box::pin(std::future::ready(Ok(spells)))
    }

    fn monsters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MonsterRecord>, StoreError>> + Send + '_>> {
        Box::pin(async { Ok(self.monsters.to_vec()) })
    }

    fn treasure_details(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DetailsRecord>, StoreError>> + Send + '_>> {
        let details = match &self.treasure_details {
            Some(details) => details.to_vec(),
            None => treasure::details(),
        };
        Box::pin(std::future::ready(Ok(details)))
    }

    fn portals(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PortalRecord>, StoreError>> + Send + '_>> {
        Box::pin(async { Ok(self.portals.to_vec()) })
    }

    fn rooms(
        &self,
        landblock: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Rooms>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.rooms)?.get(&landblock).cloned()) })
    }

    fn has_rooms(&self) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async { Ok(!lock(&self.rooms)?.is_empty()) })
    }

    fn fixtures(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FixtureRecord>, StoreError>> + Send + '_>> {
        Box::pin(async { Ok(self.fixtures.to_vec()) })
    }

    fn owned_houses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<OwnedHouse>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.houses)?.owned.values().cloned().collect()) })
    }

    fn last_house_purchase<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.houses)?.purchases.get(account).copied()) })
    }

    fn buy_house<'a>(
        &'a self,
        character_id: u32,
        purchase: &'a Purchase,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let accounts = lock(&self.inner)?;
            let mut items = lock(&self.items)?;
            let mut houses = lock(&self.houses)?;
            let mut characters = accounts.values().flat_map(|it| &it.characters);
            let Some(buyer) = characters.find(|it| it.id == character_id) else {
                return Ok(false);
            };
            let Purchase {
                house,
                now,
                deal,
                storage,
            } = purchase;
            let last = houses.purchases.get(&buyer.account);
            if houses.owned.contains_key(house)
                || houses.owned.values().any(|it| it.account == buyer.account)
                || last.is_some_and(|at| at.saturating_add(WAIT) > *now)
                || items.change(character_id, deal.change())?.is_none()
            {
                return Ok(false);
            }
            items.remove_owners(storage);
            houses.purchases.insert(buyer.account.clone(), *now);
            let owned = OwnedHouse {
                house: *house,
                owner: character_id,
                owner_name: buyer.name.clone(),
                account: buyer.account.clone(),
                bought_at: *now,
                rent_since: *now,
                rent_paid: 0,
                access: Access::default(),
            };
            houses.owned.insert(*house, owned);
            Ok(true)
        })
    }

    fn pay_rent<'a>(
        &'a self,
        payer: u32,
        payment: &'a RentPayment,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut items = lock(&self.items)?;
            let mut houses = lock(&self.houses)?;
            let Some(house) = houses.current(&payment.rent) else {
                return Ok(false);
            };
            if items.change(payer, payment.deal.change())?.is_none() {
                return Ok(false);
            }
            house.rent_paid = payment.paid;
            Ok(true)
        })
    }

    fn collect_rent<'a>(
        &'a self,
        rent: &'a Rent,
        next: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut houses = lock(&self.houses)?;
            let house = houses.current(rent);
            let is_current = house.is_some();
            if let Some(house) = house {
                (house.rent_since, house.rent_paid) = (next, 0);
            }
            Ok(is_current)
        })
    }

    fn lose_house<'a>(
        &'a self,
        rent: &'a Rent,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut houses = lock(&self.houses)?;
            if houses.current(rent).is_none() {
                return Ok(false);
            }
            houses.owned.remove(&rent.house);
            houses.lost.insert(rent.owner);
            Ok(true)
        })
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let mut houses = lock(&self.houses)?;
            let found = houses.owned.get_mut(&house);
            let found = found.filter(|it| it.owner == owner && it.access == *before);
            let is_current = found.is_some();
            if let Some(house) = found {
                house.access = after.clone();
            }
            Ok(is_current)
        })
    }

    fn forget_loss(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.houses)?.lost.remove(&character_id)) })
    }

    fn abandon_house(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let mut houses = lock(&self.houses)?;
            let mut owned = houses.owned.values();
            let house = owned.find(|it| it.owner == character_id).map(|it| it.house);
            house.inspect(|house| drop(houses.owned.remove(house)));
            Ok(house)
        })
    }

    fn corpses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CorpseRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.corpses)?.values().cloned().collect()) })
    }

    fn add_corpse<'a>(
        &'a self,
        corpse: &'a CorpseRecord,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            match lock(&self.corpses)?.entry(corpse.id) {
                Entry::Occupied(_) => Err(StoreError::new("there's a corpse with this ID")),
                Entry::Vacant(entry) => {
                    entry.insert(corpse.clone());
                    Ok(())
                }
            }
        })
    }

    fn remove_corpse(
        &self,
        id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(async move {
            lock(&self.corpses)?.remove(&id);
            Ok(())
        })
    }

    fn look_table(
        &self,
        heritage: u32,
        gender: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LookTable>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.looks)?.looks.get(&(heritage, gender)).cloned()) })
    }

    fn clothing(
        &self,
        ids: Vec<u32>,
    ) -> Pin<Box<dyn Future<Output = Result<ClothingTables, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let clothing = &lock(&self.looks)?.clothing;
            let found = ids.iter().filter_map(|id| clothing.get_key_value(id));
            Ok(found
                .map(|(id, clothing)| (*id, clothing.clone()))
                .collect())
        })
    }

    fn get_role<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Role, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.moderation)?;
            Ok(guard.roles.get(account).copied().unwrap_or_default())
        })
    }

    fn get_sanctions<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Sanctions, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let guard = lock(&self.moderation)?;
            Ok(guard.sanctions.get(account).cloned().unwrap_or_default())
        })
    }

    fn moderate<'a>(
        &'a self,
        role: Role,
        record: &'a Record,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { Ok(lock(&self.moderation)?.moderate(role, record)) })
    }

    fn add_report<'a>(
        &'a self,
        report: &'a Report,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            lock(&self.moderation)?.add_report(report);
            Ok(())
        })
    }

    fn recent_reports(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Report>, StoreError>> + Send + '_>> {
        Box::pin(async move { Ok(lock(&self.moderation)?.recent_reports()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_more_characters_can_be_added_once_all_ids_are_used() {
        let store = MemoryStore::new();
        *lock(&store.last_removed).unwrap() = LAST_CHARACTER_ID - 1;
        store.create_account("one", "pw", 0.0).await.unwrap();
        let add = |name| store.add_character("one", name, CharacterSetup::default(), 0.0);
        let added = add("Ari").await.unwrap();
        assert_eq!(added, AddCharacter::Added(LAST_CHARACTER_ID));
        let error = add("Bo").await.unwrap_err().to_string();
        assert_eq!(error, "no character IDs are left");
        assert_eq!(add("Ari").await.unwrap(), AddCharacter::NameInUse);
    }

    /// D1 runs a schema line by line. SQLite doesn't, so other tests can't see this.
    #[test]
    fn schemas_have_each_statement_on_one_line() {
        for schema in [auth_schema(None), shard_schema(None), world_schema(None)] {
            for line in schema.lines().filter(|line| !line.trim().is_empty()) {
                let end = line.trim_end();
                assert!(end.ends_with(';'), "{end}");
            }
        }
    }
}
