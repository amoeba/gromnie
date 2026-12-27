//! Showing signs, doors, houses and their crystals to the client, and using them.
//!
//! All of this is what retail servers sent in January 2017 about those of Evensong
//! Settlement, and about lifestones.

use std::collections::HashMap;

use asheron_rs::enums::{
    Command, HouseBitfield, ItemType, MovementOption, ObjectDescriptionFlag, PhysicsState,
    Placement, PropertyBool, PropertyInt, PropertyString, RadarBehavior, RadarColor, StanceMode,
    Usable, WeenieError,
};
use asheron_rs::gameevents::{HouseHouseProfile, ItemSetAppraiseInfo};
use asheron_rs::messages::s2c::{ItemCreateObject, MovementSetObjectMovement};
use asheron_rs::types::{
    DataId, HousePayment, HouseProfile, InterpretedMotionState, MovementData, MovementDataType0,
    ObjectId, PHashTable, PackableList, PhysicsDesc, PublicWeenieDesc, RestrictionDB,
};

use super::Connection;
use super::examine::{int, properties, texts, with_bools};
use super::items::{ANIMATION_FRAME, BURDEN, VALUE};
use super::npcs::{
    Creature, EFFECT_TABLE, MOTION_TABLE, POSITION, RADAR_BEHAVIOR, RADAR_COLOR, SCALE, SETUP,
    SOUND_TABLE, USABLE, USE_RADIUS, describe_creature,
};
use super::portals::{MOVEMENT, stands};
use crate::fixtures::{Fixture, Kind};
use crate::houses::{Cost, Offer};
use crate::looks::tables::plain_description;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol;
use crate::world::Door;
use crate::world::homes::{Home, Tenancy};

// Which fields a PublicWeenieDesc has, from ACProtocol's protocol.xml. See those for
// NPCs.
const OWNER: u32 = 0x200_0000;
const RESTRICTIONS: u32 = 0x400_0000;
const PHYSICS_SCRIPT: u32 = 0x800_0000;
/// A motion has a forward command: ACE's MovementStateFlag.ForwardCommand.
const FORWARD_COMMAND: u32 = 0x2;

const HOUSE_SCALE: f32 = 0.1;
/// The effect that the client plays when a house doesn't let someone in: ACE's
/// `PlayScript.RestrictionEffectBlue`.
const RESTRICTION_EFFECT: u16 = 0x98;
/// Retail's `RestrictionDB` always had this version.
pub(super) const RESTRICTIONS_VERSION: u32 = 0x1000_0002;
/// In its flags, and in those of the guest list: everyone can go in. As in the captures of
/// an owner who opened and closed a house.
pub(super) const OPEN_HOUSE: u32 = 1;
/// How many buckets the table of guests has.
const GUEST_BUCKETS: u32 = 768;

const DOOR_SOUNDS: u32 = 0x2000_0023;
const DOOR_EFFECTS: u32 = 0x3400_002B;
const CRYSTAL_SCALE: f32 = 1.2;
const LIFESTONE_SOUNDS: u32 = 0x2000_0014;

fn switch(is_on: bool) -> Command {
    if is_on { Command::On } else { Command::Off }
}

/// How something stands that doesn't move, such as a door.
fn pose(command: Command) -> InterpretedMotionState {
    InterpretedMotionState {
        flags: FORWARD_COMMAND,
        current_style: None,
        forward_command: Some(command),
        sidestep_command: None,
        turn_command: None,
        forward_speed: None,
        sidestep_speed: None,
        turn_speed: None,
        commands: Vec::new(),
    }
}

/// The same as an object shows it from the start: the kind of movement, its
/// options and the stance come first.
pub(super) fn encode_pose(command: Command) -> PackableList<u8> {
    let mut list = vec![0, 0, StanceMode::NonCombat as u8, 0];
    list.extend(protocol::encode_message(&pose(command)));
    list.resize(list.len().next_multiple_of(4), 0);
    PackableList {
        count: list.len() as u32,
        list,
    }
}

fn describe(fixture: &Fixture, door: Door, tenancy: &Tenancy) -> ItemCreateObject {
    let home = tenancy.home.as_deref();
    let name = house_name(fixture, home);
    let mut object = describe_creature(Creature {
        id: fixture.id,
        class: fixture.class,
        name: &name,
        icon: fixture.icon,
        looks: plain_description(),
        setup: fixture.setup,
        motions: fixture.motions,
        sounds: 0,
        effects: None,
        scale: None,
        position: &fixture.position,
        motions_before: 0,
        state: PhysicsState::IGNORE_COLLISION,
        behavior: ObjectDescriptionFlag::STUCK | ObjectDescriptionFlag::ATTACKABLE,
        useability: Usable::SOURCE_REMOTE,
        use_radius: None,
        radar: RadarBehavior::Undefined,
        radar_color: None,
    });
    object.physics_description = PhysicsDesc {
        flags: SETUP | POSITION,
        motion_id: None,
        sound_id: None,
        ..object.physics_description
    };
    object.weenie_description = PublicWeenieDesc {
        header: USABLE,
        type_: ItemType::MISC,
        items_capacity: None,
        container_capacity: None,
        radar_enum: None,
        ..object.weenie_description
    };
    let (body, desc) = (
        &mut object.physics_description,
        &mut object.weenie_description,
    );
    desc.use_radius = fixture.kind.use_radius();
    match &fixture.kind {
        Kind::Sign => {
            body.state |= PhysicsState::REPORT_COLLISION | PhysicsState::GRAVITY;
            desc.header |= VALUE | BURDEN;
            desc.useability = Some(Usable::SOURCE_UNUSABLE);
            desc.value = Some(fixture.value);
            desc.burden = Some(fixture.burden as u16);
        }
        Kind::Door => {
            body.flags |= MOTION_TABLE | MOVEMENT | SOUND_TABLE | EFFECT_TABLE;
            body.state = PhysicsState::REPORT_COLLISION | PhysicsState::HAS_PHYSICS_BSP;
            body.state.set(PhysicsState::ETHEREAL, door.is_open());
            body.movement_buffer = Some(encode_pose(switch(door.is_open())));
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            body.sound_id = Some(DataId(DOOR_SOUNDS));
            body.physics_script_id = Some(DataId(DOOR_EFFECTS));
            body.object_movement_sequence = door.moves;
            body.object_server_control_sequence = door.moves;
            desc.header |= USE_RADIUS;
            desc.behavior |= ObjectDescriptionFlag::DOOR;
        }
        Kind::House(_) => {
            body.flags |= SCALE | ANIMATION_FRAME;
            body.state |= PhysicsState::ETHEREAL | PhysicsState::NO_DRAW;
            body.scale = Some(HOUSE_SCALE);
            body.animation_frame = Some(Placement::Resting as u32);
            desc.header |= BURDEN | RESTRICTIONS | PHYSICS_SCRIPT;
            desc.behavior |= ObjectDescriptionFlag::UI_HIDDEN;
            desc.useability = Some(Usable::SOURCE_UNUSABLE);
            desc.burden = Some(fixture.burden as u16);
            desc.restrictions = Some(restrictions(home));
            desc.physics_script = Some(RESTRICTION_EFFECT);
        }
        Kind::Crystal(_) => {
            body.flags |= MOTION_TABLE | MOVEMENT | SCALE;
            body.state |= PhysicsState::ETHEREAL | PhysicsState::GRAVITY;
            body.movement_buffer = Some(encode_pose(switch(home.is_some())));
            body.object_movement_sequence = tenancy.changes;
            body.object_server_control_sequence = tenancy.changes;
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            body.scale = Some(CRYSTAL_SCALE);
            desc.header |= USE_RADIUS;
            desc.type_ = ItemType::empty();
        }
        Kind::Lifestone => {
            body.flags |= MOTION_TABLE | MOVEMENT | SOUND_TABLE;
            body.state |= PhysicsState::GRAVITY;
            body.movement_buffer = Some(stands());
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            body.sound_id = Some(DataId(LIFESTONE_SOUNDS));
            desc.header |= USE_RADIUS | RADAR_COLOR | RADAR_BEHAVIOR;
            desc.type_ = ItemType::LIFE_STONE;
            desc.behavior |= ObjectDescriptionFlag::LIFE_STONE;
            desc.blip_color = Some(RadarColor::Blue);
            desc.radar_enum = Some(RadarBehavior::ShowAlways);
        }
    }
    if let Some(home) = home {
        desc.header |= OWNER;
        desc.owner_id = Some(ObjectId(home.house.owner));
    }
    object
}

/// What a crystal is called. Everything else keeps its name.
pub(super) fn house_name(fixture: &Fixture, home: Option<&Home>) -> String {
    match (home, &fixture.kind) {
        (Some(home), Kind::Crystal(_)) => format!("{}'s {}", home.house.owner_name, fixture.name),
        _ => fixture.name.clone(),
    }
}

/// Who may go into a house. The client also lets the owner in, and everyone if there's
/// none.
pub(super) fn restrictions(home: Option<&Home>) -> RestrictionDB {
    /// They may also use what's stored there. ACE has the same for the owner's other
    /// characters, and says what it means: `RestrictionDB.cs`.
    const WITH_STORAGE: u32 = 1;
    const WITHOUT_STORAGE: u32 = 0;
    let access = home.map(|home| home.house.access.clone());
    let access = access.unwrap_or_default();
    let residents = home.map_or(&[][..], |home| &home.residents);
    let residents = residents.iter().map(|id| (ObjectId(*id), WITH_STORAGE));
    let guests = access.guests.keys();
    let guests = guests.map(|id| (ObjectId(*id), WITHOUT_STORAGE));
    let table: HashMap<_, _> = residents.chain(guests).collect();
    RestrictionDB {
        version: RESTRICTIONS_VERSION,
        flags: if access.is_open { OPEN_HOUSE } else { 0 },
        monarch_id: ObjectId(0),
        permissions: PHashTable {
            packed_size: GUEST_BUCKETS << 16 | table.len() as u32,
            table,
        },
    }
}

pub(super) fn describe_examined(
    fixture: &Fixture,
    door: Door,
    tenancy: &Tenancy,
) -> ItemSetAppraiseInfo {
    let worth = || {
        vec![
            (PropertyInt::Value, int(fixture.value)),
            (PropertyInt::EncumbranceVal, int(fixture.burden)),
        ]
    };
    let about = |text: &str| vec![(PropertyString::LongDesc, text.to_string())];
    match &fixture.kind {
        Kind::Sign => properties(fixture.id, worth(), about(&fixture.text)),
        Kind::House(_) => properties(fixture.id, worth(), vec![]),
        Kind::Crystal(offer) => match &tenancy.home {
            Some(home) if home.house.rent_paid < offer.rent.amount => {
                let text = "The current maintenance has not been paid.\n";
                properties(fixture.id, vec![], about(text))
            }
            Some(_) => {
                let text = "The current maintenance has been paid.\n";
                properties(fixture.id, vec![], about(text))
            }
            None => properties(
                fixture.id,
                vec![(PropertyInt::MinLevel, int(offer.min_level))],
                about("This house is available for purchase.\n"),
            ),
        },
        // TODO: Retail also said how hard its lock is, and how likely the player
        // could pick it, even if it wasn't locked.
        Kind::Door => {
            let (is_open, does) = (
                door.is_open(),
                if door.is_open() { "close" } else { "open" },
            );
            let bools = [(PropertyBool::Open, is_open), (PropertyBool::Locked, false)];
            let usage = format!("Use this item to {does} it.");
            with_bools(fixture.id, bools, vec![(PropertyString::Use, usage)])
        }
        Kind::Lifestone => {
            let usage = "Use this item to set your resurrection point.";
            texts(fixture.id, vec![(PropertyString::Use, usage.to_string())])
        }
    }
}

pub(super) fn price(costs: &[Cost], is_paid: bool) -> PackableList<HousePayment> {
    let costs = costs.iter();
    payments(costs.map(|cost| (cost, if is_paid { cost.amount } else { 0 })))
}

/// The rent, and how much of it is paid.
pub(super) fn rent(offer: &Offer, home: Option<&Home>) -> PackableList<HousePayment> {
    let paid = home.map_or(0, |home| home.house.rent_paid);
    payments(std::iter::once((&offer.rent, paid)))
}

fn payments<'a>(costs: impl Iterator<Item = (&'a Cost, u32)>) -> PackableList<HousePayment> {
    let list = costs.map(|(cost, paid)| HousePayment {
        required: cost.amount,
        paid,
        weenie_class_id: cost.item,
        name: cost.name.clone(),
        plural_name: cost.plural.clone().unwrap_or_default(),
    });
    let list: Vec<_> = list.collect();
    PackableList {
        count: list.len() as u32,
        list,
    }
}

pub(super) fn profile(crystal: u32, offer: &Offer, home: Option<&Home>) -> HouseHouseProfile {
    const NO_LIMIT: i32 = -1;
    HouseHouseProfile {
        object_id: ObjectId(crystal),
        profile: HouseProfile {
            dwelling_id: offer.number,
            owner_id: ObjectId(home.map_or(0, |home| home.house.owner)),
            flags: HouseBitfield::Active,
            min_level: int(offer.min_level),
            max_level: NO_LIMIT,
            min_alleg_rank: NO_LIMIT,
            max_alleg_rank: NO_LIMIT,
            maintenance_free: false,
            type_: offer.kind.clone(),
            owner_name: home.map_or(String::new(), |home| home.house.owner_name.clone()),
            buy: price(&offer.price, home.is_some()),
            rent: rent(offer, home),
        },
    }
}

impl Connection {
    /// Have the world know its fixtures. As with NPCs, the next player to enter
    /// tries again if that fails.
    pub(super) async fn load_fixtures(&self) {
        match self.world.load_fixtures(&*self.store).await {
            Ok(problems) => problems.iter().for_each(|problem| self.log(problem)),
            Err(err) => self.log(&format!("STORE_ERROR fixtures: {err}")),
        }
    }

    pub(super) fn build_fixture(
        &mut self,
        fixture: &Fixture,
        door: Door,
        tenancy: &Tenancy,
    ) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(fixture, door, tenancy));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Show the client that a door opened or closed.
    pub(super) fn build_door_moved(&mut self, id: u32, door: Door) -> Vec<Vec<u8>> {
        self.build_pose(id, door.is_open(), door.moves)
    }

    /// Show the client that something is on or off now. `moves` is how often it changed.
    pub(super) fn build_pose(&mut self, id: u32, is_on: bool, moves: u16) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&MovementSetObjectMovement {
            object_id: ObjectId(id),
            object_instance_sequence: INSTANCE_SEQUENCE,
            movement_data: MovementData::Type0(MovementDataType0 {
                object_movement_sequence: moves,
                object_server_control_sequence: moves,
                autonomous: 0,
                option_flags: MovementOption::None,
                stance: StanceMode::NonCombat,
                state: pose(switch(is_on)),
                sticky_object: None,
            }),
        });
        self.build_object_message(protocol::OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, &payload)
    }

    /// Use a door, a crystal or a lifestone. As in retail, the client is told that this is done
    /// after what came of it.
    pub(super) fn use_fixture(&mut self, now: f64, fixture: &Fixture) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        match &fixture.kind {
            Kind::Sign | Kind::House(_) => {}
            Kind::Lifestone => return self.start_attuning(now, fixture),
            Kind::Door => {
                if let Some(presence) = &self.presence {
                    presence.use_door(now, fixture);
                }
                outputs.extend(self.drain_mailbox());
            }
            Kind::Crystal(offer) => {
                outputs.extend(self.build_house_profile(fixture, offer));
            }
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::GameEvent;

    use super::*;

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(GameEvent::HouseHouseProfile as u32, 0x21D);
        assert_eq!(GameEvent::HouseHouseStatus as u32, 0x226);
        assert_eq!(WeenieError::BadParam as u32, 2);
        assert_eq!((Command::On as u32, Command::Off as u32), (0x0B, 0x0C));
        let open = encode_pose(switch(true));
        assert_eq!(open.list, [0, 0, 0x3D, 0, 2, 0, 0, 0, 0x0B, 0, 0, 0]);
    }
}
