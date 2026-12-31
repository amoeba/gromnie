//! The connection's internal state: the phase state machine, and the
//! scratch space that carries sequence numbers and identity across datagrams.

use std::collections::HashMap;

use super::acknowledgments::Acknowledgments;
use super::hand_ins::{Dialog, Talk};
use super::items::Load;
use super::skills::SkillUpdates;
use crate::appearance::CharacterSetup;
use crate::contracts::Tracker;
use crate::experience::VITALS_COUNT;
use crate::looks::wardrobe::Wardrobe;
use crate::moderation::Role;
use crate::movement::Position;
use crate::packet_keys::{FIRST_SEQUENCE, PacketKeys};
use crate::protocol::Secret;
use crate::received_packets::ReceivedPackets;
use crate::sent_packets::SentPackets;
use crate::throttle::Throttle;
use crate::vitae::Toll;
use asheron_rs::network::crypto::Isaac;

/// How often a client gets an answer to `/age` or `/birth`: this many times at
/// once, and then once per interval, in seconds. `/age` writes to the store.
const QUERIES: (u32, f64) = (5, 5.0);
/// How often a client can choose a title, in the same way. Each one uses the
/// store.
const TITLE_CHANGES: (u32, f64) = (5, 5.0);

/// The same for moving items. Each one is written to the database.
///
/// TODO: undecided. This lets someone sort a pack by hand.
const ITEM_MOVES: (u32, f64) = (30, 1.0);

/// The same for offering items in a trade, and agreeing to it.
///
/// TODO: undecided. This lets someone offer the most that fits at once, as the
/// client does with a whole pack.
const TRADE_CHANGES: (u32, f64) = (60, 0.5);

/// The same for turning the pages of books. Each one reads the database. When
/// players turn a page of their own, the client also sends it back.
const BOOK_READS: (u32, f64) = (60, 0.5);

/// The same for inscribing items. Each one writes to the database.
const INSCRIPTIONS: (u32, f64) = (10, 3.0);

/// The same for changing the shortcut bar. Each one writes to the database.
/// Dragging one item to a slot that has another is up to four.
const SHORTCUT_CHANGES: (u32, f64) = (60, 1.0);

/// The same for changing the spell bars and what the spellbook shows. Each one
/// writes to the database. The most that a player did at once in the retail
/// captures would have needed 241.
const SPELL_BAR_CHANGES: (u32, f64) = (300, 1.0);

/// The same for adding and changing pages. Those that stay the same don't count.
/// What does count isn't also one of the `BOOK_READS`.
///
/// The maintainer chose this, it isn't from retail. A new page takes two, so it's
/// enough to fill a whole book of 50 pages at once.
const PAGE_CHANGES: (u32, f64) = (100, 1.0);

/// Update sequence numbers of an item.
#[derive(Default)]
pub(crate) struct ItemSequences {
    /// Of which pack it's in.
    pub(crate) container: u8,
    /// Of who wears or holds it.
    pub(crate) wielder: u8,
    /// Of where they do.
    pub(crate) slots: u8,
    /// Of how many there are.
    pub(crate) amount: u8,
    /// Of how often it can still be used.
    pub(crate) uses: u8,
    /// Of who tinkered it.
    pub(crate) tinkerer: u8,
    /// Of who imbued it.
    pub(crate) imbuer: u8,
    /// Of what's behind its icon.
    pub(crate) underlay: u8,
    /// Of its icon.
    pub(crate) icon: u8,
    /// Of the glow around that.
    pub(crate) glow: u8,
    /// Of its color.
    pub(crate) color: u8,
    /// Of its armor level.
    pub(crate) armor: u8,
    /// Of everything else that tailoring changes, always all of it at once.
    pub(crate) tailored: u8,
    /// Of where it is in the world.
    pub(crate) position: u16,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Phase {
    AwaitLogin,
    AwaitConnectResponse,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
    /// The client can't log in, and has been told why. That can get lost, so
    /// this answers it until it uses the keys that it got.
    Refused,
    /// The account is banned or was booted, or the client can't log in and has
    /// been told why.
    Over,
}

impl Phase {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Phase::AwaitLogin => "AwaitLogin",
            Phase::AwaitConnectResponse => "AwaitConnectResponse",
            Phase::AwaitDDDResponse => "AwaitDDDResponse",
            Phase::AwaitEnterWorldRequest => "AwaitEnterWorldRequest",
            Phase::AwaitEnterWorld => "AwaitEnterWorld",
            Phase::Ready => "Ready",
            Phase::Refused => "Refused",
            Phase::Over => "Over",
        }
    }
}

/// Why a client can't log in with what it sent.
#[derive(Clone, Copy)]
pub(crate) enum Mistake {
    WrongPassword,
    NoPassword,
    BadTicket,
    /// The ticket is good, but the account isn't theirs.
    NotLinked,
    /// The ticket is good, but it's to play, and there's no such account.
    NoAccount,
    /// The server only takes tickets.
    PasswordsOff,
}

/// How the client logged in, or tried to, for if it does that again.
pub(crate) struct Credentials {
    pub(crate) account: String,
    /// `None` if it came without one
    pub(crate) secret: Option<Secret>,
    /// What the server answered. It's kept until the client shows that it
    /// arrived.
    pub(crate) reply: Vec<Vec<u8>>,
}

pub(crate) struct FlowState {
    pub(crate) server_sequence: u32,
    pub(crate) fragment_sequence: u32,
    pub(crate) cookie: u64,
    pub(crate) net_id: u32,
    pub(crate) table: u16,
    pub(crate) phase: Phase,
    /// Whether the client's `ConnectResponse` can reach this connection.
    pub(crate) has_world_port: bool,
    pub(crate) account: Option<String>,
    /// The id of a ticket that was used up to start over, before the login itself.
    pub(crate) used_ticket: Option<String>,
    /// What the account could do when it logged in, which is the most that this
    /// connection can.
    pub(crate) role: Role,
    pub(crate) character_id: Option<u32>,
    pub(crate) character_name: Option<String>,
    /// Appearance setup established at character creation; sent at world entry.
    pub(crate) character_setup: CharacterSetup,
    /// Whether the post-DDD roster bundle (including LoginWorldInfo) has
    /// been sent on this connection.
    pub(crate) world_info_sent: bool,
    pub(crate) game_event_sequence: u32,
    /// Seed of the outgoing ISAAC generator; set when the connect request is
    /// built. The retail client verifies every packet after the handshake with
    /// this seed (ACDiscovery: ServerSeed).
    pub(crate) outgoing_seed: u32,
    pub(crate) isaac: Option<Isaac>,
    /// What the client's packets are verified with, once it got the seed.
    pub(crate) client_keys: Option<PacketKeys>,
    /// The packets that the client may still ask for.
    pub(crate) sent: SentPackets,
    /// When to tell the client which of its packets arrived.
    pub(crate) acknowledgments: Acknowledgments,
    pub(crate) received: ReceivedPackets,
    pub(crate) credentials: Option<Credentials>,
    /// What to tell the client once it's connected, instead of letting it in.
    pub(crate) mistake: Option<Mistake>,
    /// When the client last sent something that's surely from it.
    pub(crate) last_heard: f64,
    /// When the client is gone, unless we hear from it until then.
    pub(crate) leaves_at: Option<f64>,
    /// How many datagrams were dropped because they can't be from the client.
    pub(crate) dropped: u64,
    /// How often the client asked for packets that were never sent.
    pub(crate) refused_requests: u64,
    /// The same for requests that anyone could have sent.
    pub(crate) refused_plain_requests: u64,
    /// Per-attribute update sequence numbers (1-based, per attribute).
    pub(crate) attribute_sequence: [u8; 6],
    /// Per-vital update sequence numbers (1-based, per vital).
    pub(crate) vital_sequence: [u8; 3],
    /// The same for how much the character has of each.
    pub(crate) level_sequences: [u8; VITALS_COUNT],
    /// Per-property-int64 update sequence numbers: [TotalExperience, AvailableExperience].
    pub(crate) int64_sequence: [u8; 2],
    pub(crate) skill_updates: SkillUpdates,
    /// Update sequence number of the property that says the player is away.
    pub(crate) afk_sequence: u8,
    /// The room for allegiance chat that the client was told, or 0.
    pub(crate) allegiance_room: u32,
    /// The character's rank that the client was told, or 0 without an
    /// allegiance.
    pub(crate) allegiance_rank: u32,
    /// When the account had last bought a house when the character entered the world, if it
    /// ever did.
    pub(crate) last_house_purchase: Option<u32>,
    /// Update sequence number of that rank.
    pub(crate) rank_sequence: u8,
    /// Whether the player still has to get the allegiance's message of the day.
    pub(crate) awaits_motd: bool,
    /// What the client knows about the character's deaths.
    pub(crate) toll: Toll,
    /// When its vitae ends that's down to 0 already.
    pub(crate) vitae_ends_at: Option<f64>,
    /// Whether the client has finished loading the world.
    pub(crate) login_complete: bool,
    /// Whether the player is at the barber.
    pub(crate) at_barber: bool,
    /// Update sequence number of the character's motion table.
    pub(crate) motion_table_sequence: u8,
    /// What NPCs still have to say to the player.
    pub(crate) talks: Vec<Talk>,
    /// What NPCs want to know from the player. The client shows one of them at most.
    pub(crate) dialogs: Vec<Dialog>,
    /// The player's contracts, as far as the client knows.
    pub(crate) tracker: Tracker,
    /// How often the player can choose a title.
    pub(crate) title_changes: Throttle,
    /// When the character was created, in seconds.
    pub(crate) created_at: f64,
    /// How often the player can ask about their character.
    pub(crate) queries: Throttle,
    /// How often the player can move, merge, split, drop or pick up items.
    pub(crate) item_moves: Throttle,
    /// How often the player can offer items in a trade, or agree to it.
    pub(crate) trade_changes: Throttle,
    /// How often the player can turn a page.
    pub(crate) book_reads: Throttle,
    /// How often the player can inscribe an item.
    pub(crate) inscriptions: Throttle,
    /// How often the player can change the shortcut bar.
    pub(crate) shortcut_changes: Throttle,
    /// How often the player can change the spell bars.
    pub(crate) spell_bar_changes: Throttle,
    /// How often the player can change a page.
    pub(crate) page_changes: Throttle,
    /// What the client was told about each item that changed.
    pub(crate) item_sequences: HashMap<u32, ItemSequences>,
    /// What the player carries, as far as the client knows.
    pub(crate) load: Load,
    /// The arrows that the client shows in the character's hand.
    pub(crate) nocked: Option<u32>,
    /// The stack to throw that the player wears, but that isn't in their hand right now.
    pub(crate) out_of_hand: Option<u32>,
    /// Where the character died, while its items go into its corpse there.
    pub(crate) died_at: Option<Position>,
    /// What the character wears and looks like.
    pub(crate) wardrobe: Wardrobe,
    /// Update sequence numbers of what all items weigh and are worth, by
    /// `PropertyInt`.
    pub(crate) item_totals: HashMap<u32, u8>,
    /// The IDs and names in the character list that the client has, in order.
    pub(crate) roster: Vec<(u32, String)>,
}

impl FlowState {
    pub(crate) fn new() -> Self {
        Self {
            server_sequence: FIRST_SEQUENCE, // the connect request itself goes out at sequence 0;
            // encrypted packets start at sequence 2 (ACE: UIntSequence(1))
            fragment_sequence: 1,
            cookie: 1,
            net_id: 0,
            table: 1,
            phase: Phase::AwaitLogin,
            has_world_port: true,
            account: None,
            role: Role::Player,
            character_id: None,
            character_name: None,
            character_setup: CharacterSetup::default(),
            world_info_sent: false,
            game_event_sequence: 0,
            outgoing_seed: 0,
            isaac: None,
            client_keys: None,
            sent: SentPackets::new(),
            acknowledgments: Acknowledgments::new(),
            received: ReceivedPackets::new(),
            used_ticket: None,
            credentials: None,
            mistake: None,
            last_heard: 0.0,
            leaves_at: None,
            dropped: 0,
            refused_requests: 0,
            refused_plain_requests: 0,
            attribute_sequence: [0; 6],
            vital_sequence: [0; 3],
            level_sequences: [0; VITALS_COUNT],
            int64_sequence: [0; 2],
            skill_updates: SkillUpdates::default(),
            afk_sequence: 0,
            allegiance_room: 0,
            allegiance_rank: 0,
            last_house_purchase: None,
            rank_sequence: 0,
            awaits_motd: false,
            toll: Toll::default(),
            vitae_ends_at: None,
            login_complete: false,
            at_barber: false,
            motion_table_sequence: 0,
            talks: Vec::new(),
            dialogs: Vec::new(),
            tracker: Tracker::default(),
            title_changes: Throttle::new(TITLE_CHANGES.0, TITLE_CHANGES.1),
            created_at: 0.0,
            queries: Throttle::new(QUERIES.0, QUERIES.1),
            item_moves: Throttle::new(ITEM_MOVES.0, ITEM_MOVES.1),
            trade_changes: Throttle::new(TRADE_CHANGES.0, TRADE_CHANGES.1),
            book_reads: Throttle::new(BOOK_READS.0, BOOK_READS.1),
            inscriptions: Throttle::new(INSCRIPTIONS.0, INSCRIPTIONS.1),
            shortcut_changes: Throttle::new(SHORTCUT_CHANGES.0, SHORTCUT_CHANGES.1),
            spell_bar_changes: Throttle::new(SPELL_BAR_CHANGES.0, SPELL_BAR_CHANGES.1),
            page_changes: Throttle::new(PAGE_CHANGES.0, PAGE_CHANGES.1),
            item_sequences: HashMap::new(),
            load: Load::default(),
            nocked: None,
            out_of_hand: None,
            died_at: None,
            wardrobe: Wardrobe::default(),
            item_totals: HashMap::new(),
            roster: Vec::new(),
        }
    }

    /// Go back to how it was before a character entered the world. The client
    /// also starts over with the next one, sequence numbers included.
    pub(crate) fn forget_character(&mut self) {
        self.character_id = None;
        self.character_name = None;
        self.character_setup = CharacterSetup::default();
        self.game_event_sequence = 0;
        self.attribute_sequence = [0; 6];
        self.vital_sequence = [0; 3];
        self.level_sequences = [0; VITALS_COUNT];
        self.int64_sequence = [0; 2];
        self.skill_updates.forget_character();
        self.afk_sequence = 0;
        self.allegiance_room = 0;
        self.allegiance_rank = 0;
        self.last_house_purchase = None;
        self.rank_sequence = 0;
        self.toll = Toll::default();
        self.vitae_ends_at = None;
        self.login_complete = false;
        self.at_barber = false;
        self.motion_table_sequence = 0;
        self.item_sequences.clear();
        self.load = Load::default();
        self.nocked = None;
        self.out_of_hand = None;
        self.wardrobe = Wardrobe::default();
        self.item_totals.clear();
        self.talks.clear();
        self.dialogs.clear();
        self.tracker = Tracker::default();
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::CoverageMask;

    use super::*;
    use crate::looks::Hue;
    use crate::looks::clothing::Worn;

    #[test]
    fn the_next_character_does_not_wear_the_clothes_of_the_last() {
        let mut flow = FlowState::new();
        flow.wardrobe.clothes = vec![Worn {
            coverage: CoverageMask::HEAD,
            clothing_id: 1,
            palette_template: 1,
            hue: Hue::from_bits(0).unwrap(),
        }];
        flow.forget_character();
        assert!(flow.wardrobe.clothes.is_empty());
    }
}
