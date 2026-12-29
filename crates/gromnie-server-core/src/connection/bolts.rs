//! Showing bolts and arrows to the client: when they start, when they hit, and when they're
//! gone.
//!
//! All of this is what retail servers sent for them in January 2017.

use std::f32::consts::PI;
use std::sync::Arc;

use asheron_rs::enums::{
    ChatFragmentType, ItemType, ObjectDescriptionFlag, PhysicsState, Placement, RadarBehavior,
    Usable,
};
use asheron_rs::messages::s2c::{ItemCreateObject, ItemSetState};
use asheron_rs::types::{ObjectId, PhysicsDesc, SpellId, Vector3};

use super::Connection;
use super::items::{ANIMATION_FRAME, Place, SPELL, describe as describe_item};
use super::npcs::{Creature, EFFECT_TABLE, POSITION, SCALE, SETUP, SOUND_TABLE, describe_creature};
use crate::bolts::{Bolt, Path};
use crate::bows::is_thrown;
use crate::items::{Definition, Item, ON_GROUND, Stack};
use crate::looks::tables::plain_description;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol::{OPCODE_ITEM_CREATE_OBJECT, OPCODE_ITEM_SET_STATE, encode_message};
use crate::world::flights::{Flying, Missile};

// Which other fields a PhysicsDesc has. asheron-rs has no names for them. These are from
// ACE's PhysicsDescriptionFlag.cs.
const VELOCITY: u32 = 0x4;
const OMEGA: u32 = 0x10;
const FRICTION: u32 = 0x100;
const ELASTICITY: u32 = 0x200;
const DEFAULT_SCRIPT: u32 = 0x2000;
const DEFAULT_SCRIPT_INTENSITY: u32 = 0x4000;

/// ACE's `PlayScript`s for when a bolt starts, when it hits something, and for what the
/// client does by itself if it hits something there. asheron-rs has no names for these.
const LAUNCH: i32 = 4;
const EXPLODE: i32 = 5;
const PROJECTILE_COLLISION: u32 = 0x5A;
/// How strong the first is for an arrow.
const ARROW_INTENSITY: f32 = 0.0;

/// How fast something thrown turns over in the air, in radians per second: twice around. So
/// did all 237 Throwing Daggers that flew in the captures, and all Whirling Blades.
///
/// TODO: Other things turned only once a second.
const SPIN: f32 = 4.0 * PI;

/// What a bolt is from start to end.
fn state(bolt: &Bolt) -> PhysicsState {
    let mut state = PhysicsState::MISSLE
        | PhysicsState::PATH_CLIPPED
        | PhysicsState::INELASTIC
        | PhysicsState::SCRIPTED_COLLISION;
    state.set(PhysicsState::ALIGN_PATH, !bolt.spins());
    state.set(PhysicsState::GRAVITY, bolt.flight.gravity > 0.0);
    state
}

fn describe(flying: &Flying) -> ItemCreateObject {
    match &flying.missile {
        Missile::Bolt { bolt, .. } => describe_bolt(flying, bolt),
        Missile::Arrow(arrow) => describe_arrow(flying, arrow),
    }
}

fn describe_bolt(flying: &Flying, bolt: &Bolt) -> ItemCreateObject {
    let path = &flying.path;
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
        scale: bolt.scale,
        position: &path.start,
        motions_before: 0,
        positions_before: 0,
        state: state(bolt) | PhysicsState::REPORT_COLLISION | PhysicsState::LIGHTING_ON,
        behavior: ObjectDescriptionFlag::STUCK
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::UI_HIDDEN,
        useability: Usable::empty(),
        use_radius: None,
        radar: RadarBehavior::Undefined,
        radar_color: None,
    });
    // It's no creature.
    let body = &mut object.physics_description;
    body.flags = (body.flags & SCALE)
        | SETUP
        | VELOCITY
        | FRICTION
        | ELASTICITY
        | SOUND_TABLE
        | EFFECT_TABLE
        | DEFAULT_SCRIPT
        | DEFAULT_SCRIPT_INTENSITY
        | POSITION;
    body.motion_id = None;
    set_in_motion(body, path);
    if bolt.spins() {
        turn_over(body);
    }
    body.default_script = Some(PROJECTILE_COLLISION);
    body.default_script_intensity = Some(1.0);
    let about = &mut object.weenie_description;
    about.header = SPELL;
    about.type_ = ItemType::empty();
    about.items_capacity = None;
    about.container_capacity = None;
    about.useability = None;
    about.radar_enum = None;
    about.spell_id = Some(SpellId(bolt.spell));
    object
}

/// It's the same object as in someone's pack, but there's only one of it, and it falls. In the
/// captures, it had no script of its own either.
fn describe_arrow(flying: &Flying, arrow: &Arc<Definition>) -> ItemCreateObject {
    let item = Item {
        id: flying.id,
        stack: Stack {
            definition: arrow.clone(),
            amount: 1,
            uses: None,
            own: None,
        },
        container: ON_GROUND,
        place: 0,
    };
    let path = &flying.path;
    let mut object = describe_item(&item, Place::At(path.start, 0), 0);
    let body = &mut object.physics_description;
    body.flags |= VELOCITY | FRICTION | ELASTICITY | ANIMATION_FRAME;
    body.animation_frame = Some(Placement::MissileFlight as u32);
    body.state = PhysicsState::REPORT_COLLISION
        | PhysicsState::MISSLE
        | PhysicsState::ALIGN_PATH
        | PhysicsState::PATH_CLIPPED
        | PhysicsState::GRAVITY
        | PhysicsState::INELASTIC;
    if is_thrown(arrow) {
        body.state.remove(PhysicsState::ALIGN_PATH);
        turn_over(body);
    }
    set_in_motion(body, path);
    object
}

fn turn_over(body: &mut PhysicsDesc) {
    body.flags |= OMEGA;
    body.omega = Some(Vector3 {
        x: SPIN,
        y: 0.0,
        z: 0.0,
    });
}

fn set_in_motion(body: &mut PhysicsDesc, path: &Path) {
    let [x, y, z] = path.velocity;
    body.friction = Some(1.0);
    body.elasticity = Some(0.0);
    body.velocity = Some(Vector3 { x, y, z });
}

impl Connection {
    pub(super) fn build_launch(&mut self, flying: &Flying) -> Vec<Vec<u8>> {
        let mut object = describe(flying);
        if let Missile::Arrow(arrow) = &flying.missile
            && let Some(look) = self.world.item_look(arrow)
        {
            object.object_description = look;
        }
        let payload = encode_message(&object);
        let mut outputs = self.build_object_message(OPCODE_ITEM_CREATE_OBJECT, &payload);
        let intensity = match flying.missile {
            Missile::Bolt { intensity, .. } => intensity,
            Missile::Arrow(_) => ARROW_INTENSITY,
        };
        outputs.extend(self.build_script(flying.id, LAUNCH, intensity));
        outputs
    }

    pub(super) fn build_burst(&mut self, id: u32, bolt: &Bolt, intensity: f32) -> Vec<Vec<u8>> {
        let payload = encode_message(&ItemSetState {
            object_id: ObjectId(id),
            new_state: state(bolt)
                | PhysicsState::ETHEREAL
                | PhysicsState::IGNORE_COLLISION
                | PhysicsState::NO_DRAW
                | PhysicsState::CLOAKED,
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: 1,
        });
        let mut outputs = self.build_object_message(OPCODE_ITEM_SET_STATE, &payload);
        outputs.extend(self.build_script(id, EXPLODE, intensity));
        outputs
    }

    /// Have the bolts hit that arrived. Returns what the client is told.
    pub(super) async fn go_on_with_bolts(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        let has_hit = presence.go_on_with_bolts(now);
        // The host or someone else may have let them hit.
        let curses = presence.take_landed_curses();
        if !has_hit && curses.is_empty() {
            return Vec::new();
        }
        let mut outputs = self.drain_mailbox();
        for curse in curses {
            let standing = match curse.standing {
                Some(standing) => Some(standing),
                None => self.enchant_other(&curse.spell, curse.target).await,
            };
            // Something else can have happened to a player before it was stored.
            let Some(standing) = standing else {
                continue;
            };
            let suffix = self.describe_standing(&curse.spell, standing).await;
            let text = format!("You cast {} on {}{suffix}", curse.spell.name, curse.name);
            outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        }
        outputs
    }
}
