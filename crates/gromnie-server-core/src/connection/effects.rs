//! The effects that players see and hear when someone enters the world, recalls
//! or raises something. Clients can't choose any: there are only these, and
//! only the server decides when to show them.
//!
//! Logging off has none of these. In retail, that was an animation.

use asheron_rs::enums::{PhysicsState, Sound};
use asheron_rs::messages::s2c::{EffectsPlayScriptType, EffectsSoundEvent, ItemSetState};
use asheron_rs::types::ObjectId;

use super::Connection;
use crate::movement::{INSTANCE_SEQUENCE, Snapshot};
use crate::protocol::{
    OPCODE_EFFECTS_PLAY_SCRIPT_TYPE, OPCODE_EFFECTS_SOUND_EVENT, OPCODE_ITEM_SET_STATE,
    encode_message,
};

/// Fireworks, for what can't get any higher. It's PlayScript.WeddingBliss in
/// ACE (ACE.Entity/Enum/PlayScript.cs), and what the retail captures have.
/// asheron-rs has no names for these.
const WEDDING_BLISS: i32 = 0x8D;

/// The state of a player's character. Retail used these two. Clients show an
/// effect when it changes from one to the other.
pub(super) fn physics_state(hidden: bool) -> PhysicsState {
    let state = PhysicsState::GRAVITY | PhysicsState::EDGE_SLIDE;
    if hidden {
        state | PhysicsState::HIDDEN | PhysicsState::IGNORE_COLLISION
    } else {
        state | PhysicsState::REPORT_COLLISION
    }
}

impl Connection {
    /// The client has loaded the place where its character is, so everyone can
    /// see the character. Returns what the client is told.
    pub(super) fn handle_loaded(&mut self) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let now = (self.now_fn)();
        let shown = self.presence.as_ref().and_then(|p| p.finish_loading(now));
        shown.map_or_else(Vec::new, |state| self.build_visibility(id, &state, false))
    }

    pub(super) fn build_visibility(
        &mut self,
        id: u32,
        state: &Snapshot,
        hidden: bool,
    ) -> Vec<Vec<u8>> {
        let payload = encode_message(&ItemSetState {
            object_id: ObjectId(id),
            new_state: physics_state(hidden),
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: state.sequences.state,
        });
        self.build_object_message(OPCODE_ITEM_SET_STATE, &payload)
    }

    /// The sound for a player who raised something. Others don't hear it.
    pub(super) fn build_raise_sound(&mut self) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = encode_message(&EffectsSoundEvent {
            object_id: ObjectId(id),
            sound_type: Sound::RaiseTrait,
            volume: 1.0,
        });
        self.build_object_message(OPCODE_EFFECTS_SOUND_EVENT, &payload)
    }

    /// Show fireworks around the player's character to everyone near. Returns
    /// what the client is told.
    pub(super) fn celebrate(&mut self) -> Vec<Vec<u8>> {
        if let Some(presence) = &self.presence {
            presence.celebrate();
        }
        let (id, _) = self.actor_identity();
        self.build_fireworks(id)
    }

    pub(super) fn build_fireworks(&mut self, id: u32) -> Vec<Vec<u8>> {
        let payload = encode_message(&EffectsPlayScriptType {
            object_id: ObjectId(id),
            script_type: WEDDING_BLISS,
            speed: 1.0,
        });
        self.build_object_message(OPCODE_EFFECTS_PLAY_SCRIPT_TYPE, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_those_of_the_retail_server() {
        assert_eq!(physics_state(true).bits(), 0x0040_4410);
        assert_eq!(physics_state(false).bits(), 0x0040_0408);
    }
}
