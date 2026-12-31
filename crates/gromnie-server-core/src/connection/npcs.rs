//! Showing NPCs to the client, and using them.
//!
//! All of this is what retail servers sent in January 2017. In the captures from
//! WintersEbb, 69 NPCs answered players who used them, always with a tell. What
//! they looked like to the client is the same for nearly all of them, apart from
//! what's in `Npc`.

use asheron_rs::enums::{
    GameEvent, ItemType, ObjectDescriptionFlag, PhysicsState, RadarBehavior, RadarColor, Usable,
    WeenieError,
};
use asheron_rs::gameevents::ItemUseDone;
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::{
    DataId, Frame, LandcellId, ObjDesc, ObjectId, PackedDWORD, PhysicsDesc,
    Position as WirePosition, PublicWeenieDesc, Quaternion, Vector3,
};

use super::Connection;
use super::errands::Task;
use crate::appearance::body_for;
use crate::fixtures::Kind;
use crate::movement::{INSTANCE_SEQUENCE, Position, Snapshot};
use crate::npcs::Npc;
use crate::protocol;
use crate::world::errands::NPC_RADIUS;
use crate::world::{Tell, Used};

// Which fields a PhysicsDesc has. asheron-rs has no names for them. These are
// from ACE's PhysicsDescriptionFlag.cs.
pub(super) const SETUP: u32 = 0x1;
pub(super) const MOTION_TABLE: u32 = 0x2;
pub(super) const SCALE: u32 = 0x80;
pub(super) const SOUND_TABLE: u32 = 0x800;
pub(super) const EFFECT_TABLE: u32 = 0x1000;
pub(super) const POSITION: u32 = 0x8000;
pub(super) const TRANSLUCENCY: u32 = 0x4_0000;

// Which fields a PublicWeenieDesc has. asheron-rs has no names for them either.
// These are from ACProtocol's protocol.xml, and ACE's WeenieHeaderFlag has the same.
pub(super) const ITEMS_CAPACITY: u32 = 0x2;
pub(super) const CONTAINERS_CAPACITY: u32 = 0x4;
pub(super) const USABLE: u32 = 0x10;
pub(super) const USE_RADIUS: u32 = 0x20;
pub(super) const RADAR_COLOR: u32 = 0x10_0000;
pub(super) const RADAR_BEHAVIOR: u32 = 0x80_0000;

/// The icon of 62 of the 69 NPCs in the captures, without the 0x06000000 that
/// such IDs start with.
const ICON: u32 = 0x1036;
/// Retail didn't say how much NPCs can carry.
const UNKNOWN_CAPACITY: u8 = 0xFF;

/// What differs between the creatures that the server runs, for the client.
pub(super) struct Creature<'a> {
    pub(super) id: u32,
    pub(super) class: u32,
    pub(super) name: &'a str,
    pub(super) icon: u32,
    pub(super) looks: ObjDesc,
    pub(super) setup: u32,
    pub(super) motions: u32,
    pub(super) sounds: u32,
    pub(super) effects: Option<u32>,
    pub(super) scale: Option<f32>,
    pub(super) position: &'a Position,
    /// The numbers of its latest motion and position. Clients ignore those with lower
    /// ones.
    pub(super) motions_before: u16,
    pub(super) positions_before: u16,
    pub(super) state: PhysicsState,
    pub(super) behavior: ObjectDescriptionFlag,
    pub(super) useability: Usable,
    pub(super) use_radius: Option<f32>,
    pub(super) radar: RadarBehavior,
    /// `None` if the client can tell from the rest.
    pub(super) radar_color: Option<RadarColor>,
}

fn describe(npc: &Npc, stands: &Snapshot) -> ItemCreateObject {
    let (icon, setup, motions, sounds, scale) = match &npc.looks.body {
        Some(body) => {
            let scale = Some(body.scale).filter(|scale| *scale != 1.0);
            (body.icon, body.setup, body.motions, body.sounds, scale)
        }
        None => {
            let body = body_for(npc.setup.heritage_group, npc.setup.gender);
            let tables = (body.motion_table_id, body.sound_table_id);
            (ICON, npc.setup.setup_id, tables.0, tables.1, body.scale())
        }
    };
    let mut state = PhysicsState::REPORT_COLLISION
        | PhysicsState::IGNORE_COLLISION
        | PhysicsState::GRAVITY
        | PhysicsState::REPORT_COLLISION_AS_ENVIRONMENT;
    let mut behavior = ObjectDescriptionFlag::STUCK;
    let mut radar_color = None;
    // As retail did, in the captures from WintersEbb. If a player drops an item on
    // a vendor, the client uses the vendor to sell it. So only vendors can have
    // that flag, or nobody could give the others anything. It also makes them
    // yellow on the radar, which has to be said for the others.
    if npc.shop.is_some() {
        behavior |= ObjectDescriptionFlag::VENDOR;
    } else {
        state |= PhysicsState::EDGE_SLIDE;
        radar_color = Some(RadarColor::Yellow);
    }
    let mut object = describe_creature(Creature {
        id: npc.id,
        class: npc.class,
        name: &npc.name,
        icon,
        looks: npc.looks.description(),
        setup,
        motions,
        sounds,
        effects: None,
        scale,
        position: &stands.position,
        motions_before: stands.sequences.movement,
        positions_before: stands.sequences.position,
        state,
        behavior,
        useability: Usable::SOURCE_REMOTE,
        use_radius: Some(NPC_RADIUS),
        radar: RadarBehavior::ShowAlways,
        radar_color,
    });
    let translucency = npc.looks.body.as_ref().map(|body| body.translucency);
    if let Some(translucency) = translucency.filter(|it| *it > 0.0) {
        let body = &mut object.physics_description;
        body.flags |= TRANSLUCENCY;
        body.translucency = Some(translucency);
    }
    object
}

pub(super) fn wire_position(position: &Position) -> WirePosition {
    let [x, y, z] = position.origin;
    let [w, facing_z] = position.heading;
    WirePosition {
        landcell: LandcellId(position.cell),
        frame: Frame {
            origin: Vector3 { x, y, z },
            orientation: Quaternion {
                w,
                x: 0.0,
                y: 0.0,
                z: facing_z,
            },
        },
    }
}

pub(super) fn describe_creature(creature: Creature) -> ItemCreateObject {
    let Creature { effects, scale, .. } = creature;
    let when = |there: bool, flag: u32| if there { flag } else { 0 };
    ItemCreateObject {
        object_id: ObjectId(creature.id),
        object_description: creature.looks,
        physics_description: PhysicsDesc {
            flags: SETUP
                | MOTION_TABLE
                | SOUND_TABLE
                | POSITION
                | when(effects.is_some(), EFFECT_TABLE)
                | when(scale.is_some(), SCALE),
            state: creature.state,
            movement_buffer: None,
            autonomous: None,
            animation_frame: None,
            position: Some(wire_position(creature.position)),
            motion_id: Some(DataId(creature.motions)),
            sound_id: Some(DataId(creature.sounds)),
            physics_script_id: effects.map(DataId),
            setup_id: Some(DataId(creature.setup)),
            parent_id: None,
            parent_location: None,
            children: None,
            scale,
            friction: None,
            elasticity: None,
            translucency: None,
            velocity: None,
            acceleration: None,
            omega: None,
            default_script: None,
            default_script_intensity: None,
            object_position_sequence: creature.positions_before,
            object_movement_sequence: creature.motions_before,
            object_state_sequence: 0,
            object_vector_sequence: 0,
            object_teleport_sequence: 0,
            object_server_control_sequence: 0,
            object_force_position_sequence: 0,
            object_visual_desc_sequence: 0,
            object_instance_sequence: INSTANCE_SEQUENCE,
        },
        weenie_description: PublicWeenieDesc {
            header: ITEMS_CAPACITY
                | CONTAINERS_CAPACITY
                | USABLE
                | RADAR_BEHAVIOR
                | when(creature.use_radius.is_some(), USE_RADIUS)
                | when(creature.radar_color.is_some(), RADAR_COLOR),
            name: creature.name.to_string(),
            weenie_class_id: PackedDWORD(creature.class),
            icon: PackedDWORD(creature.icon),
            type_: ItemType::CREATURE,
            behavior: creature.behavior,
            header2: None,
            plural_name: None,
            items_capacity: Some(UNKNOWN_CAPACITY),
            container_capacity: Some(UNKNOWN_CAPACITY),
            ammunition_type: None,
            value: None,
            useability: Some(creature.useability),
            use_radius: creature.use_radius,
            target_type: None,
            effects: None,
            combat_use: None,
            structure: None,
            max_structure: None,
            stack_size: None,
            max_stack_size: None,
            container_id: None,
            wielder_id: None,
            valid_slots: None,
            slot: None,
            priority: None,
            blip_color: creature.radar_color,
            radar_enum: Some(creature.radar),
            physics_script: None,
            workmanship: None,
            burden: None,
            spell_id: None,
            owner_id: None,
            restrictions: None,
            hook_item_types: None,
            monarch_id: None,
            hook_type: None,
            icon_overlay: None,
            icon_underlay: None,
            material: None,
            cooldown_id: None,
            cooldown_duration: None,
            pet_owner_id: None,
        },
    }
}

impl Connection {
    /// Have the world know its NPCs. Nobody has to wait outside if that fails:
    /// the next player to enter tries again.
    pub(super) async fn load_npcs(&self) {
        match self.world.load_npcs(&*self.store).await {
            Ok(problems) => problems.iter().for_each(|problem| self.log(problem)),
            Err(err) => self.log(&format!("STORE_ERROR npcs: {err}")),
        }
    }

    pub(super) fn build_npc(&mut self, npc: &Npc, stands: &Snapshot) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(npc, stands));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Use something: a book, a contract, an essence or food that the character carries, an NPC, a portal, a
    /// door, the crystal of a house or a corpse. The client waits until it's told that this is done, so there's always an answer.
    pub(super) async fn handle_use(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(target) = protocol::parse_use(action_data) else {
            self.log(&format!("UNPARSEABLE_USE size={}", action_data.len()));
            return self.build_use_done(WeenieError::None);
        };
        let now = (self.now_fn)();
        match self.presence.as_ref().and_then(|p| p.allow_use(now)) {
            None => return self.build_use_done(WeenieError::None),
            Some(false) => return self.build_use_done(WeenieError::YoureTooBusy),
            Some(true) => {}
        }
        if self.is_falling() {
            if self.has_essence(target).await {
                return self.build_essence_refusal(WeenieError::Dead);
            }
            return self.build_use_done(WeenieError::YoureTooBusy);
        }
        match self.use_carried(target).await {
            Ok(Some(outputs)) => outputs,
            Ok(None) => self.go_and_do(Task::Use(target)).await,
            Err(reason) => self.build_use_done(reason),
        }
    }

    /// Use something that the character has. Returns `None` if it isn't that, or if it's of no
    /// use by itself.
    async fn use_carried(&mut self, id: u32) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        if let Some(mut outputs) = self.open_book(id).await? {
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.use_contract_item(id).await? {
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.use_gem(id).await? {
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.use_altering_gem(id).await? {
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.use_scroll(id).await? {
            return Ok(Some(outputs));
        }
        if let Some(outputs) = self.use_essence(id).await? {
            return Ok(Some(outputs));
        }
        Ok(self.start_meal(id).await)
    }

    /// Tell the client that it can use something else now.
    pub(super) fn build_use_done(&mut self, failure_type: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemUseDone { failure_type });
        self.build_ordered_game_event(id, GameEvent::ItemUseDone as u32, &payload)
    }

    /// Use something in the world. If it can be walked up to, that has happened.
    pub(super) async fn use_object(&mut self, now: f64, target: u32) -> Vec<Vec<u8>> {
        if let Some(outputs) = self.use_container(now, target).await {
            return outputs;
        }
        let presence = self.presence.as_ref();
        let used = presence.and_then(|p| p.use_object(target));
        if let Some(Used::Portal(portal)) = &used {
            let passage = presence.and_then(|p| p.pass(now, portal));
            return self.build_portal_used(passage, portal.is_gateway()).await;
        }
        if let Some(Used::Npc(npc)) = &used
            && let Some(reaction) = &npc.used
        {
            let answer = self.talk_to(npc, reaction).await;
            return answer.unwrap_or_else(|reason| self.build_use_done(reason));
        }
        if let Some(Used::Fixture(fixture)) = &used {
            if let Kind::Crystal(_) = &fixture.kind {
                self.settle_rents().await;
            }
            return self.use_fixture(now, fixture);
        }
        // In the captures, this nearly always came before what the NPC said.
        let mut outputs = self.build_use_done(WeenieError::None);
        match used {
            None | Some(Used::Nothing | Used::TooFar | Used::Portal(_) | Used::Fixture(_)) => {}
            Some(Used::Npc(npc)) => {
                if npc.shop.is_some() {
                    outputs.extend(self.open_shop(&npc).await);
                    return self.greet(&npc, outputs).await;
                }
                if !npc.greeting.trim().is_empty() {
                    outputs.extend(self.build_told(&Tell {
                        sender_id: npc.id,
                        sender: npc.name.clone(),
                        text: npc.greeting.clone(),
                    }));
                }
            }
        }
        outputs
    }
}
