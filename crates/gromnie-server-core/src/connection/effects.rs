//! The effects that players see and hear when someone enters the world, recalls
//! or raises something. Those of fights are in `combat`. Clients can't choose any:
//! there are only these, and only the server decides when to show them.
//!
//! Logging off has none of these. It's an animation: see `Body::log_out`.

use asheron_rs::enums::{PhysicsState, Sound};
use asheron_rs::messages::s2c::{EffectsPlayScriptType, EffectsSoundEvent, ItemSetState};
use asheron_rs::types::ObjectId;

use super::Connection;
use crate::movement::{INSTANCE_SEQUENCE, Visibility};
use crate::protocol::{
    OPCODE_EFFECTS_PLAY_SCRIPT_TYPE, OPCODE_EFFECTS_SOUND_EVENT, OPCODE_ITEM_SET_STATE,
    encode_message,
};

/// Fireworks, for what can't get any higher. It's PlayScript.WeddingBliss in
/// ACE (ACE.Entity/Enum/PlayScript.cs), and what the retail captures have.
/// asheron-rs has no names for these.
const WEDDING_BLISS: i32 = 0x8D;

/// The state of a player's character. Retail used these. Clients show an effect when
/// someone is hidden, and when that ends.
pub(super) fn physics_state(hidden: bool, frozen: bool) -> PhysicsState {
    let mut state = PhysicsState::GRAVITY | PhysicsState::EDGE_SLIDE;
    state.set(PhysicsState::FROZEN, frozen);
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
        shown.map_or_else(Vec::new, |shown| self.build_visibility(id, shown))
    }

    pub(super) fn build_visibility(&mut self, id: u32, visibility: Visibility) -> Vec<Vec<u8>> {
        let payload = encode_message(&ItemSetState {
            object_id: ObjectId(id),
            new_state: physics_state(visibility.hidden, visibility.frozen),
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: visibility.number,
        });
        self.build_object_message(OPCODE_ITEM_SET_STATE, &payload)
    }

    /// The sound for a player who raised something. Others don't hear it.
    pub(super) fn build_raise_sound(&mut self) -> Vec<Vec<u8>> {
        self.build_sound(Sound::RaiseTrait)
    }

    /// A sound from the player's character that only the player hears.
    pub(super) fn build_sound(&mut self, sound_type: Sound) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        self.build_sound_of(id, sound_type, 1.0)
    }

    /// A sound from the player's character that everyone near hears. If it just died, that's
    /// those who are where it did.
    pub(super) fn sound(&mut self, sound: Sound) -> Vec<Vec<u8>> {
        if let Some(presence) = &self.presence {
            presence.sound(sound.clone(), self.flow.died_at);
        }
        self.build_sound(sound)
    }

    pub(super) fn build_sound_of(
        &mut self,
        id: u32,
        sound_type: Sound,
        volume: f32,
    ) -> Vec<Vec<u8>> {
        let payload = encode_message(&EffectsSoundEvent {
            object_id: ObjectId(id),
            sound_type,
            volume,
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
        self.build_script(id, WEDDING_BLISS, 1.0)
    }

    /// An effect on something, by its number in ACE's `PlayScript`.
    pub(super) fn build_script(&mut self, id: u32, script_type: i32, speed: f32) -> Vec<Vec<u8>> {
        let payload = encode_message(&EffectsPlayScriptType {
            object_id: ObjectId(id),
            script_type,
            speed,
        });
        self.build_object_message(OPCODE_EFFECTS_PLAY_SCRIPT_TYPE, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_those_of_the_retail_server() {
        assert_eq!(physics_state(true, false).bits(), 0x0040_4410);
        assert_eq!(physics_state(false, false).bits(), 0x0040_0408);
        assert_eq!(physics_state(false, true).bits(), 0x0140_0408);
    }
}
