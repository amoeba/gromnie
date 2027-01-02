//! The world that connections share: who is in it, where they are, their
//! fellowships and their allegiances. Players only see and hear those who are
//! near.
//!
//! Everything is behind one mutex, so an operation that involves several
//! players happens completely or not at all. It's never held across an await.

pub(crate) mod altars;
pub(crate) mod backlogs;
mod movement;

pub(crate) use movement::Changes;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use asheron_rs::enums::CombatMode;
use tokio::sync::mpsc;

use crate::allegiance::{self, Allegiances, Kin};
use crate::appearance::Appearance;
use crate::armor::Armor;
use crate::combat::Hand;
use crate::experience::{CharacterStats, VITALS_COUNT};
use crate::fellowship::{Action, Event, Fellow, Fellowships, MAX_MESSAGE_LENGTH, Outbox};
use crate::fixtures::Fixture;
use crate::items::Item;
use crate::killers::KillerStatus;
use crate::looks::clothing::worn_clothes;
use crate::looks::tables::Look;
use crate::moderation::{Accounts, Role};
use crate::monsters::Monster;
use crate::movement::{Body, Position, Sequences, Snapshot, Visibility};
use crate::npcs::Npc;
use crate::passing_up::Merits;
use crate::portals::Portal;
use crate::regeneration::Regeneration;
use crate::squelch::{self, Change, Kinds, Person, Squelches};
use crate::stamps::Stamp;
use crate::store::{CharacterKey, MemberRecord, Played};
use crate::throttle::Throttle;
use crate::ties::Ties;
use crate::time_played::Clock;

mod archery;
mod calling;
pub(crate) mod casting;
pub(crate) mod character_locks;
mod charges;
pub(crate) mod chases;
mod chests;
mod clinging;
mod cloaks;
pub(crate) mod containers;
mod contracts;
pub(crate) mod corpses;
mod curses;
pub(crate) mod deaths;
mod enchantments;
pub(crate) mod errands;
pub(crate) mod examine;
pub(crate) mod fights;
mod fixtures;
pub(crate) mod flights;
mod foes;
mod friends;
mod gateways;
pub(crate) mod gifts;
pub(crate) mod ground;
pub(crate) mod healing;
pub(crate) mod holding;
pub(crate) mod homes;
pub(crate) mod hooks;
mod idling;
mod item_looks;
mod item_spells;
mod killers;
mod lifestones;
pub(crate) mod locks;
pub(crate) mod meals;
mod monster_archery;
mod monster_magic;
mod monsters;
mod npcs;
mod oaths;
mod passing_up;
pub(crate) mod permits;
mod pet_fights;
mod pets;
pub(crate) mod player_corpses;
pub(crate) mod player_deaths;
mod portals;
pub(crate) mod recalls;
mod recipes;
mod regeneration;
pub(crate) mod services;
pub(crate) mod shots;
pub(crate) mod shown_items;
mod staff;
mod stocks;
mod suicides;
pub(crate) mod trades;
mod view;
pub(crate) mod waits;

pub(crate) use cloaks::Risen;
pub(crate) use examine::Examined;
pub(crate) use fixtures::{Door, DoorUse};
pub(crate) use friends::Friend;
pub(crate) use item_spells::{ItemSpells, ManaNews};
pub(crate) use npcs::{LONGEST_TALK, Talking, Used};
pub(crate) use oaths::Standing;
pub(crate) use portals::Passage;
use view::{Outlook, Shown};

/// How many events can wait for a client.
const MAILBOX_SIZE: usize = 64;
/// What others are told about a player who's away and didn't choose a message.
/// It's the retail client's default.
pub(crate) const DEFAULT_AFK_MESSAGE: &str = "I am currently away from the keyboard.";
/// How much of a mailbox is only for other events than chat, so that
/// strangers who flood it can't keep those out.
const RESERVED: usize = MAILBOX_SIZE / 2;
/// How often an account can enter the world: this many times at once, and then
/// once per interval, in seconds. Everyone here is told each time.
const ENTRIES: (u32, f64) = (5, 10.0);
/// The same for deleting and restoring characters. It's enough to delete all of
/// them at once.
const DELETIONS: (u32, f64) = (15, 10.0);
/// The same for going to the barber, whether or not anything changes there. That
/// reads the store, and everyone near is told about a new look.
const HAIRCUTS: (u32, f64) = (3, 20.0);
/// The same for asking others to trade, which opens a window for them.
///
/// TODO: undecided. Retail had a limit too, but only for about 2 seconds.
const TRADE_REQUESTS: (u32, f64) = (5, 10.0);
/// The same for asking others whether one may swear allegiance to them.
const OFFERS: (u32, f64) = (5, 10.0);
/// The same for asking about the allegiance.
const LOOKUPS: (u32, f64) = (20, 0.5);
/// The same for changing how an allegiance is run.
const ORDERS: (u32, f64) = (10, 5.0);
/// How long clients keep someone who was teleported away, in seconds, so that
/// they can show the effect. In the captures, it's 5.05 on average.
const VANISHING_TIME: f64 = 5.0;
/// The same for examining others. While its panel is open and the player isn't in
/// peace mode, the client does that every 0.75 seconds.
const EXAMINATIONS: (u32, f64) = (20, 0.5);

pub struct World {
    state: Mutex<State>,
    locks: character_locks::Locks,
    /// Who's logged in. It has its own lock, so don't use it with `state` locked.
    pub(crate) accounts: Arc<Accounts>,
    /// Whether the world has the oaths that are in the store. Hold this while
    /// changing them. Lock it before `state`.
    ///
    /// A panic can't leave a wrong value: it's false during changes, so the
    /// oaths would be loaded again.
    oaths_known: AssertUnwindSafe<tokio::sync::Mutex<bool>>,
    /// The same for the items on the ground.
    ground_known: AssertUnwindSafe<tokio::sync::Mutex<bool>>,
    /// Whoever holds this may load the corpses of players. Whether they are is in `State`.
    corpses_known: AssertUnwindSafe<tokio::sync::Mutex<()>>,
    npcs: npcs::Npcs,
    /// Whether the world has the monsters. A panic can't leave a wrong value.
    monsters_known: AssertUnwindSafe<tokio::sync::Mutex<bool>>,
    recipes: recipes::Cookbook,
    spells: casting::Spells,
    contracts: contracts::Known,
    portals: portals::Portals,
    /// Which rooms can be seen from which. It has its own lock.
    blocks: view::Blocks,
    fixtures: fixtures::Fixtures,
    item_looks: item_looks::ItemLooks,
}

/// What others see of a character.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Avatar {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) appearance: Appearance,
    pub(crate) killer_status: KillerStatus,
}

/// Something that happened to a player.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum News {
    Fellowship(Event),
    Allegiance(allegiance::Event),
    /// Someone here spoke. It may have been this player.
    Heard(Arc<Speech>),
    /// Someone sent this player a tell. It may have been this player.
    Told(Tell),
    /// Someone near reached the maximum of something.
    Fireworks(u32),
    /// Someone near uses this lifestone.
    Attunes(u32),
    /// An altar is done with this character.
    Answered(u32),
    /// Someone near starts something that takes a while, such as recalling. This is what
    /// players read about it.
    Starts(String),
    /// Someone near tinkered an item. This is what players read about it.
    Tinkered(String),
    /// Someone near got an augmentation. This is what players read about it.
    Augmented(String),
    /// Someone lets this player loot their corpse, or not anymore. This is what the player
    /// reads about it.
    Permit(String),
    /// Players or items came, went or moved, or this player isn't hidden anymore. Use
    /// `Presence::look` to find out who.
    Players,
    /// The player with this name tried to assess this one and failed.
    Assessed(String),
    /// Friends came or went. Use `Presence::changed_friends` to find out who.
    Friends,
    /// It may be time for what the player waits for to turn the pages of a book.
    PageDue,
    /// Someone tried to give this player something, but they don't want gifts.
    Offered {
        from: String,
        gift: String,
    },
    /// Something happened to this player's house.
    Rent(homes::RentNews),
    /// The owner of a house made this player a guest, or changed their mind.
    Guest {
        owner: String,
        news: homes::GuestNews,
    },
}

/// Chat that everyone near, or in a channel, gets.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Speech {
    pub(crate) kind: SpeechKind,
    pub(crate) speaker_id: u32,
    pub(crate) speaker: String,
    pub(crate) text: String,
}

/// How long a line in turbine chat can be, in UTF-16 units, which is how the
/// message counts. The final retail client doesn't show longer ones, and none of
/// the 669,899 in the retail captures is longer.
const MAX_CHANNEL_LINE: usize = 255;

/// As much of `line` as the client shows, without half a character at the end.
fn cut_channel_line(line: &mut String) {
    let mut units = 0;
    let end = line.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > MAX_CHANNEL_LINE
    });
    if let Some((end, _)) = end {
        line.truncate(end);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpeechKind {
    Talk,
    Emote,
    SoulEmote,
    /// In a chat channel, by number.
    Channel(u32),
    /// In the room with this number, for the members of one allegiance.
    Allegiance(u32),
    /// To some relatives in the allegiance.
    Kin(Kin),
    /// On a channel for staff, by number.
    Staff(u32),
}

impl SpeechKind {
    /// What someone has to squelch in order not to hear it.
    fn squelched_as(self) -> Kinds {
        match self {
            Self::Talk => squelch::SPEECH,
            Self::Emote | Self::SoulEmote => squelch::EMOTE,
            Self::Channel(_) | Self::Staff(_) => squelch::EVERYTHING,
            Self::Allegiance(_) | Self::Kin(_) => squelch::ALLEGIANCE,
        }
    }
}

/// A private message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tell {
    pub(crate) sender_id: u32,
    pub(crate) sender: String,
    pub(crate) text: String,
}

/// What became of a tell.
#[derive(Debug, PartialEq)]
pub(crate) struct Sent {
    /// The name of who got it.
    pub(crate) recipient: String,
    /// Their message, if they're away.
    pub(crate) afk_message: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct MessageTooLong;

fn check_length(text: &str) -> Result<(), MessageTooLong> {
    if text.chars().count() > MAX_MESSAGE_LENGTH {
        return Err(MessageTooLong);
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(crate) enum TellError {
    TooLong,
    /// The character isn't here, or doesn't exist, or they have too much waiting.
    Unavailable,
    /// The character with this name squelched the sender.
    Blocked(String),
}

/// A change in what a player sees.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sighting {
    /// The player had to leave a house.
    Displaced(homes::Displaced),
    /// The player's own character isn't hidden anymore, or isn't frozen.
    Shown(Visibility),
    Appeared(Avatar, Snapshot),
    /// The second is how it stands now.
    NpcAppeared(Arc<Npc>, Snapshot),
    MonsterAppeared(Arc<Monster>, chases::Bearing),
    CorpseAppeared(Arc<corpses::Corpse>),
    PortalAppeared(Arc<Portal>),
    /// The last one is its owner.
    PetAppeared(Arc<Monster>, chases::Bearing, u32),
    FixtureAppeared(Arc<Fixture>, Door, homes::Tenancy, hooks::Hung),
    /// Something else hangs on this hook now, or nothing.
    HookChanged(Arc<Fixture>, homes::Tenancy, hooks::Hung),
    /// This empty hook is hidden now, or isn't anymore.
    HookTurned(u32, hooks::Hung),
    /// Someone opened or closed this door or chest, or it closed by itself.
    DoorMoved(u32, Door),
    /// This chest was locked or unlocked.
    LockTurned(u32, Door),
    /// Someone used this altar. This is how often that happened.
    AltarUsed(u32, u16, altars::Answer),
    /// Someone bought this house or abandoned it: its crystal, or its own object.
    TenancyChanged(Arc<Fixture>, homes::Tenancy),
    /// The same owner lets others into this house than before.
    AccessChanged(Arc<Fixture>, homes::Tenancy),
    Moved(u32, Changes),
    /// Someone looks different. The number is that of the change.
    Restyled(u32, Appearance, u16),
    /// Someone became a killer, or isn't one anymore. The number is that of the change.
    Turned(u32, KillerStatus, u8),
    /// Someone was teleported away. They're `Left` once the effect is over.
    Vanished(u32, Visibility),
    Left(u32),
    ItemAppeared(Item, Position),
    ItemLeft(u32),
    /// Someone has an item in their hand.
    Holds(holding::Held),
    /// Someone doesn't have this item in their hand anymore.
    PutAway(u32),
    /// Another player did something with this one.
    Received(Delivery),
    /// Something in a fight, by the player or near them.
    Fight(fights::Fight),
}

/// Something between two players that one of them has to be told, in order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Delivery {
    Gift(gifts::Gift),
    Trade(trades::Event),
}

impl Delivery {
    /// The item that the client gets to know with this.
    fn new_item(&self) -> Option<u32> {
        match self {
            Self::Gift(gift) => Some(gift.item.id),
            Self::Trade(trades::Event::Shown(_, item)) => Some(item.id),
            Self::Trade(_) => None,
        }
    }

    /// What the player doesn't have anymore, and what they have now.
    pub(crate) fn changes(&self) -> (&[Item], &[Item]) {
        match self {
            Self::Gift(gift) => (&[], std::slice::from_ref(&gift.item)),
            Self::Trade(trades::Event::Swapped(swapped)) => (&swapped.gave, &swapped.got),
            Self::Trade(_) => (&[], &[]),
        }
    }
}

struct State {
    ground: ground::Ground,
    trades: trades::Trades,
    monsters: monsters::Monsters,
    flights: flights::Flights,
    corpses: corpses::Corpses,
    gateways: gateways::Gateways,
    pets: pets::Pets,
    /// The players who died and haven't left their corpse yet, by character.
    deaths: HashMap<u32, player_deaths::Death>,
    opened: containers::Opened,
    doors: fixtures::Doors,
    lock_spells: locks::LockSpells,
    chests: chests::Chests,
    stocks: stocks::Stocks,
    hooks: hooks::Hooks,
    altars: altars::Altars,
    homes: homes::Homes,
    sessions: HashMap<u32, Session>,
    last_token: u64,
    fellowships: Fellowships,
    /// What isn't stored about characters who left, by character: the seconds that
    /// they were played since, and where they were. It counts when the character
    /// comes back.
    unsaved: HashMap<u32, Played>,
    /// For how many seconds in the world the lifestone still protects characters who left.
    protected: HashMap<u32, f64>,
    /// When the world went on last, for those who don't know what time it is.
    went_on_at: f64,
    /// Experience from fights that isn't stored, by character. It's stored as soon as
    /// the character's connection gets to it, even if that's the next one.
    earned: HashMap<u32, deaths::Earned>,
    /// When `keep_current` last did something.
    kept_current_at: f64,
    watch: friends::Watch,
    allegiances: Allegiances,
    /// Whether the store may have other oaths than `allegiances`, apart from a change that
    /// someone makes right now.
    doubts_oaths: bool,
    /// By account.
    offers: Throttle,
    /// By account.
    lookups: Throttle,
    /// By account.
    orders: Throttle,
    /// By account.
    examinations: Throttle,
    /// By account.
    uses: Throttle,
    /// NPCs who take something, and when they're done with it. `None` is while it's
    /// being stored: see `npcs::Talking`.
    talking: HashMap<u32, npcs::Attended>,
    /// What changes about NPCs.
    poses: npcs::Poses,
    attentive: npcs::Attentive,
    services: services::Services,
    /// By account.
    haircuts: Throttle,
    /// By account.
    trade_requests: Throttle,
    /// By account.
    entries: Throttle,
    /// By account.
    deletions: Throttle,
    /// Accounts whose characters are entering the world or being deleted, and since
    /// when.
    held: HashMap<String, f64>,
}

/// A character that's in the world, and the connection that plays it.
struct Session {
    token: u64,
    avatar: Avatar,
    /// How often `avatar.killer_status` changed.
    killer_changes: u8,
    /// What it would be as a member of an allegiance, without an oath.
    member: MemberRecord,
    allegiance_options: allegiance::Options,
    account: String,
    squelches: Squelches,
    /// What the player doesn't want to hear from anyone.
    filter: Kinds,
    /// Whether the player is away from the keyboard.
    afk: bool,
    afk_message: Option<String>,
    muted_channels: BTreeSet<u32>,
    /// What the account could do when it logged in.
    role: Role,
    left_staff_channels: BTreeSet<u32>,
    body: Body,
    /// What others see when they examine the character.
    details: examine::Details,
    clock: Clock,
    mailbox: mpsc::Sender<News>,
    /// Whether `News::Players` already waits in the mailbox. One is enough,
    /// however many players come and go.
    has_players_news: bool,
    /// When to look for players again, even if there's no news.
    look_again_at: Option<f64>,
    /// Its stamps by the names of their quests, which decide whose kills count and which
    /// portals let it pass.
    quests: BTreeMap<String, Stamp>,
    /// Who was hidden by teleporting out of this player's sight since the last
    /// look. They can show again by the time of the next one.
    left_behind_by: BTreeSet<u32>,
    friends: friends::Friends,
    /// Whether friends are told that the player isn't here.
    appears_offline: bool,
    /// Whether `News::Friends` already waits in the mailbox.
    has_friends_news: bool,
    /// Whether the player waits to turn the pages of a book, and hasn't got
    /// `News::PageDue` for it.
    waits_for_page: bool,
    /// What others did with the player since the last look.
    deliveries: Vec<Delivery>,
    refuses_gifts: bool,
    /// What happened in fights since the last look.
    fights: Vec<fights::Fight>,
    nocking: archery::Nocking,
    /// Whether the character left the stance for spells since it began to cast one.
    left_magic: bool,
    /// The spells that the player paid vendors for and that work now, which its connection hasn't
    /// seen to yet.
    services: Vec<services::Service>,
    /// Tells what the player paid vendors for in this life and session from what was before. It's
    /// another one after they die or start to log off, and unlike all others.
    customer: u64,
    /// Whether a vendor lost its patience with the connection, which hasn't come back to `services`
    /// since. Then no vendor waits for it.
    is_slow: bool,
    /// The curses that the player threw and that hit, which its connection hasn't seen to yet.
    landed_curses: Vec<flights::LandedCurse>,
    /// The spell that the character's cloak casts now, which its connection hasn't seen to yet.
    woven: Option<u16>,
    /// The school of the last spell that worked, and when it did.
    last_school: Option<(u32, f64)>,
    /// What the character is doing to a monster.
    attack: Option<fights::Attack>,
    /// When its last swing ended.
    swung_at: f64,
    /// The hand of the latest swing. With a weapon in each, they take turns.
    hand: Hand,
    /// Whether it only swings once each time that the player attacks.
    attacks_once: bool,
    /// Whether it charges at what it attacks. That's faster, but only so far.
    charges: bool,
    /// While the character eats: the mode that its client is in, for after that.
    mode_after_meal: Option<CombatMode>,
    /// What the vitals were when they were last taken in order to store them.
    taken_vitals: Option<[u32; VITALS_COUNT]>,
    /// The same for where it was.
    taken_place: Option<Position>,
    regeneration: Regeneration,
    /// The monster or player that the player selected.
    watched: Option<fights::Watched>,
    /// What the character has in its hands. While it changes that, this is already what it
    /// fights with next.
    held: Vec<Item>,
    changing: Option<holding::Changing>,
    /// The armor and the shield that it wears, by the ID of the item.
    armor: BTreeMap<u32, Armor>,
    /// Those of the items that it wears whose spells work, by the ID of the item.
    item_spells: BTreeMap<u32, ItemSpells>,
    /// The cloak that it wears.
    cloak: Option<cloaks::WornCloak>,
    /// The spells that someone cast on its items, by the ID of the item.
    enchanted: BTreeMap<u32, item_spells::OnItem>,
    /// Its player knows which of these ran out until then, as how long it has been played.
    heard_until: u32,
    /// The armor, shield and clothes that it wears.
    vestments: BTreeSet<u32>,
    ignores_trades: bool,
    /// Whether others can let the player loot their corpses, and who does.
    accepts_permits: bool,
    permits: permits::Permits,
    /// Whether the player sees the chance before crafting something that can fail.
    shows_chance: bool,
    /// The same for `allegiance::Event::Changed`.
    has_allegiance_news: bool,
    /// Whether its connection has something going on that takes the character a while.
    has_task: bool,
    /// What's left of `/die`, if the player used that.
    dying: Option<suicides::Dying>,
    /// When the character is gone, if it's logging off. Its connection may be
    /// gone already.
    leaves_at: Option<f64>,
    /// Until then, it stands frozen before that, as it was in a fight with another player.
    frozen_until: Option<f64>,
    /// When another player last hit it, or the other way around.
    fought_at: Option<f64>,
    /// When the character last went through a portal.
    passed_portal_at: Option<f64>,
    /// The server took the character somewhere else, and its client doesn't know yet.
    displaced: Option<homes::Displaced>,
    life: player_deaths::Life,
    /// Whether another player killed a player killer, while they fall.
    is_beaten: bool,
    /// What other players did to them since they were last unhurt.
    harm: deaths::Harm,
    /// The names of those in `harm`, who may have left since.
    attackers: BTreeMap<u32, String>,
    /// Whether the client missed an event because its mailbox was full. If
    /// so, it gets the current state once it has caught up.
    behind: bool,
    /// While its connection has messages that wait for a lost packet, and maybe later.
    backlog: Option<backlogs::Wanted>,
}

impl Default for World {
    fn default() -> Self {
        // This is the standard library's only source of randomness.
        let context = |key: i32| RandomState::new().hash_one(key) as u32;
        Self {
            locks: character_locks::Locks::default(),
            state: Mutex::new(State {
                ground: ground::Ground::default(),
                trades: trades::Trades::default(),
                monsters: monsters::Monsters::default(),
                flights: flights::Flights::default(),
                corpses: corpses::Corpses::default(),
                gateways: gateways::Gateways::default(),
                pets: pets::Pets::default(),
                deaths: HashMap::new(),
                opened: containers::Opened::default(),
                doors: fixtures::Doors::default(),
                lock_spells: locks::LockSpells::default(),
                chests: chests::Chests::default(),
                stocks: stocks::Stocks::default(),
                hooks: hooks::Hooks::default(),
                altars: altars::Altars::default(),
                homes: homes::Homes::default(),
                sessions: HashMap::new(),
                last_token: 0,
                fellowships: Fellowships::with_first_context(context(0)),
                allegiances: Allegiances::with_first_context(context(1)),
                doubts_oaths: true,
                offers: Throttle::new(OFFERS.0, OFFERS.1),
                lookups: Throttle::new(LOOKUPS.0, LOOKUPS.1),
                orders: Throttle::new(ORDERS.0, ORDERS.1),
                examinations: Throttle::new(EXAMINATIONS.0, EXAMINATIONS.1),
                uses: Throttle::new(npcs::USES.0, npcs::USES.1),
                talking: HashMap::new(),
                poses: npcs::Poses::default(),
                attentive: npcs::Attentive::default(),
                services: services::Services::default(),
                haircuts: Throttle::new(HAIRCUTS.0, HAIRCUTS.1),
                trade_requests: Throttle::new(TRADE_REQUESTS.0, TRADE_REQUESTS.1),
                entries: Throttle::new(ENTRIES.0, ENTRIES.1),
                deletions: Throttle::new(DELETIONS.0, DELETIONS.1),
                held: HashMap::new(),
                watch: friends::Watch::default(),
                unsaved: HashMap::new(),
                protected: HashMap::new(),
                went_on_at: f64::NEG_INFINITY,
                earned: HashMap::new(),
                kept_current_at: f64::NEG_INFINITY,
            }),
            accounts: Arc::default(),
            oaths_known: AssertUnwindSafe(tokio::sync::Mutex::new(false)),
            ground_known: AssertUnwindSafe(tokio::sync::Mutex::new(false)),
            corpses_known: AssertUnwindSafe(tokio::sync::Mutex::new(())),
            npcs: npcs::Npcs::default(),
            monsters_known: AssertUnwindSafe(tokio::sync::Mutex::new(false)),
            recipes: recipes::Cookbook::default(),
            spells: casting::Spells::default(),
            contracts: contracts::Known::default(),
            portals: portals::Portals::default(),
            blocks: view::Blocks::default(),
            fixtures: fixtures::Fixtures::default(),
            item_looks: item_looks::ItemLooks::default(),
        }
    }
}

/// How long others see someone who logs off, in seconds. In the retail
/// captures, it was 5.10 to 5.31 from the client's request, however long the
/// server took to start the animation.
const LEAVING_TIME: f64 = 5.0;

/// How often a host should call `World::expire`: soon enough for others to see
/// that someone runs on before the shortest jump ends.
pub const UPKEEP_INTERVAL: Duration = Duration::from_millis(200);

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop invitations and offers that nobody answered in time, and tell the
    /// players. Take those out of the world who have logged off.
    /// Close doors that were open for long enough.
    /// Also tell them about friends who came or went, and about vitals
    /// and movement that were held back. All of these also happen when players do
    /// something, so a host only has to call this every `UPKEEP_INTERVAL`.
    pub fn expire(&self, now: f64) {
        let mut state = self.lock();
        self.close_doors(&mut state, now);
        state.finish_leaving(now);
        state.go_on_nocking(now);
        state.go_on_fighting(now);
        state.go_on_with_bolts(now);
        state.go_on_with_the_dead(now);
        state.go_on_with_suicides(now);
        state.go_on_with_dead_players(now);
        state.end_respites(now);
        state.close_deserted(now);
        state.go_on_with_corpses(now);
        state.go_on_with_gateways(now);
        state.go_on_with_pets(now);
        state.go_on_with_monsters(now);
        state.go_on_with_services(now);
        state.turn_vendors_back(now);
        state.regenerate(now);
        state.tell_health(now);
        state.end_distant_trades();
        let outbox = state.fellowships.expire(now);
        state.deliver(outbox);
        state.announce_all(now);
        state.tell_friends(now);
        state.expire_offers(now);
        for session in state.sessions.values_mut() {
            // If the mailbox is full, this has to wait for another call.
            if session.waits_for_page {
                session.waits_for_page = session.mailbox.try_send(News::PageDue).is_err();
            }
        }
    }

    /// The same, for a host where every connection does it. It costs no more
    /// with many connections than with a few. Returns whether it was time.
    pub fn keep_current(&self, now: f64) -> bool {
        // Not a whole interval, as timers aren't exact.
        let recent = 0.0..UPKEEP_INTERVAL.as_secs_f64() / 2.0;
        let mut state = self.lock();
        if recent.contains(&(now - state.kept_current_at)) {
            return false;
        }
        state.kept_current_at = now;
        drop(state);
        self.expire(now);
        true
    }

    /// The names and accounts of the characters here that are called `name`, in
    /// any case. Older databases can have the same name more than once.
    pub(crate) fn find(&self, name: &str) -> Vec<(String, String)> {
        let state = self.lock();
        let sessions = state.sessions.values();
        sessions
            .filter(|session| session.avatar.name.eq_ignore_ascii_case(name))
            .map(|session| (session.avatar.name.clone(), session.account.clone()))
            .collect()
    }

    /// Whether the character called `name`, in any case, can't talk.
    pub(crate) fn is_gagged(&self, name: &str, now: f64) -> bool {
        let characters = self.find(name);
        let mut accounts = characters.iter().map(|(_, account)| account);
        accounts.any(|account| self.accounts.is_gagged(account, now))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is only at risk if there's a bug. Don't let that stop
        // every other player.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the seconds that a character was played until `now`, by anyone, and
    /// that haven't been stored, and where it is if that may not be stored.
    pub(crate) fn take_played(&self, character: u32, now: f64) -> Played {
        let mut state = self.lock();
        let mut progress = state.unsaved.remove(&character).unwrap_or_default();
        state.count_time(now, character);
        if let Some(session) = state.sessions.get_mut(&character) {
            let played = session.take_played();
            progress.seconds = progress.seconds.saturating_add(played.seconds);
            progress.place = played.place;
            progress.vitals = played.vitals;
            progress.lifestone = played.lifestone;
            progress.ties = played.ties;
        }
        progress
    }

    /// Give back what `take_played` returned and what couldn't be stored, to
    /// whoever plays the character now or next.
    pub(crate) fn return_played(&self, character: u32, mut progress: Played) {
        let mut state = self.lock();
        match state.sessions.get_mut(&character) {
            // It has a newer place, and newer vitals.
            Some(session) if session.leaves_at.is_none() => {
                session.clock.put_back(progress.seconds);
            }
            _ => {
                // If there are vitals or a place here, they're from after it began to
                // leave.
                let newer = state.unsaved.get(&character).copied().unwrap_or_default();
                progress.vitals = newer.vitals.or(progress.vitals);
                progress.place = newer.place.or(progress.place);
                state.keep_played(character, progress);
            }
        }
    }

    /// Whether `account` can enter the world, or did so too often lately. If it
    /// can, this counts as once.
    pub(crate) fn admit(&self, now: f64, account: &str) -> bool {
        self.lock().entries.allow(now, account)
    }

    /// Whether `account` can delete or restore a character, or did so too often
    /// lately. If it can, this counts as once.
    pub(crate) fn may_delete(&self, now: f64, account: &str) -> bool {
        self.lock().deletions.allow(now, account)
    }

    /// Keep others from bringing a character of `account` into the world, or
    /// deleting one, until the returned guard is dropped. Returns `None` if
    /// someone else does, unless that has taken too long, as for `lock_characters`.
    /// So check `Hold::is_current` after waiting for something.
    pub(crate) fn hold(self: &Arc<Self>, account: &str, now: f64) -> Option<Hold> {
        let mut state = self.lock();
        let since = state.held.get(account);
        if since.is_some_and(|since| character_locks::counts(*since, now)) {
            return None;
        }
        state.held.insert(account.to_string(), now);
        Some(Hold {
            world: self.clone(),
            account: account.to_string(),
            since: now,
        })
    }

    /// Whether this character is in the world.
    pub(crate) fn has(&self, character: u32) -> bool {
        self.lock().sessions.contains_key(&character)
    }

    /// Bring a character into the world, until the returned guard is dropped.
    /// If it already is in the world, that session ends. It enters at the place in
    /// `stored`, or in its town if that has none.
    pub(crate) fn enter(
        self: &Arc<Self>,
        now: f64,
        mut fellow: Fellow,
        appearance: impl Into<Appearance>,
        account: String,
        mut stats: CharacterStats,
        stored: Played,
    ) -> Presence {
        let appearance = appearance.into();
        let setup = appearance.setup;
        let town = stats.starting_town.position();
        let (sender, mailbox) = mpsc::channel(MAILBOX_SIZE);
        let character = fellow.id;
        let mut state = self.lock();
        // Hosts may not call `expire` while nobody is connected.
        state.finish_leaving(now);
        // Go on where the session before it stopped, so that every second
        // counts once.
        let replaced = state.sessions.get_mut(&character);
        let mut clock = replaced
            .map(|session| std::mem::take(&mut session.clock))
            .unwrap_or_default();
        state.leave(now, character);
        let unsaved = state.unsaved.remove(&character).unwrap_or_default();
        clock.put_back(unsaved.seconds);
        // The session before it can have moved after its place was stored.
        let place = unsaved.place.or(stored.place).unwrap_or(town);
        // The house may have been sold since.
        let place = match self.eviction(&state, &account, character, &place) {
            Some(order) => order.exit,
            None => place,
        };
        let known = stats.current_vitals();
        if let Some(vitals) = unsaved.vitals {
            stats.set_vitals(vitals);
        }
        fellow.vitals = stats.current_vitals();
        let has_other_vitals = fellow.vitals != known;
        let details = examine::Details::new(stats.clone());
        let age = stored.seconds.saturating_add(unsaved.seconds);
        let mut body = Body::enter(now, town, place);
        body.set_lifestone(unsaved.lifestone.or(stored.lifestone));
        body.set_ties(unsaved.ties.or(stored.ties).unwrap_or_default());
        body.run_rate = stats.run_rate();
        let life = state.life_after_leaving(now, character);
        state.last_token += 1;
        let token = state.last_token;
        state.sessions.insert(
            character,
            Session {
                token,
                avatar: Avatar {
                    id: character,
                    name: fellow.name.clone(),
                    appearance,
                    killer_status: KillerStatus::of(&stats, age),
                },
                killer_changes: 0,
                member: MemberRecord {
                    id: character,
                    account: account.clone(),
                    name: fellow.name.clone(),
                    level: fellow.level,
                    heritage_group: setup.heritage_group,
                    gender: setup.gender,
                    oath: None,
                    merits: Merits::default(),
                    waiting: 0,
                },
                allegiance_options: stats.allegiance,
                account,
                squelches: stats.squelches,
                filter: stats.filter,
                afk: false,
                afk_message: stats.afk_message,
                muted_channels: stats.muted_channels,
                role: Role::Player,
                left_staff_channels: stats.left_staff_channels,
                body,
                details,
                clock,
                mailbox: sender,
                has_players_news: false,
                look_again_at: None,
                quests: BTreeMap::new(),
                left_behind_by: BTreeSet::new(),
                friends: friends::Friends::new(),
                appears_offline: stats.appear_offline,
                has_friends_news: false,
                waits_for_page: false,
                deliveries: Vec::new(),
                refuses_gifts: stats.refuses_gifts,
                fights: Vec::new(),
                changing: None,
                nocking: archery::Nocking::default(),
                left_magic: false,
                services: Vec::new(),
                customer: token,
                is_slow: false,
                landed_curses: Vec::new(),
                woven: None,
                last_school: None,
                attack: None,
                swung_at: f64::NEG_INFINITY,
                hand: Hand::Left,
                mode_after_meal: None,
                taken_vitals: None,
                taken_place: None,
                regeneration: Regeneration::default(),
                attacks_once: stats.attacks_once,
                charges: stats.client_options.charges(),
                accepts_permits: stats.accepts_permits,
                permits: permits::Permits::default(),
                has_task: false,
                dying: None,
                watched: None,
                held: Vec::new(),
                armor: BTreeMap::new(),
                item_spells: BTreeMap::new(),
                cloak: None,
                enchanted: BTreeMap::new(),
                heard_until: age,
                vestments: BTreeSet::new(),
                ignores_trades: stats.ignores_trades,
                shows_chance: stats.shows_chance,
                has_allegiance_news: false,
                leaves_at: None,
                frozen_until: None,
                fought_at: None,
                passed_portal_at: None,
                displaced: None,
                life,
                is_beaten: false,
                harm: Default::default(),
                attackers: BTreeMap::new(),
                behind: false,
                backlog: None,
            },
        );
        if has_other_vitals && let Some(session) = state.sessions.get_mut(&character) {
            session.tell_own_vitals();
        }
        state.enter_allegiance(character, &fellow.name, fellow.level);
        state.fellowships.enter(fellow, stats.accepts_invitations);
        let joins = stats.client_options.accepts_all_invitations();
        state.fellowships.accept_at_once(character, joins);
        let shares_loot = stats.client_options.shares_loot();
        state.fellowships.offer_loot(character, shares_loot);
        state.tell_near([place; 2], Some(character));
        state.watch.note(character);
        drop(state);
        Presence {
            world: self.clone(),
            character,
            token,
            mailbox,
            seen: BTreeMap::new(),
            seen_items: BTreeMap::new(),
            seen_npcs: BTreeMap::new(),
            seen_monsters: BTreeMap::new(),
            seen_monsters_held: BTreeMap::new(),
            seen_corpses: BTreeMap::new(),
            seen_gateways: BTreeMap::new(),
            contents: None,
            seen_gestures: BTreeMap::new(),
            seen_portals: BTreeMap::new(),
            seen_fixtures: BTreeMap::new(),
            has_task: false,
            pace: Default::default(),
            attempts: examine::Attempts::default(),
        }
    }
}

/// See `World::hold`.
pub(crate) struct Hold {
    world: Arc<World>,
    account: String,
    since: f64,
}

impl Hold {
    /// Whether nobody else got it, as this took too long. They may be done by now.
    pub(crate) fn is_current(&self) -> bool {
        self.world.lock().held.get(&self.account) == Some(&self.since)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.world.lock();
        if state.held.get(&self.account) == Some(&self.since) {
            state.held.remove(&self.account);
        }
    }
}

impl Session {
    /// What there is to store about it. The time counts once.
    fn take_played(&mut self) -> Played {
        // Whoever dies and leaves comes back as if they had waited.
        let (place, vitals) = if self.is_falling() {
            (self.body.comes_back_to(), self.vitals_after_death())
        } else {
            (self.body.ground(), self.details.traits.vitals)
        };
        self.taken_place = Some(place);
        self.taken_vitals = Some(vitals);
        Played {
            seconds: self.clock.take(),
            place: self.taken_place,
            vitals: self.taken_vitals,
            lifestone: self.body.lifestone(),
            ties: Some(self.body.ties()).filter(|it| *it != Ties::default()),
        }
    }

    fn person(&self) -> Person<'_> {
        Person {
            id: self.avatar.id,
            name: &self.avatar.name,
            account: &self.account,
        }
    }

    /// Whether the player wants to hear this from `speaker`.
    fn listens(&self, speaker: Person, kind: SpeechKind) -> bool {
        let muted = match kind {
            SpeechKind::Channel(channel) => self.muted_channels.contains(&channel),
            SpeechKind::Allegiance(_) => self.allegiance_options.mute_chat,
            _ => false,
        };
        !muted && !self.blocks(speaker, kind.squelched_as())
    }

    /// Whether the player squelched such messages from `speaker`. Nobody
    /// misses what they say themselves.
    fn blocks(&self, speaker: Person, kinds: Kinds) -> bool {
        speaker.id != self.avatar.id
            && (self.filter.contains(kinds) || self.squelches.block(speaker, kinds))
    }

    /// Pass chat on, unless a lot of events are waiting already. Returns
    /// whether it did.
    fn chat(&self, news: News) -> bool {
        self.mailbox.capacity() > RESERVED && self.mailbox.try_send(news).is_ok()
    }

    fn deliver(&mut self, delivery: Delivery) {
        let came = delivery.changes().1.iter();
        self.enchanted
            .extend(came.filter_map(item_spells::OnItem::of));
        self.deliveries.push(delivery);
        self.tell_about_players();
    }

    fn tell_about_players(&mut self) {
        if !self.has_players_news {
            self.has_players_news = self.mailbox.try_send(News::Players).is_ok();
            self.behind |= !self.has_players_news;
        }
    }
}

impl State {
    fn deliver(&mut self, outbox: Outbox) {
        for (character, event) in outbox {
            if let Some(session) = self.sessions.get_mut(&character)
                && session.mailbox.try_send(News::Fellowship(event)).is_err()
            {
                session.behind = true;
            }
        }
    }

    /// Remember what isn't stored, for when the character comes back.
    fn keep_played(&mut self, character: u32, progress: Played) {
        if progress != Played::default() {
            let unsaved = self.unsaved.entry(character).or_default();
            unsaved.seconds = unsaved.seconds.saturating_add(progress.seconds);
            unsaved.place = progress.place.or(unsaved.place);
            unsaved.vitals = progress.vitals.or(unsaved.vitals);
            unsaved.lifestone = progress.lifestone.or(unsaved.lifestone);
            unsaved.ties = progress.ties.or(unsaved.ties);
        }
    }

    /// Count the time until `now` as played by this character. Returns whether it's time to store
    /// it. Hosts can be late, but nobody was played after they were due to be gone.
    fn count_time(&mut self, now: f64, character: u32) -> bool {
        let session = self.sessions.get(&character);
        let leaves_at = session.and_then(|it| it.leaves_at);
        let now = leaves_at.map_or(now, |at| at.min(now));
        if session.is_some_and(|it| it.details.uncounted(now) > 0.0) {
            // Curses can't tell afterwards that the clock jumped.
            self.regenerate(now);
        }
        self.sessions.get_mut(&character).is_some_and(|session| {
            session.details.count_time(now);
            session.clock.advance(now)
        })
    }

    /// Take those out of the world who asked for it long enough ago.
    fn finish_leaving(&mut self, now: f64) {
        self.regenerate_the_leaving(now);
        self.thaw(now);
        // It's never further ahead, unless the clock was set back.
        let is_due = |at: f64| at <= now || at > now + waits::FREEZING_TIME + LEAVING_TIME;
        let due =
            |(id, session): (&u32, &Session)| session.leaves_at.is_some_and(is_due).then_some(*id);
        let mut gone: Vec<u32> = self.sessions.iter().filter_map(due).collect();
        gone.sort_unstable();
        for character in gone {
            self.leave(now, character);
        }
    }

    /// Pass on what a character says, to everyone whom this kind of speech reaches.
    fn speak(&self, character: u32, kind: SpeechKind, text: String) {
        let Some(speaker) = self.sessions.get(&character) else {
            return;
        };
        let speech = Arc::new(Speech {
            kind,
            speaker_id: character,
            speaker: speaker.avatar.name.clone(),
            text,
        });
        for (id, session) in &self.sessions {
            if self.reaches(character, kind, *id) && session.listens(speaker.person(), kind) {
                session.chat(News::Heard(speech.clone()));
            }
        }
    }

    fn leave(&mut self, now: f64, character: u32) {
        self.end_trade(character);
        self.lose_services(now, character);
        self.lose_pets(character);
        let session = self.sessions.get(&character);
        if session.is_some_and(|it| it.leaves_at.is_some()) {
            // As in ACE, the time that it took to log off counts as played. So spells go on, and
            // curses don't get more ticks.
            self.count_time(now, character);
        }
        if let Some(mut session) = self.sessions.remove(&character) {
            // Someone who logged off can have been due to go long before this.
            let left_at = session.leaves_at.map_or(now, |at| at.min(now));
            self.keep_protection(left_at, character, session.life);
            let (place, vitals) = (session.taken_place, session.taken_vitals);
            let mut progress = session.take_played();
            if session.leaves_at.is_some() {
                // Whoever logged it off stores that. But monsters can hit and kill it until
                // it's gone.
                progress.place = progress.place.filter(|_| progress.place != place);
                progress.lifestone = None;
                progress.ties = None;
                progress.vitals = progress.vitals.filter(|_| progress.vitals != vitals);
            }
            self.keep_played(character, progress);
            self.watch.leave(character, &session.friends);
            let outbox = self.fellowships.leave(character);
            self.deliver(outbox);
            let merits = session.details.merits(None);
            self.allegiances.set_merits(character, merits);
            self.leave_allegiance(character, &session.avatar.name);
            let places = [*session.body.announced(), *session.body.position()];
            self.tell_near(places, None);
            // Someone who saw them vanish can be anywhere.
            for other in self.sessions.values_mut() {
                if other.look_again_at.is_some() {
                    other.tell_about_players();
                }
            }
        }
    }
}

/// A connection's place in the world.
pub(crate) struct Presence {
    world: Arc<World>,
    character: u32,
    /// Proves that this is still the connection that plays the character.
    token: u64,
    mailbox: mpsc::Receiver<News>,
    /// See `set_has_task`.
    has_task: bool,
    /// The characters that the client was told about.
    seen: BTreeMap<u32, Seen>,
    /// The items on the ground that it was told about.
    seen_items: BTreeMap<u32, ground::Seen>,
    /// The NPCs that the client was told about, by their IDs.
    seen_npcs: BTreeMap<u32, Shown>,
    /// The same for monsters and pets.
    seen_monsters: BTreeMap<u32, Shown>,
    /// What the client was told that those hold.
    seen_monsters_held: BTreeMap<u32, holding::SeenHeld>,
    /// The same for corpses.
    seen_corpses: BTreeMap<u32, Shown>,
    /// The same for summoned portals.
    seen_gateways: BTreeMap<u32, Shown>,
    /// What's in the container that the player looks into.
    contents: Option<containers::Contents>,
    /// How many swings and gestures of each monster the client was told about, since the player
    /// entered the world. A client may still know a monster that it's told about
    /// again, so these go on then.
    seen_gestures: BTreeMap<u32, u16>,
    /// The same for portals.
    seen_portals: BTreeMap<u32, Shown>,
    /// The same for fixtures, and what the client was told about each.
    seen_fixtures: BTreeMap<u32, fixtures::Seen>,
    /// How many of them can come at once.
    pace: view::Pace,
    attempts: examine::Attempts,
}

/// What a client knows about another character.
struct Seen {
    token: u64,
    /// What it was told last.
    told: Sequences,
    visibility: Visibility,
    killer_status: KillerStatus,
    held: holding::SeenHeld,
    /// When to remove a character that was teleported away.
    gone_at: Option<f64>,
    shown: Option<Shown>,
    /// Whether the client had dropped it, the last time that the player looked.
    is_forgotten: bool,
}

impl Presence {
    /// The world, unless another connection plays this character now.
    fn world(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.world.lock();
        let session = state.sessions.get(&self.character);
        let current = session.is_some_and(|session| session.token == self.token);
        current.then_some(state)
    }

    /// Whether this still is the connection that plays the character.
    pub(crate) fn is_current(&self) -> bool {
        self.world().is_some()
    }

    /// Count the time until `now` as played. Returns whether it's time to store
    /// it.
    pub(crate) fn count_time(&self, now: f64) -> bool {
        let Some(mut state) = self.world() else {
            return false;
        };
        let session = state.sessions.get(&self.character);
        session.is_some_and(|session| session.leaves_at.is_none())
            && state.count_time(now, self.character)
    }

    /// Leave the world at once, even while logging off.
    pub(crate) fn leave(self, now: f64) {
        if let Some(mut state) = self.world() {
            state.leave(now, self.character);
        }
    }

    /// Take the seconds that were played and haven't been stored, and where the
    /// character is. Returns `None` if another connection plays it now.
    pub(crate) fn take_played(&self) -> Option<Played> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        Some(session.take_played())
    }

    /// Where the character is. `None` if another connection plays it now.
    pub(crate) fn position(&self) -> Option<Position> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        Some(*session.body.position())
    }

    /// Do something as this character.
    pub(crate) fn act(&self, now: f64, action: Action) {
        if let Some(mut state) = self.world() {
            if let Action::Recruit { target } = action {
                let session = state.sessions.get(&target);
                let is_busy = session.is_some_and(Session::is_busy);
                // Whoever only filters all fellowship chat didn't squelch anyone.
                let inviter = state.sessions.get(&self.character);
                let is_squelching = session.zip(inviter).is_some_and(|(session, inviter)| {
                    let kinds = squelch::FELLOWSHIP;
                    target != self.character && session.squelches.block(inviter.person(), kinds)
                });
                state.fellowships.set_busy(target, is_busy);
                state.fellowships.set_squelching(target, is_squelching);
            }
            let mut outbox = state.fellowships.act(now, self.character, action);
            // Any chat in there is from this character.
            if let Some(speaker) = state.sessions.get(&self.character) {
                let blocks = |id: &u32| {
                    let session = state.sessions.get(id);
                    session.is_some_and(|session| {
                        session.blocks(speaker.person(), squelch::FELLOWSHIP)
                    })
                };
                outbox.retain(|(id, event)| !matches!(event, Event::Chat { .. }) || !blocks(id));
            }
            state.deliver(outbox);
        }
    }

    /// Set whether the player joins a fellowship without being asked when someone invites
    /// them.
    pub(crate) fn accept_at_once(&self, on: bool) {
        if let Some(mut state) = self.world() {
            state.fellowships.accept_at_once(self.character, on);
        }
    }

    /// Set whether the player shares loot, from the next fellowship on.
    pub(crate) fn offer_loot(&self, on: bool) {
        if let Some(mut state) = self.world() {
            state.fellowships.offer_loot(self.character, on);
        }
    }

    /// The connection says whether the character does something that takes it a while.
    pub(crate) fn set_has_task(&mut self, on: bool) {
        // This is asked after every datagram, and hardly ever changes.
        if self.has_task == on {
            return;
        }
        self.has_task = on;
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            session.has_task = on;
        }
    }

    /// Set whether others can invite the player to a fellowship. Returns whether it was
    /// still theirs to change.
    pub(crate) fn accept_invitations(&self, on: bool) -> bool {
        let state = self.world();
        state
            .map(|mut state| state.fellowships.accept_invitations(self.character, on))
            .is_some()
    }

    /// Get `News::PageDue` when the world is next kept current.
    pub(crate) fn wait_for_page(&self) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            session.waits_for_page = true;
        }
    }

    /// Whether the character that `change` is about is in the world.
    pub(crate) fn meets(&self, change: &Change) -> bool {
        let state = self.world.lock();
        let mut avatars = state.sessions.values().map(|session| &session.avatar);
        avatars.any(|avatar| change.is_about(avatar.id, &avatar.name))
    }

    /// Change whom this character squelches. `away` is who it's about if
    /// they aren't in the world. Returns what to tell the player, and what
    /// they squelch if that changed.
    pub(crate) fn squelch(
        &self,
        change: &Change,
        away: Option<Person>,
    ) -> Option<(String, Option<(Squelches, Kinds)>)> {
        let mut state = self.world()?;
        let mut squelches = state.sessions.get(&self.character)?.squelches.clone();
        let target = state
            .sessions
            .values()
            .map(Session::person)
            .find(|person| change.is_about(person.id, person.name))
            .or(away);
        let owner = state.sessions.get(&self.character)?.person();
        match squelches.change(change, owner, target) {
            Ok(text) => {
                let session = state.sessions.get_mut(&self.character)?;
                session.squelches = squelches.clone();
                Some((text, Some((squelches, session.filter))))
            }
            Err(text) => Some((text, None)),
        }
    }

    /// Squelch a kind of message from everyone, or stop doing so. Returns the
    /// same as `squelch`.
    pub(crate) fn filter(
        &self,
        add: bool,
        kind: u32,
    ) -> Option<(String, Option<(Squelches, Kinds)>)> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        Some(match session.filter.change(add, kind) {
            Ok(text) => (text, Some((session.squelches.clone(), session.filter))),
            Err(text) => (text, None),
        })
    }

    /// Set whether the player is away. Returns whether it's still theirs to
    /// set.
    pub(crate) fn set_afk(&self, afk: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session.map(|session| session.afk = afk).is_some()
    }

    /// Set what others are told while the player is away, or `None` for
    /// the default. Returns whether it's still theirs to set.
    pub(crate) fn set_afk_message(&self, message: Option<String>) -> Result<bool, MessageTooLong> {
        let length = message
            .as_ref()
            .map_or(0, |message| message.chars().count());
        if length > MAX_MESSAGE_LENGTH {
            return Err(MessageTooLong);
        }
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        Ok(session
            .map(|session| session.afk_message = message)
            .is_some())
    }

    /// Change which chat channels the player doesn't listen to. Returns the
    /// new set, if it's still theirs to change.
    pub(crate) fn mute_channels(
        &self,
        change: impl FnOnce(&mut BTreeSet<u32>),
    ) -> Option<BTreeSet<u32>> {
        let mut state = self.world()?;
        let channels = &mut state.sessions.get_mut(&self.character)?.muted_channels;
        change(channels);
        Some(channels.clone())
    }

    /// Say something to everyone whom this kind of speech reaches, this
    /// character included. Someone with a lot of events waiting misses it, and
    /// so does anyone who squelched this character or doesn't listen to the
    /// channel. Lines in turbine chat are cut if they're too long.
    pub(crate) fn speak(&self, kind: SpeechKind, mut text: String) -> Result<(), MessageTooLong> {
        match kind {
            SpeechKind::Channel(_) | SpeechKind::Allegiance(_) => cut_channel_line(&mut text),
            _ => check_length(&text)?,
        }
        if !text.trim().is_empty()
            && let Some(state) = self.world()
        {
            state.speak(self.character, kind, text);
        }
        Ok(())
    }

    /// Send a private message to another player, however far away they are.
    /// Returns who got it, or `None` if there was nothing to send.
    pub(crate) fn tell(
        &self,
        target: CharacterKey,
        text: String,
    ) -> Result<Option<Sent>, TellError> {
        if text.chars().count() > MAX_MESSAGE_LENGTH {
            return Err(TellError::TooLong);
        }
        if text.trim().is_empty() {
            return Ok(None);
        }
        let Some(state) = self.world() else {
            return Ok(None);
        };
        let Some(sender) = state.sessions.get(&self.character) else {
            return Ok(None);
        };
        let recipient = match target {
            CharacterKey::Id(id) => state.sessions.get(&id),
            CharacterKey::Name(name) => state
                .sessions
                .values()
                .find(|session| session.avatar.name.eq_ignore_ascii_case(name.trim())),
        };
        let recipient = recipient.ok_or(TellError::Unavailable)?;
        if recipient.blocks(sender.person(), squelch::TELL) {
            return Err(TellError::Blocked(recipient.avatar.name.clone()));
        }
        let tell = News::Told(Tell {
            sender_id: self.character,
            sender: sender.avatar.name.clone(),
            text,
        });
        if !recipient.chat(tell) {
            return Err(TellError::Unavailable);
        }
        let message = recipient.afk_message.as_deref();
        Ok(Some(Sent {
            recipient: recipient.avatar.name.clone(),
            afk_message: recipient
                .afk
                .then(|| message.unwrap_or(DEFAULT_AFK_MESSAGE).to_string()),
        }))
    }

    /// Change what others see of this character.
    pub(crate) fn update(&self, now: f64, mut fellow: Fellow) {
        if let Some(mut state) = self.world() {
            if let Some(session) = state.sessions.get_mut(&self.character) {
                session.member.level = fellow.level;
                // The store may not know yet that the character died.
                fellow.max_vitals = session.details.traits.max_vitals;
                fellow.vitals = session.details.traits.vitals;
            }
            state
                .allegiances
                .update(fellow.id, &fellow.name, fellow.level);
            let outbox = state.fellowships.change(now, fellow);
            state.deliver(outbox);
        }
    }

    /// Tell the fellowship that the character reached this level.
    pub(crate) fn tell_level(&self, level: u32) {
        if let Some(mut state) = self.world() {
            let outbox = state.fellowships.tell_level(self.character, level);
            state.deliver(outbox);
        }
    }

    /// How long until the client can be told about more of what came into sight, if
    /// something of that waits.
    pub(crate) fn sees_more_in(&self, now: f64) -> Option<Duration> {
        self.pace.wakes_in(now)
    }

    /// What changed since the last time in what this character sees.
    pub(crate) fn look(&mut self, now: f64) -> Vec<Sighting> {
        self.pace.stop();
        let mut state = self.world.lock();
        let Some(session) = state
            .sessions
            .get_mut(&self.character)
            .filter(|session| session.token == self.token)
        else {
            return Vec::new();
        };
        session.has_players_news = false;
        let here = *session.body.position();
        let left_behind_by = std::mem::take(&mut session.left_behind_by);
        let own = session.body.take_visibility();
        let displaced = session.displaced.take().map(Sighting::Displaced);
        let mut sightings: Vec<_> = displaced
            .into_iter()
            .chain(own.map(Sighting::Shown))
            .collect();
        let deliveries = std::mem::take(&mut session.deliveries);
        let fights = std::mem::take(&mut session.fights);
        // These come first, as whoever swings can move on afterwards.
        let fights = fights.into_iter().filter(|it| {
            let fixtures = &self.seen_fixtures;
            let creatures = (
                &self.seen_monsters,
                &self.seen_monsters_held,
                &self.seen_npcs,
            );
            let (me, items) = (self.character, &self.seen_items);
            it.is_seen_by(me, now, &mut self.seen, creatures, fixtures, items)
        });
        let gestures = &mut self.seen_gestures;
        let counted = fights.map(|fight| fight.counted(gestures));
        sightings.extend(counted.map(Sighting::Fight));
        // Nobody sees a pet again that's gone, as the next one has another ID.
        gestures.retain(|id, _| !pets::is_pet_id(*id) || state.monsters.has(*id));
        // The client gets to know these again, so whoever holds them has to come
        // after that.
        let new_items: Vec<u32> = deliveries.iter().filter_map(Delivery::new_item).collect();
        // Only once an item left the place where it was, someone can hold it.
        let mut held = Vec::new();
        let viewer = self.world.viewer(here, now);
        // Whom to tell the client about again, and what it knew about whether they're
        // hidden. It may still have them, and ignores numbers that it had before.
        let mut again = BTreeMap::new();
        self.seen.retain(|id, seen| {
            // Someone who came back has another token, and is a new object.
            let session = state.sessions.get(id);
            let session = session.filter(|session| session.token == seen.token);
            let body = session.map(|session| session.body.state());
            let outlook = body.map(|body| viewer.look(&body.position, &mut seen.shown));
            let is_near = !matches!(outlook, None | Some(Outlook::Gone | Outlook::Unseen));
            match (body, seen.gone_at) {
                (Some(_), None) if outlook == Some(Outlook::Forgotten) => {
                    // This doesn't look at them until they're back, but someone else
                    // may get the item before.
                    let held = std::mem::take(&mut seen.held);
                    sightings.extend(held.into_keys().map(Sighting::PutAway));
                    seen.is_forgotten = true;
                    true
                }
                (Some(_), None) if outlook == Some(Outlook::Again) => {
                    if let Some(session) = session {
                        let (gone, _) = holding::look(session, &mut seen.held);
                        sightings.extend(gone.into_iter().map(Sighting::PutAway));
                    }
                    again.insert(*id, seen.visibility);
                    false
                }
                (Some(body), None) if is_near => {
                    let number = body.sequences.look;
                    if let Some(session) = session
                        && number != seen.told.look
                    {
                        seen.told.look = number;
                        let appearance = session.avatar.appearance.clone();
                        sightings.push(Sighting::Restyled(*id, appearance, number));
                    }
                    if let Some(session) = session
                        && session.avatar.killer_status != seen.killer_status
                    {
                        let status = session.avatar.killer_status;
                        seen.killer_status = status;
                        sightings.push(Sighting::Turned(*id, status, session.killer_changes));
                    }
                    if let Some(changes) = Changes::since(&seen.told, seen.visibility, body) {
                        seen.told = changes.told();
                        seen.visibility = changes.visibility.unwrap_or(seen.visibility);
                        sightings.push(Sighting::Moved(*id, changes));
                    }
                    if let Some(session) = session {
                        for id in &new_items {
                            let was_held = seen.held.remove(id).is_some();
                            sightings.extend(was_held.then_some(Sighting::PutAway(*id)));
                        }
                        let (gone, new) = holding::look(session, &mut seen.held);
                        sightings.extend(gone.into_iter().map(Sighting::PutAway));
                        held.extend(new);
                    }
                    true
                }
                (Some(_), None) if left_behind_by.contains(id) => {
                    // This doesn't look at them until they're gone or back, but
                    // someone else may get the item before.
                    let held = std::mem::take(&mut seen.held);
                    sightings.extend(held.into_keys().map(Sighting::PutAway));
                    let hidden = seen.visibility.next(true, false);
                    sightings.push(Sighting::Vanished(*id, hidden));
                    seen.gone_at = Some(now + VANISHING_TIME);
                    true
                }
                // The minimum is for a clock that was set back.
                (Some(_), Some(gone_at)) if !is_near && now < gone_at => {
                    seen.gone_at = Some(gone_at.min(now + VANISHING_TIME));
                    true
                }
                _ => {
                    sightings.push(Sighting::Left(*id));
                    self.attempts.forget(*id);
                    false
                }
            }
        });
        let vanishing = self.seen.values().filter_map(|seen| seen.gone_at);
        let look_again_at = vanishing.min_by(f64::total_cmp);
        if let Some(session) = state.sessions.get_mut(&self.character) {
            session.look_again_at = look_again_at;
        }
        let mut arrivals: Vec<(&Session, Shown)> = state
            .sessions
            .iter()
            .filter(|(id, _)| **id != self.character && !self.seen.contains_key(id))
            .filter_map(|(_, session)| {
                let mut shown = None;
                viewer.look(session.body.position(), &mut shown);
                Some((session, shown?))
            })
            .collect();
        arrivals.sort_by_key(|(session, _)| session.token);
        for (session, shown) in arrivals {
            let body = *session.body.state();
            let mut seen = Seen {
                token: session.token,
                told: Changes::on_arrival(&body).told(),
                visibility: Visibility {
                    hidden: body.hidden,
                    frozen: body.frozen,
                    number: 0,
                },
                killer_status: session.avatar.killer_status,
                held: Default::default(),
                gone_at: None,
                shown: Some(shown),
                is_forgotten: false,
            };
            held.extend(holding::look(session, &mut seen.held).1);
            sightings.push(Sighting::Appeared(session.avatar.clone(), body));
            if let Some(known) = again.get(&session.avatar.id) {
                seen.visibility = *known;
                if let Some(changes) = Changes::since(&body.sequences, *known, &body) {
                    seen.visibility = changes.visibility.unwrap_or(*known);
                    sightings.push(Sighting::Moved(session.avatar.id, changes));
                }
            }
            self.seen.insert(session.avatar.id, seen);
        }
        let items = state.ground.look(&viewer, &mut self.seen_items);
        sightings.extend(items.gone.into_iter().map(Sighting::ItemLeft));
        // What others gave or offered may have been on the ground, and has to leave
        // that first. It may also be there again since.
        sightings.extend(deliveries.into_iter().map(Sighting::Received));
        let new = items.new.into_iter();
        sightings.extend(new.map(|(item, spot)| Sighting::ItemAppeared(item, spot)));
        sightings.extend(held);
        sightings.extend(
            self.world
                .npcs
                .look(&viewer, &state.poses, &mut self.seen_npcs),
        );
        let held = &mut self.seen_monsters_held;
        // After the players, as pets leave with their owners.
        let vanishes = |id| self.seen.get(&id).is_some_and(|it| it.gone_at.is_some());
        let seen = &mut self.seen_monsters;
        let monsters = state.monsters.look(&viewer, seen, held, vanishes);
        sightings.extend(monsters);
        sightings.extend(state.corpses.look(&viewer, &mut self.seen_corpses));
        sightings.extend(self.world.portals.look(&viewer, &mut self.seen_portals));
        sightings.extend(state.gateways.look(&viewer, &mut self.seen_gateways));
        let fixtures = &self.world.fixtures;
        sightings.extend(fixtures.look(&viewer, &state, &mut self.seen_fixtures, &mut self.pace));
        sightings
    }

    /// Whether the player may go to the barber, or did so too often lately. If they
    /// may, this counts as once. `None` if another connection plays the character
    /// now.
    pub(crate) fn may_get_haircut(&self, now: f64) -> Option<bool> {
        let mut state = self.world()?;
        let state = &mut *state;
        let session = state.sessions.get(&self.character)?;
        Some(state.haircuts.allow(now, &session.account))
    }

    /// Show everyone near what the character looks like now. Returns the number of
    /// the change, unless another connection plays the character now, or a swap took
    /// clothes that this look may still have. The look has to change again then.
    pub(crate) fn restyle(&self, now: f64, look: Arc<Look>) -> Option<u16> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        let mut gave = session.deliveries.iter().map(|news| news.changes().0);
        if gave.any(|items| !worn_clothes(items).is_empty()) {
            return None;
        }
        session.avatar.appearance.look = Some(look);
        let number = session.body.change_look();
        state.announce(self.character, now);
        Some(number)
    }

    /// Let those who are near see that the character reached the maximum of
    /// something. Someone with a lot of events waiting misses it.
    pub(crate) fn celebrate(&self) {
        if let Some(state) = self.world()
            && let Some(celebrated) = state.sessions.get(&self.character)
        {
            for (id, session) in &state.sessions {
                let here = session.body.position();
                if *id != self.character && here.can_see(celebrated.body.position(), true) {
                    session.chat(News::Fireworks(self.character));
                }
            }
        }
    }

    /// Whether the client knows this character, and that it's near.
    pub(crate) fn sees(&self, character: u32) -> bool {
        let seen = self.seen.get(&character);
        seen.is_some_and(|seen| seen.gone_at.is_none() && !seen.is_forgotten)
    }

    /// Wait for the next event. It's safe to cancel this. Returns `None` if
    /// another connection plays this character now.
    pub(crate) async fn next(&mut self) -> Option<News> {
        self.mailbox.recv().await
    }

    /// The next event, if there already is one.
    pub(crate) fn try_next(&mut self) -> Option<News> {
        if let Ok(event) = self.mailbox.try_recv() {
            return Some(event);
        }
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
            && std::mem::take(&mut session.behind)
        {
            session.tell_about_players();
            if session.misses_friends_news() {
                session.tell_about_friends();
            }
            let outbox = state.fellowships.resend(self.character);
            state.deliver(outbox);
            state.resend_allegiance(self.character);
        }
        self.mailbox.try_recv().ok()
    }

    /// Whether another connection plays this character now, and there are no
    /// more events for this one.
    pub(crate) fn is_replaced(&self) -> bool {
        self.mailbox.is_closed() && self.mailbox.is_empty()
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(mut state) = self.world() {
            let session = state.sessions.get(&self.character);
            // Others see someone who logs off for a while longer.
            if session.is_some_and(|session| session.leaves_at.is_none()) {
                let now = state.went_on_at;
                state.leave(now, self.character);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::items::{Item, Stack, WORN};
    use asheron_rs::enums::EquipMask;

    fn fellow(id: u32) -> Fellow {
        Fellow::new(id, &format!("Player {id}"), &CharacterStats::new())
    }

    fn enter(world: &Arc<World>, fellow: Fellow, setup_id: u32) -> Presence {
        let setup = CharacterSetup {
            setup_id,
            ..CharacterSetup::default()
        };
        world.enter(
            0.0,
            fellow,
            setup,
            String::new(),
            CharacterStats {
                accepts_invitations: true,
                ..CharacterStats::new()
            },
            crate::store::Played::default(),
        )
    }

    fn online(world: &World) -> usize {
        world.lock().sessions.len()
    }

    #[test]
    fn many_connections_do_not_keep_the_world_current_more_often() {
        let world = World::new();
        let times = [10.0, 10.01, 10.09, 10.11, 10.2, 10.31, 5.0, 5.05];
        let done = times.map(|now| world.keep_current(now));
        // The clock goes back at the end.
        let expected = [true, false, false, true, false, true, true, false];
        assert_eq!(done, expected);
    }

    #[test]
    fn dropping_a_replaced_presence_changes_nothing() {
        let world = Arc::new(World::new());
        let old = enter(&world, fellow(1), 0);
        let new = enter(&world, fellow(1), 0);
        drop(old);
        assert_eq!(online(&world), 1);
        drop(new);
        assert_eq!(online(&world), 0);
    }

    fn names(sightings: &[Sighting]) -> Vec<String> {
        let name = |sighting: &Sighting| match sighting {
            Sighting::Appeared(avatar, _) => format!("+{}", avatar.id),
            Sighting::NpcAppeared(npc, _) => format!("+{}", npc.id),
            Sighting::MonsterAppeared(monster, _) => format!("monster {}", monster.id),
            Sighting::CorpseAppeared(corpse) => format!("corpse {}", corpse.id),
            Sighting::PortalAppeared(portal) => format!("portal {}", portal.id),
            Sighting::PetAppeared(pet, ..) => format!("pet {}", pet.id),
            Sighting::FixtureAppeared(fixture, ..) => format!("fixture {}", fixture.id),
            Sighting::DoorMoved(id, _) => format!("door {id}"),
            Sighting::LockTurned(id, _) => format!("lock {id}"),
            Sighting::HookChanged(fixture, ..) => format!("hook {}", fixture.id),
            Sighting::HookTurned(id, _) => format!("hook {id}"),
            Sighting::AltarUsed(id, ..) => format!("altar {id}"),
            Sighting::TenancyChanged(fixture, _) => format!("tenancy {}", fixture.id),
            Sighting::AccessChanged(fixture, _) => format!("access {}", fixture.id),
            Sighting::Moved(id, _) => format!("{id}"),
            Sighting::Restyled(id, ..) => format!("*{id}"),
            Sighting::Turned(id, ..) => format!("!{id}"),
            Sighting::Displaced(_) => "displaced".into(),
            Sighting::Shown(_) => "shown".into(),
            Sighting::Vanished(id, _) => format!("~{id}"),
            Sighting::Left(id) => format!("-{id}"),
            Sighting::ItemAppeared(item, _) => format!("+{:x}", item.id),
            Sighting::ItemLeft(id) => format!("-{id:x}"),
            Sighting::Holds(held) => format!("{} holds {}", held.by, held.item.id),
            Sighting::PutAway(id) => format!("{id} is put away"),
            Sighting::Received(Delivery::Gift(gift)) => {
                format!("{} from {}", gift.item.id, gift.from)
            }
            Sighting::Received(Delivery::Trade(event)) => format!("{event:?}"),
            Sighting::Fight(fight) => format!("{fight:?}"),
        };
        sightings.iter().map(name).collect()
    }

    #[test]
    fn a_crowd_takes_one_event_and_nobody_is_missed() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        assert_eq!(watcher.try_next(), None);
        let crowd = MAILBOX_SIZE as u32 * 2;
        let mut others: Vec<Presence> = (2..2 + crowd)
            .map(|id| enter(&world, fellow(id), 0))
            .collect();
        others.truncate(3); // The others leave before anyone looks
        assert_eq!(watcher.try_next(), Some(News::Players));
        assert_eq!(names(&watcher.look(0.0)), ["+2", "+3", "+4"]);
        assert_eq!(watcher.try_next(), None);

        others.remove(1);
        assert_eq!(watcher.try_next(), Some(News::Players));
        assert_eq!(names(&watcher.look(0.0)), ["-3"]);
    }

    #[test]
    fn a_full_mailbox_does_not_hide_players() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        for _ in 0..MAILBOX_SIZE {
            watcher.act(0.0, Action::SetOpen(true)); // An error, without a fellowship
        }
        let _other = enter(&world, fellow(2), 0);
        let mut news = Vec::new();
        while let Some(event) = watcher.try_next() {
            news.push(event);
        }
        assert!(news.contains(&News::Players), "{news:?}");
        assert_eq!(names(&watcher.look(0.0)), ["+2"]);
    }

    #[test]
    fn a_full_mailbox_does_not_lose_the_page_that_a_player_waits_for() {
        let world = Arc::new(World::new());
        let mut reader = enter(&world, fellow(1), 0);
        for _ in 0..MAILBOX_SIZE {
            reader.act(0.0, Action::SetOpen(true)); // An error, without a fellowship
        }
        reader.wait_for_page();
        world.expire(0.0);
        let mut news = std::iter::from_fn(|| reader.try_next());
        assert!(news.all(|news| news != News::PageDue), "there was no room");
        world.expire(1.0);
        assert_eq!(reader.try_next(), Some(News::PageDue));
        world.expire(2.0);
        assert_eq!(reader.try_next(), None, "once is enough");
    }

    #[test]
    fn a_tell_that_does_not_arrive_is_reported() {
        let world = Arc::new(World::new());
        let mut listener = enter(&world, fellow(1), 0);
        let sender = enter(&world, fellow(2), 0);
        let tell = || sender.tell(CharacterKey::Name("player 1"), "Psst".into());
        assert_eq!(listener.try_next(), Some(News::Players));
        for _ in 0..RESERVED {
            assert!(matches!(tell(), Ok(Some(_))));
        }
        assert_eq!(tell(), Err(TellError::Unavailable));
        let told = std::iter::from_fn(|| listener.try_next()).count();
        assert_eq!(told, RESERVED);
        assert!(tell().is_ok(), "there's room again");
    }

    #[test]
    fn a_flood_of_chat_leaves_room_for_other_events() {
        let world = Arc::new(World::new());
        let mut listener = enter(&world, fellow(1), 0);
        let speaker = enter(&world, fellow(2), 0);
        for _ in 0..MAILBOX_SIZE * 2 {
            speaker.speak(SpeechKind::Talk, "Spam".into()).unwrap();
        }
        speaker.act(
            0.0,
            Action::Create {
                name: "F".into(),
                share_xp: true,
            },
        );
        speaker.act(0.0, Action::Recruit { target: 1 });
        let news: Vec<News> = std::iter::from_fn(|| listener.try_next()).collect();
        let heard = news.iter().filter(|news| matches!(news, News::Heard(_)));
        assert!((1..=RESERVED).contains(&heard.count()));
        assert!(
            matches!(news.last(), Some(News::Fellowship(Event::Invite { .. }))),
            "{news:?}"
        );
        assert!(!world.lock().sessions[&1].behind);
    }

    #[test]
    fn a_replaced_character_is_a_new_object() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        let mut old = enter(&world, fellow(2), 0);
        assert_eq!(names(&watcher.look(0.0)), ["+2"]);
        let mut new = enter(&world, fellow(2), 0);
        assert_eq!(names(&watcher.look(0.0)), ["-2", "+2"]);
        assert_eq!(names(&old.look(0.0)), [""; 0]);
        assert_eq!(names(&new.look(0.0)), ["+1"]);
    }

    pub(in crate::world) fn held_dagger() -> Item {
        let mut definitions = crate::items::definitions::temporary().into_iter();
        let dagger = definitions.find(|kind| kind.name == "Dagger").unwrap();
        Item {
            id: 0x8000_0001,
            stack: Stack::new(dagger, 1).unwrap(),
            container: WORN,
            place: EquipMask::MELEE_WEAPON.bits(),
        }
    }

    /// This spell adds this much to the item.
    pub(in crate::world) fn enchant(item: &mut Item, spell: u16, points: f32) {
        let mut known = crate::spells::temporary().into_iter();
        let spell = known.find(|it| it.id == spell).unwrap();
        let spell = crate::spells::SpellRecord { points, ..spell };
        let new = crate::enchantments::Enchantment::cast(&spell, 1, 0);
        let spells = crate::items::enchanted::Enchanted::add(None, new, Vec::new(), 0, true).0;
        item.stack = item.stack.with_enchanted(Some(spells)).unwrap();
    }

    /// The partner's connection can finish the swap at any time, so also while the
    /// player's own one is at the end of a move that was stored before.
    #[test]
    fn nobody_holds_what_a_swap_took() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        let mut holder = enter(&world, fellow(2), 0);
        let dagger = held_dagger();
        let before_swap = [dagger.clone()];
        holder.hold(&before_swap);
        watcher.look(0.0);
        holder.look(0.0);

        holder.start_trade(0.0, 1).unwrap();
        holder.offer(0.0, dagger.clone()).unwrap();
        let ids = [dagger.id];
        let stamp = world.lock().trades.stamp_of(2);
        assert_eq!(
            holder.accept_trade(9.0, stamp, &ids, &[]),
            trades::Consent::Given
        );
        let consent = watcher.accept_trade(9.0, stamp, &[], &ids);
        let trades::Consent::Complete(swap) = consent else {
            panic!("{consent:?}");
        };
        let received = Item {
            container: 0,
            ..dagger.clone()
        };
        let swapped = |partner, gave, got| trades::Swapped { partner, gave, got };
        let result = [
            swapped(2, vec![], vec![received]),
            swapped(1, vec![dagger], vec![]),
        ];
        watcher.finish_swap(9.0, &swap, Ok(result));
        holder.hold(&before_swap);
        assert!(world.lock().sessions[&2].held.is_empty());
        let seen = names(&watcher.look(9.0));
        assert_eq!(seen[0], "2147483649 is put away");
        assert!(!seen.iter().any(|name| name.contains("holds")), "{seen:?}");
    }

    /// The item can turn up elsewhere while they're vanishing, but a client has one
    /// place for it.
    #[test]
    fn someone_who_vanishes_does_not_keep_what_they_held() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, fellow(1), 0);
        let holder = enter(&world, fellow(2), 0);
        let mut item = held_dagger();
        holder.hold(std::slice::from_ref(&item));
        assert_eq!(names(&watcher.look(0.0)), ["+2", "2 holds 2147483649"]);

        let far = crate::movement::Position {
            cell: 0x0101_0025,
            ..crate::movement::Position::HOLTBURG
        };
        {
            let mut state = world.lock();
            let watching = state.sessions.get_mut(&1).unwrap();
            watching.left_behind_by.insert(2);
            watching.body.teleport(0.0, far);
            watching.body.take_visibility();
        }
        let seen = names(&watcher.look(0.0));
        assert_eq!(seen, ["2147483649 is put away", "~2"]);

        holder.hold(&[]);
        (item.container, item.place) = (0, 0);
        let from = "Player 2".into();
        holder.hand_over(0.0, 1, gifts::Gift { from, item });
        assert_eq!(names(&watcher.look(0.0)), ["2147483649 from Player 2"]);
    }

    /// A world with a room 0x100, from which 0x101 can be seen but not 0x102.
    pub(super) async fn in_two_rooms() -> Arc<World> {
        let store = crate::store::MemoryStore::new();
        let rooms = [(0x100, false, vec![0x101]), (0x102, false, vec![])];
        let rooms = crate::rooms::Rooms::new(rooms);
        store.set_rooms([(0x0107, rooms)].into()).unwrap();
        let world = Arc::new(World::new());
        world.load_rooms(&store, 0x0107, 0.0).await.unwrap();
        world
    }

    pub(super) fn in_room(room: u32) -> Position {
        Position::new(0x0107_0000 | room, [0.0; 3], [1.0, 0.0, 0.0, 0.0]).unwrap()
    }

    fn go(world: &World, id: u32, now: f64, room: u32) {
        let mut state = world.lock();
        let body = &mut state.sessions.get_mut(&id).unwrap().body;
        body.teleport(now, in_room(room));
        body.finish_loading();
    }

    /// The item can turn up elsewhere while its holder is out of view.
    #[tokio::test]
    async fn someone_who_is_forgotten_does_not_keep_what_they_held() {
        let world = in_two_rooms().await;
        let mut watcher = enter(&world, fellow(1), 0);
        let holder = enter(&world, fellow(2), 0);
        let mut item = held_dagger();
        go(&world, 1, 0.0, 0x100);
        go(&world, 2, 0.0, 0x101);
        holder.hold(std::slice::from_ref(&item));
        let seen = names(&watcher.look(0.0));
        assert_eq!(seen, ["+2", "2 holds 2147483649"]);

        go(&world, 2, 1.0, 0x102);
        watcher.look(1.0);
        assert!(watcher.sees(2));
        assert_eq!(names(&watcher.look(30.0)), ["2147483649 is put away"]);
        assert!(!watcher.sees(2));
        holder.hold(&[]);
        (item.container, item.place) = (crate::items::ON_GROUND, 0);
        let position = in_room(0x101);
        let spot = crate::items::Spot {
            position,
            since: 30.0,
        };
        world.lock().ground.put(item, spot);
        assert_eq!(names(&watcher.look(31.0)), ["+80000001"]);
        go(&world, 2, 32.0, 0x101);
        assert_eq!(names(&watcher.look(32.0)), ["+2"]);
        assert!(watcher.sees(2));
    }

    #[tokio::test]
    async fn fights_out_of_view_are_told_until_the_client_forgets_who_is_in_them() {
        let world = in_two_rooms().await;
        let [mut record, ..] = crate::monsters::temporary();
        record.idles.clear();
        (record.cell, record.x, record.y, record.z) = (0x0107_0102, 0.0, 0.0, 0.0);
        record.home_radius = 0.0;
        let monster = record.id;
        let store = crate::store::MemoryStore::new().with_monsters(vec![record]);
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut watcher = enter(&world, fellow(1), 0);
        let _fighter = enter(&world, fellow(2), 0);
        go(&world, 1, 0.0, 0x102);
        go(&world, 2, 0.0, 0x102);
        watcher.look(0.0);
        let mut fights_at = |now: f64| {
            let mut state = world.lock();
            let body = &mut state.sessions.get_mut(&2).unwrap().body;
            let [_, state_of_fighter] = body.strike();
            let strike = |by, target| fights::Strike {
                by,
                target,
                command: asheron_rs::enums::Command::Invalid,
                speed: 1.0,
                clings: false,
                state: state_of_fighter,
            };
            let struck = |target| fights::Fight::Struck {
                target,
                height: asheron_rs::enums::AttackHeight::High,
                side: [true, true],
                sound: asheron_rs::enums::Sound::HitFlesh1,
                blood: Some(1.0),
                wound: None,
            };
            let fights = &mut state.sessions.get_mut(&1).unwrap().fights;
            fights.extend([
                fights::Fight::Swing(strike(2, monster)),
                fights::Fight::MonsterSwing(strike(monster, 2)),
                struck(monster),
                struck(2),
            ]);
            drop(state);
            let sightings = watcher.look(now).into_iter();
            sightings
                .filter(|it| matches!(it, Sighting::Fight(_)))
                .count()
        };
        assert_eq!(fights_at(0.0), 4);
        go(&world, 1, 1.0, 0x100);
        assert_eq!(fights_at(1.0), 4);
        assert_eq!(fights_at(2.0), 4, "the client still has both");
        assert_eq!(fights_at(30.0), 0);
    }

    /// Nobody is shown from as far away as they stay in sight. The client may still
    /// have them, so it has to hear that they're gone.
    #[tokio::test]
    async fn someone_who_is_too_far_away_to_be_shown_again_is_gone() {
        let world = in_two_rooms().await;
        let mut watcher = enter(&world, fellow(1), 0);
        let _other = enter(&world, fellow(2), 0);
        let mut look = |now: f64, room: u32, cell: u32, y: f32| {
            go(&world, 1, now, room);
            let place = [190.0, y, 0.0];
            let place = Position::new(0x0107_0000 | cell, place, [1.0, 0.0, 0.0, 0.0]);
            let mut state = world.lock();
            let body = &mut state.sessions.get_mut(&2).unwrap().body;
            body.teleport(now, place.unwrap());
            body.finish_loading();
            drop(state);
            names(&watcher.look(now))
        };
        assert_eq!(look(0.0, 0x1, 0x39, 1.0), ["+2"]);
        look(1.0, 0x100, 0x39, 1.0);
        assert_eq!(look(23.0, 0x1, 0x3B, 60.0), ["-2"], "at 199 m");
        assert_eq!(look(24.0, 0x1, 0x39, 1.0), ["+2"]);
    }

    #[tokio::test]
    async fn a_door_that_moves_out_of_view_is_right_when_it_comes_back() {
        let world = in_two_rooms().await;
        let mut record = crate::fixtures::temporary()
            .into_iter()
            .find(|it| it.kind == 1)
            .unwrap();
        (record.cell, record.x, record.y, record.z) = (0x0107_0101, 0.0, 0.0, 0.0);
        let id = record.id;
        let store = crate::store::MemoryStore::new().with_fixtures(vec![record]);
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        world.load_portals(&store).await.unwrap();
        assert!(world.load_fixtures(&store).await.unwrap().is_empty());
        let mut watcher = enter(&world, fellow(1), 0);
        let mut moves_at = |now: f64, room: u32, uses: bool| -> Vec<(bool, u16)> {
            go(&world, 1, now, room);
            if uses {
                let here = in_room(0x101);
                let door = watcher.fixture_in_sight(&here, id).unwrap();
                watcher.use_door(now, &door).unwrap();
            }
            let sightings = watcher.look(now).into_iter();
            sightings
                .filter_map(|sighting| match sighting {
                    Sighting::FixtureAppeared(_, door, ..) => Some((true, door.moves)),
                    Sighting::DoorMoved(_, door) => Some((false, door.moves)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(moves_at(0.0, 0x100, false), [(true, 0)]);
        assert_eq!(moves_at(1.0, 0x102, false), []);
        assert_eq!(moves_at(2.0, 0x102, true), [(false, 1)], "it's still known");
        assert_eq!(moves_at(30.0, 0x102, true), [], "it's forgotten");
        assert_eq!(moves_at(31.0, 0x100, false), [(true, 2)]);
        assert_eq!(moves_at(32.0, 0x100, false), []);
    }

    /// A client that still has someone ignores what's numbered like something that
    /// it was told before.
    #[tokio::test]
    async fn telling_a_client_about_someone_again_goes_on_counting() {
        let world = in_two_rooms().await;
        let mut watcher = enter(&world, fellow(1), 0);
        let _other = enter(&world, fellow(2), 0);
        let go = |id: u32, now: f64, room: u32| go(&world, id, now, room);
        let numbers = |sightings: Vec<Sighting>| -> Vec<Option<(bool, u16)>> {
            let number = |sighting| match sighting {
                Sighting::Appeared(..) => Some(None),
                Sighting::Moved(_, changes) => {
                    Some(changes.visibility.map(|it| (it.hidden, it.number)))
                }
                _ => None,
            };
            sightings.into_iter().filter_map(number).collect()
        };
        go(1, 0.0, 0x100);
        go(2, 0.0, 0x101);
        assert_eq!(numbers(watcher.look(0.0)), [None]);
        let hide = |hidden: bool| {
            let mut state = world.lock();
            let body = &mut state.sessions.get_mut(&2).unwrap().body;
            let here = *body.position();
            body.teleport(0.0, here);
            if !hidden {
                body.finish_loading();
            }
        };
        hide(true);
        assert_eq!(numbers(watcher.look(1.0)), [Some((true, 1))]);
        go(2, 1.0, 0x102);
        assert_eq!(numbers(watcher.look(2.0)), [Some((false, 2))]);
        hide(true);
        assert_eq!(numbers(watcher.look(60.0)), [], "it's forgotten");
        {
            let mut state = world.lock();
            let body = &mut state.sessions.get_mut(&2).unwrap().body;
            body.teleport(60.0, in_room(0x101));
        }
        let seen = numbers(watcher.look(61.0));
        assert_eq!(seen, [None, Some((true, 3))]);
        hide(false);
        assert_eq!(numbers(watcher.look(62.0)), [Some((false, 4))]);
    }

    #[test]
    fn a_panic_does_not_stop_the_world() {
        let world = Arc::new(World::new());
        let result = std::thread::scope(|scope| {
            let panicking = || {
                let _state = world.lock();
                panic!("on purpose");
            };
            scope.spawn(panicking).join()
        });
        assert!(result.is_err());
        let _presence = enter(&world, fellow(1), 0);
        assert_eq!(online(&world), 1);
    }

    /// Everyone does everything at once, while logging in and out.
    #[test]
    fn concurrent_players_cannot_break_the_rules() {
        const PLAYERS: u32 = 24;
        let world = Arc::new(World::new());
        let play = |id: u32| {
            let mut random = u64::from(id);
            let mut roll = |sides: u32| {
                random = random
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695);
                ((random >> 33) % u64::from(sides)) as u32
            };
            let mut presence = enter(&world, fellow(id), 0);
            let mut joined = 0;
            for step in 0..3000 {
                let now = f64::from(step);
                while let Some(event) = presence.try_next() {
                    if let News::Fellowship(Event::Invite { context, .. }) = event {
                        let accept = roll(8) > 0;
                        presence.act(now, Action::Answer { context, accept });
                        joined += u32::from(accept);
                    }
                }
                let target = 1 + roll(PLAYERS);
                let action = match roll(100) {
                    0..20 => Action::Create {
                        name: "Everyone".into(),
                        share_xp: true,
                    },
                    20..85 => Action::Recruit { target },
                    85..90 => Action::SetOpen(target.is_multiple_of(2)),
                    90..92 => Action::SetLeader { target },
                    92..94 => Action::Dismiss { target },
                    94..96 => Action::Quit { disband: false },
                    96 => Action::Quit { disband: true },
                    97 => {
                        // Replaces the old presence before that's dropped.
                        presence = enter(&world, fellow(id), 0);
                        continue;
                    }
                    _ => {
                        world.lock().fellowships.assert_consistent();
                        continue;
                    }
                };
                presence.act(now, action);
            }
            joined
        };
        let joined: u32 = std::thread::scope(|scope| {
            let players: Vec<_> = (1..=PLAYERS)
                .map(|id| scope.spawn(move || play(id)))
                .collect();
            players.into_iter().map(|p| p.join().unwrap()).sum()
        });
        assert!(joined > 100, "only {joined} invitations were accepted");
        let state = world.lock();
        state.fellowships.assert_consistent();
        assert!(state.sessions.is_empty());
        assert!(state.fellowships.is_empty());
    }

    /// Cloudflare's runtime needs this for whatever a Durable Object keeps. It
    /// only shows in a deployment build, which CI doesn't do.
    #[test]
    fn the_world_can_outlast_a_panic() {
        fn check<T: std::panic::RefUnwindSafe + std::panic::UnwindSafe>() {}
        check::<Arc<World>>();
    }
}
