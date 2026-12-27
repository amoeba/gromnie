//! Showing bolts to the client: when they start, when they hit, and when they're gone.
//!
//! All of this is what retail servers sent for them in January 2017.

use asheron_rs::enums::{ItemType, ObjectDescriptionFlag, PhysicsState, RadarBehavior, Usable};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemSetState};
use asheron_rs::types::{ObjectId, SpellId, Vector3};

use super::Connection;
use super::items::SPELL;
use super::npcs::{Creature, EFFECT_TABLE, POSITION, SETUP, SOUND_TABLE, describe_creature};
use crate::looks::tables::plain_description;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol::{OPCODE_ITEM_CREATE_OBJECT, OPCODE_ITEM_SET_STATE, encode_message};
use crate::world::flights::Flying;

// Which other fields a PhysicsDesc has. asheron-rs has no names for them. These are from
// ACE's PhysicsDescriptionFlag.cs.
const VELOCITY: u32 = 0x4;
const FRICTION: u32 = 0x100;
const ELASTICITY: u32 = 0x200;
const DEFAULT_SCRIPT: u32 = 0x2000;
const DEFAULT_SCRIPT_INTENSITY: u32 = 0x4000;

/// ACE's `PlayScript`s for when a bolt starts, when it hits something, and for what the
/// client does by itself if it hits something there. asheron-rs has no names for these.
const LAUNCH: i32 = 4;
const EXPLODE: i32 = 5;
const PROJECTILE_COLLISION: u32 = 0x5A;
/// How strong these are for a spell of level I.
const INTENSITY: f32 = 0.0;

/// What a bolt is from start to end.
const STATE: PhysicsState = PhysicsState::MISSLE
    .union(PhysicsState::ALIGN_PATH)
    .union(PhysicsState::PATH_CLIPPED)
    .union(PhysicsState::INELASTIC)
    .union(PhysicsState::SCRIPTED_COLLISION);

fn describe(flying: &Flying) -> ItemCreateObject {
    let Flying { bolt, path, .. } = flying;
    let mut object = describe_creature(Creature {
        id: flying.id,
        class: bolt.class,
        name: bolt.name,
        icon: bolt.icon,
        looks: plain_description(),
        setup: bolt.setup,
        motions: 0,
        sounds: bolt.sounds,
        effects: Some(bolt.effects),
        scale: None,
        position: &path.start,
        motions_before: 0,
        positions_before: 0,
        state: STATE | PhysicsState::REPORT_COLLISION | PhysicsState::LIGHTING_ON,
        behavior: ObjectDescriptionFlag::STUCK
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::UI_HIDDEN,
        useability: Usable::empty(),
        use_radius: None,
        radar: RadarBehavior::Undefined,
        radar_color: None,
    });
    // It's no creature.
    let [x, y, z] = path.velocity;
    let body = &mut object.physics_description;
    body.flags = SETUP
        | VELOCITY
        | FRICTION
        | ELASTICITY
        | SOUND_TABLE
        | EFFECT_TABLE
        | DEFAULT_SCRIPT
        | DEFAULT_SCRIPT_INTENSITY
        | POSITION;
    body.motion_id = None;
    body.friction = Some(1.0);
    body.elasticity = Some(0.0);
    body.velocity = Some(Vector3 { x, y, z });
    body.default_script = Some(PROJECTILE_COLLISION);
    body.default_script_intensity = Some(1.0);
    let about = &mut object.weenie_description;
    about.header = SPELL;
    about.type_ = ItemType::empty();
    about.items_capacity = None;
    about.container_capacity = None;
    about.useability = None;
    about.radar_enum = None;
    about.spell_id = Some(SpellId(flying.spell));
    object
}

impl Connection {
    pub(super) fn build_launch(&mut self, flying: &Flying) -> Vec<Vec<u8>> {
        let payload = encode_message(&describe(flying));
        let mut outputs = self.build_object_message(OPCODE_ITEM_CREATE_OBJECT, &payload);
        outputs.extend(self.build_script(flying.id, LAUNCH, INTENSITY));
        outputs
    }

    pub(super) fn build_burst(&mut self, bolt: u32) -> Vec<Vec<u8>> {
        let payload = encode_message(&ItemSetState {
            object_id: ObjectId(bolt),
            new_state: STATE
                | PhysicsState::ETHEREAL
                | PhysicsState::IGNORE_COLLISION
                | PhysicsState::NO_DRAW
                | PhysicsState::CLOAKED,
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: 1,
        });
        let mut outputs = self.build_object_message(OPCODE_ITEM_SET_STATE, &payload);
        outputs.extend(self.build_script(bolt, EXPLODE, INTENSITY));
        outputs
    }

    /// Have the bolts hit that arrived. Returns what the client is told.
    pub(super) fn go_on_with_bolts(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        if presence.is_some_and(|it| it.go_on_with_bolts(now)) {
            self.drain_mailbox()
        } else {
            Vec::new()
        }
    }
}
