/// Host runtime for loading and executing WASM scripts
///
/// This crate provides the runtime for the game client to load and run WASM scripts.
/// Scripts should depend on gromnie-scripting-api, not this crate.
use gromnie_scripting_api as api;
use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

pub mod context;
mod parsed_events;
pub mod registry;
pub mod reload;
pub mod script_runner;
pub mod script_scanner;
pub mod timer;
pub mod wasm;

// Re-export commonly used types for host-side scripting
pub use api::Script as ApiScript;
pub use context::{ClientState, ClientStateSnapshot, ScriptContext};
pub use reload::setup_reload_signal_handler;
pub use script_runner::{ScriptConsumer, ScriptRunner, create_script_consumer};
pub use timer::{TimerId, TimerManager};

// Registry is now just a utility function
pub use registry::create_runner_from_config;

// Host-friendly trait wrapper
/// Trait that scripts must implement (combines API and host requirements)
pub trait Script: Send + 'static {
    /// Unique identifier for this script (e.g., "hello_world")
    fn id(&self) -> &str;

    /// Human-readable name for this script
    fn name(&self) -> &str;

    /// Description of what this script does
    fn description(&self) -> &str;

    /// Called when the script is first loaded
    fn on_load(&mut self, ctx: Arc<ScriptContext>);

    /// Called when the script is being unloaded
    fn on_unload(&mut self, ctx: Arc<ScriptContext>);

    /// Return the list of events this script wants to receive
    fn subscribed_events(&self) -> &[EventFilter];

    /// Handle an event that matches one of the subscribed filters
    fn on_event(&mut self, event: &gromnie_events::ClientEvent, ctx: Arc<ScriptContext>);

    /// Called periodically at a fixed rate (configurable, default ~20Hz)
    fn on_tick(&mut self, ctx: Arc<ScriptContext>, delta: Duration);

    /// Allow downcasting to concrete script type for state access
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Filter for subscribing to specific events
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventFilter {
    /// Subscribe to all events
    All,

    // Protocol events
    /// Character list received from server (`S2CEvent::LoginCharacterSet`)
    ProtocolLoginCharacterSet,
    /// Character error received from server (`S2CEvent::CharacterError`)
    ProtocolCharacterError,
    /// Chat message received (`ProtocolEvent::as_chat_message`)
    ProtocolChatMessage,
    /// Parsed protocol message without a dedicated typed event in WIT
    ProtocolParsed,

    // State events
    /// Client state: Connecting
    StateConnecting,
    /// Client state: Connected
    StateConnected,
    /// Client state: Connecting failed
    StateConnectingFailed,
    /// Client state: Patching
    StatePatching,
    /// Client state: Patched
    StatePatched,
    /// Client state: Patching failed
    StatePatchingFailed,
    /// Client state: Character select
    StateCharacterSelect,
    /// Client state: Entering world
    StateEnteringWorld,
    /// Client state: In world
    StateInWorld,
    /// Client state: Exiting world
    StateExitingWorld,
    /// Client state: Character error
    StateCharacterError,

    // System events
    /// System: Authentication succeeded
    SystemAuthenticationSucceeded,
    /// System: Authentication failed
    SystemAuthenticationFailed,
    /// System: Connecting started
    SystemConnectingStarted,
    /// System: Connecting progress
    SystemConnectingProgress,
    /// System: Connecting done
    SystemConnectingDone,
    /// System: Updating started
    SystemUpdatingStarted,
    /// System: Updating progress
    SystemUpdatingProgress,
    /// System: Updating done
    SystemUpdatingDone,
    /// System: Login succeeded
    SystemLoginSucceeded,
    /// System: Connection lost
    SystemDisconnected,
    /// System: Attempting to reconnect
    SystemReconnecting,
    /// System: Reload scripts
    SystemReloadScripts,
    /// System: Shutdown
    SystemShutdown,
}

impl EventFilter {
    /// Check if this filter matches the given event
    pub fn matches(&self, event: &gromnie_events::ClientEvent) -> bool {
        use gromnie_events::{ClientEvent, ClientStateEvent, ProtocolEvent, S2CEvent};

        match self {
            EventFilter::All => true,

            // Protocol event filters
            EventFilter::ProtocolLoginCharacterSet => matches!(
                event,
                ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::LoginCharacterSet { .. }))
            ),
            EventFilter::ProtocolCharacterError => matches!(
                event,
                ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::CharacterError { .. }))
            ),
            EventFilter::ProtocolChatMessage => matches!(
                event,
                ClientEvent::Protocol(protocol) if protocol.as_chat_message().is_some()
            ),
            EventFilter::ProtocolParsed => match event {
                ClientEvent::Protocol(ProtocolEvent::Parsed(_)) => true,
                ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) => {
                    parsed_events::game_event_as_parsed(event).is_some()
                }
                _ => false,
            },

            // State event filters
            EventFilter::StateConnecting => {
                matches!(event, ClientEvent::State(ClientStateEvent::Connecting))
            }
            EventFilter::StateConnected => {
                matches!(event, ClientEvent::State(ClientStateEvent::Connected))
            }
            EventFilter::StateConnectingFailed => {
                matches!(
                    event,
                    ClientEvent::State(ClientStateEvent::ConnectingFailed { .. })
                )
            }
            EventFilter::StatePatching => {
                matches!(event, ClientEvent::State(ClientStateEvent::Patching))
            }
            EventFilter::StatePatched => {
                matches!(event, ClientEvent::State(ClientStateEvent::Patched))
            }
            EventFilter::StatePatchingFailed => {
                matches!(
                    event,
                    ClientEvent::State(ClientStateEvent::PatchingFailed { .. })
                )
            }
            EventFilter::StateCharacterSelect => {
                matches!(event, ClientEvent::State(ClientStateEvent::CharacterSelect))
            }
            EventFilter::StateEnteringWorld => {
                matches!(event, ClientEvent::State(ClientStateEvent::EnteringWorld))
            }
            EventFilter::StateInWorld => {
                matches!(event, ClientEvent::State(ClientStateEvent::InWorld))
            }
            EventFilter::StateExitingWorld => {
                matches!(event, ClientEvent::State(ClientStateEvent::ExitingWorld))
            }
            EventFilter::StateCharacterError => {
                matches!(event, ClientEvent::State(ClientStateEvent::CharacterError))
            }

            // System event filters
            EventFilter::SystemAuthenticationSucceeded => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::AuthenticationSucceeded)
                )
            }
            EventFilter::SystemAuthenticationFailed => {
                matches!(
                    event,
                    ClientEvent::System(
                        gromnie_events::ClientSystemEvent::AuthenticationFailed { .. }
                    )
                )
            }
            EventFilter::SystemConnectingStarted => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::ConnectingStarted)
                )
            }
            EventFilter::SystemConnectingProgress => {
                matches!(
                    event,
                    ClientEvent::System(
                        gromnie_events::ClientSystemEvent::ConnectingProgress { .. }
                    )
                )
            }
            EventFilter::SystemConnectingDone => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::ConnectingDone)
                )
            }
            EventFilter::SystemUpdatingStarted => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::UpdatingStarted)
                )
            }
            EventFilter::SystemUpdatingProgress => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::UpdatingProgress { .. })
                )
            }
            EventFilter::SystemUpdatingDone => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::UpdatingDone)
                )
            }
            EventFilter::SystemLoginSucceeded => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::LoginSucceeded { .. })
                )
            }
            EventFilter::SystemDisconnected => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::Disconnected { .. })
                )
            }
            EventFilter::SystemReconnecting => {
                matches!(
                    event,
                    ClientEvent::System(gromnie_events::ClientSystemEvent::Reconnecting { .. })
                )
            }
            EventFilter::SystemReloadScripts => {
                // ReloadScripts is only in the event bus SystemEvent, not ClientSystemEvent
                // Scripts won't receive this as it's handled at the runner level
                false
            }
            EventFilter::SystemShutdown => {
                // Shutdown is only in the event bus SystemEvent, not ClientSystemEvent
                // Scripts won't receive this as it's handled at the runner level
                false
            }
        }
    }

    /// Convert a u32 discriminant to an EventFilter
    /// These discriminants correspond to the WIT interface event IDs
    pub fn from_discriminant(id: u32) -> Option<Self> {
        match id {
            0 => Some(EventFilter::All),
            // Protocol events (1-99)
            1 => Some(EventFilter::ProtocolLoginCharacterSet),
            2 => Some(EventFilter::ProtocolCharacterError),
            3 => Some(EventFilter::ProtocolChatMessage),
            4 => Some(EventFilter::ProtocolParsed),
            // State events (100-199)
            100 => Some(EventFilter::StateConnecting),
            101 => Some(EventFilter::StateConnected),
            102 => Some(EventFilter::StateConnectingFailed),
            103 => Some(EventFilter::StatePatching),
            104 => Some(EventFilter::StatePatched),
            105 => Some(EventFilter::StatePatchingFailed),
            106 => Some(EventFilter::StateCharacterSelect),
            107 => Some(EventFilter::StateEnteringWorld),
            108 => Some(EventFilter::StateInWorld),
            109 => Some(EventFilter::StateExitingWorld),
            110 => Some(EventFilter::StateCharacterError),
            // System events (200-299)
            200 => Some(EventFilter::SystemAuthenticationSucceeded),
            201 => Some(EventFilter::SystemAuthenticationFailed),
            202 => Some(EventFilter::SystemConnectingStarted),
            203 => Some(EventFilter::SystemConnectingDone),
            204 => Some(EventFilter::SystemUpdatingStarted),
            205 => Some(EventFilter::SystemUpdatingDone),
            206 => Some(EventFilter::SystemLoginSucceeded),
            207 => Some(EventFilter::SystemReloadScripts),
            208 => Some(EventFilter::SystemShutdown),
            209 => Some(EventFilter::SystemConnectingProgress),
            210 => Some(EventFilter::SystemUpdatingProgress),
            211 => Some(EventFilter::SystemDisconnected),
            212 => Some(EventFilter::SystemReconnecting),
            _ => None,
        }
    }

    /// Get the discriminant value for this event filter
    pub fn to_discriminant(&self) -> u32 {
        match self {
            EventFilter::All => 0,
            // Protocol events (1-99)
            EventFilter::ProtocolLoginCharacterSet => 1,
            EventFilter::ProtocolCharacterError => 2,
            EventFilter::ProtocolChatMessage => 3,
            EventFilter::ProtocolParsed => 4,
            // State events (100-199)
            EventFilter::StateConnecting => 100,
            EventFilter::StateConnected => 101,
            EventFilter::StateConnectingFailed => 102,
            EventFilter::StatePatching => 103,
            EventFilter::StatePatched => 104,
            EventFilter::StatePatchingFailed => 105,
            EventFilter::StateCharacterSelect => 106,
            EventFilter::StateEnteringWorld => 107,
            EventFilter::StateInWorld => 108,
            EventFilter::StateExitingWorld => 109,
            EventFilter::StateCharacterError => 110,
            // System events (200-299)
            EventFilter::SystemAuthenticationSucceeded => 200,
            EventFilter::SystemAuthenticationFailed => 201,
            EventFilter::SystemConnectingStarted => 202,
            EventFilter::SystemConnectingDone => 203,
            EventFilter::SystemUpdatingStarted => 204,
            EventFilter::SystemUpdatingDone => 205,
            EventFilter::SystemLoginSucceeded => 206,
            EventFilter::SystemReloadScripts => 207,
            EventFilter::SystemShutdown => 208,
            EventFilter::SystemConnectingProgress => 209,
            EventFilter::SystemUpdatingProgress => 210,
            EventFilter::SystemDisconnected => 211,
            EventFilter::SystemReconnecting => 212,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_events::{
        ClientEvent, ClientSystemEvent, GameEventMsg, OrderedGameEvent, ParsedProtocolMessage,
        ProtocolEvent, S2CEvent,
    };
    use gromnie_scripting_api::events::{
        EVENT_PROTOCOL_PARSED, EVENT_SYSTEM_CONNECTING_PROGRESS, EVENT_SYSTEM_DISCONNECTED,
        EVENT_SYSTEM_RECONNECTING, EVENT_SYSTEM_UPDATING_PROGRESS,
    };

    #[test]
    fn parsed_filter_matches_only_parsed_events() {
        let parsed = ClientEvent::Protocol(ProtocolEvent::Parsed(ParsedProtocolMessage {
            opcode: 0xF7E3,
            message_type: "DDDErrorMessage".to_string(),
            sequence: 7,
            game_event: None,
            fields: Default::default(),
        }));
        let typed = ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::CharacterLogOff));

        assert!(EventFilter::ProtocolParsed.matches(&parsed));
        assert!(!EventFilter::ProtocolParsed.matches(&typed));
    }

    /// Scripts have no typed form of these, so they get them as parsed events.
    #[test]
    fn parsed_filter_matches_game_events_that_wit_lacks() {
        let game_event = |event| {
            ClientEvent::Protocol(ProtocolEvent::GameEvent(OrderedGameEvent {
                object_id: 1,
                sequence: 2,
                message_sequence: 1,
                event,
            }))
        };

        assert!(
            EventFilter::ProtocolParsed.matches(&game_event(GameEventMsg::FellowshipDisbanded))
        );
        assert!(!EventFilter::ProtocolParsed.matches(&game_event(GameEventMsg::TradeClosed)));
    }

    #[test]
    fn wit_copies_are_identical() {
        // The host and the guest-facing API each ship a copy of the same WIT
        // interface. If they drift, guests and hosts disagree about the event
        // schema silently, so keep them byte-identical.
        let host_dir = env!("CARGO_MANIFEST_DIR");
        let host_wit = std::fs::read_to_string(
            std::path::Path::new(host_dir).join("src/wit/gromnie-script.wit"),
        )
        .expect("host WIT should be readable");
        let api_wit = std::fs::read_to_string(
            std::path::Path::new(host_dir)
                .join("../gromnie-scripting-api/src/wit/gromnie-script.wit"),
        )
        .expect("guest-facing WIT should be readable");

        assert_eq!(
            host_wit, api_wit,
            "gromnie-script.wit is out of sync between gromnie-scripting-host and gromnie-scripting-api"
        );
    }

    #[test]
    fn parsed_filter_discriminant_round_trips() {
        assert_eq!(
            EventFilter::from_discriminant(EVENT_PROTOCOL_PARSED),
            Some(EventFilter::ProtocolParsed)
        );
        assert_eq!(
            EventFilter::ProtocolParsed.to_discriminant(),
            EVENT_PROTOCOL_PARSED
        );
    }

    #[test]
    fn system_detail_filters_match_their_events() {
        let connecting =
            ClientEvent::System(ClientSystemEvent::ConnectingProgress { progress: 0.5 });
        let updating = ClientEvent::System(ClientSystemEvent::UpdatingProgress { progress: 0.5 });
        let disconnected = ClientEvent::System(ClientSystemEvent::Disconnected {
            will_reconnect: true,
            reconnect_attempt: 1,
            delay_secs: 5,
        });
        let reconnecting = ClientEvent::System(ClientSystemEvent::Reconnecting {
            attempt: 1,
            delay_secs: 5,
        });

        assert!(EventFilter::SystemConnectingProgress.matches(&connecting));
        assert!(EventFilter::SystemUpdatingProgress.matches(&updating));
        assert!(EventFilter::SystemDisconnected.matches(&disconnected));
        assert!(EventFilter::SystemReconnecting.matches(&reconnecting));
        assert!(!EventFilter::SystemConnectingProgress.matches(&updating));
        assert!(!EventFilter::SystemDisconnected.matches(&reconnecting));
    }

    #[test]
    fn system_detail_filter_discriminants_round_trip() {
        let cases = [
            (
                EventFilter::SystemConnectingProgress,
                EVENT_SYSTEM_CONNECTING_PROGRESS,
            ),
            (
                EventFilter::SystemUpdatingProgress,
                EVENT_SYSTEM_UPDATING_PROGRESS,
            ),
            (EventFilter::SystemDisconnected, EVENT_SYSTEM_DISCONNECTED),
            (EventFilter::SystemReconnecting, EVENT_SYSTEM_RECONNECTING),
        ];

        for (filter, discriminant) in cases {
            assert_eq!(
                EventFilter::from_discriminant(discriminant),
                Some(filter.clone())
            );
            assert_eq!(filter.to_discriminant(), discriminant);
        }
    }
}
