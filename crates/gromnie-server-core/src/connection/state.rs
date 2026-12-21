//! The connection's internal state: the phase state machine, and the
//! scratch space that carries sequence numbers and identity across datagrams.

use crate::crypto::ISAAC;

#[derive(Clone, Copy)]
pub(crate) enum PhaseName {
    AwaitLogin,
    AwaitConnectResponse,
    AwaitDDDResponse,
    AwaitEnterWorldRequest,
    AwaitEnterWorld,
    Ready,
}

impl PhaseName {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PhaseName::AwaitLogin => "AwaitLogin",
            PhaseName::AwaitConnectResponse => "AwaitConnectResponse",
            PhaseName::AwaitDDDResponse => "AwaitDDDResponse",
            PhaseName::AwaitEnterWorldRequest => "AwaitEnterWorldRequest",
            PhaseName::AwaitEnterWorld => "AwaitEnterWorld",
            PhaseName::Ready => "Ready",
        }
    }
}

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
    pub(crate) fn as_name(self) -> PhaseName {
        match self {
            Phase::AwaitLogin => PhaseName::AwaitLogin,
            Phase::AwaitConnectResponse => PhaseName::AwaitConnectResponse,
            Phase::AwaitDDDResponse => PhaseName::AwaitDDDResponse,
            Phase::AwaitEnterWorldRequest => PhaseName::AwaitEnterWorldRequest,
            Phase::AwaitEnterWorld => PhaseName::AwaitEnterWorld,
            Phase::Ready => PhaseName::Ready,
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
    pub(crate) account: Option<String>,
    pub(crate) character_id: Option<u32>,
    pub(crate) character_name: Option<String>,
    /// Seed of the outgoing ISAAC generator; set when the connect request is
    /// built. The retail client verifies every packet after the handshake with
    /// this seed (ACDiscovery: ServerSeed).
    pub(crate) outgoing_seed: u32,
    pub(crate) issac: Option<ISAAC>,
    pub(crate) seed_counter: u32,
    /// Per-attribute update sequence numbers (1-based, per attribute).
    pub(crate) attribute_sequence: [u8; 6],
    /// Per-vital update sequence numbers (1-based, per vital).
    pub(crate) vital_sequence: [u8; 3],
    /// Per-property-int64 update sequence numbers: [TotalExperience, AvailableExperience].
    pub(crate) int64_sequence: [u8; 2],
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
            account: None,
            character_id: None,
            character_name: None,
            outgoing_seed: 0,
            issac: None,
            seed_counter: 0,
            attribute_sequence: [0; 6],
            vital_sequence: [0; 3],
            int64_sequence: [0; 2],
        }
    }
}
