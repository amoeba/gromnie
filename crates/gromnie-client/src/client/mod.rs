// What the network sends must not end a client.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

// Re-export main types
pub use self::client::Client;
pub use self::connection::ServerInfo;
pub use self::constants::UI_DELAY_MS;
#[cfg(not(target_arch = "wasm32"))]
pub use self::driver::{
    ClientCommand, ClientHandle, ClientLoopStopped, LoopExit, spawn_client_loop,
};
pub use self::event_queue::{EventReceiver, EventSender, event_queue};
pub use self::messages::{OutgoingMessage, OutgoingMessageContent};
pub use self::protocol::C2SPacketExt;
pub use self::pump::{Pump, PumpError, Step};
pub use self::scene::{
    CharacterCreateScene, CharacterSelectScene, ClientError, ConnectingProgress, ConnectingScene,
    EnteringWorldState, ErrorScene, InWorldScene, PatchingProgress, Scene,
};
pub use self::session::{Account, ClientSession, ConnectionState, SessionState};
pub use self::snapshot::{ClientLink, ClientSnapshot};
pub use self::trade::PendingTradeState;

// Re-export event types from gromnie-events for compatibility
pub use gromnie_events::{
    ClientEvent, ClientStateEvent, ClientSystemEvent, ProtocolEvent, SimpleClientAction,
};
// Re-export internal types
pub use types::ClientAction;

pub mod ace_protocol;
#[allow(clippy::module_inception)]
mod client;
mod connection;
mod constants;
// The driver loop uses `tokio::time` deadlines, which have no timer driver on
// wasm32 (see `crate::instant` for the same reason). `gromnie-web` has its own
// loop, which shares `pump` with this one.
#[cfg(not(target_arch = "wasm32"))]
pub mod driver;
mod event_queue;
pub mod game_event_handler;
pub mod message_handler;
mod message_handlers;
mod messages;
mod pending_message;
mod protocol;
pub(crate) mod protocol_conversions;
pub mod protocol_coverage;
mod pump;
mod scene;
mod session;
mod snapshot;
mod trade;
pub mod types;
