//! Movement game actions, and telling clients who moved and how.

use asheron_rs::enums::{Command, MovementOption, StanceMode};
use asheron_rs::messages::s2c::{MovementSetObjectMovement, MovementVectorUpdate};
use asheron_rs::types::{
    InterpretedMotionState, MovementData, MovementDataType0, ObjectId, PackedMotionCommand, Vector3,
};

use super::Connection;
use super::world_entry::{push_u16, write_u32s};
use crate::emotes::{BY_PLAYER, clap_command, log_out_command};
use crate::movement::{
    Correction, Forward, INSTANCE_SEQUENCE, Jump, Motion, Position, Report, Sequences, Sidestep,
    Snapshot,
};
use crate::protocol::{
    self, GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION, GAME_ACTION_MOVEMENT_JUMP,
    GAME_ACTION_MOVEMENT_MOVE_TO_STATE, OPCODE_MOVEMENT_POSITION_EVENT,
    OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, OPCODE_MOVEMENT_VECTOR_UPDATE,
};
use crate::world::{Avatar, Changes};

/// Factors for walking backwards and sideways, from ACE and the client.
const BACKWARDS_SPEED: f32 = 0.65;
const SIDESTEP_SPEED: f32 = 3.12 / 1.25 * 0.5;
const MAX_SIDESTEP_SPEED: f32 = 3.0;

fn write_f32s(out: &mut Vec<u8>, values: &[f32]) {
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// A landcell, a place in it and a rotation.
pub(super) fn write_position(out: &mut Vec<u8>, position: &Position) {
    let [w, z] = position.heading;
    write_u32s(out, &[position.cell]);
    write_f32s(out, &position.origin);
    write_f32s(out, &[w, 0.0, 0.0, z]);
}

/// The payload of Movement_PositionEvent. PositionFlags' orientation bits are
/// inverted (`OrientationHasNoW/X/Y/Z`), so all of them clear means that W, X,
/// Y and Z are there.
///
/// It's always grounded, even for someone who says that they're in the air for
/// longer than any jump. The retail server sent a velocity with positions in
/// the air, but there's none to send here, and nobody should be able to hide
/// where they are.
fn encode_position(id: u32, position: &Position, sequences: &Sequences) -> Vec<u8> {
    let mut out = Vec::new();
    write_u32s(&mut out, &[id, 0x04]); // PositionFlags::IsGrounded
    write_position(&mut out, position);
    push_u16(&mut out, INSTANCE_SEQUENCE);
    push_u16(&mut out, sequences.position);
    push_u16(&mut out, sequences.teleport);
    push_u16(&mut out, sequences.force_position);
    out
}

/// Clients don't know how fast others run, so the speeds have to include it.
fn encode_motion(
    id: u32,
    motion: &Motion,
    gestures: Vec<PackedMotionCommand>,
    movement: u16,
    state: &Snapshot,
) -> Vec<u8> {
    let rate = if motion.runs { state.run_rate } else { 1.0 };
    let sideways = (SIDESTEP_SPEED * rate).min(MAX_SIDESTEP_SPEED);
    let forward = motion.forward.map(|forward| match forward {
        Forward::Walk => (Command::WalkForward, 1.0),
        Forward::Run => (Command::RunForward, rate),
        Forward::Back => (Command::WalkForward, -BACKWARDS_SPEED * rate),
        Forward::Pose(pose) => (pose.command(), 1.0),
    });
    let sidestep = motion.sidestep.map(|sidestep| match sidestep {
        Sidestep::Left => (Command::SideStepRight, -sideways),
        Sidestep::Right => (Command::SideStepRight, sideways),
    });
    let turn = motion.turn.map(|speed| (Command::TurnRight, speed));
    let mut flags = (gestures.len() as u32) << 7;
    let is_players_doing = gestures
        .iter()
        .all(|it| it.packed_sequence & BY_PLAYER != 0);
    // Each has a flag for its command, and the next one for its speed.
    for (flag, part) in [(0x2, &forward), (0x8, &sidestep), (0x20, &turn)] {
        if part.is_some() {
            flags |= flag | flag << 1;
        }
    }
    let (forward_command, forward_speed) = forward.unzip();
    let (sidestep_command, sidestep_speed) = sidestep.unzip();
    let (turn_command, turn_speed) = turn.unzip();
    protocol::encode_message(&MovementSetObjectMovement {
        object_id: ObjectId(id),
        object_instance_sequence: INSTANCE_SEQUENCE,
        movement_data: MovementData::Type0(MovementDataType0 {
            object_movement_sequence: movement,
            object_server_control_sequence: state.sequences.server_control,
            autonomous: is_players_doing.into(),
            option_flags: match motion.charging_jump {
                true => MovementOption::StandingLongJump,
                false => MovementOption::None,
            },
            stance: StanceMode::NonCombat, // There's no other stance.
            state: InterpretedMotionState {
                flags,
                current_style: None,
                forward_command,
                sidestep_command,
                turn_command,
                forward_speed,
                sidestep_speed,
                turn_speed,
                commands: gestures,
            },
            sticky_object: None,
        }),
    })
}

fn encode_jump(id: u32, jump: &Jump, sequences: &Sequences) -> Vec<u8> {
    let [x, y, z] = jump.velocity;
    protocol::encode_message(&MovementVectorUpdate {
        object_id: ObjectId(id),
        velocity: Vector3 { x, y, z },
        omega: Vector3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        object_instance_sequence: INSTANCE_SEQUENCE,
        object_vector_sequence: sequences.vector,
    })
}

impl Connection {
    /// Handle what the client says that its character does. Returns what the
    /// client is told.
    pub(super) async fn handle_movement(
        &mut self,
        opcode: u32,
        sequence: u32,
        data: &[u8],
    ) -> Vec<Vec<u8>> {
        let report = match opcode {
            GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION => Report::parse_position(sequence, data),
            GAME_ACTION_MOVEMENT_MOVE_TO_STATE => Report::parse_motion(sequence, data),
            GAME_ACTION_MOVEMENT_JUMP => Report::parse_jump(sequence, data),
            _ => None,
        };
        let Some(report) = report else {
            self.log(&format!(
                "INVALID_MOVEMENT opcode=0x{opcode:04x} size={}",
                data.len()
            ));
            return Vec::new();
        };
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let Some(followed) = presence.and_then(|presence| presence.follow(now, &report)) else {
            return self.drain_mailbox();
        };
        let mut outputs = Vec::new();
        if let Some(correction) = followed.correction {
            let (id, name) = self.actor_identity();
            let kind = match correction {
                Correction::Unneeded(_) => None,
                Correction::PullBack(_) => Some("pulled back"),
                Correction::Teleport { .. } => Some("teleported again"),
            };
            if let Some(kind) = kind {
                self.log(&format!("MOVEMENT_CORRECTED {name} ({id}): {kind}"));
            }
            outputs.extend(self.build_correction(correction));
        }
        if let Some(passage) = followed.passage {
            outputs.extend(self.build_passage(passage));
        }
        self.load_rooms().await;
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// Take the character to the town where it started. Returns what the client is
    /// told.
    pub(super) async fn handle_recall(&mut self, name: &str) -> Vec<Vec<u8>> {
        let (id, actor_name) = self.actor_identity();
        self.log(&format!("Teleporting {actor_name} ({id}) via {name}"));
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let correction = presence.and_then(|presence| presence.recall(now));
        let mut outputs = Vec::new();
        if let Some(correction) = correction {
            outputs.extend(self.build_correction(correction));
        }
        self.load_rooms().await;
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// Have the world know which rooms can be seen from the one that the character
    /// is in, if it is. Until that works, players see what's near. Do this whenever
    /// the character moved, before `drain_mailbox`.
    pub(super) async fn load_rooms(&self) {
        let Some(presence) = &self.presence else {
            return;
        };
        let now = (self.now_fn)();
        if let Err((block, err)) = presence.load_rooms(&*self.store, now).await {
            self.log(&format!("STORE_ERROR rooms(0x{block:04X}): {err}"));
        }
    }

    /// Tell the client where the server has its own character.
    pub(super) fn build_correction(&mut self, correction: Correction) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        match correction {
            Correction::Unneeded(state) | Correction::PullBack(state) => {
                self.build_position(id, &state)
            }
            Correction::Teleport { state, visibility } => {
                let mut outputs = self.build_effects_player_teleport(state.sequences.teleport);
                // The client shows an effect while it's hidden, and waits for
                // the end of that.
                outputs.extend(self.build_visibility(id, visibility));
                outputs.extend(self.build_position(id, &state));
                outputs
            }
        }
    }

    pub(super) fn build_position(&mut self, id: u32, state: &Snapshot) -> Vec<Vec<u8>> {
        let payload = encode_position(id, &state.position, &state.sequences);
        self.build_object_message(OPCODE_MOVEMENT_POSITION_EVENT, &payload)
    }

    /// The same for an item.
    pub(super) fn build_item_spot(&mut self, id: u32, spot: &Position) -> Vec<Vec<u8>> {
        let sequences = Sequences {
            position: self.next_item_spot(id),
            ..Sequences::default()
        };
        let payload = encode_position(id, spot, &sequences);
        self.build_object_message(OPCODE_MOVEMENT_POSITION_EVENT, &payload)
    }

    fn build_motion(
        &mut self,
        id: u32,
        motion: &Motion,
        gestures: Vec<PackedMotionCommand>,
        movement: u16,
        state: &Snapshot,
    ) -> Vec<Vec<u8>> {
        let payload = encode_motion(id, motion, gestures, movement, state);
        self.build_object_message(OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, &payload)
    }

    /// Show the client that its own character logs off.
    pub(super) fn build_own_log_out(&mut self, id: u32, state: &Snapshot) -> Vec<Vec<u8>> {
        let number = self.next_own_motion();
        let log_out = vec![log_out_command(number)];
        self.build_motion(id, &Motion::default(), log_out, number, state)
    }

    /// Clap while crafting. Returns what the client is told. Whatever else the
    /// character does goes on.
    pub(super) fn clap(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let state = self.presence.as_ref().and_then(|it| it.clap(now));
        let Some(state) = state else {
            return Vec::new();
        };
        let (id, _) = self.actor_identity();
        let number = self.next_own_motion();
        let clap = vec![clap_command(number)];
        self.build_motion(id, &state.motion, clap, number, &state)
    }

    /// The client only hears how its own character moves if that's the server's
    /// doing, so those have numbers of their own.
    fn next_own_motion(&mut self) -> u16 {
        self.flow.own_motions = self.flow.own_motions.wrapping_add(1);
        self.flow.own_motions
    }

    /// Show the client a character that it doesn't know yet.
    pub(super) fn build_appearance(
        &mut self,
        avatar: &Avatar,
        mut state: Snapshot,
    ) -> Vec<Vec<u8>> {
        let id = avatar.id;
        let changes = Changes::on_arrival(&state);
        let jump = state.jump.filter(|_| changes.jump);
        let first = jump.map_or(state.sequences.movement, |jump| jump.movement_sequence);
        // The client only accepts these if they're newer than the character.
        if changes.jump {
            state.sequences.vector = state.sequences.vector.wrapping_sub(1);
        }
        if changes.jump || changes.motion {
            state.sequences.movement = first.wrapping_sub(1);
        }
        let mut outputs = self.build_player_create_object(avatar, &state);
        outputs.extend(self.build_changes(id, changes));
        outputs
    }

    /// Tell the client how a character that it knows moved.
    pub(super) fn build_changes(&mut self, id: u32, changes: Changes) -> Vec<Vec<u8>> {
        let Changes {
            state,
            visibility,
            position,
            jump,
            motion,
            gestures: [before, gestures],
        } = changes;
        let mut outputs = Vec::new();
        let jump = state.jump.filter(|_| jump);
        if let Some(visibility) = visibility {
            outputs.extend(self.build_visibility(id, visibility));
        }
        if position {
            // The client works out the rest of the jump from its start.
            let from = jump.map_or(state.position, |jump| jump.takeoff);
            let state = Snapshot {
                position: from,
                ..state
            };
            outputs.extend(self.build_position(id, &state));
        }
        if let Some(jump) = jump {
            // According to ACE, a jump out of a run looks wrong unless the
            // character stops first.
            let still = Motion::default();
            let movement = jump.movement_sequence;
            outputs.extend(self.build_motion(id, &still, before, movement, &state));
            let payload = encode_jump(id, &jump, &state.sequences);
            outputs.extend(self.build_object_message(OPCODE_MOVEMENT_VECTOR_UPDATE, &payload));
        }
        if motion {
            let movement = state.sequences.movement;
            outputs.extend(self.build_motion(id, &state.motion, gestures, movement, &state));
        }
        outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motions_look_like_those_of_the_retail_server() {
        // From a capture, except for the object's ID and the speeds: running
        // while turning left, and standing still
        let motion = Motion {
            forward: Some(Forward::Run),
            turn: Some(-1.5),
            runs: true,
            ..Motion::default()
        };
        let state = Snapshot {
            run_rate: 1.5,
            sequences: Sequences {
                server_control: 2,
                ..Sequences::default()
            },
            ..Snapshot::at(Position::HOLTBURG)
        };
        let mut expected = vec![7, 0, 0, 0, 1, 0, 6, 0, 2, 0, 1, 0, 0, 0, 0x3D, 0];
        let still = [&expected[..], &[0; 4]].concat();
        expected.extend([
            0x66, 0, 0, 0, 7, 0, 0x0D, 0, 0, 0, 0xC0, 0x3F, 0, 0, 0xC0, 0xBF,
        ]);
        assert_eq!(encode_motion(7, &motion, Vec::new(), 6, &state), expected);
        assert_eq!(
            encode_motion(7, &Motion::default(), Vec::new(), 6, &state),
            still
        );
    }
}
