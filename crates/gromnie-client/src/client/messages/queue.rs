use std::sync::Arc;

use crate::instant::Instant;

use asheron_rs::enums::FragmentGroup;
use asheron_rs::message::C2SMessage;

/// Enum for outgoing messages to be sent in the network loop
#[derive(Debug, Clone)]
pub enum OutgoingMessageContent {
    // ACE-compatible character creation (uses custom serialization format).
    // Boxed because it is intentionally much larger than the generic C2S path.
    CharacterCreationAce(String, Box<crate::client::ace_protocol::AceCharGenResult>),
    // Any top-level C2S message, serialized uniformly by `C2SMessage::write`.
    C2S(Arc<C2SMessage>),
    // Raw fragment payload (including opcode) with an explicit fragment group.
    RawFragment { data: Vec<u8>, group: FragmentGroup },
}

/// Struct for outgoing messages that may have attributes like delay, queue, etc.
#[derive(Debug)]
pub struct OutgoingMessage {
    pub content: OutgoingMessageContent,
    pub deadline: Option<Instant>, // None means send immediately
                                   // Future attributes could include: queue, priority, etc.
}

impl OutgoingMessage {
    /// Create a new immediate message (send right away)
    pub fn new(content: OutgoingMessageContent) -> Self {
        Self {
            content,
            deadline: None,
        }
    }

    /// Add a delay to the message (in seconds from now)
    pub fn with_delay(mut self, delay_seconds: u64) -> Self {
        self.deadline = Some(Instant::now() + std::time::Duration::from_secs(delay_seconds));
        self
    }

    /// Add a delay to the message (in milliseconds from now)
    pub fn with_delay_ms(mut self, delay_ms: u64) -> Self {
        self.deadline = Some(Instant::now() + std::time::Duration::from_millis(delay_ms));
        self
    }

    /// Check if this message is ready to be sent
    pub fn is_ready(&self) -> bool {
        match self.deadline {
            None => true,                                 // No deadline, send immediately
            Some(deadline) => Instant::now() >= deadline, // Deadline passed, send now
        }
    }
}
