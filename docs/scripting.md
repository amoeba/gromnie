# Scripting

Gromnie scripts are WASM components that can respond to game events, send actions to client, and query client state.

## Client State

Scripts can access state of the client in two ways:

1. Listen for client state change events
2. Get a snapshot with `host::get_client_state()`

### Client State Events

Scripts receive state change events through the `on_event` callback. Here's how to handle them:

```rs
use gromnie_scripting_api as gromnie;
use gromnie::host;

fn on_event(&mut self, event: gromnie::ScriptEvent) {
    match event {
        // State events - UI/scene changes
        gromnie::ScriptEvent::State(state_event) => match state_event {
            host::StateEvent::InWorld => {
                host::log("Now in-game!");
                // Start doing in-world tasks
            }
            host::StateEvent::CharacterSelect => {
                host::log("At character select screen");
                let state = host::get_client_state();
                if let host::Scene::CharacterSelect(select) = &state.scene {
                    host::log(&format!(
                        "Account: {}, {} characters available",
                        select.account_name,
                        select.characters.len()
                    ));
                }
            }
            host::StateEvent::Connecting => {
                host::log("Connecting to server...");
            }
            host::StateEvent::ConnectingFailed(err) => {
                host::log(&format!("Connection failed: {}", err));
            }
            _ => {}
        },

        // System events - lifecycle and auth
        gromnie::ScriptEvent::System(system_event) => match system_event {
            host::SystemEvent::AuthenticationSucceeded => {
                host::log("Authenticated successfully!");
            }
            host::SystemEvent::LoginSucceeded(info) => {
                host::log(&format!(
                    "Logged in as {} (ID: {})",
                    info.character_name, info.character_id
                ));
            }
            host::SystemEvent::Disconnected(info) => {
                host::log(&format!(
                    "Disconnected (reconnect={}, attempt={}, delay={}s)",
                    info.will_reconnect, info.reconnect_attempt, info.delay_secs
                ));
            }
            host::SystemEvent::Reconnecting(info) => {
                host::log(&format!(
                    "Reconnecting attempt {} in {}s",
                    info.attempt, info.delay_secs
                ));
            }
            host::SystemEvent::ConnectingProgress(progress) => {
                host::log(&format!("Connecting: {:.0}%", progress * 100.0));
            }
            host::SystemEvent::UpdatingProgress(progress) => {
                host::log(&format!("Patching: {:.0}%", progress * 100.0));
            }
            host::SystemEvent::Shutdown => {
                host::log("Shutting down");
            }
            _ => {}
        },

        // Game events - see protocol events below
        _ => {}
    }
}
```

### Client Snapshots

Use `host::get_client_state()` to query current client state at any time. During an
event, it's the state after that event or a later one:

```rs
// Get current state snapshot
let state = host::get_client_state();

// Check protocol connection state
match state.session.state {
    host::SessionState::WorldConnected => {
        host::log("Connected to world server");
        // Safe to send game actions
    }
    host::SessionState::AuthConnected => {
        host::log("Connected to auth server");
        // Waiting to select character
    }
    _ => {
        host::log("Not connected yet");
    }
}

// Check UI scene state
match &state.scene {
    host::Scene::Connecting(conn) => {
        host::log(&format!(
            "Connecting: patch progress = {:?}",
            conn.patch_progress
        ));
    }
    host::Scene::CharacterSelect(select) => {
        host::log(&format!("Account: {}", select.account_name));
        for char in &select.characters {
            host::log(&format!(
                "  - {} (ID: 0x{:08X})",
                char.name, char.character_id
            ));
        }

        // Auto-login with specific character
        if let Some(char) = select.characters.iter().find(|c| c.name == "MyCharacter") {
            host::login_character(
                &select.account_name,
                char.character_id,
                &char.name,
            );
        }
    }
    host::Scene::InWorld(in_world) => {
        host::log(&format!(
            "Playing as {} (ID: {})",
            in_world.character_name, in_world.character_id
        ));
        // Game active - can send chat, etc.
    }
    host::Scene::Error(err) => {
        host::log(&format!("Error: {:?}", err.error));
        if err.can_retry {
            host::log("Can retry");
        }
    }
    _ => {}
}
```

### Example: Complete Script Structure

Here's a complete example showing how to put it all together. It's also in
[`tests/scripting/examples`](../tests/scripting/examples/complete_script.rs), where the
tests run it:

```rs
use gromnie::events::EVENT_ALL;
use gromnie::host;
use gromnie_scripting_api as gromnie;

struct MyScript {
    in_world_millis: u64,
}

impl gromnie::Script for MyScript {
    fn new() -> Self {
        host::log("Script initialized");
        Self { in_world_millis: 0 }
    }

    fn id(&self) -> &str {
        "my_script"
    }

    fn name(&self) -> &str {
        "My Script"
    }

    fn description(&self) -> &str {
        "A simple example script"
    }

    fn on_load(&mut self) {
        host::log("Script loaded!");
    }

    fn on_unload(&mut self) {
        host::log("Script unloading...");
    }

    fn subscribed_events(&self) -> Vec<u32> {
        vec![EVENT_ALL]
    }

    fn on_event(&mut self, event: gromnie::ScriptEvent) {
        match event {
            gromnie::ScriptEvent::Protocol(protocol_event) => {
                handle_protocol_event(protocol_event);
            }
            gromnie::ScriptEvent::State(state_event) => {
                handle_state_event(state_event);
            }
            gromnie::ScriptEvent::System(system_event) => {
                handle_system_event(system_event);
            }
        }
    }

    fn on_tick(&mut self, delta_millis: u64) {
        // Check current state periodically
        let state = host::get_client_state();

        if let host::Scene::InWorld(_) = &state.scene {
            // Do something once a minute
            self.in_world_millis += delta_millis;
            if self.in_world_millis >= 60_000 {
                self.in_world_millis = 0;
                host::log("Still in world");
            }
        }
    }
}

fn handle_protocol_event(protocol_event: gromnie::ProtocolEvent) {
    match protocol_event {
        host::ProtocolEvent::S2c(host::S2cEvent::ItemCreateObject(msg)) => {
            host::log(&format!(
                "Object {}: {} (type={}, burden={}, value={})",
                msg.object_id, msg.name, msg.item_type, msg.burden, msg.value
            ));
        }
        host::ProtocolEvent::S2c(host::S2cEvent::LoginCharacterSet(msg)) => {
            host::log(&format!(
                "Character list for {} (status={}, slots={}, deleted={}, turbine={}, ToD={})",
                msg.account,
                msg.status,
                msg.num_slots,
                msg.deleted_characters.len(),
                msg.use_turbine_chat,
                msg.has_throneof_destiny
            ));
        }
        host::ProtocolEvent::S2c(host::S2cEvent::HearSpeech(msg)) => {
            host::log(&format!(
                "{} (0x{:08X}): {}",
                msg.sender_name, msg.sender_id, msg.message
            ));
        }
        host::ProtocolEvent::S2c(host::S2cEvent::TextboxChat(msg)) => {
            host::log(&format!("Server: {}", msg.message));
        }
        host::ProtocolEvent::S2c(host::S2cEvent::TurbineChat(msg)) => {
            host::log(&format!(
                "[{}] {}: {}",
                msg.chat_type, msg.sender_name, msg.message
            ));
        }
        host::ProtocolEvent::GameEvent(game) => {
            match game.event {
                host::GameEventMsg::HearDirectSpeech(msg) => {
                    host::log(&format!("{}: {}", msg.sender_name, msg.message));

                    // Respond to specific messages
                    if msg.message.contains("hello") {
                        host::send_chat("Hello there!");
                    }
                }
                host::GameEventMsg::PopUpString(msg) => {
                    host::log(&format!("Server popup: {}", msg.message));
                }
                host::GameEventMsg::TradeItemAdded(msg) => {
                    host::log(&format!(
                        "Trade item 0x{:08X} on side {}",
                        msg.item_id, msg.side
                    ));
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn handle_state_event(state_event: host::StateEvent) {
    match state_event {
        host::StateEvent::InWorld => {
            host::log("Entered world!");
        }
        host::StateEvent::CharacterSelect => {
            host::log("At character selection");
        }
        _ => {}
    }
}

fn handle_system_event(system_event: host::SystemEvent) {
    match system_event {
        host::SystemEvent::LoginSucceeded(info) => {
            host::log(&format!("Welcome back, {}!", info.character_name));
        }
        host::SystemEvent::Disconnected(info) => {
            host::log(&format!(
                "Lost connection (reconnect={}, attempt={}, delay={}s)",
                info.will_reconnect, info.reconnect_attempt, info.delay_secs
            ));
        }
        _ => {}
    }
}

gromnie::register_script!(MyScript);
```

### Subscribing to events

`subscribed_events` returns IDs from `gromnie_scripting_api::events`. `EVENT_ALL`, which
is `0`, is for all events. An ID that doesn't exist, such as `0xFFFFFFFF`, gets no
events, and is logged as a warning when the script loads.

### When a script fails

A script that panics is stopped until it's reloaded, and other scripts go on. The log
has an error with the script's name and the reason.

### Typed receive fields

Typed WIT records mirror the fields carried by their Rust events. For example,
`login-character-set-msg` includes `status`, `deleted-characters`,
`use-turbine-chat`, and `has-throneof-destiny`; speech events include
`sender-id` (and `range` for ranged speech); `ddd-interrogation-msg` includes
`supported-languages`; and `hear-direct-speech-msg` / `trade-item-added-msg`
include `secret-flags` / `side`. Scripts compiled against older WIT shapes need
to be recompiled.

`trade-failure-msg` leaves out the item's ID, since adding it would break scripts that
are already compiled.

The movement records leave out the animation data (`MovementData`) on purpose, to
keep events small.

`item-on-view-contents` and `player-containers-received` are defined, but the
client never sends them. Container contents arrive as a parsed event instead (see
below), with the `message_type` `ItemOnViewContents`.

### Parsed protocol events

Messages without a dedicated typed WIT variant are delivered as
`ProtocolEvent::Parsed`:

```rust,ignore
host::ProtocolEvent::Parsed(parsed) => {
    host::log(&format!(
        "{} (0x{:08X}): {}",
        parsed.message_type, parsed.opcode, parsed.fields_json
    ));
}
```

`fields_json` contains the complete parsed payload as JSON. For nested game
events, `game_event` carries the `object_id` and `sequence` from the
`OrderedGameEvent` wrapper. Subscribe with `EVENT_PROTOCOL_PARSED` (ID `4`) or
`EVENT_ALL`.

Fellowship, channel chat, confirmation, and `WeenieError` events also arrive this
way. In `CommunicationChannelBroadcast`, `SenderName` is who spoke and `Message`
is what they said. `SenderName` is empty for your own messages. (Before gromnie
had `SenderName`, `Message` was the sender's name.)

Messages that the client can't parse aren't delivered to scripts, only logged.

## Sending Game Actions

`host::send_game_action` sends any game action, including those without a helper
of their own. It takes a `GameActionMessage` from asheron-rs as JSON:

```rust,ignore
host::send_game_action(r#"{"CommunicationTalk": {"Message": "hello"}}"#);
```

It returns `false` if the JSON doesn't match a game action.

### Accepting a trade

`host::accept_trade()` accepts the trade as the events up to now described it. If the
other player has changed it since, the client doesn't send this and logs a warning. The
script then gets an event about the change, and can decide again. Events also count if
the script doesn't subscribe to them.
