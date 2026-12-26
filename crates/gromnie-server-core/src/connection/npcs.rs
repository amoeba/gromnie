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
use crate::appearance::body_for;
use crate::movement::INSTANCE_SEQUENCE;
use crate::npcs::Npc;
use crate::protocol;
use crate::world::{Tell, Used};

// Which fields a PhysicsDesc has. asheron-rs has no names for them. These are
// from ACE's PhysicsDescriptionFlag.cs.
const SETUP: u32 = 0x1;
const MOTION_TABLE: u32 = 0x2;
const SCALE: u32 = 0x80;
const SOUND_TABLE: u32 = 0x800;
const POSITION: u32 = 0x8000;

// Which fields a PublicWeenieDesc has. asheron-rs has no names for them either.
// These are from ACProtocol's protocol.xml, and ACE's WeenieHeaderFlag has the same.
const ITEMS_CAPACITY: u32 = 0x2;
const CONTAINERS_CAPACITY: u32 = 0x4;
const USABLE: u32 = 0x10;
const USE_RADIUS: u32 = 0x20;
const RADAR_COLOR: u32 = 0x10_0000;
const RADAR_BEHAVIOR: u32 = 0x80_0000;

/// The icon of 62 of the 69 NPCs in the captures, without the 0x06000000 that
/// such IDs start with.
const ICON: u32 = 0x1036;
/// How close players have to be, in meters. The client only shows it; the server
/// is less strict, see `Position::can_reach`.
const RADIUS: f32 = 3.0;
/// Retail didn't say how much NPCs can carry.
const UNKNOWN_CAPACITY: u8 = 0xFF;

/// TODO: They're all bare, because their definitions don't say anything about
/// looks and clothes yet.
fn describe(npc: &Npc) -> ItemCreateObject {
    let body = body_for(npc.setup.heritage_group, npc.setup.gender);
    let scale = body.scale();
    let [x, y, z] = npc.position.origin;
    let [facing_w, facing_z] = npc.position.heading;
    let mut state = PhysicsState::REPORT_COLLISION
        | PhysicsState::IGNORE_COLLISION
        | PhysicsState::GRAVITY
        | PhysicsState::REPORT_COLLISION_AS_ENVIRONMENT;
    let mut header = ITEMS_CAPACITY | CONTAINERS_CAPACITY | USABLE | USE_RADIUS | RADAR_BEHAVIOR;
    let mut behavior = ObjectDescriptionFlag::STUCK;
    let mut blip_color = None;
    // As retail did, in the captures from WintersEbb. If a player drops an item on
    // a vendor, the client uses the vendor to sell it. So only vendors can have
    // that flag, or nobody could give the others anything. It also makes them
    // yellow on the radar, which has to be said for the others.
    if npc.shop.is_some() {
        behavior |= ObjectDescriptionFlag::VENDOR;
    } else {
        state |= PhysicsState::EDGE_SLIDE;
        header |= RADAR_COLOR;
        blip_color = Some(RadarColor::Yellow);
    }
    ItemCreateObject {
        object_id: ObjectId(npc.id),
        object_description: ObjDesc {
            version: 0x11,
            palette_count: 0,
            texture_count: 0,
            model_count: 0,
            palette: None,
            subpalettes: Vec::new(),
            tm_changes: Vec::new(),
            ap_changes: Vec::new(),
        },
        physics_description: PhysicsDesc {
            flags: SETUP | MOTION_TABLE | SOUND_TABLE | POSITION | scale.map_or(0, |_| SCALE),
            state,
            movement_buffer: None,
            autonomous: None,
            animation_frame: None,
            position: Some(WirePosition {
                landcell: LandcellId(npc.position.cell),
                frame: Frame {
                    origin: Vector3 { x, y, z },
                    orientation: Quaternion {
                        w: facing_w,
                        x: 0.0,
                        y: 0.0,
                        z: facing_z,
                    },
                },
            }),
            motion_id: Some(DataId(body.motion_table_id)),
            sound_id: Some(DataId(body.sound_table_id)),
            physics_script_id: None,
            setup_id: Some(DataId(npc.setup.setup_id)),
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
            object_position_sequence: 0,
            object_movement_sequence: 0,
            object_state_sequence: 0,
            object_vector_sequence: 0,
            object_teleport_sequence: 0,
            object_server_control_sequence: 0,
            object_force_position_sequence: 0,
            object_visual_desc_sequence: 0,
            object_instance_sequence: INSTANCE_SEQUENCE,
        },
        weenie_description: PublicWeenieDesc {
            header,
            name: npc.name.clone(),
            weenie_class_id: PackedDWORD(npc.class),
            icon: PackedDWORD(ICON),
            type_: ItemType::CREATURE,
            behavior,
            header2: None,
            plural_name: None,
            items_capacity: Some(UNKNOWN_CAPACITY),
            container_capacity: Some(UNKNOWN_CAPACITY),
            ammunition_type: None,
            value: None,
            useability: Some(Usable::SOURCE_REMOTE),
            use_radius: Some(RADIUS),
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
            blip_color,
            radar_enum: Some(RadarBehavior::ShowAlways),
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

    pub(super) fn build_npc(&mut self, npc: &Npc) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(npc));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Use something: a book that the character carries, or an NPC. The client
    /// waits until it's told that this is done, so there's always an answer.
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
        match self.open_book(target).await {
            Ok(Some(mut outputs)) => {
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs
            }
            Ok(None) => self.use_npc(target),
            Err(reason) => self.build_use_done(reason),
        }
    }

    /// Tell the client that it can use something else now.
    pub(super) fn build_use_done(&mut self, failure_type: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemUseDone { failure_type });
        self.build_ordered_game_event(id, GameEvent::ItemUseDone as u32, &payload)
    }

    fn use_npc(&mut self, target: u32) -> Vec<Vec<u8>> {
        let used = self.presence.as_ref().and_then(|p| p.use_object(target));
        // In the captures, this nearly always came before what the NPC said.
        let mut outputs = self.build_use_done(WeenieError::None);
        match used {
            None | Some(Used::Nothing) => {}
            // TODO: Retail walked the player there, turned the NPC to them, and
            // had many NPCs wave or nod.
            Some(Used::TooFar) => {
                outputs.extend(self.build_textbox_string("You're too far away."));
            }
            Some(Used::Npc(npc)) => {
                // Retail vendors nearly always spoke right after this.
                if let Some(shop) = &npc.shop {
                    outputs.extend(self.build_shop(npc.id, shop));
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
