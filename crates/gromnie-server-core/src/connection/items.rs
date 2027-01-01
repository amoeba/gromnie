//! Telling the client about the items that its character has, and moving them.

use std::collections::BTreeMap;
use std::io::Cursor;

use asheron_rs::enums::{
    AmmoType, ContainerProperties, CoverageMask, EquipMask, GameEvent, GameMessageGroup,
    IconHighlight, ItemType, ObjectDescriptionFlag, ParentLocation, PhysicsState, Placement,
    PropertyInstanceId, PropertyInt, S2CMessage, Sound, Usable, WeenieError,
};
use asheron_rs::gameactions::{
    InventoryDropItem, InventoryGetAndWieldItem, InventoryPutItemInContainer,
    InventoryStackableMerge, InventoryStackableSplitTo3D, InventoryStackableSplitToContainer,
};
use asheron_rs::gameevents::{
    CharacterServerSaysAttemptFailed, CommunicationWeenieError, ItemOnViewContents,
    ItemServerSaysContainId, ItemServerSaysMoveItem, ItemWearItem,
};
use asheron_rs::messages::s2c::{
    InventoryPickupEvent, ItemCreateObject, ItemParentEvent, ItemServerSaysRemove,
    ItemUpdateStackSize, QualitiesPrivateUpdateInt, QualitiesUpdateInstanceId, QualitiesUpdateInt,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{
    ContentProfile, DataId, Frame, InventoryPlacement, LandcellId, ObjDesc, ObjectId, PackableList,
    PackedDWORD, PhysicsDesc, PublicWeenieDesc, Quaternion, SpellId, Vector3,
};

use super::Connection;
use super::errands::Task;
use super::hand_ins::Talk;
use super::hooks::{check_hook, hook_type};
use super::item_spells::{Effects, PutOn};
use crate::cloaks;
use crate::experience::CharacterStats;
use crate::items::moves::{Inventory, Position, Refusal};
use crate::items::placements::PlacedQuest;
use crate::items::store::Moved;
use crate::items::{
    ELSEWHERE, Item, Move, NOCKED, ON_GROUND, Own, Spot, Stack, WORN, carried, definitions, hand,
};
use crate::looks::clothing::worn_clothes;
use crate::movement::{self, INSTANCE_SEQUENCE};
use crate::protocol;
use crate::stamps::{StampChange, duration, time_left};
use crate::world::ItemSpells;
use crate::world::character_locks::CharacterLocks;
use crate::world::errands::Goal;
use crate::world::gifts::Deliveries;
use crate::world::ground::{OutOfReach, Turn};
use crate::world::holding::Held;
use crate::world::{Delivery, Presence, World};

// Which fields a PhysicsDesc has. asheron-rs has no names for them. These are
// from ACE's PhysicsDescriptionFlag.cs.
const SETUP: u32 = 0x1;
const SCALE: u32 = 0x80;
const SOUND_TABLE: u32 = 0x800;
const EFFECT_TABLE: u32 = 0x1000;
const PARENT: u32 = 0x20;
const POSITION: u32 = 0x8000;
pub(super) const ANIMATION_FRAME: u32 = 0x2_0000;

// Which fields a PublicWeenieDesc has. asheron-rs has no names for them either.
// These are from ACProtocol's protocol.xml, and ACE's WeenieHeaderFlag has the same.
const PLURAL_NAME: u32 = 0x1;
const ITEMS_CAPACITY: u32 = 0x2;
pub(super) const VALUE: u32 = 0x8;
const USABLE: u32 = 0x10;
const USE_RADIUS: u32 = 0x20;
const ICON_EFFECTS: u32 = 0x80;
const AMMUNITION_TYPE: u32 = 0x100;
const COMBAT_USE: u32 = 0x200;
const STRUCTURE: u32 = 0x400;
const MAX_STRUCTURE: u32 = 0x800;
const STACK_SIZE: u32 = 0x1000;
const MAX_STACK_SIZE: u32 = 0x2000;
const CONTAINER: u32 = 0x4000;
const WIELDER: u32 = 0x8000;
const VALID_SLOTS: u32 = 0x1_0000;
const SLOTS: u32 = 0x2_0000;
const COVERAGE: u32 = 0x4_0000;
const TARGET_TYPE: u32 = 0x8_0000;
pub(super) const BURDEN: u32 = 0x20_0000;
pub(super) const SPELL: u32 = 0x40_0000;
const WORKMANSHIP: u32 = 0x100_0000;
/// Which hooks it can hang on, or what kind of hook it is.
pub(super) const HOOK_TYPE: u32 = 0x1000_0000;
const ICON_OVERLAY: u32 = 0x4000_0000;
const MATERIAL: u32 = 0x8000_0000;
/// In the second header, which `ObjectDescriptionFlag` says whether there is.
const ICON_UNDERLAY: u32 = 0x1;
const COOLDOWN_ID: u32 = 0x2;
const COOLDOWN_DURATION: u32 = 0x4;

/// How many times as much as `Augmentations::capacity` a character can carry at most, as in ACE. Up
/// to that capacity, it doesn't slow them down. Retail refused
/// to let someone pick up too much, too (`WeenieError::YouAreTooEncumbered`).
const MAX_LOAD: u32 = 3;

pub(super) fn container_type(item: &Item) -> ContainerProperties {
    match item.stack.capacity() {
        Some(_) => ContainerProperties::Container,
        None if item.stack.takes_pack_slot() => ContainerProperties::Foci,
        None => ContainerProperties::None,
    }
}

/// The list of what's in a player's main pack, as in Login_PlayerDescription.
/// It's also what's in a pack, as in Item_OnViewContents.
pub(super) fn content_profile<'a>(
    items: impl Iterator<Item = &'a Item>,
) -> PackableList<ContentProfile> {
    let items = items.map(|item| ContentProfile {
        object_id: ObjectId(item.id),
        container_type: container_type(item),
    });
    let list: Vec<_> = items.collect();
    PackableList {
        count: list.len() as u32,
        list,
    }
}

/// What the character wears and holds, as in Login_PlayerDescription.
pub(super) fn worn_items(items: &Inventory) -> Vec<InventoryPlacement> {
    let worn = items.contents(WORN).map(|item| InventoryPlacement {
        object_id: ObjectId(item.id),
        location: EquipMask::from_bits_retain(item.place),
        priority: CoverageMask::from_bits_retain(item.stack.definition.coverage.unwrap_or(0)),
    });
    worn.collect()
}

/// The client gets totals as signed numbers.
fn total(numbers: impl Iterator<Item = u32>) -> i32 {
    let total = numbers.fold(0, u32::saturating_add);
    i32::try_from(total).unwrap_or(i32::MAX)
}

pub(super) fn burdens<'a>(items: impl Iterator<Item = &'a Item>) -> impl Iterator<Item = u32> {
    items.map(|item| item.stack.burden())
}

/// How much all of it weighs, in burden units.
pub(super) fn total_burden<'a>(items: impl Iterator<Item = &'a Item>) -> i32 {
    total(burdens(items))
}

/// How much each stack of coins is worth.
fn coins(items: &[Item]) -> impl Iterator<Item = u32> {
    let coins = items
        .iter()
        .filter(|item| item.stack.definition.kind == ItemType::MONEY.bits());
    coins.map(|item| item.stack.value())
}

/// How much all of the coins are worth. The client shows it next to a stack of
/// them.
pub(super) fn total_coins(items: &[Item]) -> i32 {
    total(coins(items))
}

/// The burden and worth in coins of each item that the player carries, by ID, as
/// far as their client knows. News of a gift can arrive after news of what was
/// stored later, so it only brings the item, not what everything weighs then.
#[derive(Debug, Default)]
pub(crate) struct Load(BTreeMap<u32, (u32, u32)>);

impl Load {
    pub(super) fn new(items: &[Item]) -> Self {
        let mut load = Self::default();
        items.iter().for_each(|item| load.add(item));
        load
    }

    /// Adding an item again changes nothing.
    pub(super) fn add(&mut self, item: &Item) {
        let coins = coins(std::slice::from_ref(item)).sum();
        self.0.insert(item.id, (item.stack.burden(), coins));
    }

    pub(super) fn has(&self, id: u32) -> bool {
        self.0.contains_key(&id)
    }

    /// What these items weigh and how many coins they are, as far as they're there.
    pub(super) fn of(&self, ids: impl Iterator<Item = u32>) -> (i32, i32) {
        let items: BTreeMap<_, _> = ids.filter_map(|id| Some((id, *self.0.get(&id)?))).collect();
        let part = Self(items);
        (part.burden(), part.coins())
    }

    /// Returns whether it was there.
    fn remove(&mut self, id: u32) -> bool {
        self.0.remove(&id).is_some()
    }

    pub(super) fn burden(&self) -> i32 {
        total(self.0.values().map(|(burden, _)| *burden))
    }

    pub(super) fn coins(&self) -> i32 {
        total(self.0.values().map(|(_, coins)| *coins))
    }
}

/// Where an item is, as the client is told.
pub(super) enum Place {
    /// In this container.
    In(u32),
    /// On the ground, and the number of the message that says so.
    At(movement::Position, u16),
    /// Worn or held by this character in these slots. If it's known where they
    /// stand, that's with it, and so is the number of the message. The second to last
    /// part is where they hold it, if it's in a hand.
    On(
        u32,
        EquipMask,
        Option<movement::Position>,
        Option<(ParentLocation, Placement)>,
        u16,
    ),
}

/// What the client needs to know about an item. The fields are those that retail
/// servers sent. `contents` is the burden of what's in it.
/// The value of that doesn't count: retail's packs that weighed up to 13481
/// still had a value of 65, the same as empty ones.
pub(super) fn describe(item: &Item, place: Place, contents: u32) -> ItemCreateObject {
    let stack = &item.stack;
    let definition = &*stack.definition;
    // A pack can weigh more than the message has room for.
    let burden = u16::try_from(stack.burden().saturating_add(contents)).unwrap_or(u16::MAX);
    let burden = Some(burden).filter(|burden| *burden > 0);
    let is_stack = definition.max_stack > 1 || stack.amount > 1;
    let (mut container, mut wielder, mut slots, mut held) = (None, None, None, None);
    let (mut spot, mut sequence) = (None, 0);
    match place {
        Place::In(id) => container = Some(ObjectId(id)),
        Place::At(position, number) => (spot, sequence) = (Some(position), number),
        Place::On(id, at, position, hand, number) => {
            sequence = number;
            (wielder, slots, held) = (Some(ObjectId(id)), Some(at), hand);
            spot = position.filter(|_| held.is_some());
        }
    }
    let parent = wielder.filter(|_| held.is_some());
    let (location, placement) = held.unzip();

    let when = |there: bool, flag: u32| if there { flag } else { 0 };
    let physics_flags = SETUP
        | ANIMATION_FRAME
        | when(definition.sounds.is_some(), SOUND_TABLE)
        | when(definition.effects.is_some(), EFFECT_TABLE)
        | when(definition.scale.is_some(), SCALE)
        | when(parent.is_some(), PARENT)
        | when(spot.is_some(), POSITION);
    let combat_use = definition.combat_use.and_then(|n| n.try_into().ok());
    let uses = stack.uses();
    // In the captures, essences without any charges had none in here.
    let structure = uses.map(|(left, _)| left).filter(|left| *left > 0);
    let value = Some(stack.value()).filter(|value| *value > 0);
    let material = stack.own.as_ref().and_then(Own::material);
    let workmanship = stack.average_workmanship();
    let header = when(value.is_some(), VALUE)
        | when(workmanship.is_some(), WORKMANSHIP)
        | when(material.is_some(), MATERIAL)
        | when(container.is_some(), CONTAINER)
        | when(wielder.is_some(), WIELDER)
        | when(slots.is_some(), SLOTS)
        | when(definition.slots.is_some(), VALID_SLOTS)
        | when(definition.coverage.is_some(), COVERAGE)
        | when(definition.ammunition_type.is_some(), AMMUNITION_TYPE)
        | when(combat_use.is_some(), COMBAT_USE)
        | when(structure.is_some(), STRUCTURE)
        | when(uses.is_some(), MAX_STRUCTURE)
        | when(is_stack, STACK_SIZE | MAX_STACK_SIZE)
        | when(definition.items_capacity.is_some(), ITEMS_CAPACITY)
        | when(definition.plural.is_some(), PLURAL_NAME)
        | when(definition.usable.is_some(), USABLE)
        | when(definition.use_radius.is_some(), USE_RADIUS)
        | when(definition.target_kind.is_some(), TARGET_TYPE)
        | when(stack.icon_effects().is_some(), ICON_EFFECTS)
        | when(definition.icon_overlay.is_some(), ICON_OVERLAY)
        | when(definition.hooks.is_some(), HOOK_TYPE)
        | when(definition.spell.is_some(), SPELL)
        | when(burden.is_some(), BURDEN);
    let mut behavior = ObjectDescriptionFlag::from_bits_retain(definition.behavior);
    let header2 = when(definition.icon_underlay.is_some(), ICON_UNDERLAY)
        | when(definition.cooldown_id.is_some(), COOLDOWN_ID)
        | when(definition.cooldown.is_some(), COOLDOWN_DURATION);
    let header2 = Some(header2).filter(|flags| *flags != 0);
    behavior.set(
        ObjectDescriptionFlag::INCLUDES_SECOND_HEADER,
        header2.is_some(),
    );

    ItemCreateObject {
        object_id: ObjectId(item.id),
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
            flags: physics_flags,
            state: PhysicsState::ETHEREAL | PhysicsState::IGNORE_COLLISION | PhysicsState::GRAVITY,
            movement_buffer: None,
            autonomous: None,
            animation_frame: Some(placement.unwrap_or(Placement::Resting) as u32),
            position: spot.map(position),
            motion_id: None,
            sound_id: definition.sounds.map(DataId),
            physics_script_id: definition.effects.map(DataId),
            setup_id: Some(DataId(definition.setup_id)),
            parent_id: parent,
            parent_location: location,
            children: None,
            scale: definition.scale,
            friction: None,
            elasticity: None,
            translucency: None,
            velocity: None,
            acceleration: None,
            omega: None,
            default_script: None,
            default_script_intensity: None,
            object_position_sequence: sequence,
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
            name: definition.name.clone(),
            weenie_class_id: PackedDWORD(definition.class),
            icon: PackedDWORD(definition.icon),
            type_: ItemType::from_bits_retain(definition.kind),
            behavior,
            header2,
            plural_name: definition.plural.clone(),
            items_capacity: definition.items_capacity,
            container_capacity: None,
            ammunition_type: definition.ammunition_type.map(AmmoType::from_bits_retain),
            value,
            useability: definition.usable.map(Usable::from_bits_retain),
            use_radius: definition.use_radius,
            target_type: definition.target_kind.map(ItemType::from_bits_retain),
            effects: stack.icon_effects().map(IconHighlight::from_bits_retain),
            combat_use,
            structure,
            max_structure: uses.map(|(_, max)| max),
            stack_size: is_stack.then_some(stack.amount),
            max_stack_size: is_stack.then_some(definition.max_stack),
            container_id: container,
            wielder_id: wielder,
            valid_slots: definition.slots.map(EquipMask::from_bits_retain),
            slot: slots,
            priority: definition.coverage.map(CoverageMask::from_bits_retain),
            blip_color: None,
            radar_enum: None,
            physics_script: None,
            workmanship,
            burden,
            spell_id: definition.spell.map(SpellId),
            owner_id: None,
            restrictions: None,
            hook_item_types: None,
            monarch_id: None,
            hook_type: hook_type(definition),
            icon_overlay: definition.icon_overlay.map(PackedDWORD),
            icon_underlay: definition.icon_underlay.map(PackedDWORD),
            material,
            cooldown_id: definition.cooldown_id.map(Into::into),
            // asheron-rs has a `u64` here, as in ACProtocol, but retail sent an `f64`: 30.0 for
            // Blackmoor's Favor. Both are 8 bytes, so these are its bits, until that's fixed: #187.
            cooldown_duration: definition.cooldown.map(|it| f64::from(it).to_bits()),
            pet_owner_id: None,
        },
    }
}

fn position(spot: movement::Position) -> asheron_rs::types::Position {
    let [x, y, z] = spot.origin;
    let [w, turn] = spot.heading;
    asheron_rs::types::Position {
        landcell: LandcellId(spot.cell),
        frame: Frame {
            origin: Vector3 { x, y, z },
            orientation: Quaternion {
                w,
                x: 0.0,
                y: 0.0,
                z: turn,
            },
        },
    }
}

/// What a client can ask for.
#[derive(Debug)]
pub(super) enum Request {
    Drop(InventoryDropItem),
    SplitToGround(InventoryStackableSplitTo3D),
    Put(InventoryPutItemInContainer),
    Merge(InventoryStackableMerge),
    Split(InventoryStackableSplitToContainer),
    Wear(InventoryGetAndWieldItem),
}

impl Request {
    /// The item that the client waits for.
    pub(super) fn item(&self) -> u32 {
        match self {
            Self::Drop(drop) => drop.object_id.0,
            Self::SplitToGround(split) => split.object_id.0,
            Self::Put(put) => put.object_id.0,
            Self::Merge(merge) => merge.object_id.0,
            Self::Split(split) => split.object_id.0,
            Self::Wear(wear) => wear.object_id.0,
        }
    }

    /// The other stack, or what something goes into.
    pub(super) fn target(&self) -> Option<u32> {
        match self {
            Self::Drop(_) | Self::SplitToGround(_) | Self::Wear(_) => None,
            Self::Put(put) => Some(put.container_id.0),
            Self::Merge(merge) => Some(merge.target_id.0),
            Self::Split(split) => Some(split.container_id.0),
        }
    }

    /// Every item that it would change, and the pack that something goes into.
    fn changes(&self) -> impl Iterator<Item = u32> {
        std::iter::once(self.item()).chain(self.target())
    }

    pub(super) fn drops(&self) -> bool {
        matches!(self, Self::Drop(_) | Self::SplitToGround(_))
    }
}

/// How the client calls a pack. The main one has the character's ID.
pub(super) fn container_id(container: u32, owner: u32) -> u32 {
    match container {
        0 => owner,
        container => container,
    }
}

/// How much a character with these stats can carry.
pub(super) fn burden_limit(stats: &CharacterStats) -> i32 {
    let strength = stats.attribute(0);
    let max = strength.saturating_mul(stats.augmentations.capacity() * MAX_LOAD);
    i32::try_from(max).unwrap_or(i32::MAX)
}

pub(super) fn reason(refusal: Refusal) -> WeenieError {
    match refusal {
        Refusal::NotCarried => WeenieError::IllegalInventoryTransaction,
        Refusal::BadContainer => WeenieError::BadContain,
        Refusal::BadAmount => WeenieError::BadParam,
        Refusal::DifferentStacks => WeenieError::YouCannotMergeDifferentStacks,
        // Only for gifts, which have an error with a name for it
        Refusal::TheirsFull => WeenieError::BadContain,
        Refusal::NotEmpty => WeenieError::TradeNonEmptyContainer,
        Refusal::WrongSlots => WeenieError::InvalidInventoryLocation,
        Refusal::SlotsInUse => WeenieError::ConflictingInventoryLocation,
        Refusal::Attuned => WeenieError::AttunedItem,
    }
}

fn lying(items: &[Item]) -> Vec<Item> {
    let lying = items.iter().filter(|item| item.container == ON_GROUND);
    lying.cloned().collect()
}

/// Read what a client sent, if it's complete.
pub(super) fn parse<T: ACDataType>(action_data: &[u8]) -> Option<T> {
    T::read(&mut Cursor::new(action_data)).ok()
}

impl Connection {
    /// What a character has, or `None` if that can't be read. Leaves out items
    /// without a definition, so that they don't lock anyone out. They stay in
    /// the store, and come back with their definition.
    pub(super) async fn load_items(&self, character_id: u32) -> Option<Inventory> {
        let records = match self.store.list_items(character_id).await {
            Ok(records) => records,
            Err(err) => {
                self.log(&format!("STORE_ERROR list_items({character_id}): {err}"));
                return None;
            }
        };
        let mut classes: Vec<u32> = records.iter().map(|record| record.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = match self.store.item_definitions(&classes).await {
            Ok(definitions) => definitions::by_class(definitions),
            Err(err) => {
                self.log(&format!(
                    "STORE_ERROR item_definitions({character_id}): {err}"
                ));
                return None;
            }
        };
        let (mut inventory, wrong) = Inventory::new(records, &definitions);
        // Nobody else uses mana, and nothing is taken off then.
        let now = (self.now_fn)();
        if let Some(age) = self.world.age_of(character_id, now) {
            inventory.count_down(age, now);
        }
        if let Some(earned) = self.world.earned_by(character_id) {
            inventory.grow_cloak(earned);
        }
        for record in wrong {
            self.log(&format!("UNKNOWN_ITEM of {character_id}: {record:?}"));
        }
        Some(inventory)
    }

    /// Tell the client about everything that the character has: first the main
    /// pack, then what's in each of the others, and then what it wears or holds.
    pub(super) fn build_items(&mut self, character_id: u32, inventory: &Inventory) -> Vec<Vec<u8>> {
        let main: Vec<Item> = inventory.contents(0).cloned().collect();
        let mut outputs = self.build_objects(character_id, inventory, &main);
        for pack in main.iter().filter(|item| item.stack.capacity().is_some()) {
            let contents: Vec<Item> = inventory.contents(pack.id).cloned().collect();
            outputs.extend(self.build_contents(pack.id, &contents));
            outputs.extend(self.build_objects(character_id, inventory, &contents));
        }
        let worn: Vec<Item> = inventory.contents(WORN).cloned().collect();
        outputs.extend(self.build_objects(character_id, inventory, &worn));
        outputs
    }

    /// What's in a pack. The client can't put anything in a pack that it got
    /// without this.
    pub(super) fn build_contents(&mut self, pack: u32, contents: &[Item]) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let list = protocol::encode_message(&ItemOnViewContents {
            container_id: ObjectId(pack),
            items: content_profile(contents.iter()),
        });
        let event = GameEvent::ItemOnViewContents as u32;
        self.build_ordered_game_event(character_id, event, &list)
    }

    /// One of the player's own items, wherever it is.
    pub(super) fn describe_own(
        &self,
        character_id: u32,
        item: &Item,
        contents: u32,
    ) -> ItemCreateObject {
        let position = self.presence.as_ref().and_then(Presence::footing);
        let place = match item.worn_in() {
            Some(slots) => {
                let sequence = self.item_spot(item.id);
                Place::On(character_id, slots, position, item.hand(), sequence)
            }
            None => Place::In(container_id(item.container, character_id)),
        };
        self.describe_item(item, place, contents)
    }

    /// Tell a client about an item, with its colors and textures. In retail, it had them
    /// everywhere: in packs too, where nobody sees them.
    pub(super) fn describe_item(
        &self,
        item: &Item,
        place: Place,
        contents: u32,
    ) -> ItemCreateObject {
        let mut object = describe(item, place, contents);
        if let Some(look) = self.world.item_look(&item.stack.definition) {
            object.object_description = look;
        }
        object
    }

    /// Have the world know what items look like. If the store fails, they're plain until
    /// the next player enters.
    pub(super) async fn load_item_looks(&self) {
        if let Err(err) = self.world.load_item_looks(&*self.store).await {
            self.log(&format!("STORE_ERROR clothing: {err}"));
        }
    }

    pub(super) fn build_objects(
        &mut self,
        character_id: u32,
        inventory: &Inventory,
        items: &[Item],
    ) -> Vec<Vec<u8>> {
        let payloads: Vec<Vec<u8>> = items
            .iter()
            .map(|item| {
                let contents = burdens(inventory.contents(item.id)).fold(0, u32::saturating_add);
                protocol::encode_message(&self.describe_own(character_id, item, contents))
            })
            .collect();
        let messages: Vec<_> = payloads
            .iter()
            .map(|payload| protocol::OutgoingMessage {
                opcode: protocol::OPCODE_ITEM_CREATE_OBJECT,
                payload,
                group: GameMessageGroup::SmartBox,
            })
            .collect();
        self.build_s2c_messages(&messages)
    }

    /// Put, merge, split, drop, pick up or wear items. Returns what the client
    /// is told. It waits for an answer to each of these, so there has to be one
    /// even if nothing happens.
    pub(super) async fn handle_item_move(
        &mut self,
        opcode: u32,
        action_data: &[u8],
    ) -> Vec<Vec<u8>> {
        let request = match opcode {
            protocol::GAME_ACTION_DROP_ITEM => parse(action_data).map(Request::Drop),
            protocol::GAME_ACTION_SPLIT_TO_GROUND => parse(action_data).map(Request::SplitToGround),
            protocol::GAME_ACTION_PUT_ITEM_IN_CONTAINER => parse(action_data).map(Request::Put),
            protocol::GAME_ACTION_WEAR_ITEM => parse(action_data).map(Request::Wear),
            protocol::GAME_ACTION_MERGE_STACKS => parse(action_data).map(Request::Merge),
            _ => parse(action_data).map(Request::Split),
        };
        let Some(request) = request else {
            self.log(&format!(
                "UNPARSEABLE_ITEM_MOVE opcode=0x{opcode:04x} size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if !self.has_character() {
            return Vec::new();
        }
        let id = request.item();
        let is_busy = self.is_falling() || self.is_dying() || self.is_reaching();
        if is_busy || !self.flow.item_moves.allow((self.now_fn)(), "") {
            return self.build_item_refusal(id, WeenieError::YoureTooBusy);
        }
        let (character_id, name) = self.actor_identity();
        self.log(&format!(
            "Item move of {name} ({character_id}): {request:?}"
        ));
        // Changes to what the character has don't stop it from going somewhere.
        let presence = self.presence.as_ref();
        let goal = Goal::PickUp(id);
        if presence.is_some_and(|presence| presence.progress_to(goal).is_some()) {
            return self.go_and_do(Task::Move(request)).await;
        }
        self.do_item_move(request).await
    }

    /// The same, once the character is near enough. It has to reach for hooks first, or get
    /// into another stance.
    pub(super) async fn do_item_move(&mut self, request: Request) -> Vec<Vec<u8>> {
        match self.hook_for(&request).await {
            Ok(Some(hook)) => self.reach_for(hook, request).await,
            Ok(None) => self.move_with_stance(request).await,
            Err(reason) => self.build_item_refusal(request.item(), reason),
        }
    }

    /// Do it now. This checks everything, also if something was checked before.
    pub(super) async fn finish_item_move(&mut self, request: Request) -> Vec<Vec<u8>> {
        let id = request.item();
        let (character_id, _) = self.actor_identity();
        if request.changes().any(|id| self.is_traded(id)) {
            return self.build_item_refusal(id, WeenieError::TradeItemBeingTraded);
        }
        let mut outputs = Vec::new();
        let is_on = self.presence.as_ref().is_some_and(|it| it.wears_cloak(id));
        let goes_on = matches!(&request, Request::Wear(wear) if wear.slot.contains(cloaks::SLOT));
        if is_on || goes_on {
            // What the character earned until now is for the cloak that it wears now, if any.
            outputs.extend(self.collect_experience().await);
            if self
                .presence
                .as_ref()
                .is_some_and(|it| it.has_earned_for_cloak())
            {
                outputs.extend(self.build_item_refusal(id, WeenieError::ActionCancelled));
                return outputs;
            }
        }
        let left = self.hooks_left();
        match self.move_items(character_id, request).await {
            Ok(moved) => {
                outputs.extend(moved);
                if left.is_some() {
                    // How the hook looks now
                    outputs.extend(self.drain_mailbox());
                    outputs.extend(self.build_hook_limit(left).await);
                }
            }
            Err(reason) => outputs.extend(self.build_item_refusal(id, reason)),
        }
        outputs
    }

    /// Returns what the client is told, which is what retail servers sent, or
    /// why it isn't possible.
    async fn move_items(
        &mut self,
        character_id: u32,
        request: Request,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let inventory = self.load_items(character_id).await;
        let mut inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        // This has to come before the turn for the ground.
        let locks = self.lock_items(None).await;
        let locks = locks.ok_or(WeenieError::ActionCancelled)?;
        let now = (self.now_fn)();
        let world = self.world.clone();
        let mut turn = None;
        let mut max_burden = None;
        let mut from_container = false;
        // A container that isn't the player's, but that they can put something into.
        let mut storage = None;
        if request.drops() {
            turn = Some(self.ground(&world, now).await?);
        } else if inventory.has(request.item()) {
            let target = request.target().filter(|id| *id != character_id);
            if let Some(target) = target.filter(|id| !inventory.has(*id))
                && let Some((to, contents)) = self.reach_into(target).await?
            {
                let item = inventory.carried(request.item()).map_err(reason)?;
                check_hook(&to, &contents, item)?;
                // What's in a pack goes with it.
                let is_offered = |item: &Item| self.is_traded(item.id);
                if inventory.contents(item.id).any(is_offered) {
                    return Err(WeenieError::TradeItemBeingTraded);
                }
                storage = to.room.map(|_| to.container);
                inventory.reach_into(to.container, &contents, to.room);
            }
        } else if let Some((from, contents)) = self.reach_into(request.item()).await? {
            from_container = true;
            max_burden = Some(self.max_burden(character_id).await?);
            let item = contents.carried(request.item()).map_err(reason)?;
            let quest = item.stack.definition.quest.as_ref();
            if let Some(name) = quest.filter(|_| from.is_loot) {
                let id = item.id;
                let quest = PlacedQuest {
                    name: name.clone(),
                    wait: item.stack.definition.quest_wait.ok_or_else(|| {
                        self.log(&format!("UNKNOWN_QUEST {name} of item {id}"));
                        WeenieError::ActionCancelled
                    })?,
                };
                match self.next_stamp(character_id, &quest, now).await? {
                    Ok(stamp) => inventory.stamp_with(stamp),
                    Err(left) => return Ok(self.build_too_early(id, left)),
                }
            }
            storage = from.room.map(|_| from.container);
            inventory.reach_into(from.container, &contents, from.room);
        } else {
            // Then it can only be on the ground.
            max_burden = Some(self.max_burden(character_id).await?);
            turn = Some(self.ground(&world, now).await?);
            let presence = self.presence.as_ref();
            let found = presence.map_or(Err(OutOfReach::Unknown), |presence| {
                presence.reach_for(request.item())
            });
            let (item, spot, placement) = found.map_err(|reason| match reason {
                OutOfReach::Unknown => WeenieError::IllegalInventoryTransaction,
                OutOfReach::TooFar => WeenieError::YouHaveMovedTooFar,
            })?;
            let quest = placement.as_ref().and_then(|there| there.quest.as_ref());
            if let Some(quest) = quest {
                let id = item.id;
                match self.next_stamp(character_id, quest, now).await? {
                    Ok(stamp) => inventory.stamp_with(stamp),
                    Err(left) => return Ok(self.build_too_early(id, left)),
                }
            }
            inventory.reach_for(item, spot);
        }
        let from_ground = max_burden.is_some() && turn.is_some();
        // The main pack is 0 for the server, but not for the client. No item is in
        // `ON_GROUND`, which only the server puts them in.
        let container = |ObjectId(id)| match id {
            id if id == character_id => 0,
            id if storage == Some(id) => ELSEWHERE,
            0 | ON_GROUND | WORN | ELSEWHERE => character_id,
            id => id,
        };
        match request {
            Request::Drop(drop) => {
                let ObjectId(id) = drop.object_id;
                let position = self.footing()?;
                let spot = Spot {
                    position,
                    since: now,
                };
                let planned = inventory.clone().drop(id, spot);
                let (planned, item) = planned.map_err(reason)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, _) = changed.await?;
                outputs.extend(self.build_item_container(id, 0));
                let dropped = protocol::encode_message(&ItemServerSaysMoveItem {
                    object_id: ObjectId(item.id),
                });
                let event = GameEvent::ItemServerSaysMoveItem as u32;
                outputs.extend(self.build_ordered_game_event(character_id, event, &dropped));
                // In the captures, that was so all 3,908 times. None of the 74 times that players
                // dropped a part of a stack had a sound, which isn't so in ACE.
                outputs.extend(self.sound(Sound::DropItem));
                outputs.extend(self.build_item_spot(id, &spot.position));
                Ok(outputs)
            }
            Request::SplitToGround(split) => {
                let position = self.footing()?;
                let spot = Spot {
                    position,
                    since: now,
                };
                let planned =
                    inventory
                        .clone()
                        .split_to_ground(split.object_id.0, split.amount, spot);
                let (planned, left, mut new) = planned.map_err(reason)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, moved) = changed.await?;
                new.id = *moved.new_ids.first().ok_or(WeenieError::ActionCancelled)?;
                outputs.extend(self.build_stack_size(&left));
                outputs.extend(self.build_ground_item(&new, spot.position));
                Ok(outputs)
            }
            Request::Put(put) => {
                let ObjectId(id) = put.object_id;
                let to = container(put.container_id);
                let planned = inventory.put(id, to, put.slot_index);
                let (planned, position) = planned.map_err(reason)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, _) = changed.await?;
                let item = inventory.items().iter().find(|item| item.id == id);
                let is_in = put.container_id.0;
                let kind = item.map_or(ContainerProperties::None, container_type);
                if (from_ground || from_container) && kind == ContainerProperties::Container {
                    let contents: Vec<Item> = inventory.contents(id).cloned().collect();
                    outputs.extend(self.build_contents(id, &contents));
                }
                // In the captures, that was so for 10,497 of 10,814 items out of containers, and
                // never when players moved their own, split stacks or merged them.
                if from_ground || (from_container && !inventory.is_elsewhere(to)) {
                    outputs.extend(self.sound(Sound::PickUpItem));
                }
                // Retail had another order for each.
                if from_ground {
                    outputs.extend(self.build_item_position(id, is_in, position, kind));
                    outputs.extend(self.build_item_taken(id));
                    outputs.extend(self.build_item_container(id, is_in));
                } else if inventory.is_elsewhere(to) {
                    outputs.extend(self.build_item_position(id, is_in, position, kind));
                    outputs.extend(self.build_item_container(id, is_in));
                } else {
                    outputs.extend(self.build_item_container(id, is_in));
                    outputs.extend(self.build_item_position(id, is_in, position, kind));
                }
                Ok(outputs)
            }
            Request::Wear(wear) => {
                let id = wear.object_id.0;
                if !self.can_wield(character_id, &inventory, id).await? {
                    return Ok(self.build_not_wielded(character_id, &inventory, id));
                }
                let put_on = self.put_on(character_id, &inventory, id).await?;
                if let Some((put_on, _)) = &put_on {
                    inventory.replace(id, put_on.stack.clone());
                }
                let was = inventory.items().iter().find(|item| item.id == id);
                let was = was.and_then(Item::worn_in);
                let (planned, _) = inventory.wear(id, wear.slot).map_err(reason)?;
                let after = inventory.after(&planned, &[]);
                let prepared = self.prepare_clothes(&after).await;
                prepared.map_err(|()| WeenieError::ActionCancelled)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, _) = changed.await?;
                if from_ground || from_container {
                    outputs.extend(self.sound(Sound::PickUpItem));
                }
                if from_ground {
                    outputs.extend(self.build_item_taken(id));
                }
                let mut effects = Effects::default();
                if let Some((PutOn { works, .. }, spells)) = put_on {
                    match works {
                        Ok(()) => {
                            if let Some(spells) = spells {
                                let (told, seen) = self.begin_item_spells(id, spells).await;
                                outputs.extend(told);
                                effects = seen;
                            }
                        }
                        // The character wears it anyway.
                        Err(trouble) => outputs.extend(self.build_trouble(trouble)),
                    }
                }
                let hand = after.iter().find(|item| item.id == id);
                let hand = hand.and_then(Item::hand);
                outputs.extend(self.build_worn(id, was, wear.slot, hand, &effects));
                Ok(outputs)
            }
            Request::Merge(merge) => {
                let planned = inventory.merge(merge.object_id.0, merge.target_id.0, merge.amount);
                let (planned, [from, to]) = planned.map_err(reason)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, _) = changed.await?;
                outputs.extend(self.build_stack_size(&to));
                if from.stack.amount > 0 {
                    outputs.extend(self.build_stack_size(&from));
                } else if from_ground {
                    outputs.extend(self.build_ground_item_gone(from.id));
                } else {
                    outputs.extend(self.build_item_gone(from.id));
                }
                Ok(outputs)
            }
            Request::Split(split) => {
                let to = container(split.container_id);
                let ObjectId(id) = split.object_id;
                let planned = inventory.split(id, to, split.slot_index, split.amount);
                let (planned, left, mut new, position) = planned.map_err(reason)?;
                let changed = self.change_items(&locks, turn, max_burden, &inventory, &planned);
                let (mut outputs, moved) = changed.await?;
                new.id = *moved.new_ids.first().ok_or(WeenieError::ActionCancelled)?;
                let is_in = split.container_id.0;
                let kind = container_type(&new);
                if to == ELSEWHERE {
                    new.container = is_in;
                }
                outputs.extend(self.build_stack_size(&left));
                outputs.extend(self.build_item_position(new.id, is_in, position, kind));
                outputs.extend(self.build_objects(character_id, &inventory, &[new]));
                Ok(outputs)
            }
        }
    }

    /// Whether the character has what it takes to wear or hold an item. Those that nobody has
    /// are refused later, for other reasons.
    pub(super) async fn can_wield(
        &self,
        character_id: u32,
        inventory: &Inventory,
        id: u32,
    ) -> Result<bool, WeenieError> {
        let item = inventory.items().iter().find(|item| item.id == id);
        let definition = item.map(|item| &item.stack.definition);
        match definition.filter(|it| it.requirements.is_some()) {
            Some(definition) => {
                let stats = self.load_stats(character_id).await?;
                Ok(definition.can_be_put_on(&stats))
            }
            None => Ok(true),
        }
    }

    /// The character can't wear or hold this. Retail had the same error for all kinds of
    /// requirements, also for levels, which isn't so in ACE. It also told the client where the
    /// item still is. No capture shows that for one in a corpse or chest, so it's done as for
    /// those that the character has.
    fn build_not_wielded(
        &mut self,
        character_id: u32,
        inventory: &Inventory,
        id: u32,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.build_item_refusal(id, WeenieError::SkillTooLow);
        let item = inventory.items().iter().find(|item| item.id == id);
        if item.is_some_and(|item| item.container == ON_GROUND) {
            outputs.extend(self.build_item_container(id, 0));
        } else if let Some(item) = item
            && let Some(position) = inventory.position(item)
        {
            let is_in = match item.container {
                ELSEWHERE => inventory.reached().unwrap_or_default(),
                container => container_id(container, character_id),
            };
            outputs.extend(self.build_item_position(id, is_in, position, container_type(item)));
            outputs.extend(self.build_item_container(id, is_in));
        }
        outputs
    }

    /// What becomes of a cloak, or of an item with spells, when the character puts it on. `None` for
    /// anything else, or if it's on already.
    async fn put_on(
        &self,
        character_id: u32,
        inventory: &Inventory,
        id: u32,
    ) -> Result<Option<(PutOn, Option<ItemSpells>)>, WeenieError> {
        let mut items = inventory.items().iter();
        let item = items.find(|item| item.id == id && item.worn_in().is_none());
        let Some(item) = item else {
            return Ok(None);
        };
        let earned = self.world.earned_by(character_id);
        if let Some(stack) = earned.and_then(|earned| item.stack.begin_to_grow(earned)) {
            let spells = self.spells_to_begin(id, &stack).await?;
            let works = Ok(());
            return Ok(Some((PutOn { stack, works }, spells)));
        }
        if item.stack.mana().is_none() {
            return Ok(None);
        }
        let stats = self.load_stats(character_id).await?;
        let age = self
            .presence
            .as_ref()
            .and_then(|it| it.age((self.now_fn)()));
        let age = age.ok_or(WeenieError::ActionCancelled)?;
        let Some(put_on) = PutOn::new(&item.stack, &stats, age) else {
            return Ok(None);
        };
        let spells = self.spells_to_begin(id, &put_on.stack).await?;
        Ok(Some((put_on, spells)))
    }

    async fn spells_to_begin(
        &self,
        id: u32,
        stack: &Stack,
    ) -> Result<Option<ItemSpells>, WeenieError> {
        self.item_spells(id, stack).await.map_err(|err| {
            self.log(&format!("STORE_ERROR spells: {err}"));
            WeenieError::ActionCancelled
        })
    }

    /// The stamp for doing `quest` now, or how many seconds that isn't possible yet.
    async fn next_stamp(
        &self,
        character_id: u32,
        quest: &PlacedQuest,
        now: f64,
    ) -> Result<Result<StampChange, u32>, WeenieError> {
        let before = match self.store.stamp(character_id, &quest.name).await {
            Ok(before) => before,
            Err(err) => {
                self.log(&format!("STORE_ERROR stamp({character_id}): {err}"));
                return Err(WeenieError::ActionCancelled);
            }
        };
        let left = before.and_then(|stamp| time_left(stamp.stamped_at, quest.wait, now));
        Ok(match left {
            Some(left) => Err(left),
            None => Ok(StampChange::new(&quest.name, before, now)),
        })
    }

    /// The player has to wait until they can take this item, as retail said it.
    fn build_too_early(&mut self, id: u32, left: u32) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let reason = WeenieError::YouHaveSolvedThisQuestTooRecently;
        let error = protocol::encode_message(&CommunicationWeenieError {
            type_: reason.clone(),
        });
        let event = GameEvent::CommunicationWeenieError as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &error);
        let text = format!("You may complete this quest again in {}.", duration(left));
        outputs.extend(self.build_textbox_string(&text));
        outputs.extend(self.build_item_refusal(id, reason));
        outputs
    }

    fn footing(&self) -> Result<movement::Position, WeenieError> {
        let footing = self.presence.as_ref().and_then(Presence::footing);
        footing.ok_or(WeenieError::ActionCancelled)
    }

    /// Make sure that the world knows what's on the ground.
    pub(super) async fn load_ground(&self) {
        if self.world.is_changing_ground() {
            return;
        }
        // It's logged if that fails, and the next one to need it tries again.
        let _ = self.ground(&self.world, (self.now_fn)()).await;
    }

    /// Wait for the turn to change what's on the ground.
    pub(super) async fn ground<'a>(
        &self,
        world: &'a World,
        now: f64,
    ) -> Result<Turn<'a>, WeenieError> {
        match world.ground(&*self.store, now).await {
            Ok(turn) => {
                for row in &turn.unreadable {
                    self.log(&format!("UNKNOWN_ITEM on the ground: {row:?}"));
                }
                for id in &turn.unusable {
                    self.log(&format!("UNUSABLE_PLACEMENT {id}"));
                }
                Ok(turn)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR ground_items: {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }

    /// The most that the character can carry, in burden units.
    pub(super) async fn max_burden(&self, character_id: u32) -> Result<i32, WeenieError> {
        let stats = self.load_stats(character_id).await?;
        Ok(burden_limit(&stats))
    }

    pub(super) async fn load_stats(
        &self,
        character_id: u32,
    ) -> Result<CharacterStats, WeenieError> {
        match self.store.get_stats(character_id).await {
            Ok(stats) => {
                let mut stats = stats.unwrap_or_else(CharacterStats::new);
                self.add_worn_spells(character_id, &mut stats);
                Ok(stats)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({character_id}): {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }

    /// Store a move, and change the world if it's about the ground, which needs a
    /// `turn`. Returns what the client is told about the character first.
    /// `max_burden` is how much they can have then. The locks are from `lock_items`.
    pub(super) async fn change_items(
        &mut self,
        _locks: &CharacterLocks,
        mut turn: Option<Turn<'_>>,
        max_burden: Option<i32>,
        inventory: &Inventory,
        planned: &Move,
    ) -> Result<(Vec<Vec<u8>>, Moved), WeenieError> {
        let (character_id, _) = self.actor_identity();
        let before = carried(inventory.items());
        // The ID doesn't matter yet.
        let after = carried(&inventory.after(planned, &[0]));
        if max_burden.is_some_and(|max| total_burden(after.iter()) > max) {
            return Err(WeenieError::YouAreTooEncumbered);
        }
        let drops = max_burden.is_none();
        if let (Some(turn), Some(spot)) = (&turn, &planned.spot)
            && drops
            && !turn.has_room(&spot.position)
        {
            return Err(WeenieError::BadDrop);
        }
        if let Some(turn) = &mut turn {
            turn.start();
        }
        let moved = self.store_move(character_id, planned).await?;
        // The move may put a gift on the ground, so deliveries come first.
        let received = self.presence.as_mut().map(Presence::take_deliveries);
        let received = received.unwrap_or_default();
        let after = carried(&inventory.after(planned, &moved.new_ids));
        if let Some(presence) = &mut self.presence {
            let stamp = planned.stamp();
            let stamp = stamp.and_then(|it| Some((it.quest.as_str(), it.after?)));
            presence.change_quests(stamp, []);
            presence.let_go(&after);
            if let Some((id, items)) = inventory.elsewhere_after(planned, &moved.new_ids) {
                presence.has_changed((self.now_fn)(), id, items);
            }
        }
        if let (Some(turn), Some(spot)) = (turn, planned.spot) {
            let gone: Vec<u32> = lying(inventory.items())
                .iter()
                .map(|item| item.id)
                .collect();
            let new = lying(&inventory.after(planned, &moved.new_ids));
            turn.finish(&gone, new, spot, self.presence.as_mut());
        }
        let (mut outputs, old) = self.build_received(received, &before, &after);
        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        Ok((outputs, moved))
    }

    /// What the player carries now, after others took and gave these. That isn't
    /// what the others saw, as something else can have changed since.
    pub(super) fn build_new_totals(&mut self, left: &[Item], came: &[Item]) -> Vec<Vec<u8>> {
        for item in left {
            self.flow.load.remove(item.id);
        }
        came.iter().for_each(|item| self.flow.load.add(item));
        let mut outputs = Vec::new();
        if total_burden(left.iter()) != total_burden(came.iter()) {
            let burden = self.flow.load.burden();
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        if total_coins(left) != total_coins(came) {
            let coins = self.flow.load.coins();
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        outputs
    }

    /// Tell the client what others did for the player before it hears about a change
    /// to what they carry. That was `before` and is now `after`. The client's totals
    /// are in `flow.load` then. Returns those it had until the change, too.
    pub(super) fn build_received(
        &mut self,
        received: Deliveries,
        before: &[Item],
        after: &[Item],
    ) -> (Vec<Vec<u8>>, Load) {
        let clothes = self.flow.wardrobe.clothes.clone();
        let mut outputs = Vec::new();
        for id in received.left_ground {
            outputs.extend(self.build_ground_item_gone(id));
        }
        for id in received.put_away {
            outputs.extend(self.build_put_away(id));
        }
        self.flow.load = Load::new(before);
        let mut load = Load::new(after);
        // An item can leave and come back, so only the last news of each counts.
        let mut news = BTreeMap::new();
        for delivery in &received.deliveries {
            let (left, came) = delivery.changes();
            news.extend(left.iter().map(|item| (item.id, None)));
            news.extend(came.iter().map(|item| (item.id, Some(item))));
        }
        let mut kept = after.to_vec();
        for (id, item) in news {
            match item {
                None => {
                    load.remove(id);
                    kept.retain(|item| item.id != id);
                }
                // Otherwise the change knew about it, and may have changed it.
                Some(item) if !self.flow.load.has(id) => load.add(item),
                Some(_) => {}
            }
        }
        // Each is only counted when the client hears of it.
        for delivery in received.deliveries.iter().rev() {
            let (left, came) = delivery.changes();
            for item in came {
                self.flow.load.remove(item.id);
            }
            left.iter().for_each(|item| self.flow.load.add(item));
        }
        for delivery in received.deliveries {
            outputs.extend(self.build_delivery(delivery));
        }
        let old = std::mem::replace(&mut self.flow.load, load);
        if let Some(presence) = &self.presence {
            presence.hold(&kept);
        }
        self.flow.wardrobe.clothes = worn_clothes(&kept);
        // As in the captures, their look comes before the sound.
        outputs.extend(self.show_clothes(&clothes));
        for item in before {
            let stays = |other: &Item| other.id == item.id && other.worn_in().is_some();
            if let Some(slots) = item.worn_in().filter(|_| !after.iter().any(stays)) {
                outputs.extend(self.build_taken_off(item.id, slots));
            }
        }
        outputs.extend(self.end_worn_spells());
        (outputs, old)
    }

    /// The player wears an item now, or holds it in this hand. It was in these slots before,
    /// if any.
    fn build_worn(
        &mut self,
        id: u32,
        was: Option<EquipMask>,
        slots: EquipMask,
        hand: Option<(ParentLocation, Placement)>,
        effects: &Effects,
    ) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let worn = protocol::encode_message(&ItemWearItem {
            object_id: ObjectId(id),
            slot: slots,
        });
        let event = GameEvent::ItemWearItem as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &worn);
        outputs.extend(self.show_on_wearer(effects));
        // In the captures, all 6 that went from one hand to the other had both sounds. ACE only
        // has the second one then.
        if was.is_some_and(|was| was != slots) {
            outputs.extend(self.sound(Sound::UnwieldObject));
        }
        // As in ACE, there's also one if it's still in the same hand. The captures don't show that.
        if was != Some(slots) || hand.is_some() {
            outputs.extend(self.sound(Sound::WieldObject));
        }
        outputs.extend(self.build_item_container(id, 0));
        outputs.extend(self.build_wielder(id, character_id));
        outputs.extend(self.build_item_slots(id, slots));
        if let Some(hand) = hand {
            outputs.extend(self.build_in_hand(id, hand));
        }
        outputs.extend(self.build_effects_on_item(id, effects));
        outputs
    }

    /// The player has an item in this hand now.
    fn build_in_hand(
        &mut self,
        id: u32,
        (location, placement): (ParentLocation, Placement),
    ) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemParentEvent {
            parent_id: ObjectId(character_id),
            child_id: ObjectId(id),
            location,
            placement,
            object_instance_sequence: INSTANCE_SEQUENCE,
            child_position_sequence: self.next_item_spot(id),
        });
        self.build_object_message(S2CMessage::ItemParentEvent as u32, &payload)
    }

    /// The player has the next of these arrows ready.
    pub(super) fn build_nocked(&mut self, arrows: u32) -> Vec<Vec<u8>> {
        self.flow.nocked = Some(arrows);
        self.build_in_hand(arrows, NOCKED)
    }

    /// The player doesn't have these arrows ready anymore. The client may know that
    /// already. By now, they could lie on the ground, and would vanish there.
    pub(super) fn build_unnocked(&mut self, arrows: u32) -> Vec<Vec<u8>> {
        match self.flow.nocked.take_if(|nocked| *nocked == arrows) {
            Some(_) => self.build_item_taken(arrows),
            None => Vec::new(),
        }
    }

    /// The player just threw one of this stack, and takes the next one.
    pub(super) fn build_hand_emptied(&mut self, stack: u32) -> Vec<Vec<u8>> {
        self.flow.out_of_hand = Some(stack);
        self.build_item_taken(stack)
    }

    /// The player has the next one, unless the stack is elsewhere by now.
    pub(super) fn build_hand_filled(&mut self, stack: u32) -> Vec<Vec<u8>> {
        match self.flow.out_of_hand.take_if(|id| *id == stack) {
            Some(_) => self.build_in_hand(stack, NOCKED),
            None => Vec::new(),
        }
    }

    /// The player doesn't wear or hold an item anymore. Where it's now comes after
    /// this. In the captures, each one had this sound, wherever it went: into a pack, on the
    /// ground, to someone else or into the player's corpse, and also the last arrow that
    /// they shot.
    pub(super) fn build_taken_off(&mut self, id: u32, slots: EquipMask) -> Vec<Vec<u8>> {
        let mut outputs = self.sound(Sound::UnwieldObject);
        outputs.extend(self.build_wielder(id, 0));
        outputs.extend(self.build_item_slots(id, EquipMask::empty()));
        if hand(slots).is_some() {
            outputs.extend(self.build_item_taken(id));
        }
        outputs.extend(self.build_unnocked(id));
        self.flow.out_of_hand.take_if(|stack| *stack == id);
        outputs
    }

    /// Tell the client what another player did for this one.
    pub(super) fn build_delivery(&mut self, delivery: Delivery) -> Vec<Vec<u8>> {
        match delivery {
            Delivery::Gift(gift) => self.build_gift(gift),
            Delivery::Trade(event) => self.build_trade_event(event),
        }
    }

    pub(super) async fn store_move(
        &self,
        character_id: u32,
        planned: &Move,
    ) -> Result<Moved, WeenieError> {
        if planned.changed.is_empty() {
            return Ok(Moved::default());
        }
        match self.store.move_items(character_id, planned).await {
            Ok(Some(moved)) => Ok(moved),
            Ok(None) => {
                self.log(&format!("OUTDATED_ITEM_MOVE of {character_id}"));
                Err(WeenieError::ActionCancelled)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR move_items({character_id}): {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }

    /// Whether the player offers an item in a trade. Until that ends, it has to stay
    /// as the other one saw it.
    pub(super) fn is_traded(&self, item: u32) -> bool {
        let presence = self.presence.as_ref();
        presence.is_some_and(|presence| presence.offers(item))
    }

    pub(super) fn build_item_refusal(&mut self, item: u32, reason: WeenieError) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&CharacterServerSaysAttemptFailed {
            object_id: ObjectId(item),
            reason,
        });
        let event = GameEvent::CharacterServerSaysAttemptFailed as u32;
        self.build_ordered_game_event(character_id, event, &payload)
    }

    /// Tell the client about an item that it didn't know, in this container.
    pub(super) fn build_new_item(&mut self, item: &Item, container: u32) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&self.describe_item(item, Place::In(container), 0));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Show the client an item on the ground.
    pub(super) fn build_ground_item(
        &mut self,
        item: &Item,
        spot: movement::Position,
    ) -> Vec<Vec<u8>> {
        let sequence = self.next_item_spot(item.id);
        let payload =
            protocol::encode_message(&self.describe_item(item, Place::At(spot, sequence), 0));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    /// Show the client an item that someone else has in their hand.
    pub(super) fn build_held_item(&mut self, held: &Held) -> Vec<Vec<u8>> {
        let sequence = self.next_item_spot(held.item.id);
        let payload = protocol::encode_message(&self.describe_held(held, sequence));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }

    pub(super) fn describe_held(&self, held: &Held, sequence: u16) -> ItemCreateObject {
        let place = Place::On(
            held.by,
            held.slots,
            Some(held.position),
            Some(held.hand.clone()),
            sequence,
        );
        self.describe_item(&held.item, place, 0)
    }

    /// The client can't see it on the ground anymore.
    pub(super) fn build_ground_item_gone(&mut self, id: u32) -> Vec<Vec<u8>> {
        self.flow.item_sequences.remove(&id);
        self.build_player_delete_object(id)
    }

    /// An item that the client saw on the ground or in a hand isn't there anymore,
    /// but someone still has it.
    pub(super) fn build_item_taken(&mut self, id: u32) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&InventoryPickupEvent {
            object_id: ObjectId(id),
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_position_sequence: self.next_item_spot(id),
        });
        self.build_object_message(S2CMessage::InventoryPickupEvent as u32, &payload)
    }

    /// Someone else doesn't hold an item anymore that the client saw in their hand.
    ///
    /// Retail servers mostly sent just the second message, and both if the item was
    /// about to leave the player. This doesn't know where it goes. The client
    /// would remember who held it, even when it hears about the item again, and
    /// refuse to wield it or to pick it up (`ACCObjectMaint::SetWeenieDesc`).
    pub(super) fn build_put_away(&mut self, id: u32) -> Vec<Vec<u8>> {
        let mut outputs = self.build_wielder(id, 0);
        outputs.extend(self.build_item_taken(id));
        outputs
    }

    /// The number of the last message about where an item is in the world.
    pub(super) fn item_spot(&self, id: u32) -> u16 {
        let sequences = self.flow.item_sequences.get(&id);
        sequences.map_or(0, |it| it.position)
    }

    /// The number of the next message about where an item is in the world.
    pub(super) fn next_item_spot(&mut self, id: u32) -> u16 {
        let sequence = &mut self.flow.item_sequences.entry(id).or_default().position;
        *sequence = sequence.wrapping_add(1);
        *sequence
    }

    /// What everything that the player carries weighs, or how many coins they have. An NPC's
    /// gifts are stored before it speaks of them, and the client hears of those later. So they
    /// don't count until then.
    pub(super) fn build_item_total(&mut self, key: PropertyInt, value: i32) -> Vec<Vec<u8>> {
        let gifts = self.flow.talks.iter().flat_map(Talk::untold_gifts);
        let (burden, coins) = self.flow.load.of(gifts);
        let untold = match key {
            PropertyInt::EncumbranceVal => burden,
            PropertyInt::CoinValue => coins,
            _ => 0,
        };
        let value = value - untold;
        let sequence = self.flow.item_totals.entry(key.clone() as u32).or_default();
        *sequence = sequence.wrapping_add(1);
        let payload = protocol::encode_message(&QualitiesPrivateUpdateInt {
            sequence: *sequence,
            key,
            value,
        });
        self.build_ui_message(protocol::OPCODE_QUALITIES_PRIVATE_UPDATE_INT, &payload)
    }

    /// Tell the client which pack an item is in.
    pub(super) fn build_item_container(&mut self, item: u32, container: u32) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item).or_default().container;
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        self.build_item_link(sequence, item, PropertyInstanceId::Container, container)
    }

    /// Tell the client who wears or holds an item, or that nobody does.
    fn build_wielder(&mut self, item: u32, wielder: u32) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item).or_default().wielder;
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        self.build_item_link(sequence, item, PropertyInstanceId::Wielder, wielder)
    }

    fn build_item_link(
        &mut self,
        sequence: u8,
        item: u32,
        key: PropertyInstanceId,
        value: u32,
    ) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&QualitiesUpdateInstanceId {
            sequence,
            object_id: ObjectId(item),
            key,
            value: ObjectId(value),
        });
        self.build_ui_message(S2CMessage::QualitiesUpdateInstanceId as u32, &payload)
    }

    /// Tell the client in which slots an item is worn or held.
    fn build_item_slots(&mut self, item: u32, slots: EquipMask) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item).or_default().slots;
        *sequence = sequence.wrapping_add(1);
        let payload = protocol::encode_message(&QualitiesUpdateInt {
            sequence: *sequence,
            object_id: ObjectId(item),
            key: PropertyInt::CurrentWieldedLocation,
            value: slots.bits() as i32,
        });
        self.build_ui_message(S2CMessage::QualitiesUpdateInt as u32, &payload)
    }

    /// Tell the client where in a pack to show an item.
    pub(super) fn build_item_position(
        &mut self,
        item: u32,
        container: u32,
        position: Position,
        container_type: ContainerProperties,
    ) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemServerSaysContainId {
            object_id: ObjectId(item),
            container_id: ObjectId(container),
            slot_index: position as u32,
            container_type,
        });
        let event = GameEvent::ItemServerSaysContainId as u32;
        self.build_ordered_game_event(character_id, event, &payload)
    }

    /// The player doesn't have this item anymore.
    pub(super) fn build_item_gone(&mut self, id: u32) -> Vec<Vec<u8>> {
        self.flow.item_sequences.remove(&id);
        let payload = protocol::encode_message(&ItemServerSaysRemove {
            object_id: ObjectId(id),
        });
        self.build_ui_message(S2CMessage::ItemServerSaysRemove as u32, &payload)
    }

    /// Tell the client how often an item can still be used.
    pub(super) fn build_uses(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item.id).or_default().uses;
        *sequence = sequence.wrapping_add(1);
        let payload = protocol::encode_message(&QualitiesUpdateInt {
            sequence: *sequence,
            object_id: ObjectId(item.id),
            key: PropertyInt::Structure,
            value: item.stack.uses().map_or(0, |(left, _)| left.into()),
        });
        self.build_ui_message(S2CMessage::QualitiesUpdateInt as u32, &payload)
    }

    /// What's left of the items that the character paid with.
    pub(super) fn build_taken(&mut self, taken: &[Item]) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        for item in taken {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_gone(item.id),
                _ => self.build_stack_size(item),
            });
        }
        outputs
    }

    pub(super) fn build_stack_size(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item.id).or_default().amount;
        *sequence = sequence.wrapping_add(1);
        let payload = protocol::encode_message(&ItemUpdateStackSize {
            sequence: *sequence,
            object_id: ObjectId(item.id),
            amount: item.stack.amount.into(),
            new_value: item.stack.value(),
        });
        self.build_ui_message(S2CMessage::ItemUpdateStackSize as u32, &payload)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use asheron_rs::enums::{CombatUse, CoverageMask};
    use asheron_rs::messages::s2c::ItemCreateObject;
    use asheron_rs::readers::ACDataType;

    use super::*;
    use crate::items::definitions::temporary;
    use crate::items::{Definition, Stack};

    /// The client finds the fields by the flags in both headers.
    #[test]
    fn a_client_can_read_everything_that_a_definition_has() {
        let apple = temporary().swap_remove(0);
        let definition = Definition {
            plural: Some("Apples of Gold".into()),
            use_radius: Some(0.5),
            target_kind: Some(ItemType::FOOD.bits()),
            icon_overlay: Some(0x10),
            icon_underlay: Some(0x11),
            icon_effects: Some(IconHighlight::POISONED.bits()),
            items_capacity: Some(24),
            scale: Some(1.5),
            slots: Some(EquipMask::HEAD.bits()),
            coverage: Some(CoverageMask::HEAD.bits()),
            combat_use: Some(CombatUse::Shield as u8),
            ..apple
        };
        let item = Item {
            id: 0x8000_0000,
            stack: Stack::new(definition.clone(), 2).unwrap(),
            container: 0,
            place: 0,
        };
        let sent = protocol::encode_message(&describe(&item, Place::In(7), 50));
        let mut reader = Cursor::new(&sent);
        let read = ItemCreateObject::read(&mut reader).unwrap();
        assert_eq!(reader.position(), sent.len() as u64);

        assert_eq!(read.physics_description.scale, definition.scale);
        assert_eq!(
            read.physics_description.sound_id,
            definition.sounds.map(DataId)
        );
        let weenie = read.weenie_description;
        assert_eq!(weenie.plural_name, definition.plural);
        assert_eq!(weenie.useability.map(|u| u.bits()), definition.usable);
        assert_eq!(weenie.use_radius, definition.use_radius);
        assert_eq!(weenie.target_type, Some(ItemType::FOOD));
        assert_eq!(weenie.icon_overlay, Some(PackedDWORD(0x10)));
        assert_eq!(weenie.icon_underlay, Some(PackedDWORD(0x11)));
        assert_eq!(weenie.effects, Some(IconHighlight::POISONED));
        assert_eq!(weenie.stack_size, Some(2));
        assert_eq!(weenie.burden, Some(150));
        assert_eq!(weenie.items_capacity, Some(24));
        assert_eq!(weenie.valid_slots, Some(EquipMask::HEAD));
        assert_eq!(weenie.priority, Some(CoverageMask::HEAD));
        assert_eq!(weenie.combat_use, Some(CombatUse::Shield));
        assert_eq!(weenie.container_id, Some(ObjectId(7)));
    }

    /// Apart from the size of the stack, which is left out, this is what retail sent in the
    /// captures, all 22 times. The last one is as in ACE World, where only its
    /// model differs from the others.
    #[test]
    fn contract_items_are_as_in_retail() {
        let contracts = temporary().into_iter().filter(|it| it.contract.is_some());
        let numbers = contracts.map(|definition| {
            let (class, contract) = (definition.class, definition.contract.unwrap());
            let item = Item {
                id: 0x8000_0000,
                stack: Stack::new(definition, 1).unwrap(),
                container: 0,
                place: 0,
            };
            let sent = describe(&item, Place::In(7), 0);
            let physics = sent.physics_description;
            let setup = if contract == 279 {
                0x0200_0C79
            } else {
                0x0200_0155
            };
            assert_eq!(physics.setup_id, Some(DataId(setup)));
            assert_eq!(physics.sound_id, Some(DataId(0x2000_0014)));
            assert_eq!(physics.physics_script_id, Some(DataId(0x3400_002B)));
            let weenie = sent.weenie_description;
            let header = 0x8_7098 & !(STACK_SIZE | MAX_STACK_SIZE);
            assert_eq!((weenie.header, weenie.header2), (header, Some(6)));
            let cooldown = (weenie.cooldown_id, weenie.cooldown_duration);
            assert_eq!(cooldown, (Some(100), Some(2.0_f64.to_bits())));
            assert_eq!(weenie.icon, PackedDWORD(0x6FD9));
            assert_eq!(weenie.type_, ItemType::GEM);
            assert_eq!(weenie.behavior.bits(), 0x0400_0012);
            assert_eq!(weenie.value, Some(100));
            assert_eq!(weenie.useability, Some(Usable::SOURCE_CONTAINED));
            assert_eq!(weenie.target_type, Some(ItemType::CREATURE));
            assert_eq!(weenie.effects, Some(IconHighlight::POISONED));
            (class, contract)
        });
        let numbers: Vec<_> = numbers.collect();
        let retail = [(44900, 191), (44902, 192), (44907, 199)];
        assert_eq!(numbers[..3], retail);
        assert_eq!(numbers[3..], [(51222, 279)]);
    }

    /// Apart from the size of the stack, which is left out, this is what retail sent in the
    /// captures.
    #[test]
    fn blackmoors_favor_is_as_in_retail() {
        let mut all = temporary().into_iter();
        let gem = all.find(|it| it.class == 31000).unwrap();
        let item = Item {
            id: 0x8000_0000,
            stack: Stack::new(gem, 1).unwrap(),
            container: 0,
            place: 0,
        };
        let sent = describe(&item, Place::In(7), 0);
        let physics = sent.physics_description;
        assert_eq!(physics.flags, 0x2_1801);
        assert_eq!(physics.setup_id, Some(DataId(0x0200_0179)));
        let weenie = sent.weenie_description;
        let header = 0x1048_7090 & !(STACK_SIZE | MAX_STACK_SIZE);
        assert_eq!((weenie.header, weenie.header2), (header, Some(6)));
        assert_eq!(weenie.icon, PackedDWORD(0x4D8D));
        assert_eq!(weenie.type_, ItemType::GEM);
        assert_eq!(weenie.behavior.bits(), 0x0400_0012);
        assert_eq!(weenie.useability, Some(Usable::SOURCE_CONTAINED));
        assert_eq!(weenie.target_type, Some(ItemType::CREATURE));
        assert_eq!(weenie.effects, Some(IconHighlight::MAGICAL));
        assert_eq!(weenie.spell_id, Some(SpellId(3811)));
        assert_eq!(weenie.hook_type.map(|it| it.bits()), Some(0xB));
        let cooldown = (weenie.cooldown_id, weenie.cooldown_duration);
        // The last 8 bytes
        assert_eq!(cooldown, (Some(3), Some(0x403E_0000_0000_0000)));
    }

    /// This is what retail sent about Handy Healing Kits in the captures.
    #[test]
    fn healing_kits_are_as_in_retail() {
        let mut all = temporary().into_iter();
        let kit = all.find(|it| it.class == 628).unwrap();
        let mut item = Item {
            id: 0x8000_0000,
            stack: Stack::new(kit, 1).unwrap(),
            container: 0,
            place: 0,
        };
        for (uses, left, value) in [
            (None, 20, Some(10)),
            (Some(19), 19, Some(9)),
            (Some(1), 1, None),
        ] {
            item.stack.uses = uses;
            let sent = describe(&item, Place::In(7), 0);
            let physics = sent.physics_description;
            assert_eq!(physics.flags, SETUP | ANIMATION_FRAME);
            assert_eq!(physics.setup_id, Some(DataId(0x0200_02FA)));
            let weenie = sent.weenie_description;
            let without_value = 0x28_4C10;
            let flag = if value.is_some() { VALUE } else { 0 };
            assert_eq!(weenie.header, without_value | flag);
            assert_eq!(weenie.icon, PackedDWORD(0x32EF));
            assert_eq!(weenie.type_, ItemType::MISC);
            assert_eq!(weenie.behavior.bits(), 0x1_0012);
            assert_eq!(weenie.value, value);
            assert_eq!(weenie.useability.map(|it| it.bits()), Some(0x22_0008));
            assert_eq!(weenie.target_type, Some(ItemType::CREATURE));
            assert_eq!(
                (weenie.structure, weenie.max_structure),
                (Some(left), Some(20))
            );
            assert_eq!(weenie.burden, Some(50));
        }
    }

    /// This is what retail sent about those of higher levels, apart from the value.
    #[test]
    fn scrolls_are_as_in_retail() {
        let scroll = temporary().into_iter().find(|it| it.spell == Some(7));
        let item = Item {
            id: 0x8000_0000,
            stack: Stack::new(scroll.unwrap(), 1).unwrap(),
            container: 0,
            place: 0,
        };
        let sent = describe(&item, Place::In(7), 0);
        let physics = sent.physics_description;
        assert_eq!(physics.setup_id, Some(DataId(0x0200_018A)));
        assert_eq!(physics.sound_id, Some(DataId(0x2000_0014)));
        assert_eq!(physics.physics_script_id, Some(DataId(0x3400_002B)));
        assert_eq!(physics.scale, Some(1.5));
        let weenie = sent.weenie_description;
        assert_eq!(weenie.header, 0x60_4018);
        assert_eq!(weenie.icon, PackedDWORD(0x3546));
        assert_eq!(weenie.type_, ItemType::WRITABLE);
        assert_eq!(weenie.behavior.bits(), 0x12);
        assert_eq!(weenie.useability, Some(Usable::SOURCE_CONTAINED));
        assert_eq!(weenie.burden, Some(30));
        assert_eq!(weenie.spell_id, Some(SpellId(7)));
    }

    /// How a new item of the same class looks in the same place, and what a retail server sent.
    fn compare(hex: &str) -> (String, String) {
        compare_as(hex, |stack| stack)
    }

    /// The same for one that isn't new.
    fn compare_as(hex: &str, change: impl FnOnce(Stack) -> Stack) -> (String, String) {
        const HOOK_TYPE: u32 = 0x1000_0000;
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        let mut retail = ItemCreateObject::read(&mut Cursor::new(&bytes)).unwrap();
        let weenie = &mut retail.weenie_description;
        let class = weenie.weenie_class_id.0;
        let definition = temporary().into_iter().find(|it| it.class == class);
        let item = Item {
            id: retail.object_id.0,
            stack: change(
                Stack::new(definition.unwrap(), weenie.stack_size.unwrap_or(1).into()).unwrap(),
            ),
            container: 0,
            place: 0,
        };
        if class == 4616 {
            weenie.header &= !HOOK_TYPE;
            weenie.hook_type = None;
        }
        let mut ours = describe(&item, Place::In(weenie.container_id.unwrap().0), 0);
        retail.object_description = ours.object_description.clone();
        // Each server counts how often it created and moved an object.
        let physics = &mut ours.physics_description;
        physics.object_instance_sequence = retail.physics_description.object_instance_sequence;
        physics.object_position_sequence = retail.physics_description.object_position_sequence;
        (format!("{ours:#?}"), format!("{retail:#?}"))
    }

    /// What Thorolf takes and gives, and what's in his chest, from the captures and without
    /// the opcode. What the colors are is left out, as clients don't show those here, and
    /// so is that the mana charge could hang on a hook in a house.
    #[test]
    fn what_newcomers_get_is_as_in_retail() {
        let captured = [
            "89D6ADD71100020100001C041C00011C021C002B21000000811802001404000065000000140000202B0000340E0A00021F852B3F00000000000000000000000000000000010000001070200010005061746877617264656E20546F6B656E000000804D8300809564800000001000000001000000010064003E7B1E500A000000", // Token
            "5B09ACAE11000000011802001404000065000000140000202B000034600100020200000000000000000000000000000001000000104C280015005061746877617264656E20537570706C79204B657900008048831914004000001200000000000800200080020000010001001BB60F500A000000", // Supply Key
            "47929BAE110506017E007F04500C7F04600C7F04740C7F04AE42CC055C0400D503640200D403B80200B00BDF0200BE0CE00200C402CD0200CC02D90200740400011802001404000065000000140000202B000034D400000200000000000000000000000000000000080000001040250018005061746877617264656E20506C617465204861756265726B000000803D83F612020000001200000000000100000072409B7A001E0000003C0000C4090000", // Hauberk
            "7F02AAAE110102017E007F04881000D803D00200DA03CF02004D0600011802001404000065000000140000202B000034A801000200000000000000000000000000000000070000001040250019005061746877617264656E20506C617465204C656767696E67730000804183DC0F020000001200000000000100000072409B7A0060000000030000D0070000", // Leggings
            "7402AAAE110102017E007F04A00800C00CCE0300DA03CE0300B00400011802001404000065000000140000202B000034DE00000200000000000000000000000000000000070000001040250014005061746877617264656E20536F6C6C6572657473000000804583AD0F020000001200000000000100000072409B7A00010000000001001C020000", // Sollerets
            "1902AAAE110101017E007F04A806003D203D200086040000011802001404000065000000140000202B000034D800000200000000000000000000000000000000070000001040250014005061746877617264656E204761756E746C657473000000804683CD0F020000001200000000000100000072409B7A200000000080000084030000", // Gauntlets
            "7202AAAE110101017E007F04F00A00C803C803006D040000011802001404000065000000140000202B000034DA0000020000000000000000000000000000000007000000104025100F005061746877617264656E2048656C6D00000000804783CF0F020000001200000000000100000072409B7A010000000040000058020200", // Helm
            "9532A6AE11000000010002001404000065000000B9040002000000000000000000000000000000000A0000009840281011004772656174204D616E6120436861726765000812CC3200000800120000007C15000008000A001F8900000100000072409B7A32000200", // Great Mana Charge
            "5EF0A9AE110404017E00C60E2828CE05500CCE05740C7304600C00D5037C1800D4037D1800B00B791800BE0C7818007F04000000011802001404000065000000140000202B000034A601000200000000000000000000000000000000DBE70000104025000F005061746877617264656E20526F62650000000080F79D921B040000001200000000000100000072409B7A017F0000007F0100FA000000", // Robe
            "04B9A8AE11000000811802001404000065000000140000202B000034790100021F852B3F000000000000000000000000000000006CE900001840210012005061746877617264656E205472696E6B6574008029A20080A46A0800000012000000320000000100000072409B7A000000043C000000", // Trinket
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            assert_eq!(ours, retail);
        }
    }

    /// The same for lockpicks that nobody had used, from other captures.
    #[test]
    fn lockpicks_look_as_in_retail() {
        let captured = [
            "12A410D81100000081000200140400006500000066010002000000400100000000000000000000000000000005000000184C28000E00506C61696E204C6F636B7069636B01026C1D0040000012000200C80000000800200080020000140014004793DED732000000", // Plain Lockpick
            "AFE441D81100000081000200140400006500000066010002000000400100000000000000000000000000000003000000184C28001200457863656C6C656E74204C6F636B7069636B0202681D0040000012000200EE0200000800200080020000230023004AC247D832000000", // Excellent Lockpick
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            assert_eq!(ours, retail);
        }
    }

    /// The same for what the Holtburg part of Regicide is about, and what comes of it. Their looks aren't checked,
    /// see `compare`.
    #[test]
    fn what_regicide_gives_is_as_in_retail() {
        let captured = [
            "8928BFAE11000000011802001404000065000000140000202B000034E20B000202000000000000000000000000000000D4E70000304020000E00412043727970746963204E6F74656D38D2230020000010010000080000000000803F6E45BDAE05000000", // A Cryptic Note
            "18E100AC11000000011802001404000065000000140000202B0000345501000202000000000000000000000000000000000000003040200023005369722052796C616E616E2773204C657474657220746F205369722054656E7368696E0000006738C3230020000010010000080000000000803F4C75105005000000", // Sir Rylanan's Letter to Sir Tenshin
            "895CEDDC1100010100280B6C1E006705011802001404000065000000140000202B00003460010002020000000000000000000000000000007FDD0000184C28000B0053746F72616765204B65790000006438D523004000001200000032000000080020008002000001000100B827ECDC32000000", // Storage Key
            "F773FFAB1100010100DD0A6A1E00582801000200140C000065000000200900020000000000000000000000000000000001000000104020000E00476C617373205370686572756C655838D02380000000120000000100000031B0107096000000", // Glass Spherule
            "8EE07CAE11010101EF0BEE0B000000900F950F009A020000811802001404000065000000140000202B00003481010002CDCCCC3E0000000000000000000000000000000024000000184020000A00576F6F64204865617274590E5C1A800000001200000005000000010000000100005096000000", // Wood Heart
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            // The spherule glowed.
            assert_eq!(ours, retail.replace(" | LIGHTING_ON", ""));
        }
    }

    /// The same for what Monty takes and gives. The look of the token isn't checked, see `compare`.
    #[test]
    fn what_monty_trades_is_as_in_retail() {
        let captured = [
            "E29FD1B011000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000140000001970200014005472616465204E6F746520283235302C30303029000096506127000004001000000015005472616465204E6F74657320283235302C3030302900A0ACB90301000000FA00FA00DF9FD1B0FA000000", // 20 Trade Notes
            "71A78CC61100020100001C041C00011C021C002B21000000811802001404000065000000140000202B0000340E0A00021F852B3F020000000000000000000000000000000A000000187020001A00486967682D5374616B65732047616D626C696E6720546F6B656E0080ADAEF41F80000000100000000000A0860100010000000A0064000100005064000000", // 10 tokens
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            assert_eq!(ours, retail);
        }
    }

    /// The same for the other trade notes that Archmage Cindrue sells.
    #[test]
    fn trade_notes_look_as_in_retail() {
        let captured = [
            "97AF8DAE11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000030000001970200010005472616465204E6F746520283130302900003D0ACB16000004001000000011005472616465204E6F7465732028313030290064000000010000000100FA006CAF8DAE01000000", // 100
            "E953DEAD11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000010000001970200010005472616465204E6F746520283530302900003E0ACD16000004001000000011005472616465204E6F74657320283530302900F4010000010000000100FA00DF53DEAD01000000", // 500
            "420EC1AE11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000000000001970200012005472616465204E6F74652028312C303030293F0ACE16000004001000000013005472616465204E6F7465732028312C30303029000000D0070000010000000200FA003D0EC1AE02000000", // 1,000
            "8C02388111000000011802001404000065000000140000202B00003455010002000000000000000000000000000000007A0100001970200012005472616465204E6F74652028352C30303029400ACC16000004001000000013005472616465204E6F7465732028352C3030302900000040420F0001000000C800FA004C0F0280C8000000", // 5,000
            "41D9409611000000011802001404000065000000140000202B00003455010002000000000000000000000000000000003BE900001970200013005472616465204E6F7465202831302C30303029000000410AC916000004001000000014005472616465204E6F746573202831302C303030290000204E0000010000000200FA00FD5A4B8602000000", // 10,000
            "E8B9D88011000000011802001404000065000000140000202B00003455010002000000000000000000000000000000009A0200001970200013005472616465204E6F7465202835302C30303029000000420ACA16000004001000000014005472616465204E6F746573202835302C30303029000020AA4400010000005A00FA00872405805A000000", // 50,000
            "3472B68F11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000640100001970200014005472616465204E6F746520283130302C303030290000430ACF16000004001000000015005472616465204E6F74657320283130302C3030302900400D0300010000000200FA00B7FF028002000000", // 100,000
            "F7AE8DAE11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000030000001970200014005472616465204E6F746520283135302C30303029000094505F27000004001000000015005472616465204E6F74657320283135302C3030302900A0BB0D00010000000600FA006CAF8DAE06000000", // 150,000
            "9CAE8DAE11000000011802001404000065000000140000202B0000345501000200000000000000000000000000000000030000001970200014005472616465204E6F746520283230302C30303029000095506027000004001000000015005472616465204E6F74657320283230302C3030302900801A0600010000000200FA006CAF8DAE02000000", // 200,000
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            assert_eq!(ours, retail);
        }
    }

    /// The same for what only came with random treasure, new or empty, in corpses. All such items in
    /// the captures were the same, from 796 lockpicks to 2,585 peas. The pea's colors aren't
    /// checked, see `compare`.
    #[test]
    fn treasure_looks_as_in_retail() {
        let captured = [
            "59864FAE110000008100020014040000650000006601000200000040010000000000000000000000000000000F000000184C2800110052656C6961626C65204C6F636B7069636B0021026D1D00400000120002009001000008002000800200002300230014A450AE32000000", // Reliable Lockpick
            "9F0E54AE11000000010002001404000065000000FA0200020100000000000000000000000000000000000000184C280011004164657074204865616C696E67204B6974007502F0328000000012000100320000000800220010000000190019009C0E54AE32000000", // Adept Healing Kit
            "378051AE11000000010002001404000065000000B704000201000000000000000000000000000000050000001840281011004C6573736572204D616E612053746F6E65008209CF320000080012000000F401000008000A001F89000063E050AE32000200", // Lesser Mana Stone
            "6B1D52AE11000000010002001404000065000000B904000201000000000000000000000000000000000000001840281010004D696E6F72204D616E612053746F6E650000C36ACE320000080012000000FA00000008000A001F890000681D52AE32000200", // Minor Mana Stone
            "1D9050AE11010101EF0BEF0B0000007F0F7F0F00BE0D0000811802001404000065000000140000202B0000340B030002C3F5A83E01000000000000000000000000000000090000001870200008004C65616420506561000089206B1E0010000010000000F40100000100000001006400DE644CAE0A000000", // Lead Pea
        ];
        for hex in captured {
            let (ours, retail) = compare(hex);
            assert_eq!(ours, retail);
        }
    }

    /// The glow tells the client that it's full.
    #[test]
    fn full_mana_stones_look_as_in_retail() {
        let captured = [
            "DC8F39D811000000010002001404000065000000B704000200000000000000000000000000000000000000009840281011004C6573736572204D616E612053746F6E65008209CF320000080012000000F401000008000A001F890000010000001AAE1A5032000200", // Lesser Mana Stone
            "39C75FD811000000010002001404000065000000B904000200000000000000000000000000000000070000009840281010004D696E6F72204D616E612053746F6E650000C36ACE320000080012000000FA00000008000A001F89000001000000A47B1E5032000200", // Minor Mana Stone
        ];
        for hex in captured {
            let (ours, retail) = compare_as(hex, |stack| stack.with_charge(307).unwrap());
            assert_eq!(ours, retail);
            let (emptied, _) = compare_as(hex, |stack| {
                stack.with_charge(307).unwrap().with_charge(0).unwrap()
            });
            assert_eq!(emptied, compare(hex).0);
            assert_ne!(emptied, retail);
        }
    }

    #[test]
    fn totals_have_a_limit() {
        assert_eq!(total([u32::MAX, u32::MAX].into_iter()), i32::MAX);
    }
}
