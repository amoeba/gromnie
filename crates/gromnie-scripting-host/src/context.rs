use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc::UnboundedSender;

use super::timer::TimerId;
use asheron_rs::message::GameActionMessage;
use gromnie_client::client::{ClientLink, ClientSnapshot, PendingTradeState};
use gromnie_events::SimpleClientAction;

/// Snapshot of client state at the time of an event (deprecated - use ClientSnapshot instead)
#[derive(Debug, Clone)]
pub struct ClientStateSnapshot {
    /// Current character ID (if logged in)
    pub character_id: Option<u32>,
    /// Current character name (if logged in)
    pub character_name: Option<String>,
    /// Whether we're currently in the game world
    pub is_ingame: bool,
    /// Whether we're authenticated with the server
    pub is_authenticated: bool,
}

impl ClientStateSnapshot {
    /// Create a new empty state snapshot
    pub fn new() -> Self {
        Self {
            character_id: None,
            character_name: None,
            is_ingame: false,
            is_authenticated: false,
        }
    }
}

impl Default for ClientStateSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

/// Context provided to scripts for interacting with the client
pub struct ScriptContext {
    /// The client's state and game actions. The client itself is locked nearly all the
    /// time, so nothing here may need it.
    client: ClientLink,
    /// The trade as the events up to now described it. The client may already know of a
    /// change that scripts haven't heard of.
    trade: Option<PendingTradeState>,
    /// Channel for sending client actions
    action_tx: UnboundedSender<SimpleClientAction>,
    /// Shared timer manager
    timer_manager: Arc<super::timer::TimerManager>,
    /// Timestamp when the current event occurred
    event_time: SystemTime,
    /// Runs the timers, since a script's call may be on a thread outside of it
    runtime: tokio::runtime::Handle,
}

impl ScriptContext {
    /// Create a new script context. This has to be called in a Tokio runtime.
    pub(crate) fn new(
        client: ClientLink,
        trade: Option<PendingTradeState>,
        action_tx: UnboundedSender<SimpleClientAction>,
        timer_manager: Arc<super::timer::TimerManager>,
        event_time: SystemTime,
    ) -> Self {
        Self {
            client,
            trade,
            action_tx,
            timer_manager,
            event_time,
            runtime: tokio::runtime::Handle::current(),
        }
    }

    /// Get the client's state, which is at least as new as the current event
    pub fn client_snapshot(&self) -> ClientSnapshot {
        self.client.snapshot()
    }

    // ===== Action Methods =====

    /// Send a chat message (say to nearby players)
    pub fn send_chat(&self, message: impl Into<String>) {
        let _ = self.action_tx.send(SimpleClientAction::SendChatSay {
            message: message.into(),
        });
    }

    /// Send a direct message to a specific player
    pub fn send_tell(&self, recipient: impl Into<String>, message: impl Into<String>) {
        let _ = self.action_tx.send(SimpleClientAction::SendChatTell {
            recipient_name: recipient.into(),
            message: message.into(),
        });
    }

    // ===== Generic Game Actions ====

    /// Send a game action by JSON-serialized `GameActionMessage`.
    ///
    /// The JSON is a serde-tagged `GameActionMessage` value (e.g.
    /// `{"CommunicationTalk": {"Message": "hello"}}`), serialized exactly as
    /// asheron-rs writes it. Returns true when the action was parsed and queued.
    pub fn send_game_action(&self, action_json: &str) -> bool {
        let Some(action) = parse_game_action(action_json) else {
            return false;
        };
        self.client.send_game_action(action)
    }

    // ===== Trading =====

    pub fn open_trade(&self, partner_id: u32) {
        use asheron_rs::gameactions::TradeOpenTradeNegotiations;
        use asheron_rs::types::ObjectId;
        self.client
            .send_game_action(GameActionMessage::TradeOpenTradeNegotiations(
                TradeOpenTradeNegotiations {
                    object_id: ObjectId(partner_id),
                },
            ));
    }

    pub fn add_to_trade(&self, item_id: u32, slot: u32) {
        use asheron_rs::gameactions::TradeAddToTrade;
        use asheron_rs::types::ObjectId;
        self.client
            .send_game_action(GameActionMessage::TradeAddToTrade(TradeAddToTrade {
                object_id: ObjectId(item_id),
                slot_index: slot,
            }));
    }

    /// Accept the trade that scripts have heard of. The client doesn't send this if the
    /// trade has changed since.
    pub fn accept_trade(&self) {
        let Some(trade) = &self.trade else {
            tracing::warn!(target: "scripting", "accept_trade called but no pending trade");
            return;
        };
        self.client
            .send_game_action(GameActionMessage::TradeAcceptTrade(trade.accept()));
    }

    pub fn decline_trade(&self) {
        use asheron_rs::gameactions::TradeDeclineTrade;
        self.client
            .send_game_action(GameActionMessage::TradeDeclineTrade(TradeDeclineTrade {}));
    }

    pub fn reset_trade(&self) {
        use asheron_rs::gameactions::TradeResetTrade;
        self.client
            .send_game_action(GameActionMessage::TradeResetTrade(TradeResetTrade {}));
    }

    pub fn close_trade(&self) {
        use asheron_rs::gameactions::TradeCloseTradeNegotiations;
        self.client
            .send_game_action(GameActionMessage::TradeCloseTradeNegotiations(
                TradeCloseTradeNegotiations {},
            ));
    }

    // ===== Spell Casting =====

    pub fn cast_targeted_spell(&self, target_id: u32, spell_id: u32) {
        use asheron_rs::gameactions::MagicCastTargetedSpell;
        use asheron_rs::types::{LayeredSpellId, ObjectId, SpellId};
        self.client
            .send_game_action(GameActionMessage::MagicCastTargetedSpell(
                MagicCastTargetedSpell {
                    object_id: ObjectId(target_id),
                    spell_id: LayeredSpellId {
                        id: SpellId(spell_id as u16),
                        layer: 0,
                    },
                },
            ));
    }

    pub fn cast_untargeted_spell(&self, spell_id: u32) {
        use asheron_rs::gameactions::MagicCastUntargetedSpell;
        use asheron_rs::types::{LayeredSpellId, SpellId};
        self.client
            .send_game_action(GameActionMessage::MagicCastUntargetedSpell(
                MagicCastUntargetedSpell {
                    spell_id: LayeredSpellId {
                        id: SpellId(spell_id as u16),
                        layer: 0,
                    },
                },
            ));
    }

    /// Send a client action
    pub fn send_action(&self, action: SimpleClientAction) {
        let _ = self.action_tx.send(action);
    }

    /// Send a raw message (advanced usage) - deprecated, use send_action instead
    pub fn send_message_deprecated(&self, _message: &str) {
        // This method is no longer supported with SimpleClientAction
        // Use send_action() with the appropriate variant instead
    }

    // ===== Timer Methods =====

    /// Schedule a one-shot timer that fires after a delay
    pub fn schedule_timer(&self, delay_secs: u64, name: impl Into<String>) -> TimerId {
        let _runtime = self.runtime.enter();
        self.timer_manager
            .schedule_timer(Duration::from_secs(delay_secs), name.into())
    }

    /// Schedule a recurring timer that fires repeatedly at an interval
    pub fn schedule_recurring(&self, interval_secs: u64, name: impl Into<String>) -> TimerId {
        let _runtime = self.runtime.enter();
        self.timer_manager
            .schedule_recurring(Duration::from_secs(interval_secs), name.into())
    }

    /// Cancel a timer
    pub fn cancel_timer(&self, timer_id: TimerId) -> bool {
        self.timer_manager.cancel_timer(timer_id)
    }

    /// Check if a timer has fired (consumes the fired state)
    pub fn check_timer(&self, timer_id: TimerId) -> bool {
        self.timer_manager.check_timer(timer_id)
    }

    // ===== State Access =====

    /// Get a read-only snapshot of the client state
    /// Note: In the new architecture, scripts should maintain their own state based on events.
    /// This method returns a minimal state snapshot for backward compatibility.
    pub fn client_state(&self) -> ClientStateSnapshot {
        ClientStateSnapshot::new()
    }

    /// Get the timestamp when the current event occurred
    pub fn event_time(&self) -> SystemTime {
        self.event_time
    }
}

/// Parse a JSON-serialized `GameActionMessage`.
///
/// Returns `None` (with a warn) when the JSON does not match a known variant.
pub(crate) fn parse_game_action(action_json: &str) -> Option<GameActionMessage> {
    match serde_json::from_str::<GameActionMessage>(action_json) {
        Ok(action) => Some(action),
        Err(e) => {
            tracing::warn!(target: "scripting", "send_game_action rejected JSON: {}", e);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_game_action;

    #[test]
    fn parses_known_variant() {
        let json = r#"{"CommunicationTalk": {"Message": "hello"}}"#;
        let action = parse_game_action(json).expect("should parse");
        match action {
            asheron_rs::message::GameActionMessage::CommunicationTalk(msg) => {
                assert_eq!(msg.message, "hello");
            }
            other => panic!("expected CommunicationTalk, got {:?}", other),
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_game_action("not json").is_none());
        assert!(parse_game_action(r#"{"NoSuchVariant": {}}"#).is_none());
    }
}
