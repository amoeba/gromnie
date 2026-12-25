//! The connection's internal state: the phase state machine, and the
//! scratch space that carries sequence numbers and identity across datagrams.

use crate::appearance::CharacterSetup;
use crate::throttle::Throttle;
use asheron_rs::network::crypto::Isaac;

/// How often a client gets an answer to `/age` or `/birth`: this many times at
/// once, and then once per interval, in seconds. `/age` writes to the store.
const QUERIES: (u32, f64) = (5, 5.0);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Phase {
    AwaitLogin,
    AwaitConnectResponse,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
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
        }
    }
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
    pub(crate) seed_counter: u32,
    /// Per-attribute update sequence numbers (1-based, per attribute).
    pub(crate) attribute_sequence: [u8; 6],
    /// Per-vital update sequence numbers (1-based, per vital).
    pub(crate) vital_sequence: [u8; 3],
    /// Per-property-int64 update sequence numbers: [TotalExperience, AvailableExperience].
    pub(crate) int64_sequence: [u8; 2],
    /// Update sequence number of the property that says the player is away.
    pub(crate) afk_sequence: u8,
    /// Whether the client has finished loading the world.
    pub(crate) login_complete: bool,
    /// When the character was created, in seconds.
    pub(crate) created_at: f64,
    /// How often the player can ask about their character.
    pub(crate) queries: Throttle,
}

impl FlowState {
    pub(crate) fn new() -> Self {
        Self {
            server_sequence: 2, // the connect request itself goes out at sequence 0;
            // encrypted packets start at sequence 2 (ACE: UIntSequence(1))
            fragment_sequence: 1,
            cookie: 1,
            net_id: 0,
            table: 1,
            phase: Phase::AwaitLogin,
            has_world_port: true,
            account: None,
            character_id: None,
            character_name: None,
            character_setup: CharacterSetup::default(),
            world_info_sent: false,
            game_event_sequence: 0,
            outgoing_seed: 0,
            isaac: None,
            seed_counter: 0,
            attribute_sequence: [0; 6],
            vital_sequence: [0; 3],
            int64_sequence: [0; 2],
            afk_sequence: 0,
            login_complete: false,
            created_at: 0.0,
            queries: Throttle::new(QUERIES.0, QUERIES.1),
        }
    }
}
