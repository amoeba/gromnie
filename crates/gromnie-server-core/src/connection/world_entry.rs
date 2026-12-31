//! World-entry (post-`LoginSendEnterWorld`) messages: character info, chat
//! channel registration, and the player object the client needs to enter the
//! 3D world. Wire layouts mirror ACE/pcap (see docs/acnetworkprotocol.md and
//! etc/data/pcaps/entergameworld.pcap).

use std::io::Cursor;

use asheron_rs::enums::{
    ACBaseQualitiesFlags, ACQualitiesFlags, CharacterOptions2, ChatFragmentType, GameMessageGroup,
    ObjectDescriptionFlag, PropertyDataId, PropertyInt, PropertyInt64, PropertyString,
};
use asheron_rs::messages::s2c::ItemDeleteObject;
use asheron_rs::types::ObjectId;
use asheron_rs::writers::{write_packed_dword, write_string};

use super::Connection;
use super::allegiance::to_client_options;
use super::combat;
use super::crafting;
use super::effects::physics_state;
use super::examine;
use super::game_actions::{OPEN_CHANNELS, listen_option};
use super::items::{content_profile, total_burden, total_coins, worn_items};
use super::movement::write_position;
use super::shortcuts;
use super::skills::write_skill_table;
use super::{enchantments, spells, vitae};
use super::{fellowship, gifts, permits, trade};
use crate::appearance::{Appearance, CharacterSetup, body_for};
use crate::experience::{ATTRIBUTES_COUNT, CharacterStats, VITALS_COUNT};
use crate::items::moves::Inventory;
use crate::items::{MAX_PACK_ITEMS, MAX_SIDE_PACKS};
use crate::killers::KillerStatus;
use crate::movement::{INSTANCE_SEQUENCE, Snapshot};
use crate::protocol;
use crate::protocol::{
    OPCODE_COMMUNICATION_TEXTBOX_STRING, OPCODE_ORDERED_GAME_EVENT,
    OPCODE_QUALITIES_PRIVATE_UPDATE_INT,
};
use crate::skills;
use crate::vitae::Toll;
use crate::world::Avatar;

const EVENT_LOGIN_PLAYER_DESCRIPTION: u32 = 0x0013;
pub(super) const EVENT_COMMUNICATION_WEENIE_ERROR: u32 = 0x028A;
pub(super) const EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING: u32 = 0x028B;
const EVENT_COMMUNICATION_CHAT_ROOM_TRACKER: u32 = 0x0295;
const EVENT_CHARACTER_RETURN_PING: u32 = 0x01EA;

// WeenieError / WeenieErrorWithString / TurbineChatChannel values from ACE.
const WEENIE_ERROR_TURBINE_CHAT_IS_ENABLED: u32 = 0x051D;
const WEENIE_ERROR_STRING_ENTERED_CHANNEL: u32 = 0x051B;
const WEENIE_ERROR_STRING_LEFT_CHANNEL: u32 = 0x051C;

pub(super) fn align4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

pub(super) fn write_u32s(out: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
pub(super) fn write_string16l(out: &mut Vec<u8>, value: &str) {
    let mut cursor = Cursor::new(Vec::new());
    write_string(&mut cursor, value).expect("writing a string to Vec cannot fail");
    out.extend_from_slice(&cursor.into_inner());
}

#[expect(clippy::expect_used, reason = "writing to a Vec cannot fail")]
fn write_packed(out: &mut Vec<u8>, value: u32) {
    let mut cursor = Cursor::new(Vec::new());
    write_packed_dword(&mut cursor, value).expect("writing a packed dword to Vec cannot fail");
    out.extend_from_slice(&cursor.into_inner());
}

pub(super) fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// `others` are numbers that aren't in the stats. `now` is in milliseconds.
pub(crate) fn encode_login_player_description(
    name: &str,
    stats: &CharacterStats,
    age: u32,
    setup: CharacterSetup,
    items: &Inventory,
    others: Vec<(PropertyInt, i32)>,
    now: u64,
) -> Vec<u8> {
    let total_credits = skills::total_credits(setup.heritage_group, stats.level);
    // Base qualities: property flags + weenie type + property hash tables.
    let mut int_props = vec![
        (PropertyInt::TotalSkillCredits as u32, total_credits as i32),
        (
            PropertyInt::AvailableSkillCredits as u32,
            stats.available_skill_credits(setup.heritage_group) as i32,
        ),
        (PropertyInt::Level as u32, stats.level.max(1) as i32),
        (
            PropertyInt::HeritageGroup as u32,
            setup.heritage_group as i32,
        ),
        (PropertyInt::Gender as u32, setup.gender as i32),
        // Nobody is a Player Killer Lite when they enter.
        (
            PropertyInt::PlayerKillerStatus as u32,
            KillerStatus::of(stats, age).number(),
        ),
        (
            PropertyInt::EncumbranceVal as u32,
            total_burden(items.items().iter()),
        ),
        (PropertyInt::CoinValue as u32, total_coins(items.items())),
    ];
    if stats.summoning_mastery > 0 {
        let mastery = stats.summoning_mastery as i32;
        int_props.push((PropertyInt::SummoningMastery as u32, mastery));
    }
    if stats.deaths.count > 0 {
        let deaths = vitae::properties(&stats.deaths).into_iter();
        int_props.extend(deaths.map(|(key, value)| (key as u32, value)));
    }
    let augmentations = stats.augmentations.all();
    int_props.extend(augmentations.map(|(it, count)| (it.property() as u32, count as i32)));
    int_props.extend(others.into_iter().map(|(key, value)| (key as u32, value)));
    let int64_props: [(u32, i64); 2] = [
        (
            PropertyInt64::TotalExperience as u32,
            stats.total_experience as i64,
        ),
        (
            PropertyInt64::AvailableExperience as u32,
            stats.available_experience as i64,
        ),
    ];
    let property_flags = ACBaseQualitiesFlags::PROPERTY_INT
        | ACBaseQualitiesFlags::PROPERTY_INT64
        | ACBaseQualitiesFlags::PROPERTY_STRING
        | ACBaseQualitiesFlags::PROPERTY_DATA_ID;

    let mut out = Vec::new();
    write_u32s(&mut out, &[property_flags.bits(), 10]); // WeenieType::Creature

    // Int32 property table
    push_u16(&mut out, int_props.len() as u16);
    push_u16(&mut out, 64);
    for (key, value) in int_props {
        write_u32s(&mut out, &[key, value as u32]);
    }

    // Int64 property table
    push_u16(&mut out, int64_props.len() as u16);
    push_u16(&mut out, 64);
    for (key, value) in int64_props {
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }

    // String property table (Name)
    push_u16(&mut out, 1);
    push_u16(&mut out, 32);
    out.extend_from_slice(&(PropertyString::Name as u32).to_le_bytes());
    write_string16l(&mut out, name);

    // DataId property table
    let body = body_for(setup.heritage_group, setup.gender);
    push_u16(&mut out, 1);
    push_u16(&mut out, 32);
    let combat_table = PropertyDataId::CombatTable as u32;
    write_u32s(&mut out, &[combat_table, body.combat_table_id]);

    // Qualities: vector flags, has_health, attributes, skills, spells. Retail
    // left out an empty spellbook.
    let spellbook = spells::to_client(&stats.spells);
    let mut vector_flags = ACQualitiesFlags::ATTRIBUTES | ACQualitiesFlags::SKILLS;
    vector_flags.set(ACQualitiesFlags::SPELL_BOOK, spellbook.is_some());
    let enchantments = enchantments::registry(&stats.enchantments, age);
    vector_flags.set(ACQualitiesFlags::ENCHANTMENTS, enchantments.is_some());
    write_u32s(&mut out, &[vector_flags.bits(), 1]);

    // AttributeCache.Full: six attributes + three vitals.
    write_u32s(&mut out, &[0x1FF]);
    for attr in &stats.attributes {
        write_u32s(&mut out, &[attr.ranks, attr.innate, attr.experience_spent]);
    }
    for vital in &stats.vitals {
        write_u32s(
            &mut out,
            &[
                vital.ranks,
                vital.innate,
                vital.experience_spent,
                vital.current,
            ],
        );
    }

    write_skill_table(&mut out, stats, now);
    if let Some(spellbook) = spellbook {
        out.extend(spellbook);
    }
    if let Some(enchantments) = enchantments {
        out.extend(protocol::encode_message(&enchantments));
    }

    // PlayerModule: option flags, CharacterOptions1, shortcuts, 8 spell bars,
    // SpellbookFilters, CharacterOptions2, inventory, and what's worn or held.
    // CharacterOptions2 | SpellbookFilters | SpellLists8, and maybe
    // CharacterOptionDataFlag.Shortcut in ACE, which asheron-rs has no name for
    const SHORTCUTS: u32 = 0x1;
    let shortcuts = shortcuts::to_client(&stats.shortcuts);
    let option_flags = 0x40 | 0x20 | 0x400 | shortcuts.as_ref().map_or(0, |_| SHORTCUTS);
    let (deceives, shown) = examine::to_client_options(stats.disclosure);
    let (kept, kept_too) = stats.client_options.sets();
    let first_options = (to_client_options(stats.allegiance)
        | kept
        | deceives
        | gifts::to_client_options(stats)
        | trade::to_client_options(stats)
        | fellowship::to_client_options(stats)
        | combat::to_client_options(stats)
        | crafting::to_client_options(stats)
        | permits::to_client_options(stats))
    .bits();
    write_u32s(&mut out, &[option_flags, first_options]);
    if let Some(shortcuts) = shortcuts {
        write_u32s(&mut out, &[shortcuts.count]);
        for shortcut in &shortcuts.list {
            out.extend(protocol::encode_message(shortcut));
        }
    }
    for bar in stats.spells.bars() {
        out.extend(protocol::encode_message(&spells::bar_to_client(bar)));
    }
    let mut options = shown | kept_too;
    for (channel, _) in OPEN_CHANNELS {
        options.set(
            listen_option(channel),
            !stats.muted_channels.contains(&channel),
        );
    }
    options.set(CharacterOptions2::APPEAR_OFFLINE, stats.appear_offline);
    options.set(CharacterOptions2::HEAR_PKDEATH, !stats.ignores_defeats);
    // SpellbookFilters, CharacterOptions2
    write_u32s(&mut out, &[stats.spells.filter().bits(), options.bits()]);
    let content = content_profile(items.contents(0));
    write_u32s(&mut out, &[content.count]);
    for entry in &content.list {
        out.extend(protocol::encode_message(entry));
    }
    let worn = worn_items(items);
    write_u32s(&mut out, &[worn.len() as u32]);
    for entry in &worn {
        out.extend(protocol::encode_message(entry));
    }
    debug_assert_eq!(stats.attributes.len(), ATTRIBUTES_COUNT);
    debug_assert_eq!(stats.vitals.len(), VITALS_COUNT);
    out
}

pub(crate) fn encode_chat_room_tracker(allegiance_room: u32) -> Vec<u8> {
    // ACE GameEventSetTurbineChatChannels field order.
    let mut out = Vec::new();
    write_u32s(
        &mut out,
        &[
            allegiance_room,
            2,  // General
            3,  // Trade
            4,  // LFG
            5,  // Roleplay
            10, // Olthoi
            0,  // society
            7,  // SocietyCelestialHand
            8,  // SocietyEldrytchWeb
            9,  // SocietyRadiantBlood
        ],
    );
    out
}

pub(crate) fn encode_weenie_error(error: u32) -> Vec<u8> {
    error.to_le_bytes().to_vec()
}

pub(crate) fn encode_weenie_error_with_string(error: u32, text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&error.to_le_bytes());
    write_string16l(&mut out, text);
    out
}

pub(crate) fn encode_textbox_string(text: &str, chat_type: ChatFragmentType) -> Vec<u8> {
    let mut out = Vec::new();
    write_string16l(&mut out, text);
    write_u32s(&mut out, &[chat_type as u32]);
    out
}

/// ACE `GameMessageCreateObject` for a player, the client's own or another.
pub(crate) fn encode_player_create_object(avatar: &Avatar, state: &Snapshot) -> Vec<u8> {
    let Appearance { setup, look } = &avatar.appearance;
    let look = look.as_deref();
    let body = body_for(setup.heritage_group, setup.gender);
    let scale = body.scale();
    let mut out = Vec::new();
    out.extend_from_slice(&avatar.id.to_le_bytes());

    out.extend(protocol::encode_message(&avatar.appearance.description()));

    // PhysicsDesc: CSetup|MTable|STable|PeTable|Position, and maybe ObjScale.
    const PHYSICS_FLAGS: u32 = 0x0001 | 0x0002 | 0x0800 | 0x1000 | 0x8000;
    const OBJ_SCALE: u32 = 0x0080;
    let physics_flags = PHYSICS_FLAGS | scale.map_or(0, |_| OBJ_SCALE);
    let physics_state = physics_state(state.hidden, state.frozen).bits();
    write_u32s(&mut out, &[physics_flags, physics_state]);
    write_position(&mut out, &state.position);
    // MotionId, SoundId, PhysicsScriptId, SetupId.
    write_u32s(
        &mut out,
        &[
            look.and_then(|look| look.motion_table_id)
                .unwrap_or(body.motion_table_id),
            body.sound_table_id,
            body.physics_table_id,
            look.and_then(|look| look.setup_id)
                .unwrap_or(setup.setup_id),
        ],
    );
    if let Some(scale) = scale {
        out.extend_from_slice(&scale.to_le_bytes());
    }
    let sequences = &state.sequences;
    for sequence in [
        sequences.position,
        sequences.movement,
        0, // State, see `Visibility`
        sequences.vector,
        sequences.teleport,
        sequences.server_control,
        sequences.force_position,
        sequences.look,
        INSTANCE_SEQUENCE,
    ] {
        push_u16(&mut out, sequence);
    }
    align4(&mut out);

    // PublicWeenieDesc: ItemsCapacity | ContainersCapacity | Usable |
    // UseRadius | RadarBehavior.
    const WEENIE_FLAGS: u32 = 0x0000_0002 | 0x0000_0004 | 0x0000_0010 | 0x0000_0020 | 0x0080_0000;
    write_u32s(&mut out, &[WEENIE_FLAGS]);
    write_string16l(&mut out, &avatar.name);
    write_packed(&mut out, 1); // WeenieClassId
    write_packed(&mut out, 0); // Icon
    write_u32s(&mut out, &[0x10]); // ItemType::CREATURE
    let behavior = ObjectDescriptionFlag::STUCK
        | ObjectDescriptionFlag::PLAYER
        | ObjectDescriptionFlag::ATTACKABLE
        | avatar.killer_status.flags();
    write_u32s(&mut out, &[behavior.bits()]);
    align4(&mut out);
    write_u8_into(&mut out, MAX_PACK_ITEMS); // ItemsCapacity
    write_u8_into(&mut out, MAX_SIDE_PACKS); // ContainersCapacity
    write_u32s(&mut out, &[0x0000_0001]); // Usable::No
    out.extend_from_slice(&0.5f32.to_le_bytes()); // UseRadius
    write_u8_into(&mut out, 4); // RadarBehavior::ShowAlways
    align4(&mut out);
    out
}

fn write_u8_into(out: &mut Vec<u8>, value: u8) {
    out.push(value);
}

impl Connection {
    pub(crate) fn build_ordered_game_event(
        &mut self,
        character_id: u32,
        event_opcode: u32,
        event_payload: &[u8],
    ) -> Vec<Vec<u8>> {
        self.flow.game_event_sequence += 1;
        let sequence = self.flow.game_event_sequence;
        let mut payload = Vec::with_capacity(12 + event_payload.len());
        write_u32s(&mut payload, &[character_id, sequence, event_opcode]);
        payload.extend_from_slice(event_payload);
        self.build_ui_message(OPCODE_ORDERED_GAME_EVENT, &payload)
    }

    pub(crate) fn build_character_description(
        &mut self,
        character_id: u32,
        name: &str,
        stats: &CharacterStats,
        age: u32,
        setup: CharacterSetup,
        items: &Inventory,
    ) -> Vec<Vec<u8>> {
        self.flow.toll = Toll::of(stats);
        // Retail sent the rank even if it's 0.
        let mut others = vec![(
            PropertyInt::AllegianceRank,
            self.flow.allegiance_rank as i32,
        )];
        if let Some(time) = self.flow.last_house_purchase {
            let time = i32::try_from(time).unwrap_or(i32::MAX);
            others.push((PropertyInt::HousePurchaseTimestamp, time));
        }
        let payload = encode_login_player_description(
            name,
            stats,
            age,
            setup,
            items,
            others,
            self.milliseconds(),
        );
        self.build_ordered_game_event(character_id, EVENT_LOGIN_PLAYER_DESCRIPTION, &payload)
    }

    pub(crate) fn build_turbine_chat_enabled(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error(WEENIE_ERROR_TURBINE_CHAT_IS_ENABLED);
        self.build_ordered_game_event(character_id, EVENT_COMMUNICATION_WEENIE_ERROR, &payload)
    }

    pub(crate) fn build_joined_chat_channel(
        &mut self,
        character_id: u32,
        channel: &str,
    ) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error_with_string(WEENIE_ERROR_STRING_ENTERED_CHANNEL, channel);
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
            &payload,
        )
    }

    pub(super) fn build_left_chat_channel(
        &mut self,
        character_id: u32,
        channel: &str,
    ) -> Vec<Vec<u8>> {
        let payload = encode_weenie_error_with_string(WEENIE_ERROR_STRING_LEFT_CHANNEL, channel);
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
            &payload,
        )
    }

    pub(crate) fn build_chat_room_tracker(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = encode_chat_room_tracker(self.flow.allegiance_room);
        self.build_ordered_game_event(
            character_id,
            EVENT_COMMUNICATION_CHAT_ROOM_TRACKER,
            &payload,
        )
    }

    pub(crate) fn build_ping_response(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        self.build_ordered_game_event(character_id, EVENT_CHARACTER_RETURN_PING, &[])
    }

    pub(crate) fn build_textbox_string(&mut self, text: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(text, ChatFragmentType::Default)
    }

    pub(super) fn build_typed_textbox_string(
        &mut self,
        text: &str,
        chat_type: ChatFragmentType,
    ) -> Vec<Vec<u8>> {
        let payload = encode_textbox_string(text, chat_type);
        self.build_ui_message(OPCODE_COMMUNICATION_TEXTBOX_STRING, &payload)
    }

    pub(crate) fn build_player_create_object(
        &mut self,
        avatar: &Avatar,
        state: &Snapshot,
    ) -> Vec<Vec<u8>> {
        let payload = encode_player_create_object(avatar, state);
        self.build_s2c_message_in_group(
            protocol::OPCODE_ITEM_CREATE_OBJECT,
            &payload,
            GameMessageGroup::SmartBox,
        )
    }

    pub(crate) fn build_player_delete_object(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&ItemDeleteObject {
            object_id: ObjectId(character_id),
            object_instance_sequence: INSTANCE_SEQUENCE,
        });
        self.build_s2c_message_in_group(
            protocol::OPCODE_ITEM_DELETE_OBJECT,
            &payload,
            GameMessageGroup::SmartBox,
        )
    }

    /// Tell the client its character's rank in the allegiance, or 0 without one.
    pub(super) fn build_rank_update(&mut self, rank: u32) -> Vec<Vec<u8>> {
        self.flow.rank_sequence = self.flow.rank_sequence.wrapping_add(1);
        let mut payload = vec![self.flow.rank_sequence];
        write_u32s(&mut payload, &[PropertyInt::AllegianceRank as u32, rank]);
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_INT, &payload)
    }

    /// Tell the client how many seconds its character has been played.
    pub(crate) fn build_age_update(&mut self, age: u32) -> Vec<Vec<u8>> {
        let mut payload = vec![0]; // sequence
        write_u32s(&mut payload, &[PropertyInt::Age as u32, age]);
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_INT, &payload)
    }
}
