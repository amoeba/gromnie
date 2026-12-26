// Test script that exercises all major scripting functionality
// This will be compiled to WASM for testing the scripting host

use gromnie::host_interface::ProtocolEvent;
use gromnie::ScriptEvent;
use gromnie_scripting_api as gromnie;

/// Helper function to handle protocol events with detailed pattern matching
/// This demonstrates how scripts can access strongly-typed protocol events
fn handle_protocol_event(protocol_event: ProtocolEvent) {
    use gromnie::host::*;

    match protocol_event {
        // Top-level S2C messages
        ProtocolEvent::S2c(s2c_event) => match s2c_event {
            S2cEvent::LoginCreatePlayer(msg) => {
                gromnie::log(&format!(
                    "[Protocol] LoginCreatePlayer - Character ID: 0x{:08X}",
                    msg.character_id
                ));
            }
            S2cEvent::LoginCharacterSet(msg) => {
                gromnie::log(&format!(
                    "[Protocol] LoginCharacterSet - status={}, Account: {}, {} characters, {} deleted, {} slots, turbine={}, ToD={}",
                    msg.status,
                    msg.account,
                    msg.characters.len(),
                    msg.deleted_characters.len(),
                    msg.num_slots,
                    msg.use_turbine_chat,
                    msg.has_throneof_destiny
                ));
                for character in msg.characters {
                    gromnie::log(&format!(
                        "  - {} (ID: 0x{:08X})",
                        character.name, character.character_id
                    ));
                }
                for character in msg.deleted_characters {
                    gromnie::log(&format!(
                        "  - pending delete: {} (ID: 0x{:08X}, {}s)",
                        character.name, character.character_id, character.seconds_greyed_out
                    ));
                }
            }
            S2cEvent::ItemCreateObject(msg) => {
                let obj_desc = msg.obj_desc.as_ref();
                let physics_desc = msg.physics_desc.as_ref();
                let weenie_desc = msg.weenie_desc.as_ref();
                gromnie::log(&format!(
                    "[Protocol] ItemCreateObject - {} (ID: 0x{:08X}, type={}, container={:?}, burden={}, value={}, items={:?}, container_cap={:?}, obj_desc={}, physics_state={}, instance_seq={}, weenie_header={})",
                    msg.name,
                    msg.object_id,
                    msg.item_type,
                    msg.container_id,
                    msg.burden,
                    msg.value,
                    msg.items_capacity,
                    msg.container_capacity,
                    obj_desc.map(|_| "present").unwrap_or("absent"),
                    physics_desc.map(|p| p.state.as_str()).unwrap_or("absent"),
                    physics_desc.map(|p| p.object_instance_sequence).unwrap_or(0),
                    weenie_desc.map(|w| w.header).unwrap_or(0)
                ));
            }
            S2cEvent::CharacterError(err) => {
                gromnie::log(&format!(
                    "[Protocol] CharacterError - Code: 0x{:04X}, Message: {}",
                    err.error_code, err.error_message
                ));
            }
            S2cEvent::HearSpeech(msg) => {
                gromnie::log(&format!(
                    "[Protocol] HearSpeech - {} (0x{:08X}) says: \"{}\" (type: 0x{:02X})",
                    msg.sender_name, msg.sender_id, msg.message, msg.message_type
                ));
            }
            S2cEvent::HearRangedSpeech(msg) => {
                gromnie::log(&format!(
                    "[Protocol] HearRangedSpeech - {} (0x{:08X}) says: \"{}\" (range: {:.2}, type: 0x{:02X})",
                    msg.sender_name, msg.sender_id, msg.message, msg.range, msg.message_type
                ));
            }
            S2cEvent::TextboxChat(msg) => {
                gromnie::log(&format!(
                    "[Protocol] TextboxChat - {} (type: 0x{:02X})",
                    msg.message, msg.message_type
                ));
                run_command(&msg.message);
            }
            S2cEvent::TurbineChat(msg) => {
                gromnie::log(&format!(
                    "[Protocol] TurbineChat - room=0x{:02X}, speaker=0x{:08X}, {} says: \"{}\" (channel={})",
                    msg.room_id, msg.speaker_id, msg.sender_name, msg.message, msg.chat_type
                ));
            }
            S2cEvent::HearEmote(msg) => {
                gromnie::log(&format!(
                    "[Protocol] HearEmote - {} {}",
                    msg.sender_name, msg.message
                ));
            }
            S2cEvent::HearSoulEmote(msg) => {
                gromnie::log(&format!(
                    "[Protocol] HearSoulEmote - {} {}",
                    msg.sender_name, msg.message
                ));
            }
            S2cEvent::DddInterrogation(msg) => {
                gromnie::log(&format!(
                    "[Protocol] DDDInterrogation - Language: {}, Region: {}, Product: {}, Supported: {:?}",
                    msg.language, msg.region, msg.product, msg.supported_languages
                ));
            }
            S2cEvent::ChargenVerificationResponse => {
                gromnie::log(
                    "[Protocol] CharGenVerificationResponse - Character creation verified",
                );
            }
            S2cEvent::MovementPosition(msg) => {
                gromnie::log(&format!(
                    "[Protocol] MovementPosition - obj=0x{:08X} cell=0x{:08X} ({:.2}, {:.2}, {:.2})",
                    msg.object_id, msg.position.landcell,
                    msg.position.x, msg.position.y, msg.position.z
                ));
            }
            S2cEvent::MovementPositionAndMovement(msg) => {
                gromnie::log(&format!(
                    "[Protocol] MovementPositionAndMovement - obj=0x{:08X} cell=0x{:08X} ({:.2}, {:.2}, {:.2})",
                    msg.object_id, msg.position.landcell,
                    msg.position.x, msg.position.y, msg.position.z
                ));
            }
            S2cEvent::MovementSetObjectMovement(msg) => {
                gromnie::log(&format!(
                    "[Protocol] MovementSetObjectMovement - obj=0x{:08X} seq={}",
                    msg.object_id, msg.object_instance_sequence
                ));
            }
            S2cEvent::EffectsPlayerTeleport(msg) => {
                gromnie::log(&format!(
                    "[Protocol] EffectsPlayerTeleport - seq={}",
                    msg.object_teleport_sequence
                ));
            }
            // Events with no fixture handling yet — the match is kept exhaustive.
            _ => {}
        },
        // Parsed messages without a typed WIT variant
        ProtocolEvent::Parsed(parsed) => {
            gromnie::log(&format!(
                "[Protocol] Parsed {} (0x{:08X}) seq={}: {}",
                parsed.message_type, parsed.opcode, parsed.sequence, parsed.fields_json
            ));
            if let Some(game_event) = parsed.game_event {
                gromnie::log(&format!(
                    "  -> OrderedGameEvent obj=0x{:08X} seq={}",
                    game_event.object_id, game_event.sequence
                ));
            }
        }
        // Nested game events with metadata
        ProtocolEvent::GameEvent(game_event) => {
            gromnie::log(&format!(
                "[Protocol] GameEvent - Object: 0x{:08X}, Sequence: {}",
                game_event.object_id, game_event.sequence
            ));
            match game_event.event {
                GameEventMsg::HearDirectSpeech(msg) => {
                    gromnie::log(&format!(
                        "  -> HearDirectSpeech: {} (0x{:08X}) tells you: \"{}\" (type: 0x{:02X}, secret=0x{:02X})",
                        msg.sender_name, msg.sender_id, msg.message, msg.message_type, msg.secret_flags
                    ));
                }
                GameEventMsg::TransientString(msg) => {
                    gromnie::log(&format!("  -> TransientString: {}", msg.message));
                }
                GameEventMsg::PopUpString(msg) => {
                    gromnie::log(&format!("  -> PopUpString: {}", msg.message));
                }
                GameEventMsg::TradeItemAdded(msg) => {
                    gromnie::log(&format!(
                        "  -> TradeItemAdded: item=0x{:08X}, side={}",
                        msg.item_id, msg.side
                    ));
                }
                _ => {}
            }
        }
    }
}

/// Call the host from the event handler, when a test asks for it in a chat message.
fn run_command(command: &str) {
    match command {
        "tell state" => {
            let state = gromnie::get_client_state();
            gromnie::log(&format!(
                "State: {:?}, {:?}",
                state.session.state, state.scene
            ));
        }
        "accept trade" => gromnie::accept_trade(),
        "schedule timer" => {
            gromnie::schedule_timer(1, "test");
        }
        "print" => println!("asked to print"),
        "panic" => panic!("asked to panic"),
        _ => {}
    }
}

#[derive(Default)]
pub struct TestScript;

impl gromnie::Script for TestScript {
    fn new() -> Self {
        Self
    }

    fn id(&self) -> &str {
        "test_script"
    }

    fn name(&self) -> &str {
        "Test Script"
    }

    fn description(&self) -> &str {
        "Comprehensive test script for scripting system"
    }

    fn on_load(&mut self) {
        gromnie::log("Test script loaded successfully");
        gromnie::send_chat("Hello from test script!");
    }

    fn on_unload(&mut self) {
        gromnie::log("Test script unloaded successfully");
    }

    fn subscribed_events(&self) -> Vec<u32> {
        // Subscribe to all event types for testing
        vec![gromnie::events::EVENT_ALL]
    }

    fn on_event(&mut self, event: ScriptEvent) {
        use gromnie::ScriptEvent::*;
        use gromnie::SystemEvent::*;

        match event {
            Protocol(protocol_event) => {
                // Demonstrate full protocol event handling
                handle_protocol_event(protocol_event);
            }
            State(state_event) => {
                let msg = format!("State event: {:?}", state_event);
                gromnie::log(&msg);
            }
            System(system_event) => match system_event {
                AuthenticationSucceeded => {
                    gromnie::log("System: AuthenticationSucceeded");
                }
                LoginSucceeded(login_info) => {
                    let msg = format!(
                        "System: LoginSucceeded - {} (ID: {})",
                        login_info.character_name, login_info.character_id
                    );
                    gromnie::log(&msg);
                }
                ConnectingProgress(progress) => {
                    gromnie::log(&format!(
                        "System: ConnectingProgress - {:.0}%",
                        progress * 100.0
                    ));
                }
                UpdatingProgress(progress) => {
                    gromnie::log(&format!(
                        "System: UpdatingProgress - {:.0}%",
                        progress * 100.0
                    ));
                }
                Disconnected(info) => {
                    gromnie::log(&format!(
                        "System: Disconnected - reconnect={}, attempt={}, delay={}s",
                        info.will_reconnect, info.reconnect_attempt, info.delay_secs
                    ));
                }
                Reconnecting(info) => {
                    gromnie::log(&format!(
                        "System: Reconnecting - attempt={}, delay={}s",
                        info.attempt, info.delay_secs
                    ));
                }
                _ => {
                    let msg = format!("System event: {:?}", system_event);
                    gromnie::log(&msg);
                }
            },
        }
    }

    fn on_tick(&mut self, delta_millis: u64) {
        // Test periodic functionality
        let msg = format!("Tick: {}ms", delta_millis);
        gromnie::log(&msg);

        // Test client state access
        let state = gromnie::get_client_state();
        let msg = format!(
            "Client state: session={:?}, scene={:?}",
            state.session.state, state.scene
        );
        gromnie::log(&msg);
    }
}

gromnie::register_script!(TestScript);
