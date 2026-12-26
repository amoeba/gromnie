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
