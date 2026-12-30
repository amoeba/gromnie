//! Showing signs, doors, chests, houses and their crystals to the client, and using them.
//!
//! All of this is what retail servers sent in January 2017 about those of Evensong
//! Settlement, about lifestones, and about the chest in Holtburg.

use std::collections::HashMap;

use asheron_rs::enums::{
    Command, HouseBitfield, ItemType, MovementOption, ObjectDescriptionFlag, PhysicsState,
    Placement, PropertyBool, PropertyInt, PropertyString, RadarBehavior, RadarColor, Sound,
    StanceMode, Usable, WeenieError,
};
use asheron_rs::gameevents::{HouseHouseProfile, ItemSetAppraiseInfo};
use asheron_rs::messages::s2c::{ItemCreateObject, MovementSetObjectMovement};
use asheron_rs::types::{
    DataId, HousePayment, HouseProfile, InterpretedMotionState, MovementData, MovementDataType0,
    ObjectId, PHashTable, PackableList, PackedMotionCommand, PhysicsDesc, PublicWeenieDesc,
    RestrictionDB,
};

use super::Connection;
use super::examine::{int, properties, texts, with_bools};
use super::hooks;
use super::items::{ANIMATION_FRAME, BURDEN, VALUE};
use super::npcs::{
    CONTAINERS_CAPACITY, Creature, EFFECT_TABLE, ITEMS_CAPACITY, MOTION_TABLE, POSITION,
    RADAR_BEHAVIOR, RADAR_COLOR, SCALE, SETUP, SOUND_TABLE, USABLE, USE_RADIUS, describe_creature,
};
use super::portals::{MOVEMENT, stands};
use crate::chests::Chest;
use crate::fixtures::{Fixture, Kind};
use crate::houses::{Cost, Offer};
use crate::killers::Altar;
use crate::looks::tables::plain_description;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol;
use crate::world::altars::Answer;
use crate::world::homes::{Home, Tenancy};
use crate::world::hooks::Hung;
use crate::world::{Door, DoorUse};

// Which fields a PublicWeenieDesc has, from ACProtocol's protocol.xml. See those for
// NPCs.
pub(super) const OWNER: u32 = 0x200_0000;
const RESTRICTIONS: u32 = 0x400_0000;
const PHYSICS_SCRIPT: u32 = 0x800_0000;
/// A motion has a forward command: ACE's MovementStateFlag.ForwardCommand.
const FORWARD_COMMAND: u32 = 0x2;
/// How many commands follow is in the bits from this one on.
const ONE_COMMAND: u32 = 1 << 7;
/// The highest bit of a command's number says that it was the player's doing.
const MAX_COMMAND_NUMBER: u16 = 0x7FFF;

const HOUSE_SCALE: f32 = 0.1;
/// The effect that the client plays when a house doesn't let someone in: ACE's
/// `PlayScript.RestrictionEffectBlue`.
const RESTRICTION_EFFECT: u16 = 0x98;
/// Retail's `RestrictionDB` always had this version.
pub(super) const RESTRICTIONS_VERSION: u32 = 0x1000_0002;
/// In its flags, and in those of the guest list: everyone can go in. As in the captures of
/// an owner who opened and closed a house.
pub(super) const OPEN_HOUSE: u32 = 1;
/// The number of buckets for the table of who may go in, as an index in the client's list
/// (`asheron_rs::writers::BUCKET_SIZES`): 89. As in the captures.
const GUEST_BUCKETS: u32 = 3;

const DOOR_EFFECTS: u32 = 0x3400_002B;
const CRYSTAL_SCALE: f32 = 1.2;
const LIFESTONE_SOUNDS: u32 = 0x2000_0014;
const DARK_ALTAR_SOUNDS: u32 = 0x2000_0034;
const BRIGHT_ALTAR_SOUNDS: u32 = 0x2000_0035;
const CHEST_EFFECTS: u32 = 0x3400_002B;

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

pub(super) fn describe(
    fixture: &Fixture,
    door: Door,
    tenancy: &Tenancy,
    hung: &Hung,
) -> ItemCreateObject {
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
        positions_before: 0,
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
            body.state = fixture.state;
            body.state.set(PhysicsState::ETHEREAL, door.is_open);
            body.movement_buffer = Some(encode_pose(switch(door.is_open)));
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            body.sound_id = Some(DataId(fixture.sounds));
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
        Kind::Chest(chest) => {
            body.flags |= MOTION_TABLE | MOVEMENT | SOUND_TABLE | EFFECT_TABLE;
            body.state |= PhysicsState::REPORT_COLLISION | PhysicsState::GRAVITY;
            body.movement_buffer = Some(encode_pose(switch(door.is_open)));
            body.object_movement_sequence = door.moves;
            body.object_server_control_sequence = door.moves;
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            body.sound_id = Some(DataId(fixture.sounds));
            body.physics_script_id = Some(DataId(CHEST_EFFECTS));
            if fixture.scale != 1.0 {
                body.flags |= SCALE;
                body.scale = Some(fixture.scale);
            }
            desc.header |= ITEMS_CAPACITY | CONTAINERS_CAPACITY | VALUE | USE_RADIUS | BURDEN;
            desc.type_ = ItemType::CONTAINER;
            let can_open = !door.is_locked;
            desc.behavior.set(ObjectDescriptionFlag::OPENABLE, can_open);
            let capacity = chest.capacity();
            desc.items_capacity = Some(capacity.items);
            desc.container_capacity = Some(capacity.packs);
            desc.useability = Some(Usable::SOURCE_VIEWED | Usable::SOURCE_REMOTE);
            desc.value = Some(fixture.value);
            desc.burden = Some(fixture.burden as u16);
        }
        Kind::Hook(hook) => hooks::describe_hook(fixture, *hook, hung, body, desc),
        Kind::Altar(altar) => {
            body.flags |= MOTION_TABLE | MOVEMENT | SOUND_TABLE;
            body.state |= PhysicsState::GRAVITY;
            body.movement_buffer = Some(stands());
            body.object_movement_sequence = door.moves;
            body.object_server_control_sequence = door.moves;
            body.autonomous = Some(false);
            body.motion_id = Some(DataId(fixture.motions));
            let (sounds, does) = match altar {
                Altar::BaelZharon => {
                    // Only this one had it.
                    body.state |= PhysicsState::HAS_PHYSICS_BSP;
                    (DARK_ALTAR_SOUNDS, ObjectDescriptionFlag::PK_SWITCH)
                }
                Altar::Asheron => (BRIGHT_ALTAR_SOUNDS, ObjectDescriptionFlag::NPK_SWITCH),
            };
            body.sound_id = Some(DataId(sounds));
            desc.header |= USE_RADIUS | BURDEN;
            desc.behavior |= does;
            desc.burden = Some(fixture.burden as u16);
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
    let guests = guests.map(|id| {
        let right = match access.storage.contains(id) {
            true => WITH_STORAGE,
            false => WITHOUT_STORAGE,
        };
        (ObjectId(*id), right)
    });
    let table: HashMap<_, _> = residents.chain(guests).collect();
    RestrictionDB {
        version: RESTRICTIONS_VERSION,
        flags: if access.is_open { OPEN_HOUSE } else { 0 },
        monarch_id: ObjectId(0),
        permissions: PHashTable {
            packed_size: GUEST_BUCKETS << 24 | table.len() as u32,
            table,
        },
    }
}

/// `contents` is how much what's in it weighs. In the retail captures of January 2017, chests
/// in cottages had 6,000 units and that. `lock` is how hard it is to pick its lock now, if it
/// has one, and how likely the player is to do it, in percent.
pub(super) fn describe_examined(
    fixture: &Fixture,
    door: Door,
    tenancy: &Tenancy,
    contents: u32,
    lock: Option<[u32; 2]>,
) -> ItemSetAppraiseInfo {
    let lock = lock.map(|[resistance, chance]| {
        [
            (PropertyInt::ResistLockpick, int(resistance)),
            (PropertyInt::AppraisalLockpickSuccessPercent, int(chance)),
        ]
    });
    let worth = || {
        vec![
            (PropertyInt::Value, int(fixture.value)),
            (
                PropertyInt::EncumbranceVal,
                int(fixture.burden.saturating_add(contents)),
            ),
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
        // TODO: Retail also said the value, how hard the lock is and how likely the player could
        // pick it for doors in houses, which nobody ever saw locked.
        Kind::Door => {
            let (is_open, does) = (door.is_open, if door.is_open { "close" } else { "open" });
            let bools = [
                (PropertyBool::Open, is_open),
                (PropertyBool::Locked, door.is_locked),
            ];
            let usage = format!("Use this item to {does} it.");
            let answer = with_bools(fixture.id, bools, vec![(PropertyString::Use, usage)]);
            let Some(lock) = lock else {
                return answer;
            };
            let mut ints = vec![(PropertyInt::Value, int(fixture.value))];
            ints.extend(lock);
            let others = properties(fixture.id, ints, vec![]);
            ItemSetAppraiseInfo {
                flags: answer.flags | others.flags,
                int_properties: others.int_properties,
                ..answer
            }
        }
        // What's on it says more: see `hooks::describe_examined`.
        Kind::Hook(_) => {
            let bools = [(PropertyBool::Open, false)];
            let usage = "Use this item to open it and see its contents.";
            let strings = vec![
                (PropertyString::LongDesc, hooks::owned_by(tenancy)),
                (PropertyString::Use, usage.into()),
            ];
            let others = properties(fixture.id, worth(), vec![]);
            let answer = with_bools(fixture.id, bools, strings);
            ItemSetAppraiseInfo {
                flags: answer.flags | others.flags,
                int_properties: others.int_properties,
                ..answer
            }
        }
        Kind::Chest(Chest::Storage { .. }) => {
            let bools = [
                (PropertyBool::Open, door.is_open),
                (PropertyBool::Locked, false),
            ];
            let does = match door.is_open {
                true => "close it",
                false => "open it and see its contents",
            };
            let owner = tenancy.home.as_ref();
            let owner = owner.map(|home| format!("Owned by {}\n", home.house.owner_name));
            let strings = vec![
                (PropertyString::LongDesc, owner.unwrap_or_default()),
                (PropertyString::Use, format!("Use this item to {does}.")),
            ];
            let others = properties(fixture.id, worth(), vec![]);
            let answer = with_bools(fixture.id, bools, strings);
            ItemSetAppraiseInfo {
                flags: answer.flags | others.flags,
                int_properties: others.int_properties,
                ..answer
            }
        }
        // Nothing about a lock, as it has none.
        Kind::Chest(Chest::Refilling(_)) => {
            let bools = [(PropertyBool::Open, door.is_open)];
            let usage = "Use this item to open it and see its contents.";
            let strings = vec![(PropertyString::Use, usage.to_string())];
            let others = properties(fixture.id, worth(), vec![]);
            let answer = with_bools(fixture.id, bools, strings);
            ItemSetAppraiseInfo {
                flags: answer.flags | others.flags,
                int_properties: others.int_properties,
                ..answer
            }
        }
        Kind::Chest(Chest::Treasure(_)) => {
            let mut ints = worth();
            ints.extend(lock.into_iter().flatten());
            let bools = [
                (PropertyBool::Open, door.is_open),
                (PropertyBool::Locked, door.is_locked),
            ];
            let usage = "Use this item to open it and see its contents.";
            let strings = vec![(PropertyString::Use, usage.to_string())];
            let others = properties(fixture.id, ints, vec![]);
            let answer = with_bools(fixture.id, bools, strings);
            ItemSetAppraiseInfo {
                flags: answer.flags | others.flags,
                int_properties: others.int_properties,
                ..answer
            }
        }
        Kind::Altar(_) => {
            let text = vec![(PropertyString::ShortDesc, fixture.text.clone())];
            properties(fixture.id, worth(), text)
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

    /// A hook looks like what hangs there, with its colors and textures, and some chests have
    /// textures of their own.
    pub(super) fn describe_fixture(
        &self,
        fixture: &Fixture,
        door: Door,
        tenancy: &Tenancy,
        hung: &Hung,
    ) -> ItemCreateObject {
        let mut object = describe(fixture, door, tenancy, hung);
        let look = match hung.stack() {
            Some(it) => self.world.item_look(&it.definition),
            None => self.world.fixture_look(fixture),
        };
        if let Some(look) = look {
            object.object_description = look;
        }
        object
    }

    pub(super) fn build_fixture(
        &mut self,
        fixture: &Fixture,
        door: Door,
        tenancy: &Tenancy,
        hung: &Hung,
    ) -> Vec<Vec<u8>> {
        let object = self.describe_fixture(fixture, door, tenancy, hung);
        let payload = protocol::encode_message(&object);
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Show the client that a door opened or closed.
    pub(super) fn build_door_moved(&mut self, id: u32, door: Door) -> Vec<Vec<u8>> {
        self.build_pose(id, door.is_open, door.moves)
    }

    /// Show the client that something is on or off now. `moves` is how often it changed.
    pub(super) fn build_pose(&mut self, id: u32, is_on: bool, moves: u16) -> Vec<Vec<u8>> {
        self.build_fixture_motion(id, moves, pose(switch(is_on)))
    }

    fn build_fixture_motion(
        &mut self,
        id: u32,
        moves: u16,
        state: InterpretedMotionState,
    ) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&MovementSetObjectMovement {
            object_id: ObjectId(id),
            object_instance_sequence: INSTANCE_SEQUENCE,
            movement_data: MovementData::Type0(MovementDataType0 {
                object_movement_sequence: moves,
                object_server_control_sequence: moves,
                autonomous: 0,
                option_flags: MovementOption::None,
                stance: StanceMode::NonCombat,
                state,
                sticky_object: None,
            }),
        });
        self.build_object_message(protocol::OPCODE_MOVEMENT_SET_OBJECT_MOVEMENT, &payload)
    }

    /// Show the client that someone used an altar, for the nth time.
    pub(super) fn build_altar_used(&mut self, id: u32, uses: u16, answer: Answer) -> Vec<Vec<u8>> {
        let moves = InterpretedMotionState {
            flags: ONE_COMMAND,
            forward_command: None,
            commands: vec![PackedMotionCommand {
                command_id: match answer {
                    Answer::Helps => Command::Twitch1,
                    Answer::Abhors => Command::Twitch2,
                },
                packed_sequence: uses & MAX_COMMAND_NUMBER,
                speed: 1.0,
            }],
            ..pose(Command::Ready)
        };
        self.build_fixture_motion(id, uses, moves)
    }

    /// Use a door, a crystal, a lifestone or an altar. As in retail, the client is told that this is done
    /// after what came of it.
    pub(super) fn use_fixture(&mut self, now: f64, fixture: &Fixture) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        match &fixture.kind {
            // Chests and hooks are in `containers`.
            Kind::Sign | Kind::House(_) | Kind::Chest(_) | Kind::Hook(_) => {}
            Kind::Lifestone => return self.start_attuning(now, fixture),
            Kind::Altar(altar) => return self.start_praying(now, fixture, *altar),
            Kind::Door => {
                let presence = self.presence.as_ref();
                let used = presence.and_then(|it| it.use_door(now, fixture));
                outputs.extend(self.drain_mailbox());
                if used == Some(DoorUse::Locked) {
                    // Retail said this about all doors, whatever their names were.
                    outputs.extend(self.build_use_done(WeenieError::None));
                    outputs.extend(self.build_status("The door is locked!"));
                    outputs.extend(self.build_sound_of(fixture.id, Sound::OpenFailDueToLock, 1.0));
                    return outputs;
                }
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

    use std::collections::BTreeMap;
    use std::io::Cursor;

    use asheron_rs::readers::ACDataType;

    use super::*;
    use crate::items::definitions;
    use crate::looks::clothing::Clothing;
    use crate::looks::tables::Changes;
    use crate::ownership::{Access, OwnedHouse};
    use crate::protocol::encode_message;
    use crate::treasure::AllDetails;

    /// Pathwarden Thorolf's chest in the retail captures, without the opcode.
    const CHEST: &str = "72409B7A1100000003980100180400000C00000000003D00020000000C000000000000002200B4A90000C6420000EC410000BC420000803F00000000000000000000000004000009210000202B0000347C00000216000C000000000000000C0000000000B45F00003E0020001800416C757669616E205061746877617264656E204368657374000000804983201000020000140000000000780AC4090000300000000000803F1C3E";

    /// One of the chests in the Cave of Alabree, which was closed.
    const OPEN_CHEST: &str = "142016701100000003980100180400000C00000000003D00020000000C000000000000009C016201986EC74083AF40C20000404140C764BF00000000000000007BC0E5BE04000009210000202B0000347C00000201000200000000000000020000000000A90100003E0020000500436865737400810720100002000015000000780AC4090000300000000000803F0924";

    /// The chest in a cottage of Evensong Settlement that nobody owned, with
    /// nothing in it, from the same.
    const STORAGE: &str = "10302B7B1100000003980100180400000C00000000003D00020000000C000000000000000601B3B2993B1E424EA219438300E04208D44FBF0000000000000000277A153F04000009210000202B000034970A000200000200000000000000020000000000775300003E002000070053746F72616765000000D7258D2100020000150000001A01C8000000300000000000803F7017";

    /// The Storage Chest in the Asuger Temple, locked and with the spherule in it, from the same.
    const STORAGE_CHEST: &str = "31B0107011000602006E0A6E1E006F0A6D1E00700A6C1E016E0A6E1E016F0A6D1E01700A6C1E008F0501920583980100180400000C00000000003D00020000000C000000000000003E010B0187560B43F47D25C2000040C15A836C3F00000000000000002BEFC3BE04000009210000202B0000347C0000026666E63F01000200000000000000020000000000B10000003E0020000D0053746F72616765204368657374006138D3230002000014000000780AC8000000300000000000803F0618";

    /// Two altars of the same kinds as those in Hotel Swank, but somewhere else.
    const ALTARS: [&str; 2] = [
        "20901F701100000003880100100401000800000000003D000000000000000000DF01F9016ABC4442000070C23CDF3F41F30435BF0000000000000000F30435BF2E000009340000205903000201000100000000000000010000000000BB010000300020001400416C746172206F66204261656C275A6861726F6E000056034F138000000014040000200000000000A04032000000",
        "03D01F701100000003880100100400000800000000003D0000000000000000000201FD010000B4420000DCC2F4FDBFC1F30435BF0000000000000000F30435BF2D000009350000204E03000201000100000000000000010000000000CE050000300020001000416C746172206F662041736865726F6E000057034F138000000014080000200000000000A04064000000",
    ];

    /// The Armory Door in the Cave of Alabree while it's closed, from the same.
    const ARMORY_DOOR: &str = "122016701100000003980100180001000C00000000003D00020000000C000000000000008E0162010000B44200401BC30000C0400000803F00000000000000000000000016000009220000202B0000344F020002010002000000000000000200000000006C020000300000000B0041726D6F727920446F6F72000000A613171380000000141000002000000000000040";

    /// The locked door in the Holtburg Dungeon and the sarcophagus behind it, from the same.
    const LOCKED_DOOR: &str = "06601F701100000003980100180001000C00000000003D00020000000C000000000000002701F6010000DC4200402FC3000090C10000803F00000000000000000000000016000009220000202B000034810200020100020000000000000002000000000047010000300000000400446F6F7200001205121480000000141000002000000000000040";
    const SARCOPHAGUS: &str = "9B601F701100000003980100180400000C00000000003D00020000000C000000000000002F01F6012F5DDD422D3255C3000090C1F30435BF0000000000000000F30435BF24000009250000202B000034CE00000201000200000000000000020000000000470100003E0020000B00536172636F706861677573000000DE12C7120002000015000000780AC8000000300000000000803F9617";

    /// The client drops those that aren't in the order of its buckets.
    #[test]
    fn who_may_go_in_is_in_the_order_of_a_retail_server() {
        // From the same captures. The IDs were moved by a multiple of 89, so they aren't
        // those of real players but stay in their buckets. The first two share one.
        let retail = [
            (0x5001_84D7, 1),
            (0x5001_3A71, 1),
            (0x5001_AC7D, 1),
            (0x5001_55A3, 1),
            (0x5000_C4AE, 0),
            (0x5000_0053, 1),
            (0x5001_AC4B, 1),
            (0x5001_834E, 1),
            (0x5001_8463, 1),
            (0x5001_63B7, 1),
            (0x5001_3A60, 1),
            (0x5001_3A62, 1),
        ];
        let ids = |right| {
            let ids = retail.iter().filter(move |it| it.1 == right);
            ids.map(|it| it.0)
        };
        let home = Home {
            house: OwnedHouse {
                house: 130,
                owner: 0x5000_0001,
                owner_name: "Ari".into(),
                account: "ari".into(),
                bought_at: 0,
                rent_since: 0,
                rent_paid: 0,
                access: Access {
                    guests: ids(0).map(|id| (id, "Bo".into())).collect(),
                    ..Access::default()
                },
            },
            residents: ids(1).collect(),
        };
        let start = [RESTRICTIONS_VERSION, 0, 0, 0x0300_000C];
        let entries = retail.iter().flat_map(|(id, right)| [*id, *right]);
        let expected: Vec<_> = start.into_iter().chain(entries).collect();
        for _ in 0..20 {
            let bytes = encode_message(&restrictions(Some(&home)));
            let sent = bytes.chunks(4).map(|it| it.try_into().unwrap());
            assert_eq!(sent.map(u32::from_le_bytes).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn the_armory_door_looks_as_in_retail() {
        let (ours, retail) = compare(ARMORY_DOOR, Door::default());
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
        let open = Door {
            is_open: true,
            ..Door::default()
        };
        // The same number as in the capture where it was open: players can go through.
        let (ours, _) = compare(ARMORY_DOOR, open);
        assert_eq!(ours.physics_description.state.bits(), 0x0001_001C);
    }

    #[test]
    fn what_can_be_picked_looks_as_in_retail() {
        let locked = Door {
            is_locked: true,
            ..Door::default()
        };
        let (ours, retail) = compare(LOCKED_DOOR, locked);
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
        let (mut ours, mut retail) = compare(SARCOPHAGUS, Door::default());
        // Somebody had unlocked it. What's in it counts too, and that wasn't the same each time.
        let burden = &mut retail.weenie_description.burden;
        assert_eq!(burden.take(), Some(6038));
        assert_eq!(ours.weenie_description.burden.take(), Some(6000));
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }

    #[test]
    fn altars_look_as_in_retail() {
        for (altar, id) in ALTARS.into_iter().zip([0x7018_A10B, 0x7018_A10C]) {
            let mut retail = parse(altar);
            retail.object_id = ObjectId(id);
            let (mut ours, retail) = compare_with(retail, Door::default());
            // The server rounds which way something faces.
            ours.physics_description.position = retail.physics_description.position.clone();
            assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
        }
    }

    fn parse(message: &str) -> ItemCreateObject {
        let bytes: Vec<u8> = (0..message.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&message[at..at + 2], 16).unwrap())
            .collect();
        ItemCreateObject::read(&mut Cursor::new(&bytes)).unwrap()
    }

    /// How this looks to a client, and what a retail server sent for the same object.
    /// Each server counts how often it changed, so those numbers are made the same.
    fn compare(retail: &str, door: Door) -> (ItemCreateObject, ItemCreateObject) {
        compare_with(parse(retail), door)
    }

    fn compare_with(retail: ItemCreateObject, door: Door) -> (ItemCreateObject, ItemCreateObject) {
        let items = definitions::by_class(definitions::temporary());
        let mut fixtures = crate::fixtures::temporary().into_iter();
        let fixture = fixtures.find(|it| it.id == retail.object_id.0).unwrap();
        let fixture = fixture.fixture(&items, &AllDetails::new()).unwrap();
        let mut ours = describe(&fixture, door, &Tenancy::default(), &Hung::default());
        let theirs = &retail.physics_description;
        let body = &mut ours.physics_description;
        body.object_position_sequence = theirs.object_position_sequence;
        body.object_movement_sequence = theirs.object_movement_sequence;
        body.object_server_control_sequence = theirs.object_server_control_sequence;
        body.object_instance_sequence = theirs.object_instance_sequence;
        (ours, retail)
    }

    #[test]
    fn chests_look_as_in_retail() {
        let locked = Door {
            is_locked: true,
            ..Door::default()
        };
        let (ours, mut retail) = compare(CHEST, locked);
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));

        // They could be opened after that.
        let (ours, _) = compare(CHEST, Door::default());
        retail.weenie_description.behavior |= ObjectDescriptionFlag::OPENABLE;
        assert_eq!(ours.weenie_description, retail.weenie_description);
    }

    #[test]
    fn a_chest_without_a_lock_looks_as_in_retail() {
        let (mut ours, mut retail) = compare(OPEN_CHEST, Door::default());
        // What's in it counts too, and that wasn't the same each time.
        let burden = &mut retail.weenie_description.burden;
        assert!(burden.take() > Some(9000));
        assert_eq!(ours.weenie_description.burden.take(), Some(9000));
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }

    /// It's bigger than its setup, and has textures and parts of its own. Here, those come
    /// from the client's file, which `clothing` says it has.
    #[test]
    fn the_storage_chest_looks_as_in_retail() {
        let locked = Door {
            is_locked: true,
            ..Door::default()
        };
        let (mut ours, mut retail) = compare(STORAGE_CHEST, locked);
        // The spherule's 150 were in it.
        let burden = &mut retail.weenie_description.burden;
        assert_eq!(burden.take(), Some(6150));
        assert_eq!(ours.weenie_description.burden.take(), Some(6000));
        let texture = |part, old: u32, new: u32| (part, 0x0500_0000 | old, 0x0500_0000 | new);
        let changes = Changes {
            textures: (0..2)
                .flat_map(|part| {
                    [(0xA6E, 0x1E6E), (0xA6F, 0x1E6D), (0xA70, 0x1E6C)]
                        .map(|(old, new)| texture(part, old, new))
                })
                .collect(),
            parts: vec![(0, 0x0100_058F), (1, 0x0100_0592)],
        };
        let clothing = Clothing {
            fits: [(0x0200_007C, changes)].into(),
            colors: BTreeMap::new(),
        };
        ours.object_description = clothing.describe_setup(0x0200_007C).unwrap();
        // The order doesn't matter: each changes something else.
        for looks in [&mut ours, &mut retail].map(|it| &mut it.object_description) {
            looks
                .tm_changes
                .sort_by_key(|it| (it.part_index, it.old_tex_id.0));
            looks.ap_changes.sort_by_key(|it| it.part_index);
        }
        // The server rounds which way something faces.
        ours.physics_description.position = retail.physics_description.position.clone();
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }

    #[test]
    fn the_chest_in_a_house_looks_as_in_retail() {
        let (ours, retail) = compare(STORAGE, Door::default());
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }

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
