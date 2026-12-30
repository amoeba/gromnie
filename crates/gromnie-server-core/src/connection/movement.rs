//! Movement game actions, and telling clients who moved and how.

use asheron_rs::enums::{Command, MovementOption, StanceMode};
use asheron_rs::messages::s2c::{MovementSetObjectMovement, MovementVectorUpdate};
use asheron_rs::types::{
    InterpretedMotionState, LandcellId, MoveToMovementParameters, MovementData, MovementDataType0,
    MovementDataType6, MovementDataType7, MovementDataType8, MovementDataType9, ObjectId, Origin,
    PackedMotionCommand, TurnToMovementParameters, Vector3,
};

use super::Connection;
use super::world_entry::{push_u16, write_u32s};
use crate::bows::Launcher;
use crate::emotes::{
    BY_PLAYER, attune_command, clap_command, heal_other_command, heal_self_command, log_out_command,
};
use crate::movement::{
    CHARGING_RANGE, Correction, Forward, INSTANCE_SEQUENCE, Jump, Motion, Position, Report,
    Sequences, Sidestep, Snapshot, Stance,
};
use crate::portals;
use crate::protocol::{
    self, GAME_ACTION_MOVEMENT_AUTONOMOUS_POSITION, GAME_ACTION_MOVEMENT_JUMP,
    GAME_ACTION_MOVEMENT_MOVE_TO_STATE, OPCODE_MOVEMENT_POSITION_EVENT,
    OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, OPCODE_MOVEMENT_VECTOR_UPDATE,
};
use crate::world::chases::{Course, STROLL_SPACE, STROLL_SPEED, WALKING_RANGE};
use crate::world::errands::{HEALING_RADIUS, ITEM_RADIUS, Manner};
use crate::world::fights::Strike;
use crate::world::{Avatar, Changes};

/// Factors for walking backwards and sideways, from ACE and the client.
const BACKWARDS_SPEED: f32 = 0.65;
const SIDESTEP_SPEED: f32 = 3.12 / 1.25 * 0.5;
const MAX_SIDESTEP_SPEED: f32 = 3.0;
/// How fast players turn to what they hit. It's what retail sent.
const SWING_TURN_SPEED: f32 = 2.25;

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
fn describe_motion(
    motion: &Motion,
    gestures: Vec<PackedMotionCommand>,
    movement: u16,
    state: &Snapshot,
) -> MovementDataType0 {
    let rate = if motion.runs { state.run_rate } else { 1.0 };
    let sideways = (SIDESTEP_SPEED * rate).min(MAX_SIDESTEP_SPEED);
    let forward = motion.forward.map(|forward| match forward {
        Forward::Walk => (Command::WalkForward, 1.0),
        Forward::Run => (Command::RunForward, rate),
        Forward::Back => (Command::WalkForward, -BACKWARDS_SPEED * rate),
        Forward::Pose(pose) => (pose.command(), pose.speed()),
        Forward::Aim(aim) => (aim.command(), 1.0),
        Forward::Reload(speed) => (Command::Reload, speed),
        // Mud Golems did it this fast in the captures, and ACE has all monsters do that
        // (`PreCastSpeed` in `Monster_Magic.cs`).
        Forward::Cast => (Command::CastSpell, 2.0),
        Forward::Dead => (Command::Dead, 1.0),
    });
    let sidestep = motion.sidestep.map(|sidestep| match sidestep {
        Sidestep::Left => (Command::SideStepRight, -sideways),
        Sidestep::Right => (Command::SideStepRight, sideways),
    });
    let turn = motion.turn.map(|speed| (Command::TurnRight, speed));
    let stance = stance_mode(motion.stance);
    let style = motion.stance.fights().then(|| stance.clone());
    let mut flags = (gestures.len() as u32) << 7 | u32::from(motion.stance.fights());
    let is_players_doing = !state.frozen
        && gestures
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
    MovementDataType0 {
        object_movement_sequence: movement,
        object_server_control_sequence: state.sequences.server_control,
        autonomous: is_players_doing.into(),
        option_flags: match motion.charging_jump {
            true => MovementOption::StandingLongJump,
            false => MovementOption::None,
        },
        stance,
        state: InterpretedMotionState {
            flags,
            current_style: style,
            forward_command,
            sidestep_command,
            turn_command,
            forward_speed,
            sidestep_speed,
            turn_speed,
            commands: gestures,
        },
        sticky_object: None,
    }
}

fn stance_mode(stance: Stance) -> StanceMode {
    match stance {
        Stance::Peace => StanceMode::NonCombat,
        Stance::BareHands => StanceMode::HandCombat,
        Stance::OneHanded => StanceMode::SwordCombat,
        Stance::OneHandedAndShield => StanceMode::SwordShieldCombat,
        Stance::TwoHanded => StanceMode::TwoHandedSwordCombat,
        Stance::TwoWeapons => StanceMode::DualWieldCombat,
        Stance::Magic => StanceMode::Magic,
        Stance::Missiles(Launcher::Bow) => StanceMode::BowCombat,
        Stance::Missiles(Launcher::Crossbow) => StanceMode::CrossbowCombat,
        Stance::Missiles(Launcher::Atlatl) => StanceMode::AtlatlCombat,
        Stance::Missiles(Launcher::Thrown) => StanceMode::ThrownWeaponCombat,
        Stance::ThrownAndShield => StanceMode::ThrownShieldCombat,
    }
}

fn encode_movement(id: u32, movement_data: MovementData) -> Vec<u8> {
    protocol::encode_message(&MovementSetObjectMovement {
        object_id: ObjectId(id),
        object_instance_sequence: INSTANCE_SEQUENCE,
        movement_data,
    })
}

/// Someone swings, and turns to the target. Clients may also have them stay with it.
fn describe_swing(strike: &Strike) -> MovementDataType0 {
    const TURNS: u32 = 0x40; // The flag for `turn_speed`
    let state = &strike.state;
    let command = PackedMotionCommand {
        command_id: strike.command.clone(),
        packed_sequence: state.sequences.gestures & !BY_PLAYER,
        speed: strike.speed,
    };
    let movement = state.sequences.movement;
    let mut data = describe_motion(&state.motion, vec![command], movement, state);
    if strike.clings {
        data.option_flags = MovementOption::StickToObject;
        data.sticky_object = Some(ObjectId(strike.target));
    }
    data.state.flags |= TURNS;
    data.state.turn_speed = Some(SWING_TURN_SPEED);
    data
}

/// Someone walks up to something. The numbers are what retail sent for
/// that, apart from how fast they run.
fn describe_approach(
    state: &Snapshot,
    target: u32,
    at: &Position,
    manner: Manner,
) -> MovementDataType6 {
    let [x, y, z] = at.origin;
    // The first ones are flags that ACE names in MovementParams. asheron-rs has no names
    // for them. ACE has none for the upper half either, which had one of two values in
    // the captures.
    let (bitmember, distance_to_object, min_distance, fail_distance, animation_speed) = match manner
    {
        // In the captures, 317,551 of 317,689 attackers ran like that, depending on the option.
        Manner::Attack { charges: true } => (0x0041_EFF0, 0.5, 0.1, CHARGING_RANGE, 1.5),
        Manner::Attack { charges: false } => (0x0041_EFF0, 0.5, 0.1, f32::MAX, 1.0),
        Manner::Use(radius) => (0x0041_EE4F, radius, 0.0, f32::MAX, 1.0),
        Manner::Enter => (0x0041_EA4F, portals::USE_RADIUS, 0.0, f32::MAX, 1.0),
        Manner::Give => (0x0041_EE4F, ITEM_RADIUS, 0.0, 100.0, 1.0),
        Manner::Trade => (0x0041_EE4F, ITEM_RADIUS, 0.0, f32::MAX, 1.0),
        // From the only walk with a kit in the captures. The player stopped 0.96 m away.
        Manner::Heal => (0x0041_EE0F, HEALING_RADIUS, 0.0, f32::MAX, 1.0),
        Manner::PickUp => (0x0041_EE0F, ITEM_RADIUS, 0.0, f32::MAX, 1.0),
    };
    MovementDataType6 {
        object_movement_sequence: state.sequences.movement,
        object_server_control_sequence: state.sequences.server_control,
        autonomous: 0,
        option_flags: MovementOption::None,
        stance: stance_mode(state.motion.stance),
        target: ObjectId(target),
        origin: Origin {
            landcell: LandcellId(at.cell),
            location: Vector3 { x, y, z },
        },
        move_to_params: MoveToMovementParameters {
            bitmember,
            distance_to_object,
            min_distance,
            fail_distance,
            animation_speed,
            walk_run_threshold: 15.0,
            desired_heading: 0.0,
        },
        my_run_rate: state.run_rate,
    }
}

/// Where a monster goes. The numbers are what retail sent for Drudge Skulkers,
/// and for the strolls of chickens. ACE names the
/// lower half of the flags in MovementParams. The upper one had one of two values in the
/// captures.
fn describe_course(state: &Snapshot, course: Course) -> MovementData {
    let (to, bitmember, distance_to_object, min_distance, fail_distance) = match course {
        Course::After { at, stops_at, .. } => (at, 0x0041_EFF0, stops_at, 0.1, 100.0),
        Course::Home(at) => (at, 0x0041_EE0F, 0.0, 0.0, f32::MAX),
        // The other flag is for looking to `desired_heading` at the end.
        Course::Stroll(to) | Course::Crossing { to, .. } => {
            (to, 0x0041_EE4F, STROLL_SPACE, 0.0, f32::MAX)
        }
    };
    let desired_heading = match course {
        Course::Crossing { back, .. } => back,
        _ => 0.0,
    };
    let animation_speed = match course {
        Course::Stroll(_) => STROLL_SPEED,
        _ => 1.0,
    };
    let [x, y, z] = to.origin;
    let origin = Origin {
        landcell: LandcellId(to.cell),
        location: Vector3 { x, y, z },
    };
    let move_to_params = MoveToMovementParameters {
        bitmember,
        distance_to_object,
        min_distance,
        fail_distance,
        animation_speed,
        walk_run_threshold: WALKING_RANGE,
        desired_heading,
    };
    let (movement, control) = (state.sequences.movement, state.sequences.server_control);
    let stance = stance_mode(state.motion.stance);
    match course {
        Course::After { target, .. } => MovementData::Type6(MovementDataType6 {
            object_movement_sequence: movement,
            object_server_control_sequence: control,
            autonomous: 0,
            option_flags: MovementOption::None,
            stance,
            target: ObjectId(target),
            origin,
            move_to_params,
            my_run_rate: state.run_rate,
        }),
        _ => MovementData::Type7(MovementDataType7 {
            object_movement_sequence: movement,
            object_server_control_sequence: control,
            autonomous: 0,
            option_flags: MovementOption::None,
            stance,
            origin,
            move_to_params,
            my_run_rate: state.run_rate,
        }),
    }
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
        let passes = matches!(followed.passage, Some((_, Ok(_))));
        if let Some((portal, passage)) = followed.passage {
            if self.arrives_in(portal) {
                outputs.extend(self.build_portal_used(Some(passage), false).await);
                return outputs;
            }
            outputs.extend(self.build_passage(passage));
        }
        self.load_rooms().await;
        outputs.extend(self.drain_mailbox());
        outputs.extend(if passes {
            self.end_errand()
        } else {
            self.go_on_with_errand(followed.takes_over).await
        });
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
        let motion = describe_motion(motion, gestures, movement, state);
        self.build_movement(id, MovementData::Type0(motion))
    }

    fn build_movement(&mut self, id: u32, data: MovementData) -> Vec<Vec<u8>> {
        let payload = encode_movement(id, data);
        self.build_object_message(OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, &payload)
    }

    /// Tell the client whether its own character is ready to fight.
    pub(super) fn build_own_stance(&mut self, state: &Snapshot) -> Vec<Vec<u8>> {
        // Someone who reads, casts a spell, aims or reloads goes on with that.
        let motion = match state.motion.forward {
            Some(Forward::Pose(pose)) if pose.is_servers() => state.motion,
            Some(Forward::Aim(_) | Forward::Reload(_)) => state.motion,
            _ => state.motion.standing(),
        };
        self.build_own_motion(state, &motion)
    }

    /// Show the client what the server has its own character do until something else
    /// follows.
    pub(super) fn build_own_motion(&mut self, state: &Snapshot, motion: &Motion) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let mut data = describe_motion(motion, Vec::new(), state.sequences.movement, state);
        data.autonomous = 0; // It's the server's doing.
        self.build_movement(id, MovementData::Type0(data))
    }

    /// Have the client walk someone up to something.
    pub(super) fn build_approach(
        &mut self,
        by: u32,
        state: &Snapshot,
        target: u32,
        at: &Position,
        manner: Manner,
    ) -> Vec<Vec<u8>> {
        let data = describe_approach(state, target, at, manner);
        self.build_fighter(by, state, MovementData::Type6(data))
    }

    /// Show the client someone who turns to something. The numbers are what retail sent
    /// for that before spells and shots, and for vendors, who are at peace. ACE names the lower
    /// half of the flags in MovementParams.
    pub(super) fn build_turn(&mut self, by: u32, state: &Snapshot, target: u32) -> Vec<Vec<u8>> {
        let params = match state.motion.stance {
            Stance::Peace | Stance::Missiles(_) | Stance::ThrownAndShield => 0x1F09_EE0F,
            _ => 0x0041_EE0F,
        };
        self.build_turn_with(params, by, state, target)
    }

    /// The same for an NPC that isn't a vendor, when a player uses it or gives it something. In the
    /// captures, all of these sent this, and vendors what `build_turn` has for those at peace.
    pub(super) fn build_npc_turn(
        &mut self,
        npc: u32,
        state: &Snapshot,
        target: u32,
    ) -> Vec<Vec<u8>> {
        self.build_turn_with(0x0041_EE0F, npc, state, target)
    }

    fn build_turn_with(
        &mut self,
        params: u32,
        by: u32,
        state: &Snapshot,
        target: u32,
    ) -> Vec<Vec<u8>> {
        let data = MovementDataType8 {
            object_movement_sequence: state.sequences.movement,
            object_server_control_sequence: state.sequences.server_control,
            autonomous: 0,
            option_flags: MovementOption::None,
            stance: stance_mode(state.motion.stance),
            target_id: ObjectId(target),
            desired_heading: 0.0,
            turn_to_params: TurnToMovementParameters {
                bitmember: params,
                animation_speed: 1.0,
                desired_heading: 0.0,
            },
        };
        self.build_fighter(by, state, MovementData::Type8(data))
    }

    /// Show the client someone who swings.
    pub(super) fn build_swing(&mut self, strike: &Strike) -> Vec<Vec<u8>> {
        let data = describe_swing(strike);
        self.build_fighter(strike.by, &strike.state, MovementData::Type0(data))
    }

    /// Show the client a monster that does something else than swing: it gets ready to
    /// fight, doesn't fight anymore, or dies.
    pub(super) fn build_monster_motion(&mut self, monster: u32, state: &Snapshot) -> Vec<Vec<u8>> {
        let movement = state.sequences.movement;
        let mut data = describe_motion(&state.motion, Vec::new(), movement, state);
        data.autonomous = 0; // It's the server's doing.
        self.build_movement(monster, MovementData::Type0(data))
    }

    /// Show the client a monster that makes a gesture.
    pub(super) fn build_monster_gesture(
        &mut self,
        monster: u32,
        state: &Snapshot,
        command: Command,
    ) -> Vec<Vec<u8>> {
        let command = PackedMotionCommand {
            command_id: command,
            packed_sequence: state.sequences.gestures & !BY_PLAYER,
            speed: 1.0,
        };
        let movement = state.sequences.movement;
        let mut data = describe_motion(&state.motion, vec![command], movement, state);
        data.autonomous = 0; // It's the server's doing.
        self.build_movement(monster, MovementData::Type0(data))
    }

    /// Have the client turn a monster to this many degrees clockwise from north. The
    /// numbers are what retail sent for chickens.
    pub(super) fn build_monster_turn(
        &mut self,
        monster: u32,
        state: &Snapshot,
        degrees: f32,
    ) -> Vec<Vec<u8>> {
        let data = MovementDataType9 {
            object_movement_sequence: state.sequences.movement,
            object_server_control_sequence: state.sequences.server_control,
            autonomous: 0,
            option_flags: MovementOption::None,
            stance: stance_mode(state.motion.stance),
            turn_to_params: TurnToMovementParameters {
                bitmember: 0x0041_EE0F,
                animation_speed: 1.0,
                desired_heading: degrees,
            },
        };
        self.build_movement(monster, MovementData::Type9(data))
    }

    /// Have the client walk a monster somewhere.
    pub(super) fn build_course(
        &mut self,
        monster: u32,
        state: &Snapshot,
        course: Course,
    ) -> Vec<Vec<u8>> {
        self.build_movement(monster, describe_course(state, course))
    }

    /// Tell the client how someone moves in a fight. It knows where its own character
    /// is.
    fn build_fighter(&mut self, by: u32, state: &Snapshot, data: MovementData) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        if self.actor_identity().0 != by {
            outputs.extend(self.build_position(by, state));
        }
        outputs.extend(self.build_movement(by, data));
        outputs
    }

    /// Show the client that its own character logs off.
    pub(super) fn build_own_log_out(&mut self, id: u32, state: &Snapshot) -> Vec<Vec<u8>> {
        let Sequences {
            movement, gestures, ..
        } = state.sequences;
        let commands = vec![log_out_command(gestures)];
        self.build_motion(id, &Motion::default(), commands, movement, state)
    }

    /// Clap while crafting. Returns what the client is told. Whatever else the
    /// character does goes on.
    pub(super) fn clap(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let state = self.presence.as_ref().and_then(|it| it.clap(now));
        let Some(state) = state else {
            return Vec::new();
        };
        self.build_own_gesture(&state, clap_command)
    }

    /// Show the client that its own character uses a lifestone.
    pub(super) fn build_own_attuning(&mut self, state: &Snapshot) -> Vec<Vec<u8>> {
        self.build_own_gesture(state, attune_command)
    }

    /// Show the client that its own character uses a healing kit.
    pub(super) fn build_own_healing(&mut self, state: &Snapshot, is_self: bool) -> Vec<Vec<u8>> {
        let command = if is_self {
            heal_self_command
        } else {
            heal_other_command
        };
        self.build_own_gesture(state, command)
    }

    /// Show the client what the server has its own character do. Whatever else the
    /// character does goes on.
    pub(super) fn build_own_gesture(
        &mut self,
        state: &Snapshot,
        command: impl FnOnce(u16) -> PackedMotionCommand,
    ) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let Sequences {
            movement, gestures, ..
        } = state.sequences;
        let commands = vec![command(gestures)];
        self.build_motion(id, &state.motion, commands, movement, state)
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
        // Someone who was teleported within sight is only hidden after the position. In the
        // captures, that mostly came first, and ACE sends it first, too.
        let (hides, shows) = (
            visibility.filter(|it| it.hidden),
            visibility.filter(|it| !it.hidden),
        );
        if let Some(shows) = shows {
            outputs.extend(self.build_visibility(id, shows));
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
        if let Some(hides) = hides {
            outputs.extend(self.build_visibility(id, hides));
        }
        if let Some(jump) = jump {
            // According to ACE, a jump out of a run looks wrong unless the
            // character stops first.
            let still = state.motion.standing();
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
        let encode = |motion: &Motion| {
            let data = describe_motion(motion, Vec::new(), 6, &state);
            encode_movement(7, MovementData::Type0(data))
        };
        assert_eq!(encode(&motion), expected);
        assert_eq!(encode(&Motion::default()), still);
    }
}
