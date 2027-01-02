//! Players who move their items around, and what the server tells them about it.

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::{
    AttributeId, ChatFragmentType, Command, ConfirmationType, ContainerProperties, CurVitalId,
    EmoteCategory, EmoteType, EndTradeReason, EquipMask, GameAction, GameEvent, MaterialType,
    ParentLocation, PropertyBool, PropertyDataId, PropertyFloat, PropertyInstanceId, PropertyInt,
    PropertyInt64, PropertyString, S2CMessage, SkillId, Sound, SpellCategory, TradeSide,
    WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::WritingSetInscription;
use asheron_rs::gameevents::{
    CharacterConfirmationDone, CharacterConfirmationRequest, CharacterServerSaysAttemptFailed,
    CommunicationHearDirectSpeech, CommunicationPopUpString, CommunicationTransientString,
    CommunicationWeenieError, CommunicationWeenieErrorWithString,
    InventorySalvageOperationsResultData, ItemOnViewContents, ItemServerSaysContainId,
    ItemServerSaysMoveItem, ItemStopViewingObjectContents, ItemUseDone, ItemWearItem,
    LoginPlayerDescription, MagicUpdateEnchantment, SocialAddOrSetCharacterTitle,
    SocialSendClientContractTracker, TradeAcceptTrade, TradeAddToTrade, TradeCloseTrade,
    TradeDeclineTrade, TradeRegisterTrade, TradeResetTrade, TradeTradeFailure,
};
use asheron_rs::messages::s2c::{
    CommunicationTextboxString, EffectsPlayScriptType, EffectsSoundEvent, InventoryPickupEvent,
    ItemCreateObject, ItemDeleteObject, ItemParentEvent, ItemServerSaysRemove, ItemUpdateObject,
    ItemUpdateStackSize, MovementPositionEvent, MovementSetObjectMovement,
    QualitiesPrivateUpdateAttribute, QualitiesPrivateUpdateAttribute2ndLevel,
    QualitiesPrivateUpdateInt, QualitiesPrivateUpdateInt64, QualitiesPrivateUpdateSkill,
    QualitiesUpdateBool, QualitiesUpdateDataId, QualitiesUpdateFloat, QualitiesUpdateInstanceId,
    QualitiesUpdateInt, QualitiesUpdateString,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{MovementData, ObjectId};
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::Inventory;
use gromnie_server_core::items::own::{Own, Values};
use gromnie_server_core::items::{GiveItem, Move, NewItem, Stack};
use gromnie_server_core::npc_emotes::EmoteRecord;
use gromnie_server_core::npcs::{self, NpcRecord};
use gromnie_server_core::protocol::encode_message;
use gromnie_server_core::skills;
use gromnie_server_core::store::{MemoryStore, Store};

use super::*;

// Class IDs
pub const SACK: u32 = 166;
pub const APPLE: u32 = 258;
pub const BREAD: u32 = 259;
pub const PYREAL: u32 = 273;
pub const APPLE_PIE: u32 = 4709;
pub const WATER: u32 = 4746;
pub const BAKING_PAN: u32 = 4754;
pub const DOUGH: u32 = 4760;
pub const FLOUR: u32 = 4761;
pub const DAGGER: u32 = 314;
pub const BUCKLER: u32 = 44;
/// Training Spadone, a weapon for two hands
pub const SPADONE: u32 = 41512;
pub const CAP: u32 = 118;
pub const SHIRT: u32 = 130;
pub const PANTS: u32 = 127;

/// Pathwarden Plate Hauberk, whose spell makes strength 15 better, and its slots
pub const HAUBERK: u32 = 33597;
pub const HAUBERK_SLOTS: EquipMask = EquipMask::CHEST
    .union(EquipMask::ABDOMEN)
    .union(EquipMask::UPPER_ARMS)
    .union(EquipMask::LOWER_ARMS);
/// Pathwarden Helm and Trinket
pub const HELM: u32 = 33607;
pub const TRINKET: u32 = 41513;
/// `TrinketOne` in ACE's `EquipMask`. asheron-rs has no name for it.
pub const TRINKET_SLOT: EquipMask = EquipMask::from_bits_retain(0x0400_0000);

/// Cloak, whose look has no pattern and which takes damage away, and Chevron Cloak, which casts Cloaked
/// in Skill. asheron-rs has no name for the slot either: it's `Cloak` in
/// ACE's `EquipMask`.
pub const PLAIN_CLOAK: u32 = 44840;
pub const CHEVRON_CLOAK: u32 = 44850;
pub const CLOAK_SLOT: EquipMask = EquipMask::from_bits_retain(0x0800_0000);

pub const COOKING: u32 = SkillId::Cooking as u32;

/// One with these values of its own.
pub fn special(class: u32, values: Values) -> NewItem {
    NewItem {
        own: Some(Own::new(values).unwrap()),
        ..NewItem::new(class, 1)
    }
}

/// What makes a plain Staff the Staff of Frost, as someone had it in the captures. It casts Frost
/// Bolt I, and has three spells for whoever holds it: Aura of Hermetic Link Self III, Creature
/// Enchantment Mastery Self II and Aura of Spirit Drinker Self II. Its material and workmanship are
/// left out, as they were different for each.
pub fn staff_of_frost() -> Values {
    Values {
        value: Some(1398),
        melee_defense: Some(4),
        mana_conversion: Some(1),
        spell: Some(28),
        own_spells: Some(vec![1477, 558, 3254]),
        spellcraft: Some(103),
        difficulty: Some(103),
        max_mana: Some(521),
        mana_time: Some(40),
        description: Some("Staff of Frost".into()),
        ..Values::default()
    }
}

pub struct Test {
    pub server: Server,
    pub store: Arc<FlakyStore>,
    pub ari: u32,
}

impl FlakyStore {
    /// Returns the item's ID.
    pub async fn give(&self, name: &str, class: u32, amount: u32) -> u32 {
        let mut found = self.inner.item_definitions(&[class]).await.unwrap();
        let item = Stack::new(found.remove(0), amount).unwrap();
        match self.inner.give_item(name, item).unwrap() {
            GiveItem::Given(id) => id,
            other => panic!("couldn't give it: {other:?}"),
        }
    }
}

impl Test {
    pub async fn new() -> Self {
        Self::with_npcs(Vec::new()).await
    }

    pub async fn with_npcs(npcs: Vec<NpcRecord>) -> Self {
        Self::with_store(MemoryStore::new().with_npcs(npcs)).await
    }

    pub async fn with_store(inner: MemoryStore) -> Self {
        let store = Arc::new(FlakyStore {
            inner,
            ..Default::default()
        });
        let server = Server::with_store(store.clone());
        let ari = server.add("alice", "Ari").await;
        Self { server, store, ari }
    }

    pub async fn give_to(&self, name: &str, class: u32, amount: u32) -> u32 {
        self.store.give(name, class, amount).await
    }

    pub async fn give(&self, class: u32, amount: u32) -> u32 {
        self.give_to("Ari", class, amount).await
    }

    /// Take this many charges out of one of Ari's essences.
    pub async fn take_charges(&self, essence: u32, count: usize) {
        let store = &self.store.inner;
        for _ in 0..count {
            let items = store.list_items(self.ari).await.unwrap();
            let classes: Vec<u32> = items.iter().map(|it| it.class).collect();
            let known = by_class(store.item_definitions(&classes).await.unwrap());
            let used = Inventory::new(items, &known).0.use_charge(essence).unwrap();
            let stored = store.make_deal(self.ari, &used.deal).await.unwrap();
            assert!(stored.is_some());
        }
    }

    /// Ari has these instead of everything else. Returns their IDs.
    pub async fn fill(&self, items: &[NewItem]) -> Vec<u32> {
        let store = &self.store.inner;
        let before = store.list_items(self.ari).await.unwrap();
        let fill = Move::fill(before, items);
        let moved = store.move_items(self.ari, &fill).await.unwrap();
        moved.unwrap().new_ids
    }

    /// Ari cooks so well that nothing goes wrong.
    pub async fn learn_cooking(&self) {
        let mut stats = CharacterStats::new();
        // Coordination and focus, which count for Cooking
        for attribute in &mut stats.attributes[3..5] {
            attribute.innate = 4000;
        }
        let cooking = skills::info(COOKING).unwrap();
        let price = cooking.training_cost;
        stats.train_skill(cooking, price, 1).unwrap();
        self.store.inner.save_stats(self.ari, &stats).await.unwrap();
    }

    /// Ari has enough Arcane Lore for the trinket: a third of the focus, and 5.
    pub async fn learn_lore(&self) {
        let mut stats = CharacterStats::new();
        stats.attributes[4].innate = 100;
        self.store.inner.save_stats(self.ari, &stats).await.unwrap();
    }

    pub async fn play(&self) -> Player {
        self.server.enter("alice", self.ari).await
    }

    /// Everything Ari has: ID, amount, and the pack that it's in or 0.
    pub async fn has(&self) -> Vec<(u32, u32, u32)> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        let mut items: Vec<_> = items
            .iter()
            .map(|item| (item.id, item.amount, item.container))
            .collect();
        items.sort();
        items
    }
}

pub fn read<T: ACDataType>(payload: &[u8]) -> T {
    let mut reader = Cursor::new(payload);
    let value = T::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload.len() as u64);
    value
}

/// What the player has when they enter the world: the main pack in order, and
/// then each side pack with its contents.
pub fn packs(received: &[Received]) -> (Vec<u32>, Vec<(u32, Vec<u32>)>) {
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let mut main = Vec::new();
    let mut side = Vec::new();
    for (_, payload) in events {
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        if event == GameEvent::LoginPlayerDescription as u32 {
            let description: LoginPlayerDescription = read(&payload[12..]);
            main = description.content_profile.list;
        } else if event == GameEvent::ItemOnViewContents as u32 {
            let contents: ItemOnViewContents = read(&payload[12..]);
            let ids = contents.items.list.iter().map(|item| item.object_id.0);
            side.push((contents.container_id.0, ids.collect()));
        }
    }
    let containers: Vec<u32> = main
        .iter()
        .filter(|item| item.container_type == ContainerProperties::Container)
        .map(|item| item.object_id.0)
        .collect();
    let opened: Vec<u32> = side.iter().map(|(id, _)| *id).collect();
    assert_eq!(containers, opened);
    let items = main
        .iter()
        .filter(|item| item.container_type == ContainerProperties::None);
    (items.map(|item| item.object_id.0).collect(), side)
}

/// What the server told the client, in short.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    ContainerIs(u32, u32),
    /// Item, and who wears or holds it. 0 is nobody.
    WielderIs(u32, u32),
    /// Item, and the `EquipMask` of the slots that it's in.
    SlotsAre(u32, u32),
    /// The same, but this ends the client's wait.
    Wears(u32, u32),
    /// An item is in someone's hand now.
    Held(u32, u32, ParentLocation),
    /// Item, who wears or holds it, its slots, and in which hand if it's in one.
    Worn(u32, u32, u32, Option<ParentLocation>),
    /// Item, container and place.
    Contains(u32, u32, u32),
    /// The same for a pack, which has its place among the other packs.
    ContainsPack(u32, u32, u32),
    /// The same for something else that takes the place of a pack.
    ContainsFocus(u32, u32, u32),
    /// Item, amount and value.
    Size(u32, u32, u32),
    Gone(u32),
    /// Item, container and amount.
    New(u32, u32, u16),
    /// Item, amount, and where it lies in the spawn point's landblock.
    Appears(u32, u16, [f32; 3]),
    /// The player's own item now lies there.
    Lies(u32, [f32; 3]),
    Dropped(u32),
    /// What's in a pack. Without this, the client can't put anything in it.
    Holds(u32, Vec<u32>),
    /// The player doesn't look into this container anymore.
    Closes(u32),
    /// The player has it now, so it isn't in the world anymore.
    Taken(u32),
    /// An item disappeared from the world.
    Vanishes(u32),
    /// How often an item can still be used.
    Uses(u32, i32),
    Vital(CurVitalId, u32),
    /// Whether a chest or a door is locked now.
    Locked(u32, bool),
    /// An object moves like this now, such as a chest that opens.
    Moves(u32, Command),
    Hears(u32, Sound),
    /// A visual effect on someone or something, and how strong it is.
    Effect(u32, i32, f32),
    Burden(i32),
    Coins(i32),
    Refused(u32, WeenieError),
    /// Why something didn't work. The client has the text.
    Mistake(WeenieError),
    /// The skill that was used, what stays as it was, and for each material the average
    /// workmanship and the units.
    Salvaged(u32, Vec<u32>, Vec<(MaterialType, f64, u32)>),
    /// The reason, and whom it's about.
    Error(WeenieErrorWithString, String),
    Text(String),
    /// What someone says to the player: their ID and the text.
    Says(u32, String),
    Level(i32),
    Credits(i32),
    /// The number of their `SummoningMastery`
    Mastery(i32),
    /// How many of an augmentation they have.
    Augmented(PropertyInt, i32),
    /// All experience, and what can still be spent.
    Experience(i64),
    Unspent(i64),
    /// A skill, how much experience is in it, and how hard its last use was that counted.
    Skill(u32, u32, u32),
    /// An attribute: its innate points, its ranks, and how much experience is in it.
    Attribute(AttributeId, u32, u32, u32),
    /// Text about reaching a level.
    Advanced(String),
    /// Text about something that a player made.
    Crafted(String),
    /// Who tinkered this item, and its icon.
    TinkeredBy(u32, String),
    ImbuedBy(u32, String),
    Icon(u32, u32),
    /// An item, and the `IconHighlight` that its icon has now.
    Glows(u32, u32),
    /// What's behind that icon.
    Underlay(u32, u32),
    /// Which files it looks like: its setup, clothing file or palette.
    File(u32, PropertyDataId, u32),
    /// The shade of its color.
    Shade(u32, f64),
    Flag(u32, PropertyBool, bool),
    /// Its name or description.
    Label(u32, PropertyString, String),
    /// The palette template of an item, and its armor level.
    ColorIs(u32, i32),
    ArmorIs(u32, i32),
    /// How an item is now that it changed: its name and value.
    Changed(u32, String, u32),
    /// The red text over the world.
    Status(String),
    /// A title that the player has now, and whether they show it.
    Title(u32, bool),
    /// Text in a window of its own.
    PopUp(String),
    /// The player has to answer this with yes or no. The question has this number.
    Asks(u32, String),
    /// They don't have to anymore.
    AsksNoMore(u32),
    /// The same for whether to change the character.
    AsksAbout(ConfirmationType, u32, String),
    AsksAboutNoMore(ConfirmationType, u32),
    /// The client starts to show a contract, or stops to if it does already. The other
    /// two are the `ContractStage`, and whether it's the one to show first.
    ContractChanges(u32, u32, bool),
    /// A contract is at this stage.
    Contract(u32, u32),
    /// Items that share this number can't be used for so many seconds.
    CoolsDown(u16, f64),
    /// Using something is over, and why.
    Used(WeenieError),
    /// A trade starts: who asked for it, whom the client trades with, and the stamp.
    TradeStarts(u32, u32, f64),
    TradeEnds(EndTradeReason),
    /// The player offers this item.
    Offers(u32),
    /// The other player does.
    Shows(u32),
    /// The player can't offer this item.
    CannotOffer(u32, u32),
    /// This player agrees, or 0 if the client was wrong about what's offered.
    Accepts(u32),
    /// This player doesn't agree anymore.
    Withdraws(u32),
    /// This player took everything back, or 0 after a swap.
    Resets(u32),
    /// Nobody agrees anymore, as the swap wasn't possible.
    NobodyAccepts,
    TradeIsDone,
}

/// The same without what's about using a skill: the player's experience, that of the skill,
/// and that it's higher now. `practice.rs` has the tests for that.
pub fn without_practice(received: &[Received]) -> Vec<Received> {
    let is = |index: usize, message: S2CMessage| {
        let found = received.get(index);
        found.is_some_and(|(opcode, _)| *opcode == message as u32)
    };
    let mut rest = Vec::new();
    let mut index = 0;
    while index < received.len() {
        if is(index + 2, S2CMessage::QualitiesPrivateUpdateSkill)
            && is(index, S2CMessage::QualitiesPrivateUpdateInt64)
        {
            index += 3;
            if is(index, S2CMessage::EffectsSoundEvent) {
                index += 2;
            }
        } else {
            rest.push(received[index].clone());
            index += 1;
        }
    }
    rest
}

pub fn told(received: &[Received]) -> Vec<Told> {
    // Clients could ignore an event with a lower number than the one before.
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let numbers = events.map(|(_, payload)| u32::from_le_bytes(payload[4..8].try_into().unwrap()));
    assert!(numbers.is_sorted_by(|before, after| before < after));
    let one = |(opcode, payload): &Received| {
        let is = |message: S2CMessage| *opcode == message as u32;
        if is(S2CMessage::QualitiesUpdateInstanceId) {
            let update: QualitiesUpdateInstanceId = read(payload);
            let is = match update.key {
                PropertyInstanceId::Container => Told::ContainerIs,
                PropertyInstanceId::Wielder => Told::WielderIs,
                other => panic!("{other:?}"),
            };
            return is(update.object_id.0, update.value.0);
        }
        if is(S2CMessage::QualitiesUpdateInt) {
            let update: QualitiesUpdateInt = read(payload);
            let is = match update.key {
                PropertyInt::Structure => Told::Uses,
                PropertyInt::PaletteTemplate => Told::ColorIs,
                PropertyInt::ArmorLevel => Told::ArmorIs,
                PropertyInt::UiEffects => {
                    return Told::Glows(update.object_id.0, update.value as u32);
                }
                PropertyInt::CurrentWieldedLocation => {
                    return Told::SlotsAre(update.object_id.0, update.value as u32);
                }
                other => panic!("{other:?}"),
            };
            return is(update.object_id.0, update.value);
        }
        if is(S2CMessage::QualitiesUpdateString) {
            let update: QualitiesUpdateString = read(payload);
            let is = match update.key {
                PropertyString::TinkerName => Told::TinkeredBy,
                PropertyString::ImbuerName => Told::ImbuedBy,
                key => return Told::Label(update.object_id.0, key, update.value),
            };
            return is(update.object_id.0, update.value);
        }
        if is(S2CMessage::QualitiesUpdateDataId) {
            let update: QualitiesUpdateDataId = read(payload);
            let is = match update.key {
                PropertyDataId::Icon => Told::Icon,
                PropertyDataId::IconUnderlay => Told::Underlay,
                key => return Told::File(update.object_id.0, key, update.value),
            };
            return is(update.object_id.0, update.value);
        }
        if is(S2CMessage::ItemUpdateObject) {
            let update: ItemUpdateObject = read(payload);
            let about = update.weenie_desc;
            return Told::Changed(update.object_id.0, about.name, about.value.unwrap_or(0));
        }
        if is(S2CMessage::QualitiesUpdateBool) {
            let update: QualitiesUpdateBool = read(payload);
            return match update.key {
                PropertyBool::Locked => Told::Locked(update.object_id.0, update.value),
                key => Told::Flag(update.object_id.0, key, update.value),
            };
        }
        if is(S2CMessage::QualitiesUpdateFloat) {
            let update: QualitiesUpdateFloat = read(payload);
            assert_eq!(update.key, PropertyFloat::Shade);
            return Told::Shade(update.object_id.0, update.value);
        }
        if is(S2CMessage::MovementSetObjectMovement) {
            let update: MovementSetObjectMovement = read(payload);
            let MovementData::Type0(movement) = update.movement_data else {
                panic!("{update:?}");
            };
            let command = movement.state.forward_command.unwrap();
            return Told::Moves(update.object_id.0, command);
        }
        if is(S2CMessage::EffectsSoundEvent) {
            let heard: EffectsSoundEvent = read(payload);
            assert_eq!(heard.volume, 1.0);
            return Told::Hears(heard.object_id.0, heard.sound_type);
        }
        if is(S2CMessage::EffectsPlayScriptType) {
            let seen: EffectsPlayScriptType = read(payload);
            return Told::Effect(seen.object_id.0, seen.script_type, seen.speed);
        }
        if is(S2CMessage::ItemParentEvent) {
            let held: ItemParentEvent = read(payload);
            return Told::Held(held.child_id.0, held.parent_id.0, held.location);
        }
        if is(S2CMessage::ItemUpdateStackSize) {
            let update: ItemUpdateStackSize = read(payload);
            return Told::Size(update.object_id.0, update.amount, update.new_value);
        }
        if is(S2CMessage::ItemServerSaysRemove) {
            return Told::Gone(read::<ItemServerSaysRemove>(payload).object_id.0);
        }
        if is(S2CMessage::ItemCreateObject) {
            let item: ItemCreateObject = read(payload);
            let id = item.object_id.0;
            let about = item.weenie_description;
            let amount = about.stack_size.unwrap_or(1);
            if let Some(ObjectId(wielder)) = about.wielder_id {
                assert_eq!(about.container_id, None);
                let physics = item.physics_description;
                let hand = physics.parent_location;
                assert_eq!(physics.parent_id, hand.as_ref().map(|_| ObjectId(wielder)));
                return Told::Worn(id, wielder, about.slot.unwrap().bits(), hand);
            }
            return match (about.container_id, item.physics_description.position) {
                (Some(container), None) => Told::New(id, container.0, amount),
                (None, Some(position)) => {
                    assert_eq!(position.landcell.0 >> 16, SPAWN_CELL >> 16);
                    let place = position.frame.origin;
                    Told::Appears(id, amount, [place.x, place.y, place.z])
                }
                other => panic!("an item can't be in both or neither: {other:?}"),
            };
        }
        if is(S2CMessage::MovementPositionEvent) {
            let update: MovementPositionEvent = read(payload);
            assert_eq!(update.position.origin.landcell.0 >> 16, SPAWN_CELL >> 16);
            let place = update.position.origin.location;
            return Told::Lies(update.object_id.0, [place.x, place.y, place.z]);
        }
        if is(S2CMessage::InventoryPickupEvent) {
            return Told::Taken(read::<InventoryPickupEvent>(payload).object_id.0);
        }
        if is(S2CMessage::ItemDeleteObject) {
            return Told::Vanishes(read::<ItemDeleteObject>(payload).object_id.0);
        }
        if is(S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel) {
            let update: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
            return Told::Vital(update.key, update.value);
        }
        if is(S2CMessage::QualitiesPrivateUpdateInt) {
            let update: QualitiesPrivateUpdateInt = read(payload);
            return match update.key {
                PropertyInt::EncumbranceVal => Told::Burden(update.value),
                PropertyInt::CoinValue => Told::Coins(update.value),
                PropertyInt::Level => Told::Level(update.value),
                PropertyInt::AvailableSkillCredits => Told::Credits(update.value),
                PropertyInt::SummoningMastery => Told::Mastery(update.value),
                PropertyInt::AugmentationIncreasedCarryingCapacity
                | PropertyInt::AugmentationSpellsRemainPastDeath => {
                    Told::Augmented(update.key, update.value)
                }
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::QualitiesPrivateUpdateInt64) {
            let update: QualitiesPrivateUpdateInt64 = read(payload);
            return match update.key {
                PropertyInt64::TotalExperience => Told::Experience(update.value),
                PropertyInt64::AvailableExperience => Told::Unspent(update.value),
                other => panic!("{other:?}"),
            };
        }
        if is(S2CMessage::QualitiesPrivateUpdateSkill) {
            let update: QualitiesPrivateUpdateSkill = read(payload);
            let skill = update.value;
            assert_eq!(skill.last_used_time, 0.0);
            let difficulty = skill.resistance_of_last_check;
            return Told::Skill(update.key as u32, skill.experience_spent, difficulty);
        }
        if is(S2CMessage::QualitiesPrivateUpdateAttribute) {
            let QualitiesPrivateUpdateAttribute { key, value, .. } = read(payload);
            let (innate, ranks) = (value.innate_points, value.points_raised);
            return Told::Attribute(key, innate, ranks, value.experience_spent);
        }
        if is(S2CMessage::CommunicationTextboxString) {
            let text: CommunicationTextboxString = read(payload);
            if text.type_ == ChatFragmentType::Advancement {
                return Told::Advanced(text.text);
            }
            if text.type_ == ChatFragmentType::Craft {
                return Told::Crafted(text.text);
            }
            assert_eq!(text.type_, ChatFragmentType::Default);
            return Told::Text(text.text);
        }
        assert_eq!(*opcode, GAME_EVENT);
        let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
        if event == GameEvent::ItemServerSaysContainId as u32 {
            let contain: ItemServerSaysContainId = read(&payload[12..]);
            let told = match contain.container_type {
                ContainerProperties::None => Told::Contains,
                ContainerProperties::Container => Told::ContainsPack,
                ContainerProperties::Foci => Told::ContainsFocus,
            };
            return told(
                contain.object_id.0,
                contain.container_id.0,
                contain.slot_index,
            );
        }
        if event == GameEvent::ItemWearItem as u32 {
            let worn: ItemWearItem = read(&payload[12..]);
            return Told::Wears(worn.object_id.0, worn.slot.bits());
        }
        if event == GameEvent::ItemServerSaysMoveItem as u32 {
            return Told::Dropped(read::<ItemServerSaysMoveItem>(&payload[12..]).object_id.0);
        }
        if event == GameEvent::ItemOnViewContents as u32 {
            let list: ItemOnViewContents = read(&payload[12..]);
            let items = list.items.list.iter().map(|item| item.object_id.0);
            return Told::Holds(list.container_id.0, items.collect());
        }
        if event == GameEvent::ItemStopViewingObjectContents as u32 {
            let closed: ItemStopViewingObjectContents = read(&payload[12..]);
            return Told::Closes(closed.object_id.0);
        }
        if event == GameEvent::CommunicationWeenieErrorWithString as u32 {
            let error: CommunicationWeenieErrorWithString = read(&payload[12..]);
            return Told::Error(error.type_, error.text);
        }
        if event == GameEvent::CommunicationHearDirectSpeech as u32 {
            let tell: CommunicationHearDirectSpeech = read(&payload[12..]);
            assert_eq!(tell.type_, ChatFragmentType::Tell);
            return Told::Says(tell.sender_id.0, tell.message);
        }
        if event == GameEvent::SocialAddOrSetCharacterTitle as u32 {
            let title: SocialAddOrSetCharacterTitle = read(&payload[12..]);
            return Told::Title(title.new_title, title.set_as_display_title);
        }
        if event == GameEvent::SocialSendClientContractTracker as u32 {
            let update: SocialSendClientContractTracker = read(&payload[12..]);
            let contract = update.contract_tracker;
            let times = [contract.time_when_done, contract.time_when_repeats];
            assert_eq!((contract.version, times), (0, [0.0; 2]));
            let (id, stage) = (contract.contract_id as u32, contract.contract_stage);
            return match (update.delete_contract, update.set_as_display_contract) {
                (true, first) => Told::ContractChanges(id, stage, first),
                (false, first) => {
                    assert!(!first);
                    Told::Contract(id, stage)
                }
            };
        }
        if event == GameEvent::MagicUpdateEnchantment as u32 {
            let it = read::<MagicUpdateEnchantment>(&payload[12..]).enchantment;
            assert_eq!(it.spell_category, SpellCategory::Cooldown);
            assert_eq!((it.id.layer, it.power_level, it.start_time), (1, 0, 0.0));
            // Clients add 0x8000 to the number.
            return Told::CoolsDown(it.id.id.0 - 0x8000, it.duration);
        }
        if event == GameEvent::InventorySalvageOperationsResultData as u32 {
            let done = read::<InventorySalvageOperationsResultData>(&payload[12..]).result;
            assert_eq!(done.aug_bonus, 0);
            let refused = done.not_salvagable.list.iter().map(|id| id.0);
            let results = done.salvage_results.list.into_iter();
            let results = results.map(|it| (it.material, it.workmanship, it.units));
            return Told::Salvaged(done.skill_used as u32, refused.collect(), results.collect());
        }
        if let Some(told) = told_about_trade(event, &payload[12..]) {
            return told;
        }
        assert_eq!(event, GameEvent::CharacterServerSaysAttemptFailed as u32);
        let failed: CharacterServerSaysAttemptFailed = read(&payload[12..]);
        Told::Refused(failed.object_id.0, failed.reason)
    };
    received.iter().map(one).collect()
}

fn told_about_trade(event: u32, payload: &[u8]) -> Option<Told> {
    let is = |other: GameEvent| event == other as u32;
    Some(if is(GameEvent::CommunicationTransientString) {
        Told::Status(read::<CommunicationTransientString>(payload).message)
    } else if is(GameEvent::CommunicationPopUpString) {
        Told::PopUp(read::<CommunicationPopUpString>(payload).message)
    } else if is(GameEvent::CharacterConfirmationRequest) {
        let request: CharacterConfirmationRequest = read(payload);
        match request.confirmation_type {
            ConfirmationType::YesNo => Told::Asks(request.context_id, request.text),
            kind => Told::AsksAbout(kind, request.context_id, request.text),
        }
    } else if is(GameEvent::CharacterConfirmationDone) {
        let done: CharacterConfirmationDone = read(payload);
        match done.confirmation_type {
            ConfirmationType::YesNo => Told::AsksNoMore(done.context_id),
            kind => Told::AsksAboutNoMore(kind, done.context_id),
        }
    } else if is(GameEvent::ItemUseDone) {
        Told::Used(read::<ItemUseDone>(payload).failure_type)
    } else if is(GameEvent::TradeRegisterTrade) {
        let trade: TradeRegisterTrade = read(payload);
        Told::TradeStarts(trade.initiator_id.0, trade.partner_id.0, trade.stamp)
    } else if is(GameEvent::TradeCloseTrade) {
        Told::TradeEnds(read::<TradeCloseTrade>(payload).reason)
    } else if is(GameEvent::TradeAddToTrade) {
        let added: TradeAddToTrade = read(payload);
        assert_eq!(added.slot, 0);
        match added.side {
            TradeSide::Self_ => Told::Offers(added.object_id.0),
            TradeSide::Partner => Told::Shows(added.object_id.0),
        }
    } else if is(GameEvent::TradeTradeFailure) {
        let failure: TradeTradeFailure = read(payload);
        Told::CannotOffer(failure.object_id.0, failure.reason)
    } else if is(GameEvent::TradeAcceptTrade) {
        Told::Accepts(read::<TradeAcceptTrade>(payload).object_id.0)
    } else if is(GameEvent::TradeDeclineTrade) {
        Told::Withdraws(read::<TradeDeclineTrade>(payload).object_id.0)
    } else if is(GameEvent::TradeResetTrade) {
        Told::Resets(read::<TradeResetTrade>(payload).object_id.0)
    } else if is(GameEvent::TradeClearTradeAcceptance) {
        Told::NobodyAccepts
    } else if is(GameEvent::CommunicationWeenieError) {
        match read::<CommunicationWeenieError>(payload).type_ {
            WeenieError::TradeComplete => Told::TradeIsDone,
            error => Told::Mistake(error),
        }
    } else {
        return None;
    })
}

pub fn action(action: GameAction, numbers: &[u32]) -> Vec<u8> {
    let data: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    game_action(action as u32, &data)
}

pub fn put(item: u32, container: u32, place: u32) -> Vec<u8> {
    action(
        GameAction::InventoryPutItemInContainer,
        &[item, container, place],
    )
}

/// Wear or hold an item in these slots.
pub fn wear(item: u32, slots: EquipMask) -> Vec<u8> {
    action(GameAction::InventoryGetAndWieldItem, &[item, slots.bits()])
}

/// The slots that a shirt takes.
pub fn shirt() -> EquipMask {
    EquipMask::CHEST_UNDERWEAR
        | EquipMask::ABDOMEN_UNDERWEAR
        | EquipMask::UPPER_ARMS_UNDERWEAR
        | EquipMask::LOWER_ARMS_UNDERWEAR
}

pub fn merge(from: u32, to: u32, amount: u32) -> Vec<u8> {
    action(GameAction::InventoryStackableMerge, &[from, to, amount])
}

pub fn split(stack: u32, container: u32, place: u32, amount: u32) -> Vec<u8> {
    action(
        GameAction::InventoryStackableSplitToContainer,
        &[stack, container, place, amount],
    )
}

pub async fn tell(player: &mut Player, message: Vec<u8>) -> Vec<Told> {
    told(&player.send(message).await)
}

pub fn drop_item(item: u32) -> Vec<u8> {
    action(GameAction::InventoryDropItem, &[item])
}

pub fn split_to_ground(stack: u32, amount: u32) -> Vec<u8> {
    action(GameAction::InventoryStackableSplitTo3D, &[stack, amount])
}

/// Give some of a stack, or all of it, to someone.
pub fn give(to: u32, item: u32, amount: u32) -> Vec<u8> {
    action(GameAction::InventoryGiveObjectRequest, &[to, item, amount])
}

pub const SPAWN_CELL: u32 = 0xA9B4_0019;
pub const SPAWN: [f32; 3] = [84.0, 7.1, 94.005];

/// Say that the character is at `origin` now, which can be in the landblock to the
/// west. `number` has to be higher than in the last one.
pub fn stand_at(number: u32, mut origin: [f32; 3]) -> Vec<u8> {
    let mut block = SPAWN_CELL >> 16;
    if origin[0] < 0.0 {
        origin[0] += 192.0;
        block -= 0x100;
    }
    let [x, y] = [origin[0], origin[1]].map(|v| (v / 24.0) as u32);
    let cell = block << 16 | (x * 8 + y + 1);
    let mut data = cell.to_le_bytes().to_vec();
    for value in origin.into_iter().chain([1.0, 0.0, 0.0, 0.0]) {
        data.extend(value.to_le_bytes());
    }
    // Instance, server control, teleport and force position, and then whether it's on
    // the ground
    data.extend([1u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    data.extend([1, 0, 0, 0]);
    let kind = GameAction::MovementAutonomousPosition as u32;
    let payload = [&number.to_le_bytes()[..], &kind.to_le_bytes(), &data[..]].concat();
    message(0xF7B1, &payload)
}

pub const TURN_RIGHT: u32 = 0x6500_000D;

/// Say that the player presses a key or none, and what the client heard about last.
pub async fn press(
    player: &mut Player,
    number: u32,
    key: Option<u32>,
    control: u16,
) -> Vec<Received> {
    let mut standing = stand_at(number, SPAWN);
    let end = standing.len();
    standing[end - 10..end - 8].copy_from_slice(&control.to_le_bytes());
    // What comes after the number and the kind of the action is the same.
    let place = &standing[end - 44..];
    let flag = match key {
        None => 0,
        Some(TURN_RIGHT) => 0x100,
        Some(_) => 0x4,
    };
    let mut data = super::allegiance::words(&[number, GameAction::MovementMoveToState as u32]);
    data.extend(super::allegiance::words(&[0x3 | flag, 1, 0x8000_003D]));
    data.extend(key.into_iter().flat_map(u32::to_le_bytes));
    data.extend(place);
    player.send(message(0xF7B1, &data)).await
}

pub fn inscribe(item: u32, text: &str) -> Vec<u8> {
    let set = WritingSetInscription {
        object_id: ObjectId(item),
        inscription: text.into(),
    };
    game_action(
        GameAction::WritingSetInscription as u32,
        &encode_message(&set),
    )
}

pub const HAND: EquipMask = EquipMask::MELEE_WEAPON;
pub const SHIELD: EquipMask = EquipMask::SHIELD;
/// The slot of weapons for two hands in the captures. asheron-rs has no name for it.
pub const BOTH_HANDS: EquipMask = EquipMask::from_bits_retain(0x0200_0000);

/// What the client is told when a player puts something on that they carried.
pub fn worn(item: u32, by: u32, slots: EquipMask, hand: Option<ParentLocation>) -> Vec<Told> {
    let slots = slots.bits();
    let mut told = vec![
        Told::Wears(item, slots),
        Told::Hears(by, Sound::WieldObject),
        Told::ContainerIs(item, 0),
        Told::WielderIs(item, by),
        Told::SlotsAre(item, slots),
    ];
    told.extend(hand.map(|hand| Told::Held(item, by, hand)));
    told
}

/// What it's told before it hears where the item goes.
pub fn taken_off(item: u32, by: u32, is_held: bool) -> Vec<Told> {
    let mut told = vec![
        Told::Hears(by, Sound::UnwieldObject),
        Told::WielderIs(item, 0),
        Told::SlotsAre(item, 0),
    ];
    told.extend(is_held.then_some(Told::Taken(item)));
    told
}

/// What others are told when it leaves a hand. Without the first one, their client
/// says that someone else wields it when they get it later.
pub fn put_away(item: u32) -> [Told; 2] {
    [Told::WielderIs(item, 0), Told::Taken(item)]
}

/// Send a request that has the character walk somewhere, and wait until that's over
/// without walking. Returns everything else that the client is told.
pub async fn tell_from_afar(player: &mut Player, request: Vec<u8>) -> Vec<Told> {
    let mut received = player.send(request).await;
    assert!(opcodes(&received).contains(&MOTION), "nobody walks");
    received.extend(player.wake().await);
    received.retain(|(opcode, _)| *opcode != MOTION);
    told(&received)
}

/// Flinrala Ryndmad, close enough to new characters, and looking at them.
pub fn flinrala() -> NpcRecord {
    let [_, flinrala, ..] = npcs::temporary();
    let [x, y, z] = SPAWN;
    NpcRecord {
        cell: SPAWN_CELL,
        x,
        y: y + 2.0,
        z,
        qw: 0.0,
        qz: 1.0,
        ..flinrala
    }
}

/// Someone who takes this item, says thanks, and gives this much experience a
/// second later.
pub fn wanting(item: u32, experience: u32) -> NpcRecord {
    let thanks = EmoteRecord {
        category: EmoteCategory::GiveEmoteCategory as u32,
        item,
        step: 1,
        action: EmoteType::TellEmoteType as u32,
        delay: 0.0,
        text: "Thanks!".into(),
        ..Default::default()
    };
    let reward = EmoteRecord {
        step: 2,
        action: EmoteType::AwardNoShareXPEmoteType as u32,
        delay: 1.0,
        text: String::new(),
        amount: experience,
        ..thanks.clone()
    };
    NpcRecord {
        emotes: vec![thanks, reward],
        ..flinrala()
    }
}
