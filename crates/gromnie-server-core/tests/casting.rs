//! Integration tests for casting spells. What the clients are told, and the order, are
//! those of retail captures from January 2017.

#[path = "common/afflicted.rs"]
mod afflicted;
#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Waker};

use afflicted::afflicted;
use asheron_rs::enums::{
    ArmorHighlightMask, AttackHeight, AttributeId, ChatFragmentType, CombatMode, Command,
    CurVitalId, EnchantmentRegistryFlags, EnchantmentTypeFlags, EquipMask, EquipmentSet,
    GameAction, GameEvent, ItemType, MovementOption, PhysicsState, PropertyFloat, PropertyInt,
    PropertyString, ResistHighlightMask, S2CMessage, SkillId, Sound, SpellCategory, StanceMode,
    WeaponHighlightMask, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleVictimNotificationEventOther, CommunicationTransientString,
    CommunicationWeenieError, CommunicationWeenieErrorWithString, ItemSetAppraiseInfo, ItemUseDone,
    LoginPlayerDescription, MagicDispelMultipleEnchantments, MagicPurgeEnchantments,
    MagicRemoveEnchantment, MagicUpdateEnchantment,
};
use asheron_rs::messages::s2c::{
    CombatHandlePlayerDeathEvent, CommunicationHearSpeech, CommunicationTextboxString,
    EffectsPlayScriptType, EffectsSoundEvent, ItemCreateObject, ItemDeleteObject, ItemSetState,
    MovementPositionEvent, MovementSetObjectMovement, QualitiesPrivateUpdateAttribute2ndLevel,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{
    Enchantment, EnchantmentRegistry, Frame, MovementData, PackableList, SpellId,
};
use common::allegiance::{events, sworn};
use common::examining::{appraise, mana_of, query, share};
use common::items::*;
use common::*;
use gromnie_server_core::enchantments::Enchantments;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::fixtures;
use gromnie_server_core::items::NewItem;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::monsters::{MonsterRecord, temporary};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::skills;
use gromnie_server_core::spells::SpellRecord;
use gromnie_server_core::store::{MemoryStore, Played, Store};
use gromnie_server_core::ties::Ties;

const WAND: u32 = 12748;
/// Hieromancer's Orb
const ORB: u32 = 9064;
const SEARING_ORB: u32 = 27881;
/// Only some of these have spells, such as the Staff of Frost.
const STAFF: u32 = 2547;
const LEAD_SCARAB: u32 = 691;
const COPPER_SCARAB: u32 = 686;
const SILVER_SCARAB: u32 = 688;
const IRON_SCARAB: u32 = 689;
const GOLD_SCARAB: u32 = 687;
const PYREAL_SCARAB: u32 = 690;
const PLATINUM_SCARAB: u32 = 8897;
const MANA_SCARAB: u32 = 37155;
const DIAMOND_SCARAB: u32 = 7299;
const CHORIZITE: u32 = 7581;
const GEM_OF_STILLNESS: u32 = 9193;
const PRISMATIC_TAPER: u32 = 20631;
const FOCI_OF_ENCHANTMENT: u32 = 15268;
const FOCI_OF_ARTIFICE: u32 = 15269;
const FOCI_OF_VERDANCY: u32 = 15270;
const FOCI_OF_STRIFE: u32 = 15271;
const FOCI_OF_SHADOW: u32 = 43173;
/// What it takes for all spells here.
const COMPONENTS: [(u32, u32); 9] = [
    (LEAD_SCARAB, 5),
    (PRISMATIC_TAPER, 25),
    (FOCI_OF_ENCHANTMENT, 1),
    (FOCI_OF_ARTIFICE, 1),
    (FOCI_OF_VERDANCY, 1),
    (FOCI_OF_STRIFE, 1),
    (FOCI_OF_SHADOW, 1),
    (COPPER_SCARAB, 5),
    (SILVER_SCARAB, 5),
];
const HEAL_SELF: u32 = 6;
const HARM_OTHER: u32 = 7;
const DRAIN_HEALTH: u32 = 1237;
const SHOCK_WAVE: u32 = 64;
const INVULNERABILITY: u32 = 18;
const IMPERIL: u32 = 25;
const ARMOR: u32 = 24;
const FIRE_PROTECTION: u32 = 20;
const FIRE_VULNERABILITY: u32 = 21;
const REGENERATION: u32 = 165;
const FESTER: u32 = 171;
const MAGIC_YIELD: u32 = 280;
const WEAKNESS: u32 = 3;
const CURSES: [u32; 5] = [
    DESTRUCTIVE_CURSE,
    CORROSION,
    CORRUPTION,
    FESTERING_CURSE,
    WEAKENING_CURSE,
];
/// Spells that last for a minute, and do someone else no good.
const WEAKENING: [u32; 5] = [IMPERIL, FIRE_VULNERABILITY, FESTER, MAGIC_YIELD, WEAKNESS];
const BLOOD_DRINKER: u32 = 35;
const HEART_SEEKER: u32 = 1587;
const DEFENDER: u32 = 1599;
const SWIFT_KILLER: u32 = 49;
const HERMETIC_LINK: u32 = 1475;
const SPIRIT_DRINKER: u32 = 3253;
const FOCUS: u32 = 1421;
const WILLPOWER: u32 = 1445;
const REVITALIZE: u32 = 1177;
const HEALTH_TO_MANA: u32 = 1278;
const STAMINA_TO_HEALTH: u32 = 1664;
const STAMINA_TO_MANA: u32 = 1676;
const FLAME_BOLT: u32 = 27;
const FROST_BOLT: u32 = 28;
const ACID_STREAM: u32 = 58;
const LIGHTNING_BOLT: u32 = 75;
const FORCE_BOLT: u32 = 86;
const WHIRLING_BLADE: u32 = 92;
const FLAME_STREAK: u32 = 1796;
const FLAME_ARC: u32 = 2739;
const NETHER_BOLT: u32 = 5349;
const DESTRUCTIVE_CURSE: u32 = 5339;
const CORROSION: u32 = 5387;
const CORRUPTION: u32 = 5395;
const FLAME_VOLLEY: u32 = 143;
const FLAME_BLAST: u32 = 115;
const FESTERING_CURSE: u32 = 5371;
const WEAKENING_CURSE: u32 = 5379;
const NETHER_STREAK: u32 = 5357;
const NETHER_ARC: u32 = 5369;
const HEAL_OTHER: u32 = 5;
const INVULNERABILITY_OTHER: u32 = 17;
const ARMOR_OTHER: u32 = 23;
const LIFESTONE_TIE: u32 = 2644;
const LIFESTONE_RECALL: u32 = 1635;
const PRIMARY_TIE: u32 = 47;
const PRIMARY_RECALL: u32 = 48;
const SECONDARY_TIE: u32 = 2646;
const SECONDARY_RECALL: u32 = 2647;
const PORTAL_RECALL: u32 = 2645;
const SUMMON_PRIMARY: u32 = 157;
const SUMMON_SECONDARY: u32 = 2648;
const SUMMON_PRIMARY_II: u32 = 158;
const SUMMON_PRIMARY_III: u32 = 1637;
const SUMMON_SECONDARY_II: u32 = 2649;
const SUMMON_SECONDARY_III: u32 = 2650;
const STRENGTHEN_LOCK: u32 = 1575;
const WEAKEN_LOCK: u32 = 1581;
const WEAKEN_LOCK_VI: u32 = 1586;
const IMPENETRABILITY: u32 = 51;
const BLADE_BANE: u32 = 37;
const BRITTLEMAIL: u32 = 1487;
const BLOOD_LOATHER: u32 = 36;
const LURE_BLADE: u32 = 1606;
/// Mana Conversion Mastery Self I, which nobody can cast yet.
const MANA_CONVERSION: u32 = 653;
const MAGIC: ChatFragmentType = ChatFragmentType::Magic;

const PEACE: StanceMode = StanceMode::NonCombat;

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// This character starts to turn to something.
    Turns(u32, u32),
    /// It makes this gesture.
    Gesture(u32, Command),
    /// It stands in this stance.
    Stands(u32, StanceMode),
    /// Someone says the words of a spell.
    Words(u32, String),
    Vital(CurVitalId, u32),
    Says(ChatFragmentType, String),
    /// An effect on something, and how fast it is.
    Effect(u32, i32, f32),
    Sound(u32, Sound),
    Error(WeenieError),
    /// The red text over the world.
    Status(String),
    Done(WeenieError),
    AttackDone(u32),
    /// This monster falls down.
    Dies(u32),
    /// Something flies.
    Flies(u32),
    /// It hits something.
    Bursts(u32),
    Gone(u32),
    Kills(String),
    /// This spell of the character lasts for so long, and began this long ago.
    Enchanted(u32, f64, f64),
    /// It ran out.
    Expired(u32),
    /// The same for one that replaced others, with its layer
    RecastExpired(u32, u16),
    /// These spells were dispelled. Each has a layer.
    Dispelled(Vec<(u32, u16)>),
    /// The character lost some of its abilities by dying.
    Weakened,
    /// All enchantments ended.
    Purged,
    Other(u32),
}
use Answer::*;

/// Without where others stand.
fn answers(received: &[Received]) -> Vec<Answer> {
    let place = Other(S2CMessage::MovementPositionEvent as u32);
    let answers = received.iter().map(answer);
    answers.filter(|answer| *answer != place).collect()
}

fn answer((opcode, payload): &Received) -> Answer {
    let is = |message: S2CMessage| *opcode == message as u32;
    if is(S2CMessage::MovementSetObjectMovement) {
        let event: MovementSetObjectMovement = read(payload);
        let id = event.object_id.0;
        return match event.movement_data {
            MovementData::Type0(data) => {
                if !data.state.commands.is_empty() {
                    return Other(*opcode); // A monster swings.
                }
                let Some(command) = data.state.forward_command else {
                    return Stands(id, data.stance);
                };
                if command == Command::Dead {
                    return Dies(id);
                }
                assert_eq!(data.stance, StanceMode::Magic);
                // Retail sent none for a wand's own spell, which clients take for 1.
                let is_wands = command == Command::UseMagicStaff;
                let speed = if is_wands { 1.0 } else { 2.0 };
                assert_eq!(data.state.forward_speed, Some(speed));
                Gesture(id, command)
            }
            MovementData::Type8(data) => {
                assert_eq!(data.stance, StanceMode::Magic);
                assert_eq!(data.option_flags, MovementOption::None);
                let how = data.turn_to_params;
                assert_eq!((how.bitmember, how.animation_speed), (0x41_EE0F, 1.0));
                Turns(id, data.target_id.0)
            }
            MovementData::Type7(_) => Other(*opcode), // A monster goes home.
            other => panic!("{other:?}"),
        };
    }
    if is(S2CMessage::ItemCreateObject) {
        let object: ItemCreateObject = read(payload);
        if object.physics_description.velocity.is_some() {
            return Flies(object.object_id.0);
        }
    }
    if is(S2CMessage::ItemSetState) {
        let state: ItemSetState = read(payload);
        if state.new_state.contains(PhysicsState::MISSLE) {
            // What retail sent for these. Only some align with their path, or fall.
            let differs = PhysicsState::ALIGN_PATH | PhysicsState::GRAVITY;
            assert_eq!((state.new_state | differs).bits(), 0x0012_8774);
            return Bursts(state.object_id.0);
        }
    }
    if is(S2CMessage::ItemDeleteObject) {
        return Gone(read::<ItemDeleteObject>(payload).object_id.0);
    }
    if is(S2CMessage::CommunicationHearSpeech) {
        let words: CommunicationHearSpeech = read(payload);
        assert_eq!(words.type_, ChatFragmentType::Spellcasting);
        assert_eq!(words.sender_name, "Ari");
        return Words(words.sender_id.0, words.message);
    }
    if is(S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel) {
        let vital: QualitiesPrivateUpdateAttribute2ndLevel = read(payload);
        return Vital(vital.key, vital.value);
    }
    if is(S2CMessage::CommunicationTextboxString) {
        let text: CommunicationTextboxString = read(payload);
        return Says(text.type_, text.text);
    }
    if is(S2CMessage::EffectsPlayScriptType) {
        let effect: EffectsPlayScriptType = read(payload);
        return Effect(effect.object_id.0, effect.script_type, effect.speed);
    }
    if is(S2CMessage::EffectsSoundEvent) {
        let sound: EffectsSoundEvent = read(payload);
        if sound.sound_type == Sound::ResistSpell {
            assert_eq!(sound.volume, 1.0);
        }
        return Sound(sound.object_id.0, sound.sound_type);
    }
    if *opcode != GAME_EVENT {
        return Other(*opcode);
    }
    let event = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    let payload = &payload[12..];
    let is = |other: GameEvent| event == other as u32;
    if is(GameEvent::ItemUseDone) {
        Done(read::<ItemUseDone>(payload).failure_type)
    } else if is(GameEvent::CommunicationWeenieError) {
        Error(read::<CommunicationWeenieError>(payload).type_)
    } else if is(GameEvent::CommunicationTransientString) {
        Status(read::<CommunicationTransientString>(payload).message)
    } else if is(GameEvent::CombatHandleVictimNotificationEventOther) {
        Kills(read::<CombatHandleVictimNotificationEventOther>(payload).message)
    } else if is(GameEvent::CombatHandleAttackDoneEvent) {
        AttackDone(read::<CombatHandleAttackDoneEvent>(payload).number)
    } else if is(GameEvent::MagicUpdateEnchantment) {
        let enchantment = read::<MagicUpdateEnchantment>(payload).enchantment;
        match enchantment.spell_category {
            SpellCategory::Vitae => Weakened,
            _ => enchanted(&enchantment),
        }
    } else if is(GameEvent::MagicRemoveEnchantment) {
        let spell = read::<MagicRemoveEnchantment>(payload).spell_id;
        match spell.layer {
            1 => Expired(spell.id.0.into()),
            layer => RecastExpired(spell.id.0.into(), layer),
        }
    } else if is(GameEvent::MagicDispelMultipleEnchantments) {
        let spells = read::<MagicDispelMultipleEnchantments>(payload).enchantments;
        let spells = spells.list.iter().map(|it| (it.id.0.into(), it.layer));
        Dispelled(spells.collect())
    } else if is(GameEvent::MagicPurgeEnchantments) {
        read::<MagicPurgeEnchantments>(payload);
        Purged
    } else {
        Other(event)
    }
}

/// Everything but the times is what retail sent for these spells.
fn enchanted(enchantment: &Enchantment) -> Answer {
    let spell = u32::from(enchantment.id.id.0);
    let (category, kind, key, value) = match spell {
        INVULNERABILITY | INVULNERABILITY_OTHER => (
            SpellCategory::MeleeDefenseRaising,
            EnchantmentTypeFlags::SKILL,
            SkillId::MeleeDefense as u32,
            10.0,
        ),
        BLOOD_DRINKER => (
            SpellCategory::DamageRaising,
            EnchantmentTypeFlags::INT,
            PropertyInt::WeaponAuraDamage as u32,
            2.0,
        ),
        _ if harder_blood_drinker(spell).is_some() => (
            SpellCategory::DamageRaising,
            EnchantmentTypeFlags::INT,
            PropertyInt::WeaponAuraDamage as u32,
            harder_blood_drinker(spell).unwrap().points,
        ),
        SWIFT_KILLER => (
            SpellCategory::WeaponTimeRaising,
            EnchantmentTypeFlags::INT,
            PropertyInt::WeaponAuraSpeed as u32,
            10.0,
        ),
        HEART_SEEKER => (
            SpellCategory::AttackModRaising,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::WeaponAuraOffense as u32,
            0.03,
        ),
        DEFENDER => (
            SpellCategory::DefenseModRaising,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::WeaponAuraDefense as u32,
            0.03,
        ),
        HERMETIC_LINK => (
            SpellCategory::ManaConversionModRaising,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::WeaponAuraManaConv as u32,
            1.1,
        ),
        SPIRIT_DRINKER => (
            SpellCategory::SpellDamageRaising,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::WeaponAuraElemental as u32,
            0.01,
        ),
        FOCUS => (
            SpellCategory::FocusRaising,
            EnchantmentTypeFlags::ATTRIBUTE,
            AttributeId::Focus as u32,
            10.0,
        ),
        _ if harder_focus(spell).is_some() => (
            SpellCategory::FocusRaising,
            EnchantmentTypeFlags::ATTRIBUTE,
            AttributeId::Focus as u32,
            harder_focus(spell).unwrap().points,
        ),
        WILLPOWER => (
            SpellCategory::SelfRaising,
            EnchantmentTypeFlags::ATTRIBUTE,
            AttributeId::Self_ as u32,
            10.0,
        ),
        ARMOR | ARMOR_OTHER => (
            SpellCategory::ArmorRaising,
            EnchantmentTypeFlags::BODY_ARMOR_VALUE,
            0,
            20.0,
        ),
        FIRE_PROTECTION => (
            SpellCategory::FireProtection,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::ResistFire as u32,
            0.91,
        ),
        REGENERATION => (
            SpellCategory::HealthAccelerating,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::HealthRate as u32,
            1.1,
        ),
        IMPERIL => (
            SpellCategory::ArmorLowering,
            EnchantmentTypeFlags::BODY_ARMOR_VALUE,
            0,
            -20.0,
        ),
        _ if harder_imperil(spell).is_some() => (
            SpellCategory::ArmorLowering,
            EnchantmentTypeFlags::BODY_ARMOR_VALUE,
            0,
            harder_imperil(spell).unwrap().points,
        ),
        FIRE_VULNERABILITY => (
            SpellCategory::FireVulnerability,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::ResistFire as u32,
            1.1,
        ),
        FESTER => (
            SpellCategory::HealthDecelerating,
            EnchantmentTypeFlags::FLOAT,
            PropertyFloat::HealthRate as u32,
            0.91,
        ),
        MAGIC_YIELD => (
            SpellCategory::MagicDefenseLowering,
            EnchantmentTypeFlags::SKILL,
            SkillId::MagicDefense as u32,
            -10.0,
        ),
        WEAKNESS => (
            SpellCategory::StrengthLowering,
            EnchantmentTypeFlags::ATTRIBUTE,
            AttributeId::Strength as u32,
            -10.0,
        ),
        DESTRUCTIVE_CURSE => (
            SpellCategory::NetherDamageOverTimeRaising,
            EnchantmentTypeFlags::INT,
            PropertyInt::NetherOverTime as u32,
            8.4,
        ),
        CORROSION => (
            SpellCategory::NetherDamageOverTimeRaising2,
            EnchantmentTypeFlags::INT,
            PropertyInt::NetherOverTime as u32,
            CORRODES,
        ),
        CORRUPTION => (
            SpellCategory::NetherDamageOverTimeRaising3,
            EnchantmentTypeFlags::INT,
            PropertyInt::NetherOverTime as u32,
            8.0 * 2.999 * 1.05,
        ),
        FESTERING_CURSE => (
            SpellCategory::NetherDamageHealingReductionRaising,
            EnchantmentTypeFlags::INT,
            PropertyInt::HealingResistRating as u32,
            5.0,
        ),
        WEAKENING_CURSE => (
            SpellCategory::NetherDamageRatingLowering,
            EnchantmentTypeFlags::INT,
            PropertyInt::WeaknessRating as u32,
            1.0,
        ),
        other => panic!("{other}"),
    };
    let is_good =
        !WEAKENING.contains(&spell) && !CURSES.contains(&spell) && harder_imperil(spell).is_none();
    assert!(enchantment.id.layer > 0);
    assert_eq!(enchantment.spell_category, category);
    let power = match spell {
        IMPERIL | FIRE_VULNERABILITY | FESTER | HERMETIC_LINK | DESTRUCTIVE_CURSE
        | FESTERING_CURSE | WEAKENING_CURSE => 25,
        _ => {
            let focus = harder_focus(spell).map(|it| it.power);
            let imperil = harder_imperil(spell).map(|it| it.power);
            let aura = harder_blood_drinker(spell).map(|it| it.power);
            focus.or(imperil).or(aura).unwrap_or(1)
        }
    };
    assert_eq!(enchantment.power_level, power);
    assert_eq!(enchantment.has_equipment_set, 1);
    assert_eq!(enchantment.equipment_set, Some(EquipmentSet::None));
    let degrades = (enchantment.degrade_modifier, enchantment.degrade_limit);
    assert_eq!(degrades, (0.0, -666.0));
    let change = &enchantment.stat_mod;
    let how = match kind {
        EnchantmentTypeFlags::BODY_ARMOR_VALUE => {
            EnchantmentTypeFlags::MULTIPLE_STAT | EnchantmentTypeFlags::ADDITIVE
        }
        EnchantmentTypeFlags::FLOAT
            if ![HEART_SEEKER, DEFENDER, SPIRIT_DRINKER].contains(&spell) =>
        {
            EnchantmentTypeFlags::SINGLE_STAT | EnchantmentTypeFlags::MULTIPLICATIVE
        }
        _ => EnchantmentTypeFlags::SINGLE_STAT | EnchantmentTypeFlags::ADDITIVE,
    };
    let good = if is_good {
        EnchantmentTypeFlags::BENEFICIAL
    } else {
        EnchantmentTypeFlags::empty()
    };
    let kind = kind | how | good;
    assert_eq!(change.type_, kind);
    assert_eq!((change.key, change.value), (key, value));
    Enchanted(spell, enchantment.duration, -enchantment.start_time)
}

/// A drudge that stands 2 m north of where characters enter the world, who look that
/// way. It doesn't fight back.
fn dummy() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    MonsterRecord {
        cell: 0xA9B4_0019,
        z: SPAWN[2],
        x: SPAWN[0],
        y: SPAWN[1] + 2.0,
        qw: 1.0,
        qz: 0.0,
        health: 1000,
        attacks: Vec::new(),
        ..drudge
    }
}

/// Someone who knows all spells, and is so good at magic that nothing goes wrong. They
/// have 50 of 550 health, and 50 mana.
fn wizard() -> CharacterStats {
    let mut stats = CharacterStats::new();
    // Endurance, focus and self
    for (attribute, points) in [(1, 1000), (4, 4000), (5, 4000)] {
        stats.attributes[attribute].innate = points;
    }
    let life_magic = skills::info(SkillId::LifeMagic as u32).unwrap();
    let price = life_magic.training_cost;
    stats.train_skill(life_magic, price, 1).unwrap();
    let war_magic = skills::info(SkillId::WarMagic as u32).unwrap();
    let price = war_magic.training_cost;
    stats.train_skill(war_magic, price, 1).unwrap();
    let creature_magic = skills::info(SkillId::CreatureEnchantment as u32).unwrap();
    let price = creature_magic.training_cost;
    stats.train_skill(creature_magic, price, 1).unwrap();
    let item_magic = skills::info(SkillId::ItemEnchantment as u32).unwrap();
    let price = item_magic.training_cost;
    stats.train_skill(item_magic, price, 1).unwrap();
    let others = [
        HEAL_OTHER,
        INVULNERABILITY_OTHER,
        ARMOR_OTHER,
        MANA_CONVERSION,
        FLAME_BOLT,
        FROST_BOLT,
        ACID_STREAM,
        LIGHTNING_BOLT,
        FORCE_BOLT,
        WHIRLING_BLADE,
        FLAME_STREAK,
        FLAME_ARC,
        SHOCK_WAVE,
        INVULNERABILITY,
        IMPERIL,
        BLOOD_DRINKER,
        HEART_SEEKER,
        DEFENDER,
        SWIFT_KILLER,
        HERMETIC_LINK,
        SPIRIT_DRINKER,
        FOCUS,
        WILLPOWER,
        REVITALIZE,
        STAMINA_TO_MANA,
        HEALTH_TO_MANA,
        STAMINA_TO_HEALTH,
        ARMOR,
        FIRE_PROTECTION,
        FIRE_VULNERABILITY,
        REGENERATION,
        FESTER,
        MAGIC_YIELD,
        WEAKNESS,
        LIFESTONE_TIE,
        LIFESTONE_RECALL,
        PRIMARY_TIE,
        PRIMARY_RECALL,
        SECONDARY_TIE,
        SECONDARY_RECALL,
        PORTAL_RECALL,
        SUMMON_PRIMARY,
        SUMMON_SECONDARY,
        SUMMON_PRIMARY_II,
        SUMMON_PRIMARY_III,
        SUMMON_SECONDARY_II,
        SUMMON_SECONDARY_III,
        STRENGTHEN_LOCK,
        WEAKEN_LOCK,
        WEAKEN_LOCK_VI,
        IMPENETRABILITY,
        BLADE_BANE,
        BRITTLEMAIL,
        BLOOD_LOATHER,
        LURE_BLADE,
    ];
    for spell in [HEAL_SELF, HARM_OTHER, DRAIN_HEALTH]
        .into_iter()
        .chain(others)
        .chain(HARDER_BOLTS.iter().map(|it| it.spell))
        .chain(HARDER_FOCUS.iter().map(|it| it.spell))
        .chain(HARDER_BLOOD_DRINKER.iter().map(|it| it.spell))
        .chain(HARDER_IMPERIL.iter().map(|it| it.spell))
        .chain(SEVERAL_FLAMES.iter().map(|it| it.0))
        .chain(DISPELS.iter().map(|it| it.spell))
        .chain(DISPELS_FOR_OTHERS.iter().map(|it| it.spell))
    {
        assert!(stats.spells.learn(spell as u16));
    }
    stats
}

/// The same, who also trained Void Magic. That takes a few levels.
fn warlock() -> CharacterStats {
    let mut stats = wizard();
    stats.gain_experience(1_000_000);
    let void_magic = skills::info(SkillId::VoidMagic as u32).unwrap();
    let price = void_magic.training_cost;
    stats.train_skill(void_magic, price, 1).unwrap();
    for spell in [
        NETHER_BOLT,
        NETHER_STREAK,
        NETHER_ARC,
        DESTRUCTIVE_CURSE,
        CORROSION,
        CORRUPTION,
        FESTERING_CURSE,
        WEAKENING_CURSE,
    ] {
        assert!(stats.spells.learn(spell as u16));
    }
    stats.vitals[2].current = 900;
    stats
}

/// All spells, with this change.
fn spells(change: impl Fn(&mut SpellRecord)) -> Vec<SpellRecord> {
    let mut spells = gromnie_server_core::spells::temporary();
    spells.iter_mut().for_each(change);
    spells.into()
}

/// With spells that never use up components.
fn lossless(store: MemoryStore) -> MemoryStore {
    store.with_spells(spells(|spell| spell.loss = 0.0))
}

/// Ari with a wand in the hand.
struct Mage {
    test: Test,
    ari: Player,
    me: u32,
    wand: u32,
}

impl Mage {
    /// With all components, which last forever.
    async fn new(stats: CharacterStats, monsters: &[MonsterRecord]) -> Self {
        let store = MemoryStore::new().with_monsters(monsters.to_vec());
        Self::lossless(stats, store).await
    }

    /// The same, with this store.
    async fn lossless(stats: CharacterStats, store: MemoryStore) -> Self {
        Self::with(stats, lossless(store), &COMPONENTS).await
    }

    async fn with(stats: CharacterStats, store: MemoryStore, items: &[(u32, u32)]) -> Self {
        let test = Test::with_store(store).await;
        test.store.inner.save_stats(test.ari, &stats).await.unwrap();
        let wand = test.give(WAND, 1).await;
        test.give(APPLE, 1).await;
        for (class, amount) in items {
            test.give(*class, *amount).await;
        }
        let mut ari = test.play().await;
        ari.send(loaded()).await;
        // New characters don't look exactly north.
        ari.send(stand_at(1, SPAWN)).await;
        ari.send(wear(wand, EquipMask::WAND)).await;
        ari.pushed();
        let me = test.ari;
        Self {
            test,
            ari,
            me,
            wand,
        }
    }

    /// The same, but ready to cast spells.
    async fn ready(stats: CharacterStats, monsters: &[MonsterRecord]) -> Self {
        let mut mage = Self::new(stats, monsters).await;
        let stands = [Stands(mage.me, StanceMode::Magic)];
        assert_eq!(mage.send(change_mode(CombatMode::MAGIC)).await, stands);
        mage
    }

    async fn send(&mut self, message: Vec<u8>) -> Vec<Answer> {
        answers(&self.ari.send(message).await)
    }

    async fn cast(&mut self, spell: u32, target: u32) -> Vec<Answer> {
        self.send(cast(spell, target)).await
    }

    /// Wait for the next part of the spell, which has to take this long.
    async fn wait(&mut self, seconds: f64) -> Vec<Answer> {
        let time = self.ari.conn.wakes_in().unwrap().as_secs_f64();
        assert!((time - seconds).abs() < 0.002, "{time}");
        answers(&self.ari.wake().await)
    }

    async fn watcher(&mut self) -> Player {
        self.watcher_named("bo", "Bo").await
    }

    async fn watcher_named(&mut self, account: &str, name: &str) -> Player {
        let id = self.test.server.add(account, name).await;
        let mut watcher = self.test.server.enter(account, id).await;
        watcher.send(loaded()).await;
        watcher.pushed();
        self.ari.pushed();
        watcher
    }
}

fn loaded() -> Vec<u8> {
    action(GameAction::CharacterLoginCompleteNotification, &[])
}

fn change_mode(mode: CombatMode) -> Vec<u8> {
    action(GameAction::CombatChangeCombatMode, &[mode.bits()])
}

fn cast(spell: u32, target: u32) -> Vec<u8> {
    action(GameAction::MagicCastTargetedSpell, &[target, spell])
}

fn cast_untargeted(spell: u32) -> Vec<u8> {
    action(GameAction::MagicCastUntargetedSpell, &[spell])
}

/// The captures don't show anyone who tried, and in ACE nobody can either.
#[tokio::test]
async fn nobody_can_cast_spells_on_a_pet() {
    const ESSENCE: u32 = 48886;
    let mut stats = wizard();
    let summoning = skills::info(SkillId::Summoning as u32).unwrap();
    let price = summoning.training_cost;
    stats.train_skill(summoning, price, 1).unwrap();
    let store = MemoryStore::new().with_monsters(gromnie_server_core::monsters::pets());
    let items: Vec<_> = COMPONENTS.into_iter().chain([(ESSENCE, 1)]).collect();
    let mut mage = Mage::with(stats, lossless(store), &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let items = mage.test.store.inner.list_items(mage.me).await.unwrap();
    let essence = items.iter().find(|it| it.class == ESSENCE).unwrap().id;
    let used = action(GameAction::InventoryUseEvent, &[essence]);
    let received = mage.ari.send(used).await;
    let mut created = received.iter().filter(|it| it.0 == CREATE_OBJECT);
    let golem: ItemCreateObject = read(&created.next().unwrap().1);
    assert_eq!(golem.weenie_description.name, "Ari's Golem");
    let nothing = [Done(WeenieError::TargetNotAcquired)];
    for spell in [
        HARM_OTHER,
        DRAIN_HEALTH,
        IMPERIL,
        FLAME_BOLT,
        HEAL_OTHER,
        HEAL_SELF,
    ] {
        let told = mage.cast(spell, golem.object_id.0).await;
        assert_eq!(told, nothing, "{spell}");
    }
}

/// The number in a text between these two parts.
fn number(text: &str, before: &str, after: &str) -> u32 {
    let rest = text.strip_prefix(before);
    let number = rest.and_then(|rest| rest.strip_suffix(after));
    number.unwrap_or_else(|| panic!("{text}")).parse().unwrap()
}

#[tokio::test]
async fn a_wand_is_what_it_takes_to_cast_spells() {
    let mut mage = Mage::new(wizard(), &[dummy()]).await;
    let me = mage.me;
    let magic = StanceMode::Magic;
    assert_eq!(magic.clone() as u32, 0x49);
    let mut bo = mage.watcher().await;
    let ready = mage.send(change_mode(CombatMode::MAGIC)).await;
    assert_eq!(ready, [Stands(me, magic.clone())]);
    assert_eq!(answers(&bo.pushed()), [Stands(me, magic)]);

    // It's nothing to hit someone with.
    let punch = action(
        GameAction::CombatTargetedMeleeAttack,
        &[dummy().id, 2, 0.5f32.to_bits()],
    );
    let refused = mage.send(punch).await;
    assert_eq!(refused, [AttackDone(WeenieError::ActionCancelled as u32)]);

    // Without it, there's no such stance, and bare hands are left.
    let mut put_away = mage.send(put(mage.wand, me, 0)).await;
    put_away.extend(answers(&mage.ari.pushed()));
    assert!(
        put_away.contains(&Stands(me, StanceMode::HandCombat)),
        "{put_away:?}"
    );
    let told = mage.send(change_mode(CombatMode::MAGIC)).await;
    assert_eq!(told[0], Stands(me, PEACE));
}

/// The client looks for the components itself, unless it's told that nobody needs them.
#[tokio::test]
async fn the_client_checks_for_components() {
    let test = Test::new().await;
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let kind = (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let mut events = events.filter(|(_, payload)| payload[8..12] == kind);
    let (_, payload) = events.next().unwrap();
    let description = LoginPlayerDescription::read(&mut Cursor::new(&payload[12..])).unwrap();
    assert_eq!(description.base_qualities.bool_properties, None);
}

#[tokio::test]
async fn spells_need_a_focus_a_scarab_and_a_taper() {
    let refused = [
        Error(WeenieError::YouDontHaveAllTheComponents),
        Done(WeenieError::None),
    ];
    for missing in [LEAD_SCARAB, PRISMATIC_TAPER, FOCI_OF_VERDANCY] {
        let items = COMPONENTS.map(|(class, amount)| (class, amount));
        let items: Vec<_> = items.into_iter().filter(|it| it.0 != missing).collect();
        let mut mage = Mage::with(wizard(), MemoryStore::new(), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        assert_eq!(mage.cast(HEAL_SELF, mage.me).await, refused, "{missing}");
        // Another school has another focus.
        let told = mage.cast(INVULNERABILITY, mage.me).await;
        assert_eq!(told == refused, missing != FOCI_OF_VERDANCY, "{missing}");
    }
}

/// The spell always fizzles, and always uses up the taper. The order is that of the
/// captures: mana, burden, what's left, and the text.
#[tokio::test]
async fn spells_use_up_components() {
    let hard = spells(|spell| (spell.power, spell.loss) = (100_000, 1.0));
    let store = MemoryStore::new().with_spells(hard);
    let mut items = COMPONENTS;
    items[1].1 = 2;
    let mut mage = Mage::with(wizard(), store, &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    for left in [1, 0] {
        mage.cast(HEAL_SELF, mage.me).await;
        let received = mage.ari.wake().await;
        let told = answers(&received);
        assert!(matches!(told[0], Vital(CurVitalId::CurrentMana, _)));
        assert_eq!(told[1], Other(S2CMessage::QualitiesPrivateUpdateInt as u32));
        let text = |names: &str| {
            let text = format!("The spell consumed the following components: {names}");
            Says(MAGIC, text)
        };
        // The scarab is more robust: it's used up in one of ten.
        let both = text("Lead Scarab, Prismatic Taper");
        let at = told
            .iter()
            .position(|it| *it == both || *it == text("Prismatic Taper"));
        let at = at.unwrap_or_else(|| panic!("{told:?}"));
        assert_eq!(told[at + 1], Error(WeenieError::YourSpellFizzled));
        let is_both = told[at] == both;
        assert_eq!(at, if is_both { 4 } else { 3 });

        let items = mage.test.store.inner.list_items(mage.me).await.unwrap();
        let count = |class| {
            let items = items.iter().filter(move |item| item.class == class);
            items.map(|item| item.amount).sum::<u32>()
        };
        assert_eq!(count(PRISMATIC_TAPER), left);
        mage.ari.wake().await;
    }
    let refused = [
        Error(WeenieError::YouDontHaveAllTheComponents),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.cast(HEAL_SELF, mage.me).await, refused);
}

/// Someone else may be about to get them.
#[tokio::test]
async fn offered_components_do_not_count() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let bo = mage.watcher().await;
    let items = mage.test.store.inner.list_items(mage.me).await.unwrap();
    let tapers = items.iter().find(|item| item.class == PRISMATIC_TAPER);
    let tapers = tapers.unwrap().id;
    mage.send(trading::open(mage.test.ari + 1)).await;
    mage.send(trading::offer(tapers)).await;
    let refused = [
        Error(WeenieError::YouDontHaveAllTheComponents),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.cast(HEAL_SELF, mage.me).await, refused);
    mage.send(trading::close()).await;
    let told = mage.cast(HEAL_SELF, mage.me).await;
    assert_eq!(told[0], Words(mage.me, "Malar Zhapaj".into()));
    drop(bo);
}

/// The spell works anyway, but nothing is used up.
#[tokio::test]
async fn components_are_kept_if_the_store_fails() {
    let hard = spells(|spell| (spell.power, spell.loss) = (100_000, 1.0));
    let store = MemoryStore::new().with_spells(hard);
    let mut mage = Mage::with(wizard(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.cast(HEAL_SELF, mage.me).await;
    mage.test.store.failing.store(true, Ordering::Relaxed);
    let told = answers(&mage.ari.wake().await);
    mage.test.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(told[1], Error(WeenieError::YourSpellFizzled));
    let items = mage.test.store.inner.list_items(mage.me).await.unwrap();
    let tapers = items.iter().find(|item| item.class == PRISMATIC_TAPER);
    assert_eq!(tapers.unwrap().amount, 25);
}

/// The spells are loaded once.
#[tokio::test]
async fn casting_works_again_once_the_store_does() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let failing = |on| mage.test.store.failing_spells.store(on, Ordering::Relaxed);
    failing(true);
    let failed = [Done(WeenieError::ActionCancelled)];
    assert_eq!(
        answers(&mage.ari.send(cast(HEAL_SELF, mage.me)).await),
        failed
    );
    failing(false);
    for _ in 0..2 {
        let told = answers(&mage.ari.send(cast(HEAL_SELF, mage.me)).await);
        assert!(matches!(told[..], [Words(..), Gesture(..)]), "{told:?}");
        mage.ari.wake().await;
        mage.ari.wake().await;
        failing(true);
    }
}

#[tokio::test]
async fn others_see_the_wand() {
    let mut mage = Mage::new(wizard(), &[]).await;
    let id = mage.test.server.add("bo", "Bo").await;
    let mut bo = mage.test.server.log_in("bo").await;
    let received = bo.enter(id).await;
    let is_item = |(opcode, _): &&Received| *opcode == S2CMessage::ItemCreateObject as u32;
    let objects = received.iter().filter(is_item);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let wand = objects.find(|it| it.object_id.0 == mage.wand).unwrap();
    let about = wand.weenie_description;
    assert_eq!(about.name, "Training Wand");
    assert_eq!(about.type_, ItemType::CASTER);
    assert_eq!(about.slot, Some(EquipMask::WAND));
    assert_eq!(about.wielder_id.map(|it| it.0), Some(mage.me));
    // The client only offers targets that this allows.
    assert_eq!(about.target_type, Some(ItemType::CREATURE));
    mage.ari.pushed();
}

#[tokio::test]
async fn harm_other_takes_health_from_a_monster() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let me = mage.me;
    let mut bo = mage.watcher().await;

    let words = Words(me, "Equin Zhapaj".into());
    let begins = [words, Gesture(me, Command::MagicHarm)];
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, begins);
    assert_eq!(answers(&bo.pushed()), begins);

    let told = mage.wait(0.5).await;
    let [_, Says(MAGIC, text), ..] = &told[..] else {
        panic!("{told:?}");
    };
    let taken = number(
        text,
        "With Harm Other I you drain ",
        " points of health from Drudge Skulker.",
    );
    assert!((4..=6).contains(&taken), "{taken}");
    let stands = Stands(me, StanceMode::Magic);
    let effect = Effect(monster.id, 0x20, 0.0);
    let expected = [
        Vital(CurVitalId::CurrentMana, 40),
        Says(MAGIC, text.clone()),
        stands.clone(),
        effect.clone(),
    ];
    assert_eq!(told, expected);
    let mut seen = answers(&bo.pushed());
    seen.sort_by_key(|it| *it == effect);
    assert_eq!(seen, [stands, effect]);

    assert_eq!(mage.wait(0.86).await, [Done(WeenieError::None)]);
    assert_eq!(mage.ari.conn.wakes_in(), None);
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, begins);
}

#[tokio::test]
async fn heal_self_gives_health_back() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let me = mage.me;
    let words = Words(me, "Malar Zhapaj".into());
    let begins = [words, Gesture(me, Command::MagicSelfHeart)];
    assert_eq!(mage.cast(HEAL_SELF, me).await, begins);
    let told = mage.wait(0.37).await;
    let Says(_, text) = &told[4] else {
        panic!("{told:?}");
    };
    let start = "You cast Heal Self I and restore ";
    let healed = number(text, start, " points of your health.");
    assert!((10..=25).contains(&healed), "{healed}");
    let expected = [
        Stands(me, StanceMode::Magic),
        Vital(CurVitalId::CurrentMana, 35),
        Vital(CurVitalId::CurrentHealth, 50 + healed),
        Effect(me, 0x1F, 0.0),
        Says(MAGIC, text.clone()),
    ];
    assert_eq!(told, expected);
    assert_eq!(mage.wait(1.21).await, [Done(WeenieError::None)]);

    // The client can also cast it without a target.
    assert_eq!(mage.send(cast_untargeted(HEAL_SELF)).await, begins);
}

/// Someone like the wizard, but with these points of health, stamina and mana.
fn with_vitals(vitals: [u32; 3]) -> CharacterStats {
    let mut stats = wizard();
    for (vital, points) in stats.vitals.iter_mut().zip(vitals) {
        vital.current = points;
    }
    stats
}

#[tokio::test]
async fn revitalize_self_gives_stamina_back() {
    let mut mage = Mage::ready(with_vitals([50; 3]), &[]).await;
    let me = mage.me;
    let words = Words(me, "Malar Zhavik".into());
    let begins = [words, Gesture(me, Command::MagicSelfHeart)];
    assert_eq!(mage.cast(REVITALIZE, me).await, begins);
    let told = mage.wait(0.37).await;
    let Says(_, text) = &told[4] else {
        panic!("{told:?}");
    };
    let start = "You cast Revitalize Self I and restore ";
    let restored = number(text, start, " points of your stamina.");
    assert!((15..=35).contains(&restored), "{restored}");
    let expected = [
        Stands(me, StanceMode::Magic),
        Vital(CurVitalId::CurrentMana, 35),
        Vital(CurVitalId::CurrentStamina, 50 + restored),
        Effect(me, 0x23, 0.0),
        Says(MAGIC, text.clone()),
    ];
    assert_eq!(told, expected);
    assert_eq!(mage.wait(1.21).await, [Done(WeenieError::None)]);
}

#[tokio::test]
async fn casters_turn_one_vital_into_another() {
    use CurVitalId::{CurrentHealth, CurrentMana, CurrentStamina};
    // Half of 95 is 48, and nine tenths of that are 43. Nobody loses more than 50.
    let cases = [
        (
            STAMINA_TO_MANA,
            [500, 95, 50],
            ("Puish Zharil", 0x4C),
            vec![Vital(CurrentStamina, 47), Vital(CurrentMana, 83)],
            "Stamina to Mana Self I on yourself and lose 48 points of stamina and also gain 43 points of mana",
        ),
        (
            HEALTH_TO_MANA,
            [300, 95, 50],
            ("Puish Zhafeth", 0x4A),
            vec![Vital(CurrentHealth, 250), Vital(CurrentMana, 85)],
            "Health to Mana Self I on yourself and lose 50 points of health and also gain 45 points of mana",
        ),
        (
            STAMINA_TO_HEALTH,
            [100, 30, 50],
            ("Puish Zhasith", 0x4B),
            vec![
                Vital(CurrentMana, 40),
                Vital(CurrentStamina, 15),
                Vital(CurrentHealth, 113),
            ],
            "Stamina to Health Self I on yourself and lose 15 points of stamina and also gain 13 points of health",
        ),
    ];
    for (spell, vitals, (words, script), changes, text) in cases {
        let mut mage = Mage::ready(with_vitals(vitals), &[]).await;
        let me = mage.me;
        let begins = [
            Words(me, words.into()),
            Gesture(me, Command::MagicSelfHeart),
        ];
        assert_eq!(mage.cast(spell, me).await, begins);
        let mut expected = vec![Stands(me, StanceMode::Magic)];
        expected.extend(changes);
        expected.push(Effect(me, script, 0.0));
        expected.push(Says(MAGIC, format!("You cast {text}")));
        assert_eq!(mage.wait(0.37).await, expected);
        assert_eq!(mage.wait(1.21).await, [Done(WeenieError::None)]);
    }
}

#[tokio::test]
async fn turning_vitals_stops_when_there_is_no_room() {
    // They can have 550 health.
    let lost = "You cast Stamina to Health Self I on yourself and lose";
    let failed = "You cast Stamina to Health Self I on yourself and fail to affect your  stamina";
    for (health, text) in [
        (
            515,
            format!("{lost} 38 points of stamina and also gain 35 points of health"),
        ),
        (
            549,
            format!("{lost} 1 point of stamina and also gain 1 point of health"),
        ),
        (550, format!("{failed} and also gain 0 points of health")),
    ] {
        let mut mage = Mage::ready(with_vitals([health, 180, 50]), &[]).await;
        mage.cast(STAMINA_TO_HEALTH, mage.me).await;
        let told = mage.wait(0.37).await;
        assert_eq!(told.last(), Some(&Says(MAGIC, text)));
    }
}

#[tokio::test]
async fn nobody_dies_from_turning_their_health_into_mana() {
    let mut mage = Mage::ready(with_vitals([1, 50, 50]), &[]).await;
    mage.cast(HEALTH_TO_MANA, mage.me).await;
    let text = "You cast Health to Mana Self I on yourself and fail to affect your  health and also gain 0 points of mana";
    let expected = [
        Stands(mage.me, StanceMode::Magic),
        Vital(CurVitalId::CurrentMana, 40),
        Effect(mage.me, 0x4A, 0.0),
        Says(MAGIC, text.into()),
    ];
    assert_eq!(mage.wait(0.37).await, expected);
}

#[tokio::test]
async fn spells_on_ones_own_vitals_are_not_for_others() {
    let mut mage = Mage::ready(wizard(), &[dummy()]).await;
    for (spell, name) in [
        (REVITALIZE, "Revitalize Self I"),
        (HEALTH_TO_MANA, "Health to Mana Self I"),
    ] {
        let text = format!("{name} cannot be cast on Drudge Skulker.");
        let told = mage.cast(spell, dummy().id).await;
        assert_eq!(told, [Status(text), Done(WeenieError::None)]);
    }
}

#[tokio::test]
async fn nobody_gets_more_health_than_they_can_have() {
    let mut stats = wizard();
    stats.attributes[1].innate = 10; // 5 + 50 health
    let mut mage = Mage::ready(stats, &[dummy()]).await;
    mage.cast(HEAL_SELF, mage.me).await;
    let told = mage.wait(0.37).await;
    let text = "You cast Heal Self I and restore 5 points of your health.";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
    assert!(told.contains(&Vital(CurVitalId::CurrentHealth, 55)));
    mage.ari.wake().await;

    // There's no text if a drain gives nothing.
    mage.cast(DRAIN_HEALTH, dummy().id).await;
    let told = mage.wait(0.53).await;
    let expected = [
        Vital(CurVitalId::CurrentMana, 25),
        Stands(mage.me, StanceMode::Magic),
        Effect(dummy().id, 0x20, 0.0),
    ];
    assert_eq!(told, expected);
}

#[tokio::test]
async fn drain_health_moves_health_to_the_caster() {
    let mut monster = dummy();
    monster.health = 40;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let me = mage.me;
    let words = Words(me, "Feazh Zhapaj".into());
    let begins = [words, Gesture(me, Command::MagicTransfer)];
    assert_eq!(mage.cast(DRAIN_HEALTH, monster.id).await, begins);
    // A quarter of its health, and twice that for the caster
    let text = "You gain 20 points of health due to casting Drain Health Other I on Drudge Skulker";
    let expected = [
        Vital(CurVitalId::CurrentMana, 40),
        Vital(CurVitalId::CurrentHealth, 70),
        Says(MAGIC, text.into()),
        Stands(me, StanceMode::Magic),
        Effect(monster.id, 0x20, 0.0),
    ];
    assert_eq!(mage.wait(0.53).await, expected);
    assert_eq!(mage.wait(1.07).await, [Done(WeenieError::None)]);
}

#[tokio::test]
async fn spells_can_kill() {
    let monster = MonsterRecord {
        health: 3,
        ..dummy()
    };
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let (me, target) = (mage.me, monster.id);
    let mut bo = mage.watcher().await;
    mage.cast(HARM_OTHER, target).await;
    bo.pushed();
    let effect = Effect(target, 0x20, 0.0);
    let harmed = "With Harm Other I you drain 3 points of health from Drudge Skulker.";
    let expected = [
        Vital(CurVitalId::CurrentMana, 40),
        Dies(target),
        Says(MAGIC, harmed.into()),
        Kills("You killed Drudge Skulker!".into()),
        Stands(me, StanceMode::Magic),
        effect.clone(),
    ];
    assert_eq!(mage.wait(0.5).await, expected);
    let seen = answers(&bo.pushed());
    assert!(
        seen.contains(&Dies(target)) && seen.contains(&effect),
        "{seen:?}"
    );
    mage.ari.wake().await;
    let stats = mage.test.store.inner.get_stats(me).await.unwrap().unwrap();
    assert!(stats.total_experience > 1000, "{}", stats.total_experience);

    // It leaves a corpse, which is the caster's to loot.
    let mut corpses = Vec::new();
    for _ in 0..5 {
        mage.test.server.wait(1);
        mage.test.server.world.expire(mage.test.server.now());
        let created = mage.ari.pushed().into_iter();
        let created = created.filter(|it| it.0 == S2CMessage::ItemCreateObject as u32);
        corpses.extend(created.map(|(_, payload)| read::<ItemCreateObject>(&payload)));
    }
    let [corpse] = &corpses[..] else {
        panic!("{corpses:?}");
    };
    assert_eq!(corpse.weenie_description.name, "Corpse of Drudge Skulker");
    let open = action(GameAction::InventoryUseEvent, &[corpse.object_id.0]);
    let refusal = "You do not yet have the right to loot the Corpse of Drudge Skulker.";
    bo.pushed();
    let refused = answers(&bo.send(open.clone()).await);
    assert!(refused.contains(&Status(refusal.into())), "{refused:?}");
    let opened = mage.send(open).await;
    let contents = Other(GameEvent::ItemOnViewContents as u32);
    assert_eq!(opened.first(), Some(&contents), "{opened:?}");
}

#[tokio::test]
async fn casters_turn_to_the_target_first() {
    let mut monster = dummy();
    // To the east, which is a quarter turn
    [monster.x, monster.y] = [SPAWN[0] + 2.0, SPAWN[1]];
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let me = mage.me;
    let mut bo = mage.watcher().await;
    let turns = [Turns(me, monster.id)];
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, turns);
    assert_eq!(answers(&bo.pushed()), turns);
    let quarter = std::f64::consts::FRAC_PI_2 / 1.5;
    let told = mage.wait(quarter).await;
    assert!(matches!(told[..], [Words(..), Gesture(..)]), "{told:?}");
}

/// A drudge to the south, which takes a half turn.
fn behind() -> MonsterRecord {
    MonsterRecord {
        y: SPAWN[1] - 2.0,
        ..dummy()
    }
}

/// The client may not have said yet that it turned.
#[tokio::test]
async fn others_do_not_see_the_caster_turn_back() {
    let monster = behind();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    mage.cast(HARM_OTHER, monster.id).await;
    bo.pushed();
    mage.ari.wake().await;
    let place = S2CMessage::MovementPositionEvent as u32;
    assert!(!opcodes(&bo.pushed()).contains(&place));

    // Someone who comes now sees it too.
    let id = mage.test.server.add("cy", "Cy").await;
    let mut cy = mage.test.server.log_in("cy").await;
    let received = cy.enter(id).await;
    let is_object = |(opcode, _): &&Received| *opcode == S2CMessage::ItemCreateObject as u32;
    let objects = received.iter().filter(is_object);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let caster = objects.find(|it| it.object_id.0 == mage.me).unwrap();
    let place = caster.physics_description.position.unwrap();
    let z = place.frame.orientation.z;
    assert!(z.abs() > 0.999, "{z}");
}

#[tokio::test]
async fn casters_can_change_their_mind_while_they_turn() {
    let monster = behind();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(HARM_OTHER, monster.id).await;
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    let unprepared = [
        Error(WeenieError::YouAreUnpreparedToCastASpell),
        Done(WeenieError::None),
    ];
    assert_eq!(answers(&mage.ari.wake().await), unprepared);
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

/// Also if they take the wand again before the turn is over.
#[tokio::test]
async fn casters_who_put_the_wand_away_while_they_turn_do_not_cast() {
    let monster = behind();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let (wand, me) = (mage.wand, mage.me);
    mage.cast(HARM_OTHER, monster.id).await;
    mage.send(put(wand, me, 0)).await;
    mage.ari.wake().await;
    mage.send(wear(wand, EquipMask::WAND)).await;
    mage.ari.pushed();
    let unprepared = [
        Error(WeenieError::YouAreUnpreparedToCastASpell),
        Done(WeenieError::None),
    ];
    assert_eq!(answers(&mage.ari.wake().await), unprepared);
    mage.ari.wake().await; // They hold the wand again now.
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn nothing_is_paid_if_the_target_is_too_far_away_after_the_turn() {
    let monster = MonsterRecord {
        x: SPAWN[0] + 9.5,
        y: SPAWN[1],
        ..dummy()
    };
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let turns = [Turns(mage.me, monster.id)];
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, turns);
    let [x, y, z] = SPAWN;
    mage.send(stand_at(2, [x - 1.0, y, z])).await;
    let too_far = [Done(WeenieError::MissileOutOfRange)];
    assert_eq!(answers(&mage.ari.wake().await), too_far);
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

/// Both are for the right hand.
#[tokio::test]
async fn nobody_holds_a_wand_and_a_weapon_at_once() {
    let test = Test::new().await;
    let dagger = test.give(DAGGER, 1).await;
    let wand = test.give(WAND, 1).await;
    let mut ari = test.play().await;
    ari.send(wear(dagger, HAND)).await;
    let refused = [Told::Refused(
        wand,
        WeenieError::ConflictingInventoryLocation,
    )];
    assert_eq!(tell(&mut ari, wear(wand, EquipMask::WAND)).await, refused);
    ari.send(put(dagger, test.ari, 0)).await;
    let told = tell(&mut ari, wear(wand, EquipMask::WAND)).await;
    assert_eq!(told[0], Told::Wears(wand, EquipMask::WAND.bits()));
    let refused = [Told::Refused(
        dagger,
        WeenieError::ConflictingInventoryLocation,
    )];
    assert_eq!(tell(&mut ari, wear(dagger, HAND)).await, refused);
}

/// The gesture stops the walk, so the client hears that it's over.
#[tokio::test]
async fn a_spell_ends_a_walk_that_began_during_the_turn() {
    let monster = behind();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let items = mage.test.has().await;
    let (item, ..) = items.into_iter().find(|it| it.0 != mage.wand).unwrap();
    mage.send(drop_item(item)).await;
    let [x, y, z] = SPAWN;
    mage.send(stand_at(2, [x + 6.0, y, z])).await;
    mage.ari.pushed();
    let turns = [Turns(mage.me, monster.id)];
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, turns);
    let walks = mage.ari.send(put(item, mage.me, 0)).await;
    let motion = S2CMessage::MovementSetObjectMovement as u32;
    assert_eq!(opcodes(&walks), [motion]);
    let told = answers(&mage.ari.wake().await);
    let failed = GameEvent::CharacterServerSaysAttemptFailed as u32;
    assert!(
        matches!(told[..], [Other(event), Words(..), Gesture(..)] if event == failed),
        "{told:?}"
    );
}

/// A drudge that always hits, and kills whoever it hits.
fn killer() -> MonsterRecord {
    let [mut drudge, ..] = temporary();
    drudge.idles.clear();
    for attack in &mut drudge.attacks {
        attack.damage = 1000.0;
    }
    MonsterRecord {
        melee_attack: 1_000_000,
        attacks: drudge.attacks,
        ..dummy()
    }
}

impl Mage {
    /// Let some time pass, as a host does, without going on with the spell.
    fn pass(&mut self, seconds: u64) -> Vec<Answer> {
        let mut told = Vec::new();
        for _ in 0..seconds {
            self.test.server.wait(1);
            self.test.server.world.expire(self.test.server.now());
            told.extend(answers(&self.ari.pushed()));
        }
        told
    }
}

#[tokio::test]
async fn the_dead_cast_nothing() {
    // During the turn, or during the gesture
    for turns in [true, false] {
        let mut monster = killer();
        if turns {
            monster.y = SPAWN[1] - 2.0;
        }
        let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
        let told = mage.cast(HARM_OTHER, monster.id).await;
        assert_eq!(matches!(told[..], [Turns(..)]), turns);
        let mut told = mage.pass(10);
        assert!(told.contains(&Dies(mage.me)), "{told:?}");
        told.extend(answers(&mage.ari.woken().await));
        let done = told.iter().filter(|it| matches!(it, Done(_)));
        assert!(done.eq([&Done(WeenieError::ActionCancelled)]), "{told:?}");
        let has_begun = |it: &Answer| matches!(it, Words(..) | Gesture(..) | Effect(_, 0x20, _));
        assert!(!told.iter().any(has_begun), "{told:?}");
        assert_eq!(mage.ari.conn.wakes_in(), None);
    }
}

/// As in ACE, that's when they begin to turn.
#[tokio::test]
async fn casting_ends_the_protection_of_the_lifestone() {
    let monster = killer();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.pass(6);
    mage.ari.send(loaded()).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.pass(1);
    let end = "Your actions have dispelled the Lifestone's magic!";
    let end = Says(MAGIC, end.into());
    // Not if nothing happens
    let refused = mage.cast(HARM_OTHER, 0x7000_0001).await;
    assert!(!refused.contains(&end), "{refused:?}");
    let told = mage.cast(HARM_OTHER, monster.id).await;
    assert!(told.contains(&end), "{told:?}");
}

#[tokio::test]
async fn spells_can_fizzle() {
    let mut stats = CharacterStats::new();
    stats.spells.learn(HARM_OTHER as u16);
    let monster = dummy();
    // Nobody can cast spells without the training.
    let mut mage = Mage::ready(stats, std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    mage.cast(HARM_OTHER, monster.id).await;
    bo.pushed();
    let told = mage.wait(0.5).await;
    let Some(Effect(on, 0x51, speed)) = told.last() else {
        panic!("{told:?}");
    };
    assert_eq!(*on, mage.me);
    assert!((0.0..1.0).contains(speed));
    let fizzles = Effect(mage.me, 0x51, *speed);
    let expected = [
        Vital(CurVitalId::CurrentMana, 45),
        Error(WeenieError::YourSpellFizzled),
        Stands(mage.me, StanceMode::Magic),
        fizzles.clone(),
    ];
    assert_eq!(told, expected);
    assert!(answers(&bo.pushed()).contains(&fizzles));
    assert_eq!(mage.wait(0.86).await, [Done(WeenieError::None)]);
}

/// Someone like the wizard, who also trained Mana Conversion.
fn thrifty() -> CharacterStats {
    let mut stats = wizard();
    stats.gain_experience(1_000_000);
    let mana_conversion = skills::info(SkillId::ManaConversion as u32).unwrap();
    let price = mana_conversion.training_cost;
    stats.train_skill(mana_conversion, price, 1).unwrap();
    stats
}

/// Mana after a spell on the character itself, and whether the character got better at
/// Mana Conversion as it began. `None` if there wasn't enough mana.
async fn spend(mage: &mut Mage) -> Option<(u32, bool)> {
    let begun = mage.cast(HEAL_SELF, mage.me).await;
    if begun[0] == Error(WeenieError::YouDontHaveEnoughManaToCast) {
        return None;
    }
    let practiced = Other(S2CMessage::QualitiesPrivateUpdateSkill as u32);
    let words = begun.iter().position(|it| matches!(it, Words(..)));
    let practiced = begun[..words.unwrap()].contains(&practiced);
    let told = answers(&mage.ari.wake().await);
    let mana = told.iter().find_map(|it| match it {
        Vital(CurVitalId::CurrentMana, mana) => Some(*mana),
        _ => None,
    });
    mage.ari.wake().await;
    Some((mana.unwrap(), practiced))
}

/// In the captures, that made most spells much cheaper, and gave experience at once.
#[tokio::test]
async fn mana_conversion_makes_spells_cheaper() {
    let store = MemoryStore::new().with_spells(spells(|spell| {
        spell.loss = 0.0;
        spell.mana = 50;
    }));
    let mut mage = Mage::with(thrifty(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let (mana, practiced) = spend(&mut mage).await.unwrap();
    assert!((1..50).contains(&mana), "{mana}");
    assert!(practiced);
    let stats = mage.test.store.inner.get_stats(mage.me).await.unwrap();
    let stats = stats.unwrap();
    let skill = stats.skills.get(SkillId::ManaConversion as u32).unwrap();
    // Half of 50 more than the spell's power of 1.
    assert_eq!(skill.experience_spent, 25);
}

/// The orb makes that skill 5% better, which decides here. Without it, it's 500 below what
/// the spell takes, and with it, 500 above.
#[tokio::test]
async fn an_orb_makes_its_holder_better_at_mana_conversion() {
    let store = MemoryStore::new().with_spells(spells(|spell| {
        spell.loss = 0.0;
        spell.power = 40_960;
    }));
    let mut stats = thrifty();
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 60_000;
    }
    let mut mage = Mage::with(stats, store, &COMPONENTS).await;
    let orb = mage.test.give(ORB, 1).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let (_, practiced) = spend(&mut mage).await.unwrap();
    assert!(!practiced);
    // It has to be in the hand.
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    mage.ari.send(put(mage.wand, mage.me, 0)).await;
    let received = mage.ari.send(wear(orb, EquipMask::WAND)).await;
    let text = "Hieromancer's Orb cast Focus Self VI on you";
    assert_eq!(texts(&received), [text]);
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let (_, practiced) = spend(&mut mage).await.unwrap();
    assert!(practiced);
}

/// It makes the 5% of the orb 5.5%, which decides here: the skill is 500 below what the spell
/// takes, and then 500 above.
#[tokio::test]
async fn hermetic_link_makes_an_orb_better_at_mana_conversion() {
    let store = MemoryStore::new().with_spells(spells(|spell| {
        spell.loss = 0.0;
        if u32::from(spell.id) == HEAL_SELF {
            spell.power = 420_950;
        }
    }));
    let mut stats = thrifty();
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 600_000;
    }
    let skill = skills::info(SkillId::ManaConversion as u32).unwrap();
    let level = f64::from(stats.skill_level(skill).unwrap());
    // As in `mana_conversion::cost`: the easier chance is against half of the power and 50.
    let takes = f64::from(420_950 + 50) / 2.0;
    assert!(level * 1.05 < takes && takes < level * 1.055, "{level}");

    let mut mage = Mage::with(stats, store, &COMPONENTS).await;
    let orb = mage.test.give(ORB, 1).await;
    mage.ari.send(put(mage.wand, mage.me, 0)).await;
    mage.ari.send(wear(orb, EquipMask::WAND)).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let (_, practiced) = spend(&mut mage).await.unwrap();
    assert!(!practiced);
    mage.cast(HERMETIC_LINK, mage.me).await;
    mage.wait(0.45).await;
    mage.wait(1.08).await;
    let (_, practiced) = spend(&mut mage).await.unwrap();
    assert!(practiced);
}

/// What counts is what the spell costs this time, not what it costs without the skill.
#[tokio::test]
async fn mana_conversion_allows_spells_that_cost_more_than_there_is() {
    let store = MemoryStore::new().with_spells(spells(|spell| {
        spell.loss = 0.0;
        spell.mana = 1000;
    }));
    let mut mage = Mage::with(thrifty(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    // That's so in 1 of 5 casts.
    for _ in 0..200 {
        if let Some((mana, _)) = spend(&mut mage).await {
            assert!(mana < 50);
            return;
        }
    }
    panic!("it was always too expensive");
}

#[tokio::test]
async fn monsters_can_resist() {
    let mut monster = dummy();
    monster.magic_defense = 100_000;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    mage.cast(HARM_OTHER, monster.id).await;
    bo.pushed();
    let resists = Sound(monster.id, Sound::ResistSpell);
    let expected = [
        Vital(CurVitalId::CurrentMana, 40),
        Says(MAGIC, "Drudge Skulker resists your spell".into()),
        Stands(mage.me, StanceMode::Magic),
        resists.clone(),
    ];
    assert_eq!(mage.wait(0.5).await, expected);
    assert!(answers(&bo.pushed()).contains(&resists));
}

/// Some monsters only fight those who attacked them. A spell that they resist is enough.
#[tokio::test]
async fn a_spell_provokes_a_peaceful_monster() {
    let [drudge, ..] = temporary();
    let peaceful = MonsterRecord {
        magic_defense: 100_000,
        peaceful: 1,
        attacks: drudge.attacks,
        ..dummy()
    };
    for spell in [HARM_OTHER, SHOCK_WAVE] {
        let mut mage = Mage::ready(wizard(), std::slice::from_ref(&peaceful)).await;
        let mut hears = async |spell: Option<u32>| {
            if let Some(spell) = spell {
                mage.cast(spell, peaceful.id).await;
            }
            let mut told = Vec::new();
            for _ in 0..50 {
                mage.test.server.wait_millis(100);
                mage.test.server.world.expire(mage.test.server.now());
                told.extend(answers(&mage.ari.woken().await));
                told.extend(answers(&mage.ari.pushed()));
            }
            told
        };
        let swings = Other(S2CMessage::MovementSetObjectMovement as u32);
        let told = hears(None).await;
        assert!(!told.contains(&swings), "{told:?}");
        let told = hears(Some(spell)).await;
        let resists = Says(MAGIC, "Drudge Skulker resists your spell".into());
        assert!(told.contains(&resists), "{told:?}");
        assert!(told.contains(&swings), "{told:?}");
    }
}

#[tokio::test]
async fn some_spells_cannot_be_cast() {
    let monster = dummy();
    let mut far = dummy();
    (far.id, far.y) = (monster.id + 1, SPAWN[1] + 10.5);
    let monsters = [monster.clone(), far.clone()];
    let mut mage = Mage::new(wizard(), &monsters).await;
    let me = mage.me;
    let error = |error| [Error(error), Done(WeenieError::None)];
    let unprepared = error(WeenieError::YouAreUnpreparedToCastASpell);
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, unprepared);

    mage.send(change_mode(CombatMode::MAGIC)).await;
    let too_far = [Done(WeenieError::MissileOutOfRange)];
    assert_eq!(mage.cast(HARM_OTHER, far.id).await, too_far);
    let nothing = [Done(WeenieError::TargetNotAcquired)];
    assert_eq!(mage.cast(HARM_OTHER, 0x7000_0001).await, nothing);
    // This one isn't in the spellbook.
    let unknown = [Done(WeenieError::MagicInvalidSpellType)];
    assert_eq!(mage.cast(8, monster.id).await, unknown);
    assert_eq!(mage.cast(0xFFFF, monster.id).await, unknown);
    // This is in it as layer 0.
    assert_eq!(mage.cast(1 << 16 | HARM_OTHER, monster.id).await, unknown);
    let text = "Mana Conversion Mastery Self I spell not implemented, yet!".into();
    let later = [
        Says(ChatFragmentType::System, text),
        Done(WeenieError::MagicInvalidSpellType),
    ];
    assert_eq!(mage.cast(MANA_CONVERSION, me).await, later);

    let wrong = |spell: &str, name: &str| {
        let text = format!("{spell} cannot be cast on {name}.");
        [Status(text), Done(WeenieError::None)]
    };
    let ari = wrong("Harm Other I", "Ari");
    assert_eq!(mage.cast(HARM_OTHER, me).await, ari);
    assert_eq!(mage.send(cast_untargeted(HARM_OTHER)).await, ari);
    let drudge = wrong("Heal Self I", "Drudge Skulker");
    assert_eq!(mage.cast(HEAL_SELF, monster.id).await, drudge);

    // An answer comes even if the client makes no sense.
    let short = action(GameAction::MagicCastTargetedSpell, &[1]);
    assert_eq!(mage.send(short).await, [Done(WeenieError::None)]);

    // Three of these leave 5 mana.
    for left in [35, 20, 5] {
        mage.cast(HEAL_SELF, me).await;
        let told = answers(&mage.ari.wake().await);
        assert_eq!(told[1], Vital(CurVitalId::CurrentMana, left));
        mage.ari.wake().await;
    }
    let tired = error(WeenieError::YouDontHaveEnoughManaToCast);
    assert_eq!(mage.cast(HEAL_SELF, me).await, tired);
}

fn refusals(received: &[Received]) -> Vec<(WeenieErrorWithString, String)> {
    let is_refusal = |event: &[u8]| {
        event[8..12] == (GameEvent::CommunicationWeenieErrorWithString as u32).to_le_bytes()
    };
    let events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let refusals = events.filter(|(_, event)| is_refusal(event));
    let refusals = refusals.map(|(_, event)| read(&event[12..]));
    refusals
        .map(|it: CommunicationWeenieErrorWithString| (it.type_, it.text))
        .collect()
}

fn pk_lite() -> Vec<u8> {
    action(GameAction::CharacterEnterPKLite, &[])
}

impl Mage {
    /// Ready to cast spells at Bo, who's 2 m north. If they are killers, both are
    /// Player Killers Lite.
    async fn facing_bo(theirs: CharacterStats, are_killers: bool) -> (Self, Player, u32) {
        Self::facing_bo_in(lossless(MemoryStore::new()), theirs, are_killers).await
    }

    /// The same, with this store.
    async fn facing_bo_in(
        store: MemoryStore,
        theirs: CharacterStats,
        are_killers: bool,
    ) -> (Self, Player, u32) {
        let mage = Self::with(wizard(), store, &COMPONENTS).await;
        mage.meet_bo(theirs, are_killers).await
    }

    /// Bo comes, and then the mage is ready to cast spells.
    async fn meet_bo(self, theirs: CharacterStats, are_killers: bool) -> (Self, Player, u32) {
        let mut mage = self;
        let id = mage.test.server.add("bo", "Bo").await;
        let store = &mage.test.store.inner;
        store.save_stats(id, &theirs).await.unwrap();
        let mut bo = mage.test.server.enter("bo", id).await;
        bo.send(loaded()).await;
        let [x, y, z] = SPAWN;
        bo.send(stand_at(1, [x, y + 2.0, z])).await;
        if are_killers {
            for player in [&mut mage.ari, &mut bo] {
                player.send(pk_lite()).await;
                player.wake().await;
            }
        }
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        bo.pushed();
        (mage, bo, id)
    }
}

/// Someone with this much health of 505, so nothing kills them by accident.
fn healthy(health: u32) -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.attributes[1].innate = 1000;
    stats.vitals[0].current = health;
    stats
}

/// What both read is what retail sent.
#[tokio::test]
async fn killers_can_harm_each_other() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
    mage.cast(HARM_OTHER, id).await;
    bo.pushed();
    let told = mage.wait(0.5).await;
    let [
        Vital(CurVitalId::CurrentMana, 40),
        Says(MAGIC, text),
        Stands(..),
        Effect(on, script, 0.0),
    ] = &told[..]
    else {
        panic!("{told:?}");
    };
    assert_eq!(*on, id);
    let taken = number(
        text,
        "With Harm Other I you drain ",
        " points of health from Bo.",
    );
    assert!((4..=6).contains(&taken), "{taken}");
    let text = format!("Ari casts Harm Other I and drains {taken} points of your health.");
    let seen = answers(&bo.pushed());
    let expected = [
        Vital(CurVitalId::CurrentHealth, 400 - taken),
        Says(MAGIC, text),
        Effect(id, *script, 0.0),
    ];
    assert_eq!(seen[..3], expected, "{seen:?}");
}

#[tokio::test]
async fn killers_can_drain_health_from_each_other() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
    mage.cast(DRAIN_HEALTH, id).await;
    bo.pushed();
    let told = answers(&mage.ari.wake().await);
    let end = " points of health due to casting Drain Health Other I on Bo";
    let is_gain = |it: &&Answer| matches!(it, Says(_, text) if text.ends_with(end));
    assert!(told.iter().any(|it| is_gain(&it)), "{told:?}");
    let seen = answers(&bo.pushed());
    let [
        Vital(CurVitalId::CurrentHealth, left),
        Says(MAGIC, text),
        ..,
    ] = &seen[..]
    else {
        panic!("{seen:?}");
    };
    let end = " points of health due to Ari casting Drain Health Other I on you";
    assert_eq!(number(text, "You lose ", end), 400 - left);
}

#[tokio::test]
async fn a_shock_wave_hits_another_killer() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
    let wave = mage.launch(id).await;
    let seen = answers(&bo.pushed());
    assert!(seen.contains(&Flies(wave)), "{seen:?}");
    let told = answers(&mage.ari.wake().await);
    let Some(Says(MAGIC, text)) = told.last() else {
        panic!("{told:?}");
    };
    let (critical, hit) = match text.strip_prefix("Critical hit! ") {
        Some(hit) => ("Critical hit! ", hit),
        None => ("", &**text),
    };
    // It depends on how much of the health it is.
    let is_hard = hit.starts_with("You bash ");
    let [own, theirs] = [["graze", "grazes"], ["bash", "bashes"]][usize::from(is_hard)];
    let start = format!("You {own} Bo for ");
    let damage = number(hit, &start, " points with Shock Wave I.");
    let seen = answers(&bo.pushed());
    let text = format!("{critical}Ari {theirs} you for {damage} points with Shock Wave I.");
    let expected = [
        Bursts(wave),
        Effect(wave, 5, 0.0),
        Effect(id, 0x5F, 1.0),
        Vital(CurVitalId::CurrentHealth, 400 - damage),
        Says(MAGIC, text),
    ];
    assert_eq!(seen, expected);
}

/// How many points this spell takes when it's no critical hit.
async fn strike(mage: &mut Mage, spell: u32, target: u32) -> u32 {
    // Chance decides about critical hits.
    for _ in 0..100 {
        let mut told = mage.cast(spell, target).await;
        assert!(matches!(told[0], Words(..)), "{spell} {target} {told:?}");
        // The bolt leaves and arrives, and then the next spell can begin.
        while !told.contains(&Done(WeenieError::None)) {
            assert!(mage.ari.conn.wakes_in().is_some(), "{told:?}");
            told.extend(answers(&mage.ari.wake().await));
        }
        let text = told.iter().rev().find_map(|it| match it {
            Says(MAGIC, text) => Some(text),
            _ => None,
        });
        let text = text.unwrap();
        if !text.starts_with("Critical hit! ") {
            let (_, points) = text.split_once(" for ").unwrap();
            return number(points, "", &points[points.find(' ').unwrap()..]);
        }
    }
    panic!("they were all critical");
}

/// Everyone of these takes the same each time, so all of the difference is from the orb.
#[tokio::test]
async fn a_searing_orb_makes_acid_spells_stronger() {
    let strong = || {
        MemoryStore::new().with_spells(spells(|spell| {
            spell.loss = 0.0;
            spell.mana = 0;
            if [ACID_STREAM, SHOCK_WAVE].contains(&spell.id.into()) {
                (spell.least, spell.most) = (1000, 1000);
            }
        }))
    };
    let monster = MonsterRecord {
        health: 1_000_000,
        ..dummy()
    };
    let monsters = strong().with_monsters(vec![monster.clone()]);
    let alone = Mage::with(wizard(), monsters, &COMPONENTS).await;
    let mut bo = healthy(1_000_000);
    bo.vitals[0].innate = 1_000_000;
    let (facing, _bo, id) = Mage::facing_bo_in(strong(), bo, true).await;
    // Players only take half of the 2% more, as the client says about it.
    // Everyone does 5% more. The monster's resistance to acid leaves 0.75 of it, and Bo's
    // endurance half.
    for (mut mage, target, usual, more) in
        [(alone, monster.id, 788.0, 1.02), (facing, id, 525.0, 1.01)]
    {
        let orb = mage.test.give(SEARING_ORB, 1).await;
        let mut taken = Vec::new();
        for wand in [mage.wand, orb] {
            mage.send(change_mode(CombatMode::NON_COMBAT)).await;
            mage.ari.send(put(mage.wand, mage.me, 0)).await;
            mage.ari.send(wear(wand, EquipMask::WAND)).await;
            mage.send(change_mode(CombatMode::MAGIC)).await;
            for spell in [ACID_STREAM, SHOCK_WAVE] {
                taken.push(f64::from(strike(&mut mage, spell, target).await));
            }
        }
        let [acid, shock, stronger_acid, same_shock] = taken[..] else {
            panic!("{taken:?}");
        };
        assert_eq!(acid, usual);
        assert!((stronger_acid - acid * more).abs() <= 1.0, "{taken:?}");
        assert_eq!(same_shock, shock);
    }
}

/// It adds to the 2% of the orb, also only for its kind of damage and half against players. As in
/// ACE, a wand without a kind gets nothing from it.
#[tokio::test]
async fn spirit_drinker_makes_the_spells_of_an_orb_stronger() {
    let strong = || {
        MemoryStore::new().with_spells(spells(|spell| {
            spell.loss = 0.0;
            spell.mana = 0;
            if [ACID_STREAM, SHOCK_WAVE].contains(&spell.id.into()) {
                (spell.least, spell.most) = (1000, 1000);
            }
        }))
    };
    let monster = MonsterRecord {
        health: 1_000_000,
        ..dummy()
    };
    let monsters = strong().with_monsters(vec![monster.clone()]);
    let alone = Mage::with(wizard(), monsters, &COMPONENTS).await;
    let mut bo = healthy(1_000_000);
    bo.vitals[0].innate = 1_000_000;
    let (facing, _bo, id) = Mage::facing_bo_in(strong(), bo, true).await;
    for (mut mage, target, more) in [(alone, monster.id, 1.03), (facing, id, 1.015)] {
        let orb = mage.test.give(SEARING_ORB, 1).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let acid = strike(&mut mage, ACID_STREAM, target).await;
        let shock = strike(&mut mage, SHOCK_WAVE, target).await;
        mage.cast(SPIRIT_DRINKER, mage.me).await;
        mage.wait(0.45).await;
        mage.wait(1.08).await;
        assert_eq!(strike(&mut mage, ACID_STREAM, target).await, acid);
        mage.send(change_mode(CombatMode::NON_COMBAT)).await;
        mage.ari.send(put(mage.wand, mage.me, 0)).await;
        mage.ari.send(wear(orb, EquipMask::WAND)).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let stronger = f64::from(strike(&mut mage, ACID_STREAM, target).await);
        let expected = f64::from(acid) * more;
        assert!((stronger - expected).abs() <= 1.0, "{stronger} {expected}");
        assert_eq!(strike(&mut mage, SHOCK_WAVE, target).await, shock);
    }
}

/// The one who resists reads about it too, and both hear it.
#[tokio::test]
async fn killers_can_resist_spells() {
    let mut stats = healthy(400);
    // Magic Defense comes from focus and self.
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 100_000;
    }
    for spell in [HARM_OTHER, SHOCK_WAVE, IMPERIL] {
        let (mut mage, mut bo, id) = Mage::facing_bo(stats.clone(), true).await;
        mage.cast(spell, id).await;
        let mut told = answers(&mage.ari.wake().await);
        if spell == SHOCK_WAVE {
            told = answers(&mage.ari.wake().await);
        }
        let text = "Bo resists your spell";
        assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
        assert!(told.contains(&Sound(id, Sound::ResistSpell)), "{told:?}");
        let seen = answers(&bo.pushed());
        let text = "You resist the spell cast by Ari";
        assert!(seen.contains(&Says(MAGIC, text.into())), "{seen:?}");
        assert!(seen.contains(&Sound(id, Sound::ResistSpell)), "{seen:?}");
        let is_hurt = |it: &Answer| matches!(it, Vital(..) | Enchanted(..));
        assert!(!seen.iter().any(is_hurt), "{seen:?}");
    }
}

#[tokio::test]
async fn spells_can_kill_another_killer() {
    for spell in [HARM_OTHER, SHOCK_WAVE] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(1), true).await;
        mage.cast(spell, id).await;
        let mut told = answers(&mage.ari.wake().await);
        if spell == SHOCK_WAVE {
            told = answers(&mage.ari.wake().await);
        }
        let kills = told.iter().filter(|it| matches!(it, Kills(_)));
        assert_eq!(kills.count(), 1, "{told:?}");
        let seen = answers(&bo.pushed());
        assert!(seen.contains(&Dies(id)), "{seen:?}");
        assert!(!seen.iter().any(|it| matches!(it, Says(..))), "{seen:?}");
    }
}

/// The lifestone protects them, although they're ready for the next fight.
#[tokio::test]
async fn spells_do_nothing_to_those_who_just_died() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(1), true).await;
    mage.cast(HARM_OTHER, id).await;
    mage.ari.wake().await;
    mage.ari.wake().await;
    mage.pass(2);
    bo.pushed();
    bo.send(loaded()).await;
    bo.woken().await;
    let [x, y, z] = SPAWN;
    bo.send(stand_at(2, [x, y + 2.0, z])).await;
    bo.send(pk_lite()).await;
    bo.wake().await;
    mage.ari.pushed();
    for spell in [HARM_OTHER, IMPERIL] {
        let begins = mage.cast(spell, id).await;
        assert!(matches!(begins[..], [Words(..), Gesture(..)]), "{begins:?}");
        bo.pushed();
        let told = answers(&mage.ari.wake().await);
        assert!(told.contains(&Effect(id, 0x33, 1.0)), "{told:?}");
        assert!(!told.iter().any(|it| matches!(it, Says(..))), "{told:?}");
        let seen = answers(&bo.pushed());
        let error = Error(WeenieError::LifestoneMagicProtectsYou);
        assert!(seen.contains(&error), "{seen:?}");
        assert!(
            !seen
                .iter()
                .any(|it| matches!(it, Vital(..) | Enchanted(..))),
            "{seen:?}"
        );
        mage.ari.wake().await;
    }
}

/// As in ACE, that's only refused once the spell would work, and costs mana.
#[tokio::test]
async fn nobody_can_harm_other_players() {
    for (spell, recovers) in [(HARM_OTHER, 0.86), (IMPERIL, 0.61)] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
        let begins = mage.cast(spell, id).await;
        assert!(matches!(begins[..], [Words(..), Gesture(..)]), "{begins:?}");
        bo.pushed();
        let told = mage.ari.wake().await;
        let own = WeenieErrorWithString::YouFailToAffectYouAreNotPK;
        assert_eq!(refusals(&told), [(own, "Bo".into())]);
        let told = answers(&told);
        assert_eq!(told[0], Vital(CurVitalId::CurrentMana, 40));
        let seen = bo.pushed();
        let theirs = WeenieErrorWithString::FailsToAffectYouTheyAreNotPK;
        assert_eq!(refusals(&seen), [(theirs, "Ari".into())]);
        let seen = answers(&seen);
        assert!(
            !seen
                .iter()
                .any(|it| matches!(it, Vital(..) | Effect(..) | Enchanted(..)))
        );
        assert_eq!(mage.wait(recovers).await, [Done(WeenieError::None)]);
    }
}

/// What the target gets, in this order, is what retail sent for spells like these of higher
/// levels: the order in about 1,150 cases, and the texts in more than 40,000.
#[tokio::test]
async fn spells_weaken_another_killer() {
    for (spell, name, script, [lands, recovers]) in [
        (IMPERIL, "Imperil Other I", 0x38, [0.94, 0.61]),
        (
            FIRE_VULNERABILITY,
            "Fire Vulnerability Other I",
            0x2C,
            [0.94, 0.61],
        ),
        (FESTER, "Fester Other I", 0x26, [0.49, 1.25]),
        (MAGIC_YIELD, "Magic Yield Other I", 0x17, [0.56, 0.69]),
        (WEAKNESS, "Weakness Other I", 0x07, [0.56, 0.69]),
    ] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
        let me = mage.me;
        for (mana, suffix) in [(40, String::new()), (30, format!(", refreshing {name}"))] {
            let begins = mage.cast(spell, id).await;
            assert!(matches!(begins[..], [Words(..), Gesture(..)]), "{begins:?}");
            bo.pushed();
            let expected = [
                Vital(CurVitalId::CurrentMana, mana),
                Says(MAGIC, format!("You cast {name} on Bo{suffix}")),
                Stands(me, StanceMode::Magic),
                Effect(id, script, 0.0),
            ];
            assert_eq!(mage.wait(lands).await, expected);
            let expected = [
                Effect(id, script, 0.0),
                Enchanted(spell, 60.0, 0.0),
                Says(MAGIC, format!("Ari cast {name} on you{suffix}")),
            ];
            let seen = answers(&bo.pushed());
            assert_eq!(seen[..3], expected, "{seen:?}");
            assert_eq!(mage.wait(recovers).await, [Done(WeenieError::None)]);
        }
        // It's stored for Bo, and not for Ari.
        let store = &mage.test.store.inner;
        let stats = store.get_stats(id).await.unwrap().unwrap();
        assert_ne!(stats.enchantments, Default::default());
        let own = store.get_stats(me).await.unwrap().unwrap();
        assert_eq!(own.enchantments, Default::default());

        // Bo's client hears when it's over.
        let mut told = Vec::new();
        for _ in 0..7 {
            mage.test.server.wait(10);
            told.extend(answers(&bo.send(loaded()).await));
            if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
                told.extend(answers(&bo.woken().await));
            }
        }
        let ends = [RecastExpired(spell, 2), Sound(id, Sound::SpellExpire)];
        assert!(told.windows(2).any(|it| *it == ends), "{told:?}");
    }
}

/// As in ACE (`CreatePlayerSpell` in `Player_Magic.cs`), a spell that weakens someone counts
/// as a hit, unless they resist it.
#[tokio::test]
async fn nobody_gets_away_after_a_spell_that_weakens() {
    for resists in [false, true] {
        let mut stats = healthy(400);
        if resists {
            // Magic Defense comes from focus and self.
            for attribute in [4, 5] {
                stats.attributes[attribute].innate = 100_000;
            }
        }
        let (mut mage, mut bo, id) = Mage::facing_bo(stats, true).await;
        mage.cast(WEAKNESS, id).await;
        mage.wait(0.56).await;
        mage.ari.wake().await;
        for player in [&mut mage.ari, &mut bo] {
            player.pushed();
            let recall = action(GameAction::CharacterTeleToLifestone, &[]);
            let told = answers(&player.send(recall).await);
            let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
            assert_eq!(told.contains(&refused), !resists, "{told:?}");
        }
    }
}

/// Whether they stand frozen first, after another spell, or play the animation at once. The spell
/// is still there when they come back, and the time until they were gone counts for it.
#[tokio::test]
async fn spells_weaken_those_who_log_off() {
    for is_frozen in [true, false] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
        if is_frozen {
            mage.cast(WEAKNESS, id).await;
            mage.wait(0.56).await;
            mage.ari.wake().await;
        }
        let received = bo.start_log_off().await;
        let delayed = "Beginning delayed player killer logoff...";
        let is_delayed = texts(&received).iter().any(|it| it == delayed);
        assert_eq!(is_delayed, is_frozen);
        bo.pushed();
        mage.ari.pushed();
        mage.cast(IMPERIL, id).await;
        let told = mage.wait(0.94).await;
        let text = "You cast Imperil Other I on Bo";
        assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
        let seen = answers(&bo.pushed());
        assert!(seen.contains(&Enchanted(IMPERIL, 60.0, 0.0)), "{seen:?}");

        let server = &mage.test.server;
        for _ in 0..30 {
            server.wait(1);
            server.world.expire(server.now());
        }
        assert!(bo.pushed().iter().any(|(opcode, _)| *opcode == LOG_OFF));
        server.wait(1000);
        let received = bo.enter(id).await;
        let spells = registry(&received);
        let mut spells = spells.unwrap().creature_spells.unwrap().list;
        spells.retain(|it| u32::from(it.id.id.0) == IMPERIL);
        let [imperil] = &spells[..] else {
            panic!("{spells:?}");
        };
        let expected = if is_frozen { -24.0 } else { -4.0 };
        let gone = imperil.start_time - expected;
        assert!(gone.abs() <= 1.0, "{is_frozen}: {}", imperil.start_time);
    }
}

/// The order is that of 7,664 casts with the same gesture in retail captures. The texts are
/// from there too.
#[tokio::test]
async fn heal_other_gives_another_player_health() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    let words = Words(mage.me, "Malar Zhapaj".into());
    let gesture = Gesture(mage.me, Command::MagicHeal);
    assert_eq!(
        mage.cast(HEAL_OTHER, id).await,
        [words.clone(), gesture.clone()]
    );
    let seen = answers(&bo.pushed());
    assert!(seen.contains(&words) && seen.contains(&gesture), "{seen:?}");
    let told = mage.wait(0.59).await;
    let [stands, mana, effect, Says(MAGIC, text)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(*stands, Stands(mage.me, StanceMode::Magic));
    assert_eq!(*mana, Vital(CurVitalId::CurrentMana, 40));
    assert_eq!(*effect, Effect(id, 0x1F, 0.0));
    let start = "With Heal Other I you restore ";
    let gained = number(text, start, " points of health to Bo.");
    assert!((10..=25).contains(&gained), "{gained}");
    let text = format!("Ari casts Heal Other I and restores {gained} points of your health.");
    let expected = [
        Vital(CurVitalId::CurrentHealth, 400 + gained),
        effect.clone(),
        Says(MAGIC, text),
    ];
    let seen = answers(&bo.pushed());
    assert_eq!(seen[..3], expected, "{seen:?}");
    assert_eq!(mage.wait(1.11).await, [Done(WeenieError::None)]);
}

#[tokio::test]
async fn nobody_heals_another_player_beyond_their_highest_health() {
    let highest = healthy(1).max_vital(0);
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(highest - 1), false).await;
    for (gained, health) in [("1 point", Some(highest)), ("0 points", None)] {
        mage.cast(HEAL_OTHER, id).await;
        bo.pushed();
        let text = format!("With Heal Other I you restore {gained} of health to Bo.");
        assert_eq!(texts(&mage.ari.wake().await), [text]);
        mage.ari.wake().await;
        let seen = bo.pushed();
        let text = format!("Ari casts Heal Other I and restores {gained} of your health.");
        assert_eq!(texts(&seen), [text]);
        let vitals = answers(&seen).into_iter();
        let vitals: Vec<_> = vitals.filter(|it| matches!(it, Vital(..))).collect();
        let health = health.map(|health| Vital(CurVitalId::CurrentHealth, health));
        assert_eq!(vitals, Vec::from_iter(health));
    }
}

#[tokio::test]
async fn spells_can_strengthen_another_player() {
    for (spell, name, words, gesture, script, [lands, recovers]) in [
        (
            INVULNERABILITY_OTHER,
            "Invulnerability Other I",
            "Malar Ozael",
            Command::MagicBonus,
            0x16,
            [0.56, 1.37],
        ),
        (
            ARMOR_OTHER,
            "Armor Other I",
            "Helkas Quasith",
            Command::MagicClap,
            0x37,
            [0.94, 0.56],
        ),
    ] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
        let me = mage.me;
        for (mana, suffix) in [(40, String::new()), (30, format!(", refreshing {name}"))] {
            let begins = [Words(me, words.into()), Gesture(me, gesture.clone())];
            assert_eq!(mage.cast(spell, id).await, begins);
            bo.pushed();
            let lands = mage.wait(lands).await;
            let expected = [
                Stands(me, StanceMode::Magic),
                Vital(CurVitalId::CurrentMana, mana),
                Effect(id, script, 0.0),
                Says(MAGIC, format!("You cast {name} on Bo{suffix}")),
            ];
            assert_eq!(lands, expected);
            let expected = [
                Effect(id, script, 0.0),
                Enchanted(spell, 1800.0, 0.0),
                Says(MAGIC, format!("Ari cast {name} on you{suffix}")),
            ];
            let seen = answers(&bo.pushed());
            assert_eq!(seen[..3], expected, "{seen:?}");
            assert_eq!(mage.wait(recovers).await, [Done(WeenieError::None)]);
        }
        // It's stored for Bo, and not for Ari.
        let store = &mage.test.store.inner;
        let stats = store.get_stats(id).await.unwrap().unwrap();
        assert_ne!(stats.enchantments, Default::default());
        let own = store.get_stats(me).await.unwrap().unwrap();
        assert_eq!(own.enchantments, Default::default());

        // Bo's client hears when it's over.
        let mut told = Vec::new();
        for _ in 0..19 {
            mage.test.server.wait(100);
            told.extend(answers(&bo.send(loaded()).await));
            if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
                told.extend(answers(&bo.woken().await));
            }
        }
        let ends = [RecastExpired(spell, 2), Sound(id, Sound::SpellExpire)];
        assert!(told.windows(2).any(|it| *it == ends), "{told:?}");
    }
}

/// In retail captures, a cast replaced the same spell of any caster, on the next layer.
#[tokio::test]
async fn the_spell_of_another_caster_is_replaced() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let (me, name) = (mage.me, "Armor Other I");
    let id = mage.test.server.add("bo", "Bo").await;
    let mut stats = healthy(400);
    // Two others cast it before. Now there can only be one, but characters may still have both.
    let category = SpellCategory::ArmorRaising as u16;
    let old = [1, 2].map(|layer| {
        serde_json::json!({
            "spell": ARMOR_OTHER, "layer": layer, "category": category, "power": 1,
            "caster": 0x5000_1234 + layer, "duration": 1800, "until": 1800,
            "change": { "kind": 41088, "key": 0, "points": 20.0 },
        })
    });
    let old = serde_json::json!({ "vitae": 0, "spells": old });
    stats.enchantments = serde_json::from_value(old).unwrap();
    mage.test.store.inner.save_stats(id, &stats).await.unwrap();
    let mut bo = mage.test.server.enter("bo", id).await;
    bo.send(loaded()).await;
    let [x, y, z] = SPAWN;
    bo.send(stand_at(1, [x, y + 2.0, z])).await;
    mage.ari.pushed();
    bo.pushed();
    mage.cast(ARMOR_OTHER, id).await;
    let text = format!("You cast {name} on Bo, refreshing {name}");
    assert_eq!(texts(&mage.ari.wake().await), [text]);
    let seen = events(&bo.pushed(), GameEvent::MagicUpdateEnchantment as u32);
    let [event] = &seen[..] else {
        panic!("{seen:?}");
    };
    let event: MagicUpdateEnchantment = read(event);
    let enchantment = &event.enchantment;
    assert_eq!((enchantment.id.layer, enchantment.caster_id.0), (3, me));
    let stats = mage.test.store.inner.get_stats(id).await.unwrap().unwrap();
    let stored = serde_json::to_value(&stats.enchantments).unwrap();
    let stored = stored["spells"].as_array().unwrap();
    let layers: Vec<_> = stored.iter().map(|it| it["layer"].as_u64()).collect();
    assert_eq!(layers, [Some(3)]);
}

/// How these four spells go: their number, name, scarab, mana, words, script, and what they end
/// of `AFFLICTIONS`, in the order of the client's lists.
struct Dispel {
    spell: u32,
    name: &'static str,
    scarab: u32,
    mana: u32,
    words: &'static str,
    script: i32,
    ends: &'static [u32],
}

/// Incantation of Imperil Other
const IMPERIL_VIII: u32 = 4312;
/// The oldest comes first. Imperil at level VIII is too strong for dispels of level VII, and
/// Armor Self does good.
const AFFLICTIONS: [u32; 6] = [
    FESTER,
    WEAKNESS,
    ARMOR,
    IMPERIL_VIII,
    MAGIC_YIELD,
    FIRE_VULNERABILITY,
];
/// Those that multiply come first, and of each kind the newest.
static DISPELS: [Dispel; 4] = [
    Dispel {
        spell: 3194,
        name: "Eradicate Life Magic Self",
        scarab: PLATINUM_SCARAB,
        mana: 280,
        words: "Equin Zhachor",
        script: 0x92,
        ends: &[FIRE_VULNERABILITY, FESTER],
    },
    Dispel {
        spell: 4346,
        name: "Incantation of Nullify Life Magic Self",
        scarab: MANA_SCARAB,
        mana: 320,
        words: "Equin Zhachor",
        script: 0x92,
        ends: &[FIRE_VULNERABILITY, FESTER, IMPERIL_VIII],
    },
    Dispel {
        spell: 3185,
        name: "Eradicate Creature Magic Self",
        scarab: PLATINUM_SCARAB,
        mana: 280,
        words: "Equin Ochor",
        script: 0x93,
        ends: &[MAGIC_YIELD, WEAKNESS],
    },
    Dispel {
        spell: 4337,
        name: "Incantation of Nullify Creature Magic Self",
        scarab: MANA_SCARAB,
        mana: 320,
        words: "Equin Ochor",
        script: 0x93,
        ends: &[MAGIC_YIELD, WEAKNESS],
    },
];

/// Someone who has only this spell on them, with so many points.
fn cursed(stats: CharacterStats, spell: u32, points: f32) -> CharacterStats {
    let mut stats = afflicted(stats, &[spell]);
    let mut enchantments = serde_json::to_value(&stats.enchantments).unwrap();
    enchantments["spells"][0]["change"]["points"] = points.into();
    stats.enchantments = serde_json::from_value(enchantments).unwrap();
    stats
}

/// What a dispel takes, once.
fn for_dispel(scarab: u32) -> Vec<(u32, u32)> {
    [
        &just_enough(scarab, 4)[..],
        &[(DIAMOND_SCARAB, 1), (CHORIZITE, 1)],
    ]
    .concat()
}

/// What players read about these spells ending.
fn listed(ends: &[u32]) -> String {
    let all = spells(|_| {});
    let name = |id: &u32| all.iter().find(|it| u32::from(it.id) == *id).unwrap();
    let names: Vec<_> = ends.iter().map(|id| name(id).name.clone()).collect();
    match &names[..] {
        [only] => only.clone(),
        [others @ .., last] => format!("{}, and {last}", others.join(", ")),
        [] => panic!("nothing"),
    }
}

impl Mage {
    /// The three gestures of a dispel, until it works.
    async fn dispel(&mut self, dispel: &Dispel) -> Vec<Answer> {
        let me = self.me;
        let begins = [
            Words(me, dispel.words.into()),
            Gesture(me, Command::MagicPowerUp08Purple),
        ];
        assert_eq!(self.cast(dispel.spell, me).await, begins);
        let diamond = [Gesture(me, Command::MagicPowerUp04)];
        assert_eq!(self.wait(1.87).await, diamond);
        assert_eq!(self.wait(1.07).await, [Gesture(me, Command::MagicSelfHead)]);
        self.wait(0.43).await
    }
}

/// The order and the texts are those of 229 casts in the captures.
#[tokio::test]
async fn casters_can_end_harmful_spells_on_themselves() {
    for dispel in &DISPELS {
        let name = dispel.name;
        let stats = afflicted(with_vitals([50, 50, 900]), &AFFLICTIONS);
        let items = for_dispel(dispel.scarab);
        let mut mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let me = mage.me;
        let expected = [
            Vital(CurVitalId::CurrentMana, 900 - dispel.mana),
            Dispelled(dispel.ends.iter().map(|spell| (*spell, 1)).collect()),
            Says(
                MAGIC,
                format!(
                    "You cast {name} on yourself and dispel: {}.",
                    listed(dispel.ends)
                ),
            ),
            Effect(me, dispel.script, 1.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.dispel(dispel).await, expected);
        assert_eq!(mage.wait(1.05).await, [Done(WeenieError::None)]);
        let stats = mage.test.store.inner.get_stats(me).await.unwrap().unwrap();
        let stored = serde_json::to_value(&stats.enchantments).unwrap();
        let stored = stored["spells"].as_array().unwrap().iter();
        let left: Vec<_> = stored.map(|it| it["spell"].as_u64().unwrap()).collect();
        let stays = |it: &&u32| !dispel.ends.contains(it);
        let stay = AFFLICTIONS.iter().filter(stays);
        assert_eq!(left, stay.map(|it| u64::from(*it)).collect::<Vec<_>>());

        // Nothing is left that it could end. That still costs mana, and looks the same.
        let mut bo = mage.watcher().await;
        let expected = [
            Vital(CurVitalId::CurrentMana, 900 - 2 * dispel.mana),
            Says(
                MAGIC,
                format!("You cast {name} on yourself, but the dispel fails."),
            ),
            Effect(me, dispel.script, 1.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.dispel(dispel).await, expected);
        let seen = answers(&bo.pushed());
        assert!(
            seen.contains(&Effect(me, dispel.script, 1.0)),
            "{name}: {seen:?}"
        );
    }
}

/// A spell that was dispelled doesn't run out later.
#[tokio::test]
async fn nobody_hears_the_end_of_a_dispelled_spell() {
    let stats = afflicted(with_vitals([50, 50, 900]), &[WEAKNESS]);
    let items = for_dispel(PLATINUM_SCARAB);
    let mut mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.dispel(&DISPELS[2]).await;
    let text = "You cast Eradicate Creature Magic Self on yourself and dispel: Weakness Other I.";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
    mage.wait(1.05).await;
    assert_eq!(mage.play_for(1850).await, []);
}

/// Someone else's spell can be stored while the dispel waits. The client has to hear that it began
/// before it hears that it ended.
#[tokio::test]
async fn a_dispel_ends_a_spell_that_was_just_cast() {
    let dispel = &DISPELS[2];
    let mut has_ended_it = false;
    for uses in 0.. {
        let items = for_dispel(dispel.scarab);
        let store = lossless(MemoryStore::new());
        let mage = Mage::with(with_vitals([50, 50, 900]), store, &items).await;
        let (mut mage, mut bo, _) = mage.meet_bo(wizard(), true).await;
        let wand = mage.test.give_to("Bo", WAND, 1).await;
        for (class, amount) in COMPONENTS {
            mage.test.give_to("Bo", class, amount).await;
        }
        bo.send(wear(wand, EquipMask::WAND)).await;
        bo.send(change_mode(CombatMode::MAGIC)).await;

        // Bo turns around first, and makes the gesture.
        bo.send(cast(WEAKNESS, mage.me)).await;
        bo.wake().await;
        mage.ari.pushed();
        mage.cast(dispel.spell, mage.me).await;
        mage.wait(1.87).await;
        mage.wait(1.07).await;
        mage.ari.pushed();
        // Both are due now.
        mage.test.server.wait_millis(430);
        let Ok(casting) = mage.test.store.pause_after(uses, bo.woken()) else {
            break;
        };
        let (_, received, _) = interrupt(casting, mage.ari.woken()).await;
        let mut told = answers(&received);
        told.extend(answers(&mage.ari.pushed()));
        let begins = |it: &Answer| matches!(it, Enchanted(WEAKNESS, ..));
        let begins = told.iter().position(begins);
        let ends = told.iter().position(|it| matches!(it, Dispelled(..)));
        assert!(begins.is_some(), "after {uses} uses: {told:?}");
        assert!(
            ends.is_none() || begins < ends,
            "after {uses} uses: {told:?}"
        );
        has_ended_it |= ends.is_some();
        let stats = mage.test.store.inner.get_stats(mage.me).await.unwrap();
        let stored = serde_json::to_value(&stats.unwrap().enchantments).unwrap();
        let left = stored["spells"].as_array().unwrap().len();
        assert_eq!(left, usize::from(ends.is_none()), "after {uses} uses");
    }
    assert!(has_ended_it);
}

/// The same for Gem of Stillness.
#[tokio::test]
async fn a_gem_ends_a_spell_that_was_just_cast() {
    let mut has_ended_it = false;
    for uses in 0.. {
        let store = lossless(MemoryStore::new());
        let mage = Mage::with(with_vitals([50, 50, 900]), store, &[]).await;
        let (mut mage, mut bo, _) = mage.meet_bo(wizard(), true).await;
        let gem = mage.test.give(GEM_OF_STILLNESS, 1).await;
        let wand = mage.test.give_to("Bo", WAND, 1).await;
        for (class, amount) in COMPONENTS {
            mage.test.give_to("Bo", class, amount).await;
        }
        bo.send(wear(wand, EquipMask::WAND)).await;
        bo.send(change_mode(CombatMode::MAGIC)).await;
        // Bo turns around first, and makes the gesture.
        bo.send(cast(WEAKNESS, mage.me)).await;
        bo.wake().await;
        mage.test.server.wait_millis(3370);
        mage.ari.pushed();
        let Ok(casting) = mage.test.store.pause_after(uses, bo.woken()) else {
            break;
        };
        let using = action(GameAction::InventoryUseEvent, &[gem]);
        let (_, received, _) = interrupt(casting, mage.ari.send(using)).await;
        let mut told = answers(&received);
        told.extend(answers(&mage.ari.pushed()));
        let begins = |it: &Answer| matches!(it, Enchanted(WEAKNESS, ..));
        let begins = told.iter().position(begins);
        let ends = told.iter().position(|it| matches!(it, Dispelled(..)));
        assert!(begins.is_some(), "after {uses} uses: {told:?}");
        assert!(
            ends.is_none() || begins < ends,
            "after {uses} uses: {told:?}"
        );
        has_ended_it |= ends.is_some();
    }
    assert!(has_ended_it);
}

#[tokio::test]
async fn dispels_also_take_a_diamond_scarab_and_chorizite() {
    let refused = [
        Error(WeenieError::YouDontHaveAllTheComponents),
        Done(WeenieError::None),
    ];
    let dispel = &DISPELS[0];
    for missing in [
        dispel.scarab,
        DIAMOND_SCARAB,
        CHORIZITE,
        PRISMATIC_TAPER,
        FOCI_OF_VERDANCY,
    ] {
        let mut items = for_dispel(dispel.scarab);
        items.retain(|it| it.0 != missing);
        let stats = with_vitals([50, 50, 900]);
        let mut mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let told = mage.cast(dispel.spell, mage.me).await;
        assert_eq!(told, refused, "{missing}");
    }
}

/// In the captures, players were refused at once, 12 times, and paid nothing.
#[tokio::test]
async fn nobody_dispels_after_a_fight_with_a_player() {
    let (mut mage, _bo, id) = Mage::facing_bo(healthy(500), true).await;
    for (class, amount) in [(PLATINUM_SCARAB, 1), (DIAMOND_SCARAB, 1), (CHORIZITE, 1)] {
        mage.test.give(class, amount).await;
    }
    mage.cast(HARM_OTHER, id).await;
    mage.wait(0.5).await;
    mage.wait(0.86).await;
    let refused = [
        Error(WeenieError::YouHaveBeenInPKBattleTooRecently),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.cast(DISPELS[0].spell, mage.me).await, refused);
    let told = mage.cast(DISPELS_FOR_OTHERS[0].spell, id).await;
    assert_eq!(told, refused);
    // As in ACE (`Gem.cs`), the same goes for gems, and those stay.
    let gem = mage.test.give(GEM_OF_STILLNESS, 1).await;
    let before = mage.test.has().await;
    let using = action(GameAction::InventoryUseEvent, &[gem]);
    assert_eq!(mage.send(using).await, refused);
    assert_eq!(mage.test.has().await, before);
}

/// What the two spells for another player end of `AFFLICTIONS`.
static DISPELS_FOR_OTHERS: [Dispel; 2] = [
    Dispel {
        spell: 3193,
        name: "Eradicate Life Magic Other",
        ..DISPELS[0]
    },
    Dispel {
        spell: 4345,
        name: "Incantation of Nullify Life Magic Other",
        ..DISPELS[1]
    },
];

impl Mage {
    /// Ari can dispel this once, and Bo is as in `facing_bo`.
    async fn dispelling_bo(dispel: &Dispel, theirs: CharacterStats) -> (Self, Player, u32) {
        let store = lossless(MemoryStore::new());
        let stats = with_vitals([50, 50, 900]);
        let mage = Self::with(stats, store, &for_dispel(dispel.scarab)).await;
        mage.meet_bo(theirs, false).await
    }

    /// The same as `dispel`, on something else.
    async fn dispel_other(&mut self, dispel: &Dispel, target: u32) -> Vec<Answer> {
        let me = self.me;
        let begins = [
            Words(me, dispel.words.into()),
            Gesture(me, Command::MagicPowerUp08Purple),
        ];
        assert_eq!(self.cast(dispel.spell, target).await, begins);
        let diamond = [Gesture(me, Command::MagicPowerUp04)];
        assert_eq!(self.wait(1.87).await, diamond);
        assert_eq!(self.wait(1.07).await, [Gesture(me, Command::MagicClap)]);
        self.wait(0.93).await
    }
}

/// The order and the texts are those of 7 casts in the captures, and what the target sees that of
/// all others who dispelled something on a player.
#[tokio::test]
async fn casters_can_end_harmful_spells_on_others() {
    for dispel in &DISPELS_FOR_OTHERS {
        let name = dispel.name;
        let theirs = afflicted(healthy(400), &AFFLICTIONS);
        let (mut mage, mut bo, id) = Mage::dispelling_bo(dispel, theirs).await;
        let ends = listed(dispel.ends);
        let ended = dispel.ends.iter().map(|spell| (*spell, 1)).collect();
        for (mana, ended, own, theirs) in [
            (
                900 - dispel.mana,
                Some(Dispelled(ended)),
                format!(" and dispel: {ends}."),
                format!(" and dispels: {ends}."),
            ),
            (
                900 - 2 * dispel.mana,
                None,
                ", but the dispel fails.".into(),
                ", but the dispel fails.".into(),
            ),
        ] {
            let told = mage.dispel_other(dispel, id).await;
            let effect = Effect(id, dispel.script, 1.0);
            let expected = [
                Vital(CurVitalId::CurrentMana, mana),
                Says(MAGIC, format!("You cast {name} on Bo{own}")),
                Stands(mage.me, StanceMode::Magic),
                effect.clone(),
            ];
            assert_eq!(told, expected);
            let seen = answers(&bo.pushed());
            let text = Says(MAGIC, format!("Ari casts {name} on you{theirs}"));
            let expected: Vec<_> = ended.into_iter().chain([text, effect]).collect();
            let is_expected = |it: &[Answer]| it == expected;
            assert!(
                seen.windows(expected.len()).any(is_expected),
                "{expected:?} {seen:?}"
            );
            let is_dispelled = |it: &&Answer| matches!(it, Dispelled(..));
            assert_eq!(
                seen.iter().filter(is_dispelled).count(),
                expected.len() - 2,
                "{seen:?}"
            );
            assert_eq!(mage.wait(0.61).await, [Done(WeenieError::None)]);
        }
        let stats = mage.test.store.inner.get_stats(id).await.unwrap().unwrap();
        let stored = serde_json::to_value(&stats.enchantments).unwrap();
        let left = stored["spells"].as_array().unwrap().len();
        assert_eq!(left, AFFLICTIONS.len() - dispel.ends.len());
    }
}

#[tokio::test]
async fn others_see_a_dispel_but_do_not_read_about_it() {
    let dispel = &DISPELS_FOR_OTHERS[0];
    let theirs = afflicted(healthy(400), &AFFLICTIONS);
    let (mut mage, mut bo, id) = Mage::dispelling_bo(dispel, theirs).await;
    let mut cy = mage.watcher_named("cy", "Cy").await;
    bo.pushed();
    mage.dispel_other(dispel, id).await;
    let seen = answers(&cy.pushed());
    let effect = Effect(id, dispel.script, 1.0);
    let effects = seen.iter().filter(|it| **it == effect).count();
    assert_eq!(effects, 1, "{seen:?}");
    let is_private = |it: &Answer| matches!(it, Dispelled(..) | Says(..));
    assert!(!seen.iter().any(is_private), "{seen:?}");
}

/// As in ACE, targets can resist this, though it only does them good. None of 8 did in the
/// captures.
#[tokio::test]
async fn targets_can_resist_a_dispel() {
    let dispel = &DISPELS_FOR_OTHERS[0];
    let mut theirs = afflicted(healthy(400), &AFFLICTIONS);
    // Magic Defense comes from focus and self.
    for attribute in [4, 5] {
        theirs.attributes[attribute].innate = 100_000;
    }
    let (mut mage, mut bo, id) = Mage::dispelling_bo(dispel, theirs.clone()).await;
    let told = mage.dispel_other(dispel, id).await;
    let text = Says(MAGIC, "Bo resists your spell".into());
    assert!(told.contains(&text), "{told:?}");
    let seen = answers(&bo.pushed());
    let text = Says(MAGIC, "You resist the spell cast by Ari".into());
    assert!(seen.contains(&text), "{seen:?}");
    assert!(!seen.iter().any(|it| matches!(it, Dispelled(..))));
    let stats = mage.test.store.inner.get_stats(id).await.unwrap().unwrap();
    assert_eq!(stats.enchantments, theirs.enchantments);
}

/// As for other helpful spells. The captures have none on a monster.
#[tokio::test]
async fn nobody_dispels_the_spells_on_a_monster() {
    let dispel = &DISPELS_FOR_OTHERS[0];
    let monster = dummy();
    let store = lossless(MemoryStore::new().with_monsters(vec![monster.clone()]));
    let stats = with_vitals([50, 50, 900]);
    let mut mage = Mage::with(stats, store, &for_dispel(dispel.scarab)).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.cast(dispel.spell, monster.id).await;
    mage.wait(1.87).await;
    mage.wait(1.07).await;
    let told = mage.ari.wake().await;
    let reason = WeenieErrorWithString::YouFailToAffectWithBeneficialSpells;
    assert_eq!(refusals(&told), [(reason, "Drudge Skulker".into())]);
    assert_eq!(texts(&told), Vec::<String>::new());
}

/// As in ACE.
#[tokio::test]
async fn dispels_for_others_work_on_the_caster_too() {
    let dispel = &DISPELS_FOR_OTHERS[0];
    let stats = afflicted(with_vitals([50, 50, 900]), &AFFLICTIONS);
    let mut mage = Mage::with(
        stats,
        lossless(MemoryStore::new()),
        &for_dispel(dispel.scarab),
    )
    .await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.dispel_other(dispel, mage.me).await;
    let ended = dispel.ends.iter().map(|spell| (*spell, 1)).collect();
    assert_eq!(told[1], Dispelled(ended), "{told:?}");
    let ends = listed(dispel.ends);
    let text = format!("You cast {} on yourself and dispel: {ends}.", dispel.name);
    assert_eq!(told[2], Says(MAGIC, text));
}

/// As in ACE, a fight that begins during the cast also counts. The captures don't show it.
#[tokio::test]
async fn a_fight_that_begins_during_a_dispel_makes_it_fail() {
    let dispel = &DISPELS[2];
    let mut stats = afflicted(with_vitals([500, 50, 900]), &[WEAKNESS]);
    // So much health that Bo's fists don't kill
    stats.attributes[1].innate = 1000;
    let items = for_dispel(dispel.scarab);
    let mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
    // Bo always hits, but not hard.
    let mut theirs = healthy(500);
    theirs.attributes[3].innate = 100_000;
    let (mut mage, mut bo, _) = mage.meet_bo(theirs, true).await;
    bo.send(change_mode(CombatMode::MELEE)).await;

    let begins = mage.cast(dispel.spell, mage.me).await;
    let words = Words(mage.me, dispel.words.into());
    assert!(begins.contains(&words), "{begins:?}");
    let how = [mage.me, AttackHeight::High as u32, 0];
    bo.send(action(GameAction::CombatTargetedMeleeAttack, &how))
        .await;
    mage.test.server.wait_millis(500);
    mage.test.server.world.expire(mage.test.server.now());
    let seen = answers(&mage.ari.pushed());
    let is_hurt = |it: &Answer| matches!(it, Vital(CurVitalId::CurrentHealth, _));
    assert!(seen.iter().any(is_hurt), "{seen:?}");
    let mut told = Vec::new();
    for _ in 0..3 {
        told = answers(&mage.ari.wake().await);
    }
    let error = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
    assert!(told.contains(&error), "{told:?}");
    // Some came back meanwhile.
    let pays = |it: &Answer| matches!(it, Vital(CurVitalId::CurrentMana, left) if *left < 700);
    assert!(told.iter().any(pays), "{told:?}");
    let works = |it: &Answer| matches!(it, Dispelled(..) | Effect(..));
    assert!(!told.iter().any(works), "{told:?}");
    let stats = mage.test.store.inner.get_stats(mage.me).await.unwrap();
    let stored = serde_json::to_value(&stats.unwrap().enchantments).unwrap();
    assert_eq!(stored["spells"].as_array().unwrap().len(), 1);
}

/// In 10 casts in retail captures, those who weren't killers read that at the end.
#[tokio::test]
async fn only_killers_can_help_killers() {
    for spell in [HEAL_OTHER, ARMOR_OTHER] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
        bo.send(pk_lite()).await;
        bo.wake().await;
        mage.ari.pushed();
        mage.cast(spell, id).await;
        bo.pushed();
        let told = mage.ari.wake().await;
        let own = WeenieErrorWithString::YouFailToAffectYouAreNotPK;
        assert_eq!(refusals(&told), [(own, "Bo".into())]);
        let told = answers(&told);
        let begins = [
            Stands(mage.me, StanceMode::Magic),
            Vital(CurVitalId::CurrentMana, 40),
        ];
        assert_eq!(told[..2], begins);
        let seen = bo.pushed();
        let theirs = WeenieErrorWithString::FailsToAffectYouTheyAreNotPK;
        assert_eq!(refusals(&seen), [(theirs, "Ari".into())]);
        let is_effect = |it: &Answer| matches!(it, Vital(..) | Effect(..) | Enchanted(..));
        assert!(!answers(&seen).iter().any(is_effect), "{seen:?}");
        mage.ari.wake().await;

        // They can once they're one too.
        mage.send(change_mode(CombatMode::NON_COMBAT)).await;
        mage.send(pk_lite()).await;
        mage.ari.wake().await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.cast(spell, id).await;
        assert_eq!(texts(&mage.ari.wake().await).len(), 1);
    }
}

/// As in ACE.
#[tokio::test]
async fn killers_can_help_those_who_are_none() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    mage.send(pk_lite()).await;
    mage.ari.wake().await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    bo.pushed();
    mage.cast(HEAL_OTHER, id).await;
    mage.ari.wake().await;
    assert_eq!(texts(&bo.pushed()).len(), 1);
}

/// In 11 casts in retail captures, players read that at the end.
#[tokio::test]
async fn monsters_get_no_help() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    for spell in [HEAL_OTHER, ARMOR_OTHER] {
        let begins = mage.cast(spell, monster.id).await;
        assert!(matches!(begins[..], [Words(..), Gesture(..)]), "{begins:?}");
        let told = mage.ari.wake().await;
        let reason = WeenieErrorWithString::YouFailToAffectWithBeneficialSpells;
        assert_eq!(refusals(&told), [(reason, "Drudge Skulker".into())]);
        assert_eq!(texts(&told), Vec::<String>::new());
        let told = answers(&told);
        assert!(!told.iter().any(|it| matches!(it, Effect(..))), "{told:?}");
        assert!(matches!(told[1], Vital(CurVitalId::CurrentMana, _)));
        mage.ari.wake().await;
    }
}

/// As in ACE.
#[tokio::test]
async fn spells_for_others_work_on_the_caster_too() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let me = mage.me;
    mage.cast(HEAL_OTHER, me).await;
    let told = texts(&mage.ari.wake().await);
    let start = "You cast Heal Other I and restore ";
    let gained = number(&told[0], start, " points of your health.");
    assert!((10..=25).contains(&gained), "{gained}");
    mage.ari.wake().await;
    mage.cast(ARMOR_OTHER, me).await;
    let told = answers(&mage.ari.wake().await);
    assert!(told.contains(&Enchanted(ARMOR_OTHER, 1800.0, 0.0)));
    let text = "You cast Armor Other I on yourself";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
}

#[tokio::test]
async fn nobody_is_strengthened_if_it_cannot_be_stored() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    mage.cast(ARMOR_OTHER, id).await;
    bo.pushed();
    mage.test.store.failing.store(true, Ordering::Relaxed);
    let told = mage.wait(0.94).await;
    let failed = Error(WeenieError::ActionCancelled);
    assert!(told.contains(&failed), "{told:?}");
    let is_told = |it: &Answer| matches!(it, Enchanted(..) | Says(..) | Effect(..));
    assert!(!told.iter().any(is_told), "{told:?}");
    let seen = answers(&bo.pushed());
    assert!(!seen.iter().any(is_told), "{seen:?}");
}

/// Bo killed a monster, and the store takes its time with what Bo's patron gets for that.
#[tokio::test]
async fn a_spell_stays_that_lands_while_its_target_earns_experience() {
    let monster = MonsterRecord {
        health: 1,
        melee_defense: 0,
        experience: 1000,
        ..dummy()
    };
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let (mut mage, mut bo, id) = Mage::facing_bo_in(lossless(store), healthy(400), false).await;
    sworn(&mut bo, &mut mage.ari, mage.me).await;
    bo.send(change_mode(CombatMode::MELEE)).await;
    let how = [monster.id, AttackHeight::High as u32, 0];
    bo.send(action(GameAction::CombatTargetedMeleeAttack, &how))
        .await;
    let hangs = &mage.test.store.hanging_pass_up;
    hangs.store(true, Ordering::Relaxed);
    let mut context = Context::from_waker(Waker::noop());
    let mut seconds = 0;
    loop {
        assert!(seconds < 200, "nothing was earned");
        seconds += 1;
        mage.test.server.wait(1);
        mage.test.server.world.expire(mage.test.server.now());
        bo.pushed();
        let mut earns = pin!(bo.woken());
        if earns.as_mut().poll(&mut context).is_ready() {
            continue;
        }
        // The patron got theirs already.
        mage.ari.woken().await;
        mage.ari.pushed();
        mage.cast(ARMOR_OTHER, id).await;
        let told = mage.wait(0.94).await;
        let works = Says(MAGIC, "You cast Armor Other I on Bo".into());
        assert!(told.contains(&works), "{told:?}");
        mage.test
            .store
            .hanging_pass_up
            .store(false, Ordering::Relaxed);
        earns.await;
        break;
    }

    // The server still knows about it, so it ends.
    let mut told = Vec::new();
    for _ in 0..19 {
        mage.test.server.wait(100);
        told.extend(answers(&bo.send(loaded()).await));
        if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
            told.extend(answers(&bo.woken().await));
        }
    }
    assert!(told.contains(&Expired(ARMOR_OTHER)), "{told:?}");
}

/// The spell lands between when the server reads Bo's stats and when it stores the reward.
#[tokio::test]
async fn npcs_reward_someone_who_gets_a_spell_meanwhile() {
    let npc = wanting(APPLE, 200);
    let npc_id = npc.id;
    let store = MemoryStore::new().with_npcs(vec![npc]);
    let (mut mage, mut bo, id) = Mage::facing_bo_in(lossless(store), healthy(400), false).await;
    let apple = mage.test.give_to("Bo", APPLE, 1).await;
    let store = mage.test.store.clone();
    let before = store.inner.get_stats(id).await.unwrap().unwrap();
    mage.cast(ARMOR_OTHER, id).await;
    let is_held = Arc::new(AtomicBool::new(true));
    *store.held_read.lock().unwrap() = Some(is_held.clone());
    let release = async {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        is_held.store(false, Ordering::Relaxed);
    };
    let gives = bo.send(give(npc_id, apple, 1));
    let (_, told, ()) = tokio::join!(gives, mage.wait(0.94), release);
    let works = Says(MAGIC, "You cast Armor Other I on Bo".into());
    assert!(told.contains(&works), "{told:?}");
    let stats = store.inner.get_stats(id).await.unwrap().unwrap();
    assert_ne!(stats.enchantments, Default::default());
    assert_eq!(stats.total_experience, before.total_experience + 200);
}

#[tokio::test]
async fn one_spell_at_a_time() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(HARM_OTHER, monster.id).await;
    let busy = [Error(WeenieError::YoureTooBusy), Done(WeenieError::None)];
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, busy);
    assert_eq!(mage.cast(HEAL_SELF, mage.me).await, busy);
    let refused = [Error(WeenieError::YoureTooBusy)];
    for recall in [
        GameAction::CharacterTeleToMarketplace,
        GameAction::CharacterTeleToLifestone,
    ] {
        assert_eq!(mage.send(action(recall, &[])).await, refused);
    }

    // Not while the character recovers either.
    let told = mage.wait(0.5).await;
    assert_eq!(told[0], Vital(CurVitalId::CurrentMana, 40));
    assert_eq!(mage.cast(HARM_OTHER, monster.id).await, busy);
    assert_eq!(mage.wait(0.86).await, [Done(WeenieError::None)]);
}

#[tokio::test]
async fn nobody_casts_while_they_recall() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let recall = action(GameAction::CharacterTeleToLifestone, &[]);
    let told = mage.send(recall).await;
    assert!(told.contains(&Stands(mage.me, PEACE)), "{told:?}");
    let busy = Error(WeenieError::YoureTooBusy);
    let told = mage.send(change_mode(CombatMode::MAGIC)).await;
    assert!(told.contains(&busy), "{told:?}");
    let refused = [busy, Done(WeenieError::None)];
    assert_eq!(mage.cast(HEAL_SELF, mage.me).await, refused);
}

#[tokio::test]
async fn spells_fizzle_without_the_wand() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(HARM_OTHER, monster.id).await;
    let (wand, me) = (mage.wand, mage.me);
    let mut told = mage.send(put(wand, me, 0)).await;
    told.extend(answers(&mage.ari.pushed()));
    let fists = Stands(me, StanceMode::HandCombat);
    assert!(told.contains(&fists), "{told:?}");
    let told = mage.wait(0.5).await;
    assert!(told.contains(&Error(WeenieError::YourSpellFizzled)));
    assert!(told.contains(&fists), "{told:?}");
    mage.wait(0.627).await; // The wand is in the pack now.
    assert_eq!(mage.wait(0.233).await, [Done(WeenieError::None)]);
}

#[tokio::test]
async fn nothing_is_cast_by_someone_who_logs_off() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    mage.cast(HARM_OTHER, monster.id).await;
    mage.ari.start_log_off().await;
    assert_eq!(mage.ari.conn.wakes_in(), None);
    bo.pushed();
    assert_eq!(answers(&mage.ari.wake().await), []);
    assert_eq!(answers(&bo.pushed()), []);
}

/// The same as `dummy`, but 12 m away.
fn far_dummy() -> MonsterRecord {
    MonsterRecord {
        y: SPAWN[1] + 12.0,
        ..dummy()
    }
}

impl Mage {
    /// Cast Shock Wave, and wait until the wave flies. Returns its ID.
    async fn launch(&mut self, target: u32) -> u32 {
        let words = Words(self.me, "Zojak Quareth".into());
        let begins = [words, Gesture(self.me, Command::MagicRecoilMissile)];
        assert_eq!(self.cast(SHOCK_WAVE, target).await, begins);
        let told = self.wait(0.61).await;
        let [
            Vital(CurVitalId::CurrentMana, _),
            Stands(..),
            Flies(wave),
            _,
        ] = told[..]
        else {
            panic!("{told:?}");
        };
        assert_eq!(told[3], Effect(wave, 4, 0.0));
        wave
    }
}

#[tokio::test]
async fn a_shock_wave_flies_to_its_target() {
    let monster = far_dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    let begins = mage.cast(SHOCK_WAVE, monster.id).await;
    let words = Words(mage.me, "Zojak Quareth".into());
    assert_eq!(
        begins,
        [words, Gesture(mage.me, Command::MagicRecoilMissile)]
    );
    assert_eq!(answers(&bo.pushed()), begins);

    let received = mage.ari.wake().await;
    let is_object = |(opcode, _): &&Received| *opcode == S2CMessage::ItemCreateObject as u32;
    let (_, payload) = received.iter().find(is_object).unwrap();
    let object: ItemCreateObject = read(payload);
    let wave = object.object_id.0;
    let expected = [
        Vital(CurVitalId::CurrentMana, 45),
        Stands(mage.me, StanceMode::Magic),
        Flies(wave),
        Effect(wave, 4, 0.0),
    ];
    assert_eq!(answers(&received), expected);
    let seen = answers(&bo.pushed());
    assert!(expected[1..].iter().all(|it| seen.contains(it)), "{seen:?}");
    assert_eq!(seen.len(), 3);

    // All of this is what retail sent for the same spell.
    let body = object.physics_description;
    assert_eq!((body.flags, body.state.bits()), (0xFB05, 0x0002_8B48));
    assert_eq!(body.default_script, Some(0x5A));
    let about = object.weenie_description;
    assert_eq!(about.name, "Shockwave");
    assert_eq!(
        (about.header, about.spell_id),
        (0x0040_0000, Some(SpellId(SHOCK_WAVE as u16)))
    );
    // It starts right in front of the caster, 0.665 m in the captures, and goes north and a bit down.
    let start = body.position.unwrap().frame.origin;
    assert!((start.y - SPAWN[1] - 0.665).abs() < 0.005, "{start:?}");
    assert!((start.z - SPAWN[2] - 1.217).abs() < 0.02, "{start:?}");
    let speed = body.velocity.unwrap();
    assert!(speed.x.abs() < 0.001 && speed.z < 0.0, "{speed:?}");
    assert!((speed.y - 14.22).abs() < 0.01, "{speed:?}");

    let told = mage.wait(0.797).await;
    let Some(Says(MAGIC, text)) = told.last() else {
        panic!("{told:?}");
    };
    let hit = text.strip_prefix("Critical hit! ").unwrap_or(text);
    let end = " points with Shock Wave I.";
    let damage = number(hit, "You graze Drudge Skulker for ", end);
    // 16 to 32, or 48 for the strongest critical hit, and its resistance is 0.66.
    assert!((11..=32).contains(&damage), "{damage}");
    let happens = [
        Bursts(wave),
        Effect(wave, 5, 0.0),
        Effect(monster.id, 0x5F, 1.0),
    ];
    assert_eq!(told[..3], happens);
    assert_eq!(told.len(), 4);
    assert_eq!(answers(&bo.pushed()), happens);
    assert_eq!(mage.wait(0.223).await, [Done(WeenieError::None)]);
    assert_eq!(mage.ari.conn.wakes_in(), None);

    assert!(!mage.pass(4).contains(&Gone(wave)));
    assert!(mage.pass(1).contains(&Gone(wave)));
    assert!(answers(&bo.pushed()).contains(&Gone(wave)));
    assert_ne!(mage.launch(monster.id).await, wave);
}

/// A spell that throws something, and what retail sent for it.
struct Thrown {
    spell: u32,
    words: &'static str,
    /// The class of the object, its setup, its sounds and its effects.
    looks: [u32; 4],
    object: &'static str,
    scale: Option<f32>,
    /// The state of the object while it flies, and once it hit something
    states: [u32; 2],
    /// How the caster reads about little damage
    hits: &'static str,
}

const THROWN: [Thrown; 11] = [
    Thrown {
        spell: FLAME_BOLT,
        words: "Zojak Quaguz",
        looks: [1499, 0x0200_040D, 0x2000_0037, 0x3400_0005],
        object: "Flame Bolt",
        scale: None,
        states: [0x0002_8B48, 0x0012_8374],
        hits: "singe Drudge Skulker for | points with Flame Bolt I.",
    },
    Thrown {
        spell: FROST_BOLT,
        words: "Zojak Quapaj",
        looks: [1503, 0x0200_03F4, 0x2000_0036, 0x3400_0006],
        object: "Frost Bolt",
        scale: Some(0.4),
        states: [0x0002_8B48, 0x0012_8374],
        hits: "numb Drudge Skulker for | points with Frost Bolt I.",
    },
    Thrown {
        spell: ACID_STREAM,
        words: "Zojak Quafeth",
        looks: [1633, 0x0200_03F6, 0x2000_0039, 0x3400_000B],
        object: "Acid Stream",
        scale: Some(0.5),
        states: [0x0002_8B48, 0x0012_8374],
        hits: "blister Drudge Skulker for | points with Acid Stream I.",
    },
    Thrown {
        spell: LIGHTNING_BOLT,
        words: "Zojak Quasith",
        looks: [1635, 0x0200_03F0, 0x2000_0038, 0x3400_0007],
        object: "Lightning Bolt",
        scale: None,
        states: [0x0002_8B48, 0x0012_8374],
        hits: "spark Drudge Skulker for | points with Lightning Bolt I.",
    },
    Thrown {
        spell: FORCE_BOLT,
        words: "Zojak Quazael",
        looks: [1667, 0x0200_03F3, 0x2000_003B, 0x3400_0009],
        object: "Force Bolt",
        scale: Some(0.4),
        states: [0x0002_8B48, 0x0012_8374],
        hits: "nick Drudge Skulker for | points with Force Bolt I.",
    },
    Thrown {
        spell: WHIRLING_BLADE,
        words: "Zojak Quati",
        looks: [1636, 0x0200_03FC, 0x2000_003C, 0x3400_0008],
        object: "Whirling Blade",
        scale: Some(0.5),
        states: [0x0002_8A48, 0x0012_8274],
        hits: "scratch Drudge Skulker for | points with Whirling Blade I.",
    },
    Thrown {
        spell: FLAME_STREAK,
        words: "Jevak Quaguz",
        looks: [7263, 0x0200_040D, 0x2000_0037, 0x3400_0005],
        object: "Flame Bolt",
        scale: None,
        states: [0x0002_8B48, 0x0012_8374],
        hits: "singe Drudge Skulker for | points with Flame Streak I.",
    },
    Thrown {
        spell: FLAME_ARC,
        words: "Zojak Quaguz",
        looks: [20974, 0x0200_040D, 0x2000_0037, 0x3400_0005],
        object: "Flame Bolt",
        scale: None,
        states: [0x0002_8F48, 0x0012_8774],
        hits: "singe Drudge Skulker for | points with Flame Arc I.",
    },
    Thrown {
        spell: NETHER_BOLT,
        words: "Zojak Ves",
        looks: [43230, 0x0200_1A28, 0x2000_00D6, 0x3400_00CC],
        object: "Nether Bolt",
        scale: Some(0.5),
        states: [0x0002_8B48, 0x0012_8374],
        hits: "scar Drudge Skulker for | points with Nether Bolt I.",
    },
    Thrown {
        spell: NETHER_STREAK,
        words: "Jevak Ves",
        looks: [43232, 0x0200_1A28, 0x2000_00D6, 0x3400_00CC],
        object: "Nether Bolt",
        scale: None,
        states: [0x0002_8B48, 0x0012_8374],
        hits: "scar Drudge Skulker for | points with Nether Streak I.",
    },
    Thrown {
        spell: NETHER_ARC,
        words: "Zojak Ves",
        looks: [43231, 0x0200_1A28, 0x2000_00D6, 0x3400_00CC],
        object: "Nether Bolt",
        scale: None,
        states: [0x0002_8F48, 0x0012_8774],
        hits: "scar Drudge Skulker for | points with Nether Arc I.",
    },
];

#[tokio::test]
async fn every_bolt_looks_like_retails_and_hurts() {
    let monster = MonsterRecord {
        health: 10_000, // So that any damage is little
        ..far_dummy()
    };
    let mut mage = Mage::ready(warlock(), std::slice::from_ref(&monster)).await;
    for thrown in THROWN {
        let begins = mage.cast(thrown.spell, monster.id).await;
        let words = Words(mage.me, thrown.words.into());
        let gesture = Gesture(mage.me, Command::MagicRecoilMissile);
        assert_eq!(begins, [words, gesture]);
        let received = mage.ari.wake().await;
        let is = |message: S2CMessage| move |it: &&Received| it.0 == message.clone() as u32;
        let (_, payload) = received
            .iter()
            .find(is(S2CMessage::ItemCreateObject))
            .unwrap();
        let object: ItemCreateObject = read(payload);
        let body = object.physics_description;
        let about = object.weenie_description;
        assert_eq!(about.name, thrown.object);
        let spell = match thrown.spell {
            // Those of nether have another one.
            NETHER_BOLT | NETHER_STREAK => 5332,
            NETHER_ARC => 5333,
            spell => spell as u16,
        };
        assert_eq!(about.spell_id, Some(SpellId(spell)));
        let looks = [
            about.weenie_class_id.0,
            body.setup_id.unwrap().0,
            body.sound_id.unwrap().0,
            body.physics_script_id.unwrap().0,
        ];
        assert_eq!(looks, thrown.looks, "{}", thrown.object);
        assert_eq!(body.scale, thrown.scale);
        // Only blades turn over: twice a second.
        let omega = body.omega.map(|it| [it.x, it.y, it.z]);
        let spin = [4.0 * std::f32::consts::PI, 0.0, 0.0];
        assert_eq!(omega, (thrown.spell == WHIRLING_BLADE).then_some(spin));
        let mut flags = 0xFB05;
        flags |= if thrown.scale.is_some() { 0x80 } else { 0 };
        flags |= if omega.is_some() { 0x10 } else { 0 };
        assert_eq!((body.flags, body.state.bits()), (flags, thrown.states[0]));

        let mut received = Vec::new();
        while !answers(&received).iter().any(|it| matches!(it, Says(..))) {
            received = mage.ari.wake().await;
        }
        let (_, payload) = received.iter().find(is(S2CMessage::ItemSetState)).unwrap();
        let burst: ItemSetState = read(payload);
        assert_eq!(burst.new_state.bits(), thrown.states[1]);
        let told = answers(&received);
        let Some(Says(MAGIC, text)) = told.iter().find(|it| matches!(it, Says(..))) else {
            panic!("{told:?}");
        };
        let hit = text.strip_prefix("Critical hit! You ");
        let hit = hit.or_else(|| text.strip_prefix("You ")).unwrap();
        let (before, after) = thrown.hits.split_once('|').unwrap();
        assert!(number(hit, before, after) > 0);
        mage.pass(6);
        mage.ari.wake().await;
        mage.ari.pushed();
    }
}

/// A bolt of flame of level II or higher.
struct HarderBolt {
    spell: u32,
    name: &'static str,
    scarab: u32,
    tapers: u32,
    mana: u32,
    /// The gesture before the spell's own, and how long it takes
    power_up: Command,
    takes: f64,
    intensity: f32,
}

/// The names, components and mana are those of the client. The times are medians of the captured
/// casts: 537 with iron, 4,024 with copper, 3,204 with silver, 3,172 with gold, 4,208 with
/// pyreal, and 166,644 with platinum or mana.
#[rustfmt::skip]
static HARDER_BOLTS: [HarderBolt; 7] = {
    const fn level(
        spell: u32,
        name: &'static str,
        [scarab, tapers, mana]: [u32; 3],
        power_up: Command,
        takes: f64,
        intensity: f32,
    ) -> HarderBolt {
        HarderBolt { spell, name, scarab, tapers, mana, power_up, takes, intensity }
    }
    [
        level(81, "Flame Bolt II", [IRON_SCARAB, 2, 10], Command::MagicPowerUp02, 0.6, 0.2),
        level(82, "Flame Bolt III", [COPPER_SCARAB, 3, 15], Command::MagicPowerUp04, 1.07, 0.4),
        level(83, "Flame Bolt IV", [SILVER_SCARAB, 3, 20], Command::MagicPowerUp06, 1.5, 0.6),
        level(84, "Flame Bolt V", [GOLD_SCARAB, 4, 25], Command::MagicPowerUp08, 1.88, 0.8),
        level(85, "Flame Bolt VI", [PYREAL_SCARAB, 4, 30], Command::MagicPowerUp10, 1.8, 1.0),
        level(2128, "Ilservian's Flame", [PLATINUM_SCARAB, 4, 35], Command::MagicPowerUp08Purple, 1.87, 1.0),
        level(4439, "Incantation of Flame Bolt", [MANA_SCARAB, 4, 40], Command::MagicPowerUp08Purple, 1.87, 1.0),
    ]
};

#[tokio::test]
async fn harder_bolts_take_another_gesture_first_and_look_stronger() {
    let monster = MonsterRecord {
        health: 100_000, // So that any damage is little
        ..far_dummy()
    };
    for level in &HARDER_BOLTS {
        let refused = [
            Error(WeenieError::YouDontHaveAllTheComponents),
            Done(WeenieError::None),
        ];
        let mage = async |tapers| {
            let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
            let items = just_enough(level.scarab, tapers);
            let mut mage = Mage::with(wizard(), lossless(store), &items).await;
            mage.send(change_mode(CombatMode::MAGIC)).await;
            mage
        };
        let told = mage(level.tapers - 1)
            .await
            .cast(level.spell, monster.id)
            .await;
        assert_eq!(told, refused, "{}", level.name);

        let mut mage = mage(level.tapers).await;
        let me = mage.me;
        let begins = [
            Words(me, "Zojak Quaguz".into()),
            Gesture(me, level.power_up.clone()),
        ];
        let told = mage.cast(level.spell, monster.id).await;
        assert_eq!(told, begins, "{}", level.name);
        let goes_on = [Gesture(me, Command::MagicRecoilMissile)];
        assert_eq!(mage.wait(level.takes).await, goes_on);
        let told = mage.wait(0.61).await;
        let Some(Flies(bolt)) = told.iter().find(|it| matches!(it, Flies(_))) else {
            panic!("{told:?}");
        };
        let bolt = *bolt;
        assert_eq!(told[0], Vital(CurVitalId::CurrentMana, 50 - level.mana));
        assert!(told.contains(&Effect(bolt, 4, level.intensity)), "{told:?}");

        let mut told = Vec::new();
        while !told.iter().any(|it| matches!(it, Says(..))) {
            told = answers(&mage.ari.wake().await);
        }
        assert!(told.contains(&Effect(bolt, 5, level.intensity)), "{told:?}");
        let with = format!(" points with {}.", level.name);
        let is_about = |it: &Answer| matches!(it, Says(MAGIC, text) if text.ends_with(&with));
        assert!(told.iter().any(is_about), "{told:?}");
    }
}

/// How fast something flies that's thrown at someone 12 m away, and how high it starts.
async fn start_of(spell: u32) -> [f32; 2] {
    let monster = far_dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(spell, monster.id).await;
    let received = mage.ari.wake().await;
    let is_object = |(opcode, _): &&Received| *opcode == S2CMessage::ItemCreateObject as u32;
    let (_, payload) = received.iter().find(is_object).unwrap();
    let body = read::<ItemCreateObject>(payload).physics_description;
    let start = body.position.unwrap().frame.origin;
    let speed = body.velocity.unwrap();
    [speed.y.hypot(speed.z), start.z - SPAWN[2]]
}

#[tokio::test]
async fn streaks_are_faster_and_arcs_start_higher() {
    let [bolt, bolt_height] = start_of(FLAME_BOLT).await;
    let [streak, streak_height] = start_of(FLAME_STREAK).await;
    assert!((streak / bolt - 3.0).abs() < 0.001, "{streak} {bolt}");
    assert_eq!(streak_height, bolt_height);
    // From the caster's full height.
    let [arc, arc_height] = start_of(FLAME_ARC).await;
    assert!((arc / bolt - 40.0 / 15.0).abs() < 0.01, "{arc} {bolt}");
    assert!((arc_height - 1.835).abs() < 0.01, "{arc_height}");
}

/// How a spell that's thrown begins and ends. It has to hit, so the target can't resist.
async fn throw(mage: &mut Mage, spell: u32, target: u32) -> (Vec<Answer>, Vec<Answer>) {
    let begins = mage.cast(spell, target).await;
    let mut told = Vec::new();
    while !told.contains(&Done(WeenieError::None)) {
        told.extend(answers(&mage.ari.wake().await));
    }
    (begins, told)
}

/// In ACE, it's within 3 to 5 seconds: `GetCastingPreCheckStatus` in `Player_Magic.cs`.
#[tokio::test]
async fn war_and_void_magic_get_in_each_others_way() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    let fizzled = Error(WeenieError::YourSpellFizzled);
    for (first, second, text) in [
        (
            FLAME_BOLT,
            NETHER_BOLT,
            "The Elemental energies permeating your blood cause this Void magic to fail.",
        ),
        (
            NETHER_BOLT,
            FLAME_BOLT,
            "The Nether energies permeating your blood cause this War magic to fail.",
        ),
    ] {
        let mut mage = Mage::ready(warlock(), std::slice::from_ref(&monster)).await;
        let (_, told) = throw(&mut mage, first, monster.id).await;
        assert!(!told.contains(&fizzled), "{told:?}");
        // The same school goes on as before.
        let (begins, told) = throw(&mut mage, first, monster.id).await;
        assert!(matches!(begins[0], Words(..)), "{begins:?}");
        assert!(!told.contains(&fizzled), "{told:?}");

        let mana = |told: &[Answer]| {
            told.iter().rev().find_map(|it| match it {
                Vital(CurVitalId::CurrentMana, mana) => Some(*mana),
                _ => None,
            })
        };
        let before = mana(&told).unwrap();
        let (begins, told) = throw(&mut mage, second, monster.id).await;
        assert_eq!(begins[0], Says(MAGIC, text.into()), "{begins:?}");
        assert!(matches!(begins[1], Words(..)), "{begins:?}");
        assert!(told.contains(&fizzled), "{told:?}");
        assert!(!told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
        // What a spell costs that fizzles
        assert_eq!(mana(&told), Some(before - 5));

        // That one didn't work, so it's still about the one before it, and 5 seconds are enough.
        mage.pass(5);
        let (begins, told) = throw(&mut mage, second, monster.id).await;
        assert!(matches!(begins[0], Words(..)), "{begins:?}");
        assert!(!told.contains(&fizzled), "{told:?}");
    }
}

/// As for other spells that fizzle, which got cheaper in the captures.
#[tokio::test]
async fn mana_conversion_helps_when_war_and_void_magic_get_in_each_others_way() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    let mut stats = warlock();
    let mana_conversion = skills::info(SkillId::ManaConversion as u32).unwrap();
    let price = mana_conversion.training_cost;
    stats.gain_experience(100_000_000);
    stats.train_skill(mana_conversion, price, 1).unwrap();
    // Enough for both chances to work
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 60_000;
    }
    let mut mage = Mage::ready(stats, std::slice::from_ref(&monster)).await;
    let mana = |told: &[Answer]| {
        told.iter().find_map(|it| match it {
            Vital(CurVitalId::CurrentMana, mana) => Some(*mana),
            _ => None,
        })
    };
    let (_, told) = throw(&mut mage, FLAME_BOLT, monster.id).await;
    let before = mana(&told).unwrap();
    let (_, told) = throw(&mut mage, NETHER_BOLT, monster.id).await;
    assert!(told.contains(&Error(WeenieError::YourSpellFizzled)));
    let spent = before - mana(&told).unwrap();
    assert!((1..5).contains(&spent), "{spent}");
}

/// As in ACE, only the last spell that worked counts, whatever its school.
#[tokio::test]
async fn another_school_in_between_lets_void_magic_work_at_once() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    let mut mage = Mage::ready(warlock(), std::slice::from_ref(&monster)).await;
    throw(&mut mage, FLAME_BOLT, monster.id).await;
    mage.cast(HEAL_SELF, mage.me).await;
    mage.ari.wake().await;
    mage.ari.wake().await;
    let (begins, told) = throw(&mut mage, NETHER_BOLT, monster.id).await;
    assert!(matches!(begins[0], Words(..)), "{begins:?}");
    assert!(told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
}

/// As in ACE, a spell doesn't count if its target is gone, or is a player whom the caster can't
/// harm.
#[tokio::test]
async fn war_magic_that_did_not_work_does_not_get_in_the_way() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    for is_gone in [true, false] {
        let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
        let mage = Mage::with(warlock(), store, &COMPONENTS).await;
        let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), false).await;
        mage.cast(FLAME_BOLT, id).await;
        if is_gone {
            bo.log_off().await;
        }
        let mut told = Vec::new();
        while !told.contains(&Done(WeenieError::None)) {
            assert!(mage.ari.conn.wakes_in().is_some(), "{told:?}");
            told.extend(answers(&mage.ari.wake().await));
        }
        assert!(!told.contains(&Error(WeenieError::YourSpellFizzled)));
        let flies = told.iter().any(|it| matches!(it, Flies(_)));
        assert_eq!(flies, !is_gone, "{told:?}");

        let (begins, told) = throw(&mut mage, NETHER_BOLT, monster.id).await;
        assert!(matches!(begins[0], Words(..)), "{begins:?}");
        assert!(told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
    }
}

/// In ACE World, none of the monsters here has a resistance to nether, so that against blunt
/// weapons doesn't count for it.
#[tokio::test]
async fn monsters_have_nothing_against_nether() {
    let monster = MonsterRecord {
        bludgeon_resistance: 0.0,
        fire_resistance: 1.0,
        health: 1_000_000,
        ..far_dummy()
    };
    let mut taken = Vec::new();
    for spell in [FLAME_BOLT, NETHER_BOLT] {
        let store = MemoryStore::new().with_spells(spells(|spell| {
            spell.loss = 0.0;
            (spell.least, spell.most) = (100, 100);
        }));
        let store = store.with_monsters(vec![monster.clone()]);
        let mut mage = Mage::with(warlock(), store, &COMPONENTS).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        taken.push(strike(&mut mage, spell, monster.id).await);
    }
    assert!(taken[0] >= 100 && taken[0] == taken[1], "{taken:?}");
}

#[tokio::test]
async fn monsters_have_a_resistance_for_each_kind_of_damage() {
    let monster = MonsterRecord {
        fire_resistance: 0.0,
        cold_resistance: 1.0,
        acid_resistance: 2.0,
        electric_resistance: 4.0,
        ..far_dummy()
    };
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let mut lost = Vec::new();
    for spell in [FLAME_BOLT, FROST_BOLT, ACID_STREAM, LIGHTNING_BOLT] {
        mage.cast(spell, monster.id).await;
        let text = loop {
            let told = answers(&mage.ari.wake().await);
            let text = told.into_iter().find_map(|it| match it {
                Says(MAGIC, text) => Some(text),
                _ => None,
            });
            if let Some(text) = text {
                break text;
            }
        };
        let mut words = text.split(' ').skip_while(|word| *word != "for");
        lost.push(words.nth(1).unwrap().parse::<u32>().unwrap());
        mage.pass(6);
        mage.ari.wake().await;
        mage.ari.pushed();
    }
    // 16 to 31, with 15 more for a critical hit, and then 5% more: 16 to 48
    assert_eq!(lost[0], 0);
    assert!((16..=48).contains(&lost[1]), "{lost:?}");
    assert!((32..=96).contains(&lost[2]) && lost[2] % 2 == 0, "{lost:?}");
    assert!(
        (64..=192).contains(&lost[3]) && lost[3] % 4 == 0,
        "{lost:?}"
    );
}

#[tokio::test]
async fn monsters_can_resist_a_shock_wave_when_it_arrives() {
    let mut monster = far_dummy();
    monster.magic_defense = 100_000;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let wave = mage.launch(monster.id).await;
    let expected = [
        Bursts(wave),
        Effect(wave, 5, 0.0),
        Sound(monster.id, Sound::ResistSpell),
        Says(MAGIC, "Drudge Skulker resists your spell".into()),
    ];
    assert_eq!(mage.wait(0.797).await, expected);
}

#[tokio::test]
async fn a_shock_wave_can_kill_only_once() {
    let mut monster = far_dummy();
    // The second one flies longer than the first takes to arrive.
    monster.y = SPAWN[1] + 27.0;
    monster.health = 3;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    let first = mage.launch(monster.id).await;
    mage.wait(1.02).await; // Done
    let begins = mage.cast(SHOCK_WAVE, monster.id).await;
    assert!(matches!(begins[..], [Words(..), Gesture(..)]), "{begins:?}");
    let launched = mage.ari.wake().await;
    let launched = answers(&launched);
    let Some(second) = launched.iter().find_map(|it| match it {
        Flies(id) => Some(*id),
        _ => None,
    }) else {
        panic!("{launched:?}");
    };
    let told = answers(&mage.ari.wake().await);
    assert_eq!(told[0], Bursts(first));
    assert!(told.contains(&Dies(monster.id)), "{told:?}");
    assert!(told.iter().any(|it| matches!(it, Kills(_))), "{told:?}");
    assert!(!told.iter().any(|it| matches!(it, Says(..))), "{told:?}");
    let mut told = Vec::new();
    while !told.contains(&Bursts(second)) {
        told = answers(&mage.ari.wake().await);
    }
    assert_eq!(told, [Bursts(second), Effect(second, 5, 0.0)]);
}

/// The registry of enchantments that a client gets when it enters the world.
fn registry(received: &[Received]) -> Option<EnchantmentRegistry> {
    let is_it =
        |payload: &[u8]| payload[8..12] == (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
    let mut events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let (_, payload) = events.find(|(_, payload)| is_it(payload)).unwrap();
    let description: LoginPlayerDescription = read(&payload[12..]);
    description.qualities.enchantments
}

impl Mage {
    /// Cast Invulnerability Self I. Returns what the player hears about it.
    async fn protect(&mut self) -> Vec<Answer> {
        let words = Words(self.me, "Malar Ozael".into());
        let begins = [words, Gesture(self.me, Command::MagicSelfHead)];
        assert_eq!(self.cast(INVULNERABILITY, self.me).await, begins);
        let told = self.wait(0.45).await;
        assert_eq!(self.wait(1.08).await, [Done(WeenieError::None)]);
        told
    }
}

impl Mage {
    /// Play for this long. Clients send something every few seconds.
    async fn play_for(&mut self, seconds: u64) -> Vec<Answer> {
        const STEP: u64 = 50;
        let mut told = Vec::new();
        for _ in 0..seconds / STEP {
            self.test.server.wait(STEP);
            told.extend(self.send(loaded()).await);
            if self.ari.conn.wakes_in().is_some_and(|time| time.is_zero()) {
                told.extend(answers(&self.ari.woken().await));
            }
        }
        told
    }
}

const PROTECTED: &str = "You cast Invulnerability Self I on yourself";

#[tokio::test]
async fn invulnerability_self_lasts_for_half_an_hour() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let mut bo = mage.watcher().await;
    let me = mage.me;
    let lands = |mana, text: String| {
        [
            Vital(CurVitalId::CurrentMana, mana),
            Enchanted(INVULNERABILITY, 1800.0, 0.0),
            Says(MAGIC, text),
            Effect(me, 0x16, 0.0),
            Stands(me, StanceMode::Magic),
        ]
    };
    assert_eq!(mage.protect().await, lands(35, PROTECTED.into()));
    let seen = answers(&bo.pushed());
    assert!(seen.contains(&Effect(me, 0x16, 0.0)), "{seen:?}");
    assert!(!seen.iter().any(|it| matches!(it, Enchanted(..))));

    // The same spell begins again.
    let refreshed = format!("{PROTECTED}, refreshing Invulnerability Self I");
    assert_eq!(mage.protect().await, lands(20, refreshed));
    let left = mage.ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((1797.0..=1800.0).contains(&left), "{left}");
    assert_eq!(mage.play_for(1750).await, []);
    let ends = [
        RecastExpired(INVULNERABILITY, 2),
        Sound(me, Sound::SpellExpire),
    ];
    assert_eq!(mage.play_for(50).await, ends);
    assert_eq!(mage.ari.conn.wakes_in(), None);

    let stats = mage.test.store.inner.get_stats(me).await.unwrap().unwrap();
    assert_eq!(stats.enchantments, Default::default());
}

#[tokio::test]
async fn spells_raise_attributes_and_what_depends_on_them() {
    // Focus and Self are the last two.
    for (spell, attribute, name, words, script) in [
        (FOCUS, 4, "Focus Self I", "Malar Caril", 0x10),
        (WILLPOWER, 5, "Willpower Self I", "Malar Casith", 0x0E),
    ] {
        let mut mage = Mage::ready(wizard(), &[]).await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, Command::MagicSelfHead)];
        assert_eq!(mage.cast(spell, me).await, begins);
        let expected = [
            Vital(CurVitalId::CurrentMana, 35),
            Enchanted(spell, 1800.0, 0.0),
            Says(MAGIC, format!("You cast {name} on yourself")),
            Effect(me, script, 0.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(0.45).await, expected);

        let stats = mage.test.store.inner.get_stats(me).await.unwrap().unwrap();
        let before = wizard();
        // The client adds the spell itself.
        assert_eq!(stats.attributes, before.attributes);
        let more_mana = if attribute == 5 { 10 } else { 0 };
        assert_eq!(stats.max_vital(2), before.max_vital(2) + more_mana);
        // Magic takes a quarter of both.
        let life = skills::info(SkillId::LifeMagic as u32).unwrap();
        let [now, then] = [&stats, &before].map(|it| it.skill_level(life).unwrap());
        assert!((2..=3).contains(&(now - then)), "{then} {now}");
    }
}

#[tokio::test]
async fn spells_protect_and_heal_the_caster_for_half_an_hour() {
    let pray = Command::MagicPray;
    let heart = Command::MagicSelfHeart;
    for (spell, name, words, gesture, script, mana, [lands, recovers]) in [
        (
            ARMOR,
            "Armor Self I",
            "Helkas Quasith",
            pray.clone(),
            0x37,
            35,
            [0.37, 1.47],
        ),
        (
            FIRE_PROTECTION,
            "Fire Protection Self I",
            "Helkas Quatak",
            pray,
            0x2B,
            35,
            [0.37, 1.47],
        ),
        (
            REGENERATION,
            "Regeneration Self I",
            "Boquar Zhapaj",
            heart,
            0x25,
            30,
            [0.37, 1.21],
        ),
    ] {
        let mut mage = Mage::ready(wizard(), &[]).await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, gesture)];
        assert_eq!(mage.cast(spell, me).await, begins);
        let expected = [
            Vital(CurVitalId::CurrentMana, mana),
            Enchanted(spell, 1800.0, 0.0),
            Says(MAGIC, format!("You cast {name} on yourself")),
            Effect(me, script, 0.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(lands).await, expected);
        assert_eq!(mage.wait(recovers).await, [Done(WeenieError::None)]);
    }
}

/// A spell of level II or higher that raises Focus.
struct HarderFocus {
    spell: u32,
    name: &'static str,
    scarab: u32,
    tapers: u32,
    mana: u32,
    power: u32,
    lasts: f64,
    points: f32,
    /// How strong the effect looks
    intensity: f32,
}

/// The numbers are those of the client's spells and components. Those of the last five columns
/// were the same in the captured enchantments and effects.
#[rustfmt::skip]
static HARDER_FOCUS: [HarderFocus; 7] = {
    const fn level(
        spell: u32,
        name: &'static str,
        [scarab, tapers, mana]: [u32; 3],
        power: u32,
        lasts: f64,
        [points, intensity]: [f32; 2],
    ) -> HarderFocus {
        HarderFocus { spell, name, scarab, tapers, mana, power, lasts, points, intensity }
    }
    [
        level(1422, "Focus Self II", [IRON_SCARAB, 2, 30], 50, 1800.0, [15.0, 0.2]),
        level(1423, "Focus Self III", [COPPER_SCARAB, 3, 40], 100, 1800.0, [20.0, 0.4]),
        level(1424, "Focus Self IV", [SILVER_SCARAB, 3, 50], 150, 1800.0, [25.0, 0.6]),
        level(1425, "Focus Self V", [GOLD_SCARAB, 4, 60], 200, 1800.0, [30.0, 0.8]),
        level(1426, "Focus Self VI", [PYREAL_SCARAB, 4, 70], 250, 2700.0, [35.0, 1.0]),
        level(2067, "Inner Calm", [PLATINUM_SCARAB, 4, 70], 300, 3600.0, [40.0, 1.0]),
        level(4305, "Incantation of Focus Self", [MANA_SCARAB, 4, 80], 400, 5400.0, [45.0, 1.0]),
    ]
};

fn harder_focus(spell: u32) -> Option<&'static HarderFocus> {
    HARDER_FOCUS.iter().find(|it| it.spell == spell)
}

/// What this mage has for magic: every focus, and just enough for one spell.
fn just_enough(scarab: u32, tapers: u32) -> Vec<(u32, u32)> {
    let foci = [
        FOCI_OF_ENCHANTMENT,
        FOCI_OF_ARTIFICE,
        FOCI_OF_VERDANCY,
        FOCI_OF_STRIFE,
    ];
    let foci = foci.map(|class| (class, 1));
    [&foci[..], &[(scarab, 1), (PRISMATIC_TAPER, tapers)]].concat()
}

/// They have no gesture for their scarab, unlike the bolts: in the captures, 18,139 spells of
/// level VIII with this gesture came without another, and 24 with one.
#[tokio::test]
async fn harder_spells_raise_focus_more_and_as_quickly() {
    for level in &HARDER_FOCUS {
        let items = just_enough(level.scarab, level.tapers);
        let stats = with_vitals([50, 50, 500]);
        let mut mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let me = mage.me;
        let words = Words(me, "Malar Caril".into());
        let begins = [words, Gesture(me, Command::MagicSelfHead)];
        assert_eq!(mage.cast(level.spell, me).await, begins, "{}", level.name);
        let expected = [
            Vital(CurVitalId::CurrentMana, 500 - level.mana),
            Enchanted(level.spell, level.lasts, 0.0),
            Says(MAGIC, format!("You cast {} on yourself", level.name)),
            Effect(me, 0x10, level.intensity),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(0.45).await, expected);
        assert_eq!(mage.wait(1.08).await, [Done(WeenieError::None)]);
    }
}

/// Others see the same effect as the caster.
#[tokio::test]
async fn others_see_how_strong_a_spell_is() {
    let level = &HARDER_FOCUS[1];
    let items = just_enough(level.scarab, level.tapers);
    let mut mage = Mage::with(wizard(), lossless(MemoryStore::new()), &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let me = mage.me;
    let mut bo = mage.watcher().await;
    mage.cast(level.spell, me).await;
    bo.pushed();
    mage.wait(0.45).await;
    let seen = answers(&bo.pushed());
    assert!(seen.contains(&Effect(me, 0x10, 0.4)), "{seen:?}");
}

/// The client gets those that multiply something in a list of their own.
#[tokio::test]
async fn both_kinds_of_enchantments_are_kept_across_logins() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    for spell in [ARMOR, FIRE_PROTECTION] {
        mage.cast(spell, mage.me).await;
        mage.ari.wake().await;
        mage.ari.wake().await;
    }
    mage.ari.log_off().await;
    let entered = mage.ari.enter(mage.me).await;
    let registry = registry(&entered).unwrap();
    // asheron-rs has other names for them: see `connection::enchantments`.
    let both = EnchantmentRegistryFlags::LIFE_SPELLS | EnchantmentRegistryFlags::CREATURE_SPELLS;
    assert_eq!(registry.flags, both);
    let ids = |list: Option<PackableList<Enchantment>>| -> Vec<u32> {
        let list = list.unwrap().list;
        list.iter().for_each(|it| drop(enchanted(it)));
        list.iter().map(|it| it.id.id.0.into()).collect()
    };
    assert_eq!(ids(registry.life_spells), [FIRE_PROTECTION]);
    assert_eq!(ids(registry.creature_spells), [ARMOR]);
}

/// What the client shows in its chat.
fn texts(received: &[Received]) -> Vec<String> {
    let is_text = |opcode| opcode == S2CMessage::CommunicationTextboxString as u32;
    let texts = received.iter().filter(|(opcode, _)| is_text(*opcode));
    let texts = texts.map(|(_, payload)| read::<CommunicationTextboxString>(payload).text);
    texts.collect()
}

/// The texts are those of the captures: 58,255 about a better helpful spell, 11,709 about a worse
/// one, and 158,540 about the same. The latter also came if a stronger one worked, 417 of 418
/// times when players cast one on themselves again.
#[tokio::test]
async fn casters_read_which_spell_of_a_category_works() {
    const INNER_CALM: u32 = 2067;
    let cheap = |spell: &mut SpellRecord| (spell.loss, spell.mana) = (0.0, 5);
    let store = MemoryStore::new().with_spells(spells(cheap));
    let items = [&COMPONENTS[..], &[(PLATINUM_SCARAB, 1)]].concat();
    let mut mage = Mage::with(wizard(), store, &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let me = mage.me;
    let focus = "You cast Focus Self I on yourself";
    let calm = "You cast Inner Calm on yourself";
    for (spell, text) in [
        (FOCUS, focus.to_string()),
        (FOCUS, format!("{focus}, refreshing Focus Self I")),
        (INNER_CALM, format!("{calm}, surpassing Focus Self I")),
        (FOCUS, format!("{focus}, refreshing Focus Self I")),
        (INNER_CALM, format!("{calm}, refreshing Inner Calm")),
    ] {
        mage.cast(spell, me).await;
        assert_eq!(texts(&mage.ari.wake().await), [text]);
        mage.ari.wake().await;
    }
    let stats = mage.test.store.inner.get_stats(me).await.unwrap().unwrap();
    let life = skills::info(SkillId::LifeMagic as u32).unwrap();
    let [now, then] = [&stats, &wizard()].map(|it| it.skill_level(life).unwrap());
    assert_eq!(now - then, 10, "a quarter of 40");
}

/// The helm has Focus Self II and Willpower Self II.
#[tokio::test]
async fn casters_read_how_their_spells_get_along_with_those_of_items() {
    let store = MemoryStore::new().with_spells(spells(|spell| spell.loss = 0.0));
    let items = [&COMPONENTS[..], &[(HELM, 1)]].concat();
    let mut mage = Mage::with(wizard(), store, &items).await;
    let me = mage.me;
    let owned = mage.test.store.inner.list_items(me).await.unwrap();
    let helm = owned.iter().find(|item| item.class == HELM).unwrap().id;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.cast(FOCUS, me).await;
    mage.ari.wake().await;
    mage.ari.wake().await;

    let received = mage.ari.send(wear(helm, EquipMask::HEAD)).await;
    let expected = [
        "Pathwarden Helm cast Focus Self II on you, surpassing Focus Self I",
        "Pathwarden Helm cast Willpower Self II on you",
    ];
    assert_eq!(texts(&received), expected);

    // The caster's own spell begins again, but only the item's works.
    let surpassed = "but it is surpassed by";
    for (spell, text) in [
        (
            FOCUS,
            "You cast Focus Self I on yourself, refreshing Focus Self I".to_string(),
        ),
        (
            WILLPOWER,
            format!("You cast Willpower Self I on yourself, {surpassed} Willpower Self II"),
        ),
    ] {
        mage.cast(spell, me).await;
        assert_eq!(texts(&mage.ari.wake().await), [text]);
        mage.ari.wake().await;
    }
}

/// Brogord's Axe
const AXE: u32 = 5027;
/// Training Shortbow
const BOW: u32 = 12741;

impl Mage {
    /// Hit the monster until a hit is critical. Returns the damage of the others, and
    /// that of the critical one.
    async fn strike(&mut self, target: u32) -> (Vec<u32>, u32) {
        self.ari.send(change_mode(CombatMode::MELEE)).await;
        let how = [target, AttackHeight::Medium as u32, 0.9_f32.to_bits()];
        let attack = action(GameAction::CombatTargetedMeleeAttack, &how);
        let mut received = self.ari.send(attack).await;
        let mut others = Vec::new();
        for _ in 0..1500 {
            let hits = events(
                &received,
                GameEvent::CombatHandleAttackerNotificationEvent as u32,
            );
            for hit in hits {
                let hit: CombatHandleAttackerNotificationEvent = read(&hit);
                if hit.critical {
                    return (others, hit.damage);
                }
                others.push(hit.damage);
            }
            self.test.server.wait(1);
            self.test.server.world.expire(self.test.server.now());
            received = self.ari.pushed();
        }
        panic!("nothing was critical");
    }
}

#[tokio::test]
async fn aura_of_blood_drinker_makes_weapons_hurt_more() {
    let monster = MonsterRecord {
        health: 1_000_000,
        melee_defense: 0,
        ..dummy()
    };
    // Enough stamina for all swings, as those of someone without any are weaker
    let mut stats = wizard();
    stats.attributes[1].innate = 100_000;
    stats.vitals[1].current = 100_000;
    let mut mage = Mage::ready(stats, std::slice::from_ref(&monster)).await;
    let axe = mage.test.give(AXE, 1).await;
    let me = mage.me;
    let words = Words(me, "Malar Aeril".into());
    let begins = [words, Gesture(me, Command::MagicSelfHead)];
    assert_eq!(mage.cast(BLOOD_DRINKER, me).await, begins);
    let lands = [
        Vital(CurVitalId::CurrentMana, 40),
        Enchanted(BLOOD_DRINKER, 1800.0, 0.0),
        Says(
            MAGIC,
            "You cast Aura of Blood Drinker Self I on yourself".into(),
        ),
        Effect(me, 0x39, 0.0),
        Stands(me, StanceMode::Magic),
    ];
    assert_eq!(mage.wait(0.45).await, lands);
    assert_eq!(mage.wait(1.08).await, [Done(WeenieError::None)]);

    // As in ACE, it does nothing for bare hands: 0.625 to 2.5, or 5 for a critical hit. The
    // power bar makes it 1.4 times as much. The drudge's armor of 5 or 7, times 1.1, and its
    // resistance of 0.66 take some.
    let (wand, bag) = (mage.wand, mage.me);
    mage.ari.send(put(wand, bag, 0)).await;
    mage.ari.wake().await;
    let (hits, critical) = mage.strike(monster.id).await;
    assert!(hits.iter().all(|it| (1..=3).contains(it)), "{hits:?}");
    assert_eq!(critical, 5);

    // 7.5 to 15 instead of 6.5 to 13, and 30 instead of 26, and 5% more, which bare hands
    // don't have. Here, the armor is multiplied by 0.9, and the resistance is 0.86.
    mage.ari.send(wear(axe, HAND)).await;
    mage.ari.wake().await;
    let (hits, critical) = mage.strike(monster.id).await;
    assert!(hits.iter().all(|it| (9..=18).contains(it)), "{hits:?}");
    assert!((35..=36).contains(&critical), "{critical}");
}

/// What they change is from the captured enchantments, but from ACE World for Spirit Drinker, and
/// the rest from the client. The effects were the same in the captures: in 42 casts of the first
/// three, and for higher levels of the last two.
#[tokio::test]
async fn auras_change_weapons_and_wands() {
    for (spell, name, words, script) in [
        (HEART_SEEKER, "Heart Seeker", "Malar Aereth", 0x3B),
        (DEFENDER, "Defender", "Malar Aeguz", 0x3D),
        (SWIFT_KILLER, "Swift Killer", "Malar Aetak", 0x3F),
        (HERMETIC_LINK, "Hermetic Link", "Equin Aevik", 0x43),
        (SPIRIT_DRINKER, "Spirit Drinker", "Malar Aeril", 0x39),
    ] {
        let mut mage = Mage::ready(wizard(), &[]).await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, Command::MagicSelfHead)];
        assert_eq!(mage.cast(spell, me).await, begins, "{name}");
        let lands = [
            Vital(CurVitalId::CurrentMana, 40),
            Enchanted(spell, 1800.0, 0.0),
            Says(MAGIC, format!("You cast Aura of {name} Self I on yourself")),
            Effect(me, script, 0.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(0.45).await, lands, "{name}");
        assert_eq!(mage.wait(1.08).await, [Done(WeenieError::None)]);
    }
}

/// Aura of Blood Drinker Self at level II or higher.
struct HarderAura {
    spell: u32,
    level: &'static str,
    scarab: u32,
    tapers: u32,
    mana: u32,
    power: u32,
    points: f32,
    /// The gesture for the scarab, and how long that takes
    power_up: Command,
    takes: f64,
    intensity: f32,
}

/// The numbers are the client's. What it adds and how strong it looks were the same in the
/// captures, where these three were cast 3, 12 and 10 times.
#[rustfmt::skip]
static HARDER_BLOOD_DRINKER: [HarderAura; 3] = [
    HarderAura {
        spell: 1612, level: "II", scarab: IRON_SCARAB, tapers: 2, mana: 20, power: 50, points: 4.0,
        power_up: Command::MagicPowerUp02, takes: 0.6, intensity: 0.2,
    },
    HarderAura {
        spell: 1613, level: "III", scarab: COPPER_SCARAB, tapers: 3, mana: 30, power: 100, points: 8.0,
        power_up: Command::MagicPowerUp04, takes: 1.07, intensity: 0.4,
    },
    HarderAura {
        spell: 1614, level: "IV", scarab: SILVER_SCARAB, tapers: 3, mana: 40, power: 150, points: 12.0,
        power_up: Command::MagicPowerUp06, takes: 1.5, intensity: 0.6,
    },
];

fn harder_blood_drinker(spell: u32) -> Option<&'static HarderAura> {
    HARDER_BLOOD_DRINKER.iter().find(|it| it.spell == spell)
}

/// Unlike Focus Self, they have a gesture for their scarab: the client's table doesn't have the
/// flag 0x4000 for them, and 24 of these 25 casts showed it.
#[tokio::test]
async fn harder_auras_make_weapons_hurt_more() {
    for aura in &HARDER_BLOOD_DRINKER {
        let items = just_enough(aura.scarab, aura.tapers);
        let mut mage = Mage::with(wizard(), lossless(MemoryStore::new()), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let axe = mage.test.give(AXE, 1).await;
        let (me, level) = (mage.me, aura.level);
        let begins = [
            Words(me, "Malar Aeril".into()),
            Gesture(me, aura.power_up.clone()),
        ];
        assert_eq!(mage.cast(aura.spell, me).await, begins, "{level}");
        let goes_on = [Gesture(me, Command::MagicSelfHead)];
        assert_eq!(mage.wait(aura.takes).await, goes_on, "{level}");
        let text = format!("You cast Aura of Blood Drinker Self {level} on yourself");
        let lands = [
            Vital(CurVitalId::CurrentMana, 50 - aura.mana),
            Enchanted(aura.spell, 1800.0, 0.0),
            Says(MAGIC, text),
            Effect(me, 0x39, aura.intensity),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(0.45).await, lands, "{level}");
        mage.wait(1.08).await;

        for change in [put(mage.wand, me, 0), wear(axe, HAND)] {
            mage.ari.send(change).await;
            mage.ari.wake().await;
        }
        let info = appraise(&mut mage.ari, axe).await;
        let damage = info.weapon_profile.unwrap().damage;
        assert_eq!(damage, 13 + aura.points as u32, "{level}");
    }
}

/// In the captures, what someone with these spells held showed all four changes, and that they
/// were better. That was also so for bows, which ACE leaves out for Heart Seeker, and for the
/// Melee Defense of wands.
#[tokio::test]
async fn examining_a_weapon_shows_what_all_auras_of_its_holder_change() {
    let all = WeaponHighlightMask::ATTACK_SKILL
        | WeaponHighlightMask::MELEE_DEFENSE
        | WeaponHighlightMask::SPEED
        | WeaponHighlightMask::DAMAGE;
    let is_near = |value: f64, expected: f64| (value - expected).abs() < 1e-6;
    let defense = |info: &ItemSetAppraiseInfo| {
        info.float_properties.as_ref().unwrap().table[&PropertyFloat::WeaponDefense]
    };
    let cheap = |spell: &mut SpellRecord| (spell.loss, spell.mana) = (0.0, 1);
    let store = MemoryStore::new().with_spells(spells(cheap));
    let mut mage = Mage::with(wizard(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let axe = mage.test.give(AXE, 1).await;
    let bow = mage.test.give(BOW, 1).await;
    let bo_id = mage.test.server.add("bob", "Bo").await;
    let mut bo = mage.test.server.enter("bob", bo_id).await;
    let me = mage.me;
    let mut plain = Vec::new();
    for weapon in [axe, bow] {
        let info = appraise(&mut mage.ari, weapon).await;
        assert_eq!(info.weapon_highlight, None, "in the pack");
        plain.push((defense(&info), info.weapon_profile.unwrap()));
    }
    for spell in [BLOOD_DRINKER, HEART_SEEKER, DEFENDER, SWIFT_KILLER] {
        mage.cast(spell, me).await;
        mage.wait(0.45).await;
        mage.wait(1.08).await;
    }

    let wand = mage.wand;
    let info = appraise(&mut mage.ari, wand).await;
    let only = Some(WeaponHighlightMask::MELEE_DEFENSE);
    assert!(is_near(defense(&info), 1.03));
    assert!(info.weapon_profile.is_none());
    assert_eq!((info.weapon_highlight, info.weapon_color), (only, only));

    let mut held = wand;
    for ((weapon, slot), (defended, before)) in [(axe, HAND), (bow, EquipMask::MISSILE_WEAPON)]
        .into_iter()
        .zip(plain)
    {
        for change in [put(held, me, 0), wear(weapon, slot)] {
            mage.ari.send(change).await;
            mage.ari.wake().await;
        }
        held = weapon;
        mage.ari.pushed();
        bo.pushed();
        for player in [&mut mage.ari, &mut bo] {
            let info = appraise(player, weapon).await;
            assert_eq!(
                (info.weapon_highlight, info.weapon_color),
                (Some(all), Some(all))
            );
            assert!(is_near(defense(&info), defended + 0.03));
            let after = info.weapon_profile.unwrap();
            assert!(is_near(after.offsense, before.offsense + 0.03));
            assert_eq!(after.damage, before.damage + 2);
            assert_eq!(after.speed, before.speed - 10);
        }
    }
}

/// In the captures, that was also so for wands that add nothing to war spells, which ACE leaves
/// out. A wand that adds nothing to Mana Conversion showed no change of that.
#[tokio::test]
async fn examining_a_wand_shows_what_the_auras_of_its_holder_change() {
    let cheap = |spell: &mut SpellRecord| (spell.loss, spell.mana) = (0.0, 1);
    let store = MemoryStore::new().with_spells(spells(cheap));
    let mut mage = Mage::with(wizard(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let bo_id = mage.test.server.add("bob", "Bo").await;
    let mut bo = mage.test.server.enter("bob", bo_id).await;
    let me = mage.me;
    for spell in [HERMETIC_LINK, SPIRIT_DRINKER] {
        mage.cast(spell, me).await;
        mage.wait(0.45).await;
        mage.wait(1.08).await;
    }
    let orb = mage.test.give(ORB, 1).await;
    let searing = mage.test.give(SEARING_ORB, 1).await;
    let conversion = ResistHighlightMask::MANA_CONVERSION_MOD;
    let damage = ResistHighlightMask::ELEMENTAL_DAMAGE_MOD;
    let [none, of_acid] = [None, Some(1.02)];

    let mut held = mage.wand;
    for (wand, before, after, changed) in [
        (held, (0.0, none), (0.0, 1.01), damage),
        (orb, (0.05, none), (0.055, 1.01), conversion | damage),
        (searing, (0.0, of_acid), (0.0, 1.03), damage),
    ] {
        let seen = |info: &ItemSetAppraiseInfo| {
            let floats = &info.float_properties.as_ref().unwrap().table;
            let factor = floats.get(&PropertyFloat::ElementalDamageMod);
            (floats[&PropertyFloat::ManaConversionMod], factor.copied())
        };
        let is_near = |value: f64, expected: f64| (value - expected).abs() < 1e-6;
        if wand != held {
            let info = appraise(&mut mage.ari, wand).await;
            let (bonus, factor) = seen(&info);
            assert!(is_near(bonus, before.0), "{bonus}");
            assert_eq!(factor.is_some(), before.1.is_some());
            assert!(is_near(factor.unwrap_or(0.0), before.1.unwrap_or(0.0)));
            assert_eq!(info.resist_highlight, None, "in the pack");
            for change in [put(held, me, 0), wear(wand, EquipMask::WAND)] {
                mage.ari.send(change).await;
                mage.ari.wake().await;
            }
            held = wand;
        }
        mage.ari.pushed();
        bo.pushed();
        for player in [&mut mage.ari, &mut bo] {
            let info = appraise(player, wand).await;
            let (bonus, factor) = seen(&info);
            assert!(is_near(bonus, after.0), "{bonus}");
            assert!(is_near(factor.unwrap(), after.1), "{factor:?}");
            let marks = (info.resist_highlight, info.resist_color);
            assert_eq!(marks, (Some(changed), Some(changed)));
            assert_eq!(info.flags & 0xC00, 0x400);
        }
    }
}

/// In the captures, an axe that someone with such spells held had their damage, and showed
/// that they changed it and that it was better.
#[tokio::test]
async fn examining_a_weapon_shows_the_damage_with_the_spells_of_whoever_holds_it() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let axe = mage.test.give(AXE, 1).await;
    let bo_id = mage.test.server.add("bob", "Bo").await;
    let mut bo = mage.test.server.enter("bob", bo_id).await;
    mage.cast(BLOOD_DRINKER, mage.me).await;
    mage.wait(0.45).await;
    mage.wait(1.08).await;
    let better = Some(WeaponHighlightMask::DAMAGE);

    let info = appraise(&mut mage.ari, axe).await;
    assert_eq!(info.flags, 0x2D);
    assert_eq!(info.weapon_profile.unwrap().damage, 13, "in the pack");
    assert_eq!(info.weapon_highlight, None);

    let (wand, bag) = (mage.wand, mage.me);
    for change in [put(wand, bag, 0), wear(axe, HAND)] {
        mage.ari.send(change).await;
        mage.ari.wake().await;
    }
    mage.ari.pushed();
    bo.pushed();
    for player in [&mut mage.ari, &mut bo] {
        let info = appraise(player, axe).await;
        assert_eq!(info.flags, 0x82D);
        assert_eq!(info.weapon_profile.unwrap().damage, 15);
        assert_eq!(info.weapon_highlight, better);
        assert_eq!(info.weapon_color, better);
    }
}

/// They don't run out while the character isn't in the world.
#[tokio::test]
async fn enchantments_are_kept_across_logins() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    mage.protect().await;
    mage.play_for(100).await;
    mage.ari.log_off().await;
    mage.test.server.wait(5000);
    let entered = mage.ari.enter(mage.me).await;
    let registry = registry(&entered).unwrap();
    assert_eq!(registry.flags, EnchantmentRegistryFlags::CREATURE_SPELLS);
    let spells = registry.creature_spells.unwrap().list;
    let [Enchanted(INVULNERABILITY, 1800.0, begun)] =
        spells.iter().map(enchanted).collect::<Vec<_>>()[..]
    else {
        panic!("{spells:?}");
    };
    assert!((99.0..=110.0).contains(&begun), "{begun}");
    let left = mage.ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((left - (1800.0 - begun)).abs() < 2.0, "{left}");
    let told = mage.play_for(1750).await;
    assert!(told.contains(&Expired(INVULNERABILITY)), "{told:?}");

    mage.ari.log_off().await;
    let entered = mage.ari.enter(mage.me).await;
    assert_eq!(self::registry(&entered), None);
}

/// Nothing but what the character lost by dying.
fn vitae(stats: &CharacterStats) -> Enchantments {
    assert!(stats.enchantments.vitae() > 0);
    let mut vitae = Enchantments::default();
    vitae.set_vitae(stats.enchantments.vitae());
    vitae
}

#[tokio::test]
async fn dying_ends_enchantments() {
    let monster = killer();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.protect().await;
    mage.cast(HARM_OTHER, monster.id).await;
    let told = mage.pass(10);
    assert!(told.contains(&Dies(mage.me)), "{told:?}");
    let told = answers(&mage.ari.woken().await);
    assert_eq!(told.iter().filter(|it| **it == Purged).count(), 1);
    let stats = mage.test.store.inner.get_stats(mage.me).await;
    let stats = stats.unwrap().unwrap();
    assert_eq!(stats.enchantments, vitae(&stats));
    mage.pass(10);
    let told = answers(&mage.ari.woken().await);
    assert!(!told.contains(&Purged), "there's nothing left");
}

/// Whoever logs off right after dying doesn't keep them either.
#[tokio::test]
async fn logging_off_while_dead_ends_enchantments() {
    let monster = killer();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.protect().await;
    mage.cast(HARM_OTHER, monster.id).await;
    let told = mage.pass(10);
    assert!(told.contains(&Dies(mage.me)), "{told:?}");
    let told = answers(&mage.ari.log_off().await);
    assert!(!told.contains(&Purged), "it isn't back yet: {told:?}");
    let stats = mage.test.store.inner.get_stats(mage.me).await;
    let stats = stats.unwrap().unwrap();
    assert_eq!(stats.enchantments, vitae(&stats));
    let entered = mage.ari.enter(mage.me).await;
    let registry = registry(&entered).unwrap();
    assert_eq!(registry.flags, EnchantmentRegistryFlags::VITAE);
}

#[tokio::test]
async fn nothing_lasts_if_it_cannot_be_stored() {
    let mut mage = Mage::ready(wizard(), &[]).await;
    let mut bo = mage.watcher().await;
    mage.cast(INVULNERABILITY, mage.me).await;
    mage.test.store.failing.store(true, Ordering::Relaxed);
    let told = mage.wait(0.45).await;
    assert!(told.contains(&Error(WeenieError::ActionCancelled)));
    assert!(!told.iter().any(|it| matches!(it, Enchanted(..) | Says(..))));
    let seen = answers(&bo.pushed());
    assert!(!seen.contains(&Effect(mage.me, 0x16, 0.0)), "{seen:?}");
    assert_eq!(mage.wait(1.08).await, [Done(WeenieError::None)]);
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

#[tokio::test]
async fn spells_weaken_a_monster() {
    let clap = Command::MagicClap;
    for (spell, name, words, gesture, script, [lands, recovers]) in [
        (
            IMPERIL,
            "Imperil Other I",
            "Cruath Quasith",
            clap.clone(),
            0x38,
            [0.94, 0.61],
        ),
        (
            FIRE_VULNERABILITY,
            "Fire Vulnerability Other I",
            "Cruath Quatak",
            clap,
            0x2C,
            [0.94, 0.61],
        ),
        (
            FESTER,
            "Fester Other I",
            "Yanoi Zhapaj",
            Command::MagicHarm,
            0x26,
            [0.49, 1.25],
        ),
        (
            MAGIC_YIELD,
            "Magic Yield Other I",
            "Equin Opaj",
            Command::MagicPenalty,
            0x17,
            [0.56, 0.69],
        ),
        (
            WEAKNESS,
            "Weakness Other I",
            "Equin Cazael",
            Command::MagicPenalty,
            0x07,
            [0.56, 0.69],
        ),
    ] {
        let monster = dummy();
        let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, gesture)];
        let text = format!("You cast {name} on Drudge Skulker");
        let again = format!("{text}, refreshing {name}");
        for (mana, text) in [(40, text), (30, again)] {
            assert_eq!(mage.cast(spell, monster.id).await, begins);
            let expected = [
                Vital(CurVitalId::CurrentMana, mana),
                Says(MAGIC, text),
                Stands(me, StanceMode::Magic),
                Effect(monster.id, script, 0.0),
            ];
            assert_eq!(mage.wait(lands).await, expected);
            assert_eq!(mage.wait(recovers).await, [Done(WeenieError::None)]);
        }
        let refused = mage.cast(spell, me).await;
        let text = format!("{name} cannot be cast on Ari.");
        assert_eq!(refused, [Status(text), Done(WeenieError::None)]);
    }
}

/// Imperil Other at level II or higher.
struct HarderImperil {
    spell: u32,
    name: &'static str,
    scarab: u32,
    tapers: u32,
    mana: u32,
    /// The gesture before the spell's own, and how long it takes
    power_up: Command,
    takes: f64,
    intensity: f32,
    power: u32,
    lasts: f64,
    points: f32,
}

/// The numbers are those of the client's spells and components, and the times are as for
/// `HARDER_BOLTS`. How strong the effect looks on the target is captured for levels V to VIII: 68,
/// 80, 2,286 and 877 times.
#[rustfmt::skip]
static HARDER_IMPERIL: [HarderImperil; 7] = {
    const fn level(
        spell: u32,
        name: &'static str,
        [scarab, tapers, mana]: [u32; 3],
        power_up: Command,
        [takes, lasts]: [f64; 2],
        power: u32,
        [points, intensity]: [f32; 2],
    ) -> HarderImperil {
        HarderImperil { spell, name, scarab, tapers, mana, power_up, takes, intensity, power, lasts, points }
    }
    [
        level(1323, "Imperil Other II", [IRON_SCARAB, 2, 20], Command::MagicPowerUp02, [0.6, 90.0], 75, [-50.0, 0.2]),
        level(1324, "Imperil Other III", [COPPER_SCARAB, 3, 30], Command::MagicPowerUp04, [1.07, 120.0], 125, [-75.0, 0.4]),
        level(1325, "Imperil Other IV", [SILVER_SCARAB, 3, 40], Command::MagicPowerUp06, [1.5, 150.0], 175, [-100.0, 0.6]),
        level(1326, "Imperil Other V", [GOLD_SCARAB, 4, 50], Command::MagicPowerUp08, [1.88, 180.0], 225, [-150.0, 0.8]),
        level(1327, "Imperil Other VI", [PYREAL_SCARAB, 4, 60], Command::MagicPowerUp10, [1.8, 210.0], 275, [-200.0, 1.0]),
        level(2074, "Gossamer Flesh", [PLATINUM_SCARAB, 4, 70], Command::MagicPowerUp08Purple, [1.87, 240.0], 325, [-225.0, 1.0]),
        level(4312, "Incantation of Imperil Other", [MANA_SCARAB, 4, 80], Command::MagicPowerUp08Purple, [1.87, 300.0], 400, [-225.0, 1.0]),
    ]
};

fn harder_imperil(spell: u32) -> Option<&'static HarderImperil> {
    HARDER_IMPERIL.iter().find(|it| it.spell == spell)
}

#[tokio::test]
async fn harder_spells_weaken_another_killer_more_and_for_longer() {
    for level in &HARDER_IMPERIL {
        let items = just_enough(level.scarab, level.tapers);
        let stats = with_vitals([50, 50, 500]);
        let mage = Mage::with(stats, lossless(MemoryStore::new()), &items).await;
        let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
        let (me, name) = (mage.me, level.name);
        let begins = [
            Words(me, "Cruath Quasith".into()),
            Gesture(me, level.power_up.clone()),
        ];
        assert_eq!(mage.cast(level.spell, id).await, begins, "{name}");
        let goes_on = [Gesture(me, Command::MagicClap)];
        assert_eq!(mage.wait(level.takes).await, goes_on);
        bo.pushed();
        let expected = [
            Vital(CurVitalId::CurrentMana, 500 - level.mana),
            Says(MAGIC, format!("You cast {name} on Bo")),
            Stands(me, StanceMode::Magic),
            Effect(id, 0x38, level.intensity),
        ];
        assert_eq!(mage.wait(0.94).await, expected);
        let expected = [
            Effect(id, 0x38, level.intensity),
            Enchanted(level.spell, level.lasts, 0.0),
            Says(MAGIC, format!("Ari cast {name} on you")),
        ];
        let seen = answers(&bo.pushed());
        assert_eq!(seen[..3], expected, "{seen:?}");
        assert_eq!(mage.wait(0.61).await, [Done(WeenieError::None)]);
    }
}

/// As in the captures of Magic Yield Other I, there's no difference to those on the caster.
/// In the captures, "surpassing" came 59 times and "but it is surpassed by" 7 times for Imperil
/// Other at levels VII and VIII.
#[tokio::test]
async fn casters_read_which_spell_of_a_category_works_on_a_monster() {
    const GOSSAMER_FLESH: u32 = 2074;
    let cheap = |spell: &mut SpellRecord| (spell.loss, spell.mana) = (0.0, 5);
    let monster = dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let store = store.with_spells(spells(cheap));
    let items = [&COMPONENTS[..], &[(PLATINUM_SCARAB, 1)]].concat();
    let mut mage = Mage::with(wizard(), store, &items).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let imperil = "You cast Imperil Other I on Drudge Skulker";
    let flesh = "You cast Gossamer Flesh on Drudge Skulker";
    let surpassed = "but it is surpassed by Gossamer Flesh";
    for (spell, text) in [
        (GOSSAMER_FLESH, flesh.to_string()),
        (IMPERIL, format!("{imperil}, {surpassed}")),
        (IMPERIL, format!("{imperil}, refreshing Imperil Other I")),
        (
            GOSSAMER_FLESH,
            format!("{flesh}, refreshing Gossamer Flesh"),
        ),
    ] {
        mage.cast(spell, monster.id).await;
        if spell == GOSSAMER_FLESH {
            mage.wait(1.87).await; // The gesture for the scarab
        }
        assert_eq!(texts(&mage.ari.wake().await), [text]);
        mage.ari.wake().await;
    }
}

#[tokio::test]
async fn monsters_can_resist_imperil() {
    let mut monster = dummy();
    monster.magic_defense = 100_000;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(IMPERIL, monster.id).await;
    let told = mage.wait(0.94).await;
    let text = "Drudge Skulker resists your spell";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
}

/// The experience is stored later, and doesn't get in the way of the spell.
#[tokio::test]
async fn a_spell_works_while_a_bolt_kills_something() {
    let mut monster = far_dummy();
    monster.y = SPAWN[1] + 27.0;
    monster.health = 3;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.launch(monster.id).await;
    mage.wait(1.02).await; // Done
    mage.cast(INVULNERABILITY, mage.me).await;
    // Both are due now.
    mage.test.server.wait(1);
    let told = answers(&mage.ari.woken().await);
    assert!(told.iter().any(|it| matches!(it, Kills(_))), "{told:?}");
    assert!(told.contains(&Says(MAGIC, PROTECTED.into())), "{told:?}");

    mage.ari.woken().await;
    let stats = mage.test.store.inner.get_stats(mage.me).await;
    let stats = stats.unwrap().unwrap();
    assert!(stats.total_experience > 0);
    assert_ne!(stats.enchantments, Default::default());
}

#[tokio::test]
async fn what_a_bolt_kills_leaves_a_corpse() {
    let mut monster = far_dummy();
    monster.health = 3;
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.launch(monster.id).await;
    let told = answers(&mage.ari.wake().await);
    assert!(told.contains(&Dies(monster.id)), "{told:?}");
    let mut names = Vec::new();
    for _ in 0..5 {
        mage.test.server.wait(1);
        mage.test.server.world.expire(mage.test.server.now());
        mage.ari.woken().await;
        for (opcode, payload) in mage.ari.pushed() {
            if opcode == S2CMessage::ItemCreateObject as u32 {
                let object: ItemCreateObject = read(&payload);
                names.push(object.weenie_description.name);
            }
        }
    }
    assert_eq!(names, ["Corpse of Drudge Skulker"]);
}

/// As in ACE. They can't take it before it's away, or punch meanwhile.
#[tokio::test]
async fn taking_the_wand_again_does_not_save_a_spell() {
    let monster = dummy();
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&monster)).await;
    mage.cast(HARM_OTHER, monster.id).await;
    let (wand, me) = (mage.wand, mage.me);
    mage.send(put(wand, me, 0)).await;
    let punch = [monster.id, AttackHeight::Medium as u32, 0];
    let told = mage
        .send(action(GameAction::CombatTargetedMeleeAttack, &punch))
        .await;
    assert!(told.contains(&Error(WeenieError::YoureTooBusy)), "{told:?}");
    let mut told = mage.send(wear(wand, EquipMask::WAND)).await;
    told.extend(answers(&mage.ari.pushed()));
    assert!(!told.contains(&Stands(me, StanceMode::Magic)), "{told:?}");
    let told = mage.wait(0.5).await;
    assert!(
        told.contains(&Error(WeenieError::YourSpellFizzled)),
        "{told:?}"
    );
    mage.wait(0.627).await; // The wand is in the pack now.
    assert_eq!(mage.wait(0.233).await, [Done(WeenieError::None)]);

    // The next one works again.
    mage.send(wear(wand, EquipMask::WAND)).await;
    mage.ari.wake().await;
    mage.cast(HARM_OTHER, monster.id).await;
    let told = mage.wait(0.5).await;
    let fizzled = Error(WeenieError::YourSpellFizzled);
    assert!(!told.contains(&fizzled), "{told:?}");
}

/// The one in Holtburg.
const LIFESTONE: u32 = 0x7A9B_404F;
const AT_LIFESTONE: [f32; 3] = [81.3304, 11.7974, 94.0];
/// 5 m south of it, so that nobody has to turn to it.
const BEFORE_LIFESTONE: [f32; 3] = [81.3304, 6.7974, 94.005];
/// ACE's `PlayScript::Hide`, which everyone sees on someone who's about to be gone.
const HIDE: i32 = 0x74;

/// With fixtures, and with enough mana for some spells of level III.
fn traveler() -> CharacterStats {
    let mut stats = wizard();
    stats.vitals[2].current = 500;
    stats
}

/// The place where the client's own character is now, and which way it faces, if it was
/// taken somewhere.
fn arrival(received: &[Received]) -> Option<(u32, [f32; 3], [f32; 2])> {
    const TELEPORT: u32 = 0xF751;
    let at = received.iter().position(|it| it.0 == TELEPORT)?;
    let mut rest = received[at..].iter();
    let (_, payload) = rest.find(|it| it.0 == S2CMessage::MovementPositionEvent as u32)?;
    let frame = read::<MovementPositionEvent>(payload).position.origin;
    let there = frame.location;
    let heading = [read_component(payload, 0), read_component(payload, 3)];
    Some((frame.landcell.0, [there.x, there.y, there.z], heading))
}

/// The W, X, Y or Z of the rotation in the message about a position. The flags say which of
/// them are 0 and left out.
fn read_component(payload: &[u8], component: u32) -> f32 {
    let word = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
    let is_left_out = |component: u32| word(4) & (0x8 << component) != 0;
    if is_left_out(component) {
        return 0.0;
    }
    let before = (0..component).filter(|it| !is_left_out(*it)).count();
    f32::from_bits(word(24 + 4 * before))
}

impl Mage {
    /// Ready to cast spells, 5 m south of Holtburg's lifestone, and looking at it.
    async fn at_the_lifestone() -> Self {
        let store = MemoryStore::new().with_fixtures(fixtures::temporary());
        let mut mage = Self::lossless(traveler(), store).await;
        mage.walk(2, BEFORE_LIFESTONE).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        mage
    }

    async fn walk(&mut self, number: u32, place: [f32; 3]) {
        self.test.server.wait(2);
        self.ari.send(stand_at(number, place)).await;
    }

    /// Tie to the lifestone, which has to work.
    async fn tie(&mut self) {
        self.cast(LIFESTONE_TIE, LIFESTONE).await;
        self.wait(1.07).await;
        let told = self.wait(0.38).await;
        let linked = Error(WeenieError::YouSuccessfullyLinkWithLifestone);
        assert!(told.contains(&linked), "{told:?}");
        self.wait(1.38).await;
    }

    /// Cast this up to where it works. Returns what the caster is told then.
    async fn recall(&mut self) -> Vec<Answer> {
        let me = self.me;
        let begins = [
            Words(me, "Shurov Thiguz".into()),
            Gesture(me, Command::MagicPowerUp04),
        ];
        assert_eq!(self.cast(LIFESTONE_RECALL, me).await, begins);
        let goes_on = [Gesture(me, Command::MagicSelfHead)];
        assert_eq!(self.wait(1.07).await, goes_on);
        self.wait(0.43).await
    }
}

/// The words, the gestures, the times, the order and the error, which says that it worked,
/// are those of 9 captured casts.
#[tokio::test]
async fn lifestone_tie_links_the_caster_to_a_lifestone() {
    let mut mage = Mage::at_the_lifestone().await;
    let me = mage.me;
    let mut bo = mage.watcher().await;
    // The client asks for these numbers.
    assert_eq!(Command::MagicPowerUp04 as u32, 0x72);
    assert_eq!(Command::MagicPortal as u32, 0x38);
    assert_eq!(WeenieError::YouSuccessfullyLinkWithLifestone as u32, 0x49D);

    let begins = [
        Words(me, "Quavosh Thiguz".into()),
        Gesture(me, Command::MagicPowerUp04),
    ];
    assert_eq!(mage.cast(LIFESTONE_TIE, LIFESTONE).await, begins);
    assert_eq!(answers(&bo.pushed()), begins);
    let ties = [Gesture(me, Command::MagicPortal)];
    assert_eq!(mage.wait(1.07).await, ties);
    assert_eq!(answers(&bo.pushed()), ties);
    let worked = [
        Vital(CurVitalId::CurrentMana, 450),
        Error(WeenieError::YouSuccessfullyLinkWithLifestone),
        Stands(me, StanceMode::Magic),
        Effect(me, 0x0E, 0.4),
    ];
    assert_eq!(mage.wait(0.38).await, worked);
    assert!(answers(&bo.pushed()).contains(&Effect(me, 0x0E, 0.4)));
    assert_eq!(mage.wait(1.38).await, [Done(WeenieError::None)]);
    assert_eq!(mage.ari.conn.wakes_in(), None);

    // It's stored at once, and has nothing to do with where they come back after dying.
    let store = &mage.test.store.inner;
    let stored = store.save_played(me, Played::default()).await.unwrap();
    let ties = Ties {
        lifestone: Some(LIFESTONE),
        ..Ties::default()
    };
    assert_eq!((stored.ties, stored.lifestone), (Some(ties), None));
}

/// In the captures, all 485 arrived at the stone or 2.22 m north of it, whichever way it
/// faced, and faced the same way. Here, it's always the second.
#[tokio::test]
async fn lifestone_recall_leads_to_that_lifestone() {
    let mut mage = Mage::at_the_lifestone().await;
    let me = mage.me;
    mage.tie().await;
    mage.walk(3, SPAWN).await;
    let mut bo = mage.watcher().await;

    let worked = [
        Vital(CurVitalId::CurrentMana, 400),
        Effect(me, 0x0E, 0.4),
        Effect(me, HIDE, 1.0),
        Stands(me, StanceMode::Magic),
    ];
    assert_eq!(mage.recall().await, worked);
    let seen = answers(&bo.pushed());
    for effect in [Effect(me, 0x0E, 0.4), Effect(me, HIDE, 1.0)] {
        assert!(seen.contains(&effect), "{seen:?}");
    }
    // They can go on before they're gone: 2 seconds after the effect.
    assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
    let left = mage.ari.conn.wakes_in().unwrap().as_secs_f64();
    assert!((left - 0.91).abs() < 0.002, "{left}");
    let (cell, place, heading) = arrival(&mage.ari.wake().await).expect("they're still here");
    let [x, y, z] = AT_LIFESTONE;
    assert_eq!((cell, place), (SPAWN_CELL, [x, y + 2.22, z]));
    for (seen, stone) in heading.into_iter().zip([0.839_091, -0.543_991]) {
        assert!((seen - stone).abs() < 1e-5, "{heading:?}");
    }
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

/// In the captures, 105 were hit or walked away meanwhile, and all of them got there.
#[tokio::test]
async fn walking_away_does_not_stop_a_recall() {
    let mut mage = Mage::at_the_lifestone().await;
    mage.tie().await;
    mage.recall().await;
    mage.wait(1.09).await;
    mage.ari.send(stand_at(3, SPAWN)).await;
    assert!(arrival(&mage.ari.wake().await).is_some());
}

/// In 16 captured casts, that came when the spell worked otherwise, so it cost the mana.
#[tokio::test]
async fn whoever_is_not_tied_to_a_lifestone_stays() {
    let mut mage = Mage::at_the_lifestone().await;
    let me = mage.me;
    assert_eq!(WeenieError::YouMustLinkToLifestoneToRecall as u32, 0x49E);
    let refused = [
        Vital(CurVitalId::CurrentMana, 450),
        Error(WeenieError::YouMustLinkToLifestoneToRecall),
        Effect(me, 0x0E, 0.4),
        Stands(me, StanceMode::Magic),
    ];
    assert_eq!(mage.recall().await, refused);
    assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
    assert_eq!(mage.ari.conn.wakes_in(), None);
}

/// Using a lifestone is something else, as in retail.
#[tokio::test]
async fn using_a_lifestone_ties_nobody_to_it() {
    let mut mage = Mage::at_the_lifestone().await;
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    mage.walk(3, [AT_LIFESTONE[0], AT_LIFESTONE[1] - 1.5, 94.005])
        .await;
    mage.send(action(GameAction::InventoryUseEvent, &[LIFESTONE]))
        .await;
    mage.ari.wake().await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.recall().await;
    let refused = Error(WeenieError::YouMustLinkToLifestoneToRecall);
    assert!(told.contains(&refused), "{told:?}");
}

#[tokio::test]
async fn ties_are_kept_across_logins() {
    let mut mage = Mage::at_the_lifestone().await;
    let me = mage.me;
    mage.tie().await;
    let restarted = Server::with_store(mage.test.store.clone());
    mage.ari = restarted.enter("alice", me).await;
    mage.test.server = restarted;
    mage.ari.send(loaded()).await;
    mage.ari.send(stand_at(1, SPAWN)).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.ari.pushed();
    mage.recall().await;
    mage.wait(1.09).await;
    assert!(arrival(&mage.ari.wake().await).is_some());
}

#[tokio::test]
async fn whoever_logs_off_does_not_recall_anymore() {
    let mut mage = Mage::at_the_lifestone().await;
    mage.tie().await;
    mage.recall().await;
    mage.ari.start_log_off().await;
    assert_eq!(arrival(&mage.ari.wake().await), None);
}

/// The store takes its time with the components, and they die meanwhile.
#[tokio::test]
async fn whoever_dies_does_not_recall_anymore() {
    // Something is always used up.
    let costly = spells(|spell| {
        spell.loss = match u32::from(spell.id) == LIFESTONE_RECALL {
            true => 1_000_000.0,
            false => 0.0,
        }
    });
    let store = MemoryStore::new()
        .with_spells(costly)
        .with_fixtures(fixtures::temporary())
        .with_monsters(vec![killer()]);
    let mut mage = Mage::with(traveler(), store, &COMPONENTS).await;
    let me = mage.me;
    mage.walk(2, BEFORE_LIFESTONE).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.tie().await;
    mage.cast(LIFESTONE_RECALL, me).await;
    mage.wait(1.07).await;

    let store = mage.test.store.clone();
    let works = store.start(mage.ari.wake());
    for _ in 0..5 {
        mage.test.server.wait(1);
        let server = &mage.test.server;
        server.world.expire(server.now());
    }
    let mut received = works.await;
    for _ in 0..5 {
        mage.test.server.wait(1);
        received.extend(mage.ari.woken().await);
        received.extend(mage.ari.pushed());
    }
    let told = answers(&received);
    assert!(told.contains(&Dies(me)), "{told:?}");
    // Only to where they come back
    let teleports = received.iter().filter(|it| it.0 == 0xF751);
    assert_eq!(teleports.count(), 1);
}

/// As in ACE (`HandleCastSpell_PortalRecall` in `WorldObject_Magic.cs`). In the captures,
/// this error came once, for a spell that summons a portal, also when it would have worked.
#[tokio::test]
async fn nobody_recalls_by_spell_after_a_fight_with_a_player() {
    let free = spells(|spell| (spell.loss, spell.mana) = (0.0, 0));
    let store = MemoryStore::new().with_spells(free);
    let (mut mage, _bo, id) = Mage::facing_bo_in(store, healthy(500), true).await;
    let me = mage.me;
    mage.cast(HARM_OTHER, id).await;
    let told = mage.wait(0.5).await;
    let harmed = |it: &Answer| matches!(it, Says(MAGIC, text) if text.contains("you drain"));
    assert!(told.iter().any(harmed), "{told:?}");
    mage.wait(0.86).await;
    let told = mage.recall().await;
    let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
    assert!(told.contains(&refused), "{told:?}");
    assert!(told.contains(&Effect(me, 0x0E, 0.4)), "{told:?}");
    assert!(!told.contains(&Effect(me, HIDE, 1.0)), "{told:?}");
}

#[tokio::test]
async fn only_lifestones_in_reach_can_be_tied_to() {
    let monster = dummy();
    let store = MemoryStore::new()
        .with_fixtures(fixtures::temporary())
        .with_monsters(vec![monster.clone()]);
    let mut mage = Mage::lossless(traveler(), store).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let wrong = |name: &str| {
        let text = format!("Lifestone Tie cannot be cast on {name}.");
        [Status(text), Done(WeenieError::None)]
    };
    let drudge = mage.cast(LIFESTONE_TIE, monster.id).await;
    assert_eq!(drudge, wrong("Drudge Skulker"));
    assert_eq!(mage.cast(LIFESTONE_TIE, mage.me).await, wrong("Ari"));
    let nothing = [Done(WeenieError::TargetNotAcquired)];
    assert_eq!(mage.cast(LIFESTONE_TIE, 0x7000_0001).await, nothing);

    // Skill doesn't help: it's 10 m for everyone.
    let [x, y, z] = AT_LIFESTONE;
    mage.walk(2, [x, y + 10.5, z]).await;
    mage.ari.pushed();
    let too_far = [Done(WeenieError::MissileOutOfRange)];
    assert_eq!(mage.cast(LIFESTONE_TIE, LIFESTONE).await, too_far);
}

/// A spell of level III takes a Copper Scarab and three tapers, and each of them can be used
/// up. The text has every single one, as in the captures.
#[tokio::test]
async fn spells_of_level_iii_take_other_components() {
    let refused = [
        Error(WeenieError::YouDontHaveAllTheComponents),
        Done(WeenieError::None),
    ];
    for (missing, left) in [(COPPER_SCARAB, 0), (PRISMATIC_TAPER, 2)] {
        let items = COMPONENTS.map(|(class, amount)| match class == missing {
            true => (class, left),
            false => (class, amount),
        });
        let items: Vec<_> = items.into_iter().filter(|it| it.1 > 0).collect();
        let mut mage = Mage::with(traveler(), MemoryStore::new(), &items).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let told = mage.cast(LIFESTONE_RECALL, mage.me).await;
        assert_eq!(told, refused, "{missing}");
        // Spells of level I need less.
        assert_ne!(mage.cast(HEAL_SELF, mage.me).await, refused, "{missing}");
    }

    let hard = spells(|spell| (spell.power, spell.loss) = (100_000, 1.0));
    let store = MemoryStore::new().with_spells(hard);
    let mut mage = Mage::with(traveler(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.recall().await;
    assert!(told.contains(&Error(WeenieError::YourSpellFizzled)));
    let tapers = "Prismatic Taper, Prismatic Taper, Prismatic Taper";
    let text = "The spell consumed the following components: ";
    let without = Says(MAGIC, format!("{text}{tapers}"));
    let with = Says(MAGIC, format!("{text}Copper Scarab, {tapers}"));
    assert!(told.contains(&without) || told.contains(&with), "{told:?}");
    let items = mage.test.store.inner.list_items(mage.me).await.unwrap();
    let tapers = items.iter().find(|item| item.class == PRISMATIC_TAPER);
    assert_eq!(tapers.unwrap().amount, 22);
}

/// The gesture for the spell itself doesn't come anymore, and the end is as without the
/// gesture before it.
#[tokio::test]
async fn whoever_puts_the_wand_away_first_does_not_make_the_gesture() {
    let mut mage = Mage::at_the_lifestone().await;
    let me = mage.me;
    mage.cast(LIFESTONE_RECALL, me).await;
    mage.send(put(mage.wand, me, 0)).await;
    mage.ari.pushed();
    let mut told = Vec::new();
    while mage.ari.conn.wakes_in().is_some() {
        told.extend(answers(&mage.ari.wake().await));
    }
    let gesture = Gesture(me, Command::MagicSelfHead);
    assert!(!told.contains(&gesture), "{told:?}");
    assert!(told.contains(&Error(WeenieError::YourSpellFizzled)));
}

/// The way into the Cave of Alabree, out of it, into Hotel Swank and out of that. They stand
/// this far north of where players arrive, so that nobody has to turn to them.
fn portal(class: u32, north: f32) -> PortalRecord {
    let mut portals = portals::temporary().into_iter();
    let portal = portals.find(|portal| portal.class == class).unwrap();
    let [x, y, z] = SPAWN;
    PortalRecord {
        cell: SPAWN_CELL,
        x,
        y: y + north,
        z,
        ..portal
    }
}

const CAVE: u32 = 4937;
const SURFACE: u32 = 4938;
const HOTEL: u32 = 6827;
/// Nobody can tie to this one or recall to it.
const WAY_OUT: u32 = 22760;
/// Where the Cave of Alabree's portal leads.
const IN_CAVE: (u32, [f32; 3], [f32; 2]) = (0x0162_01D1, [60.0, -10.0, 12.0], [0.0, -1.0]);
const IN_CAVE_CELL: u32 = IN_CAVE.0;

impl Mage {
    /// Ready to cast spells near these portals.
    async fn near(portals: &[PortalRecord]) -> Self {
        Self::near_as(traveler(), portals).await
    }

    async fn near_as(stats: CharacterStats, portals: &[PortalRecord]) -> Self {
        let store = MemoryStore::new()
            .with_portals(portals.to_vec())
            .with_fixtures(fixtures::temporary());
        let mut mage = Self::lossless(stats, store).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        mage
    }

    /// The same, but tied to something already.
    async fn tied(portals: &[PortalRecord], ties: Ties) -> Self {
        Self::tied_as(traveler(), portals, ties).await
    }

    async fn tied_as(stats: CharacterStats, portals: &[PortalRecord], ties: Ties) -> Self {
        let mut mage = Self::near_as(stats, portals).await;
        let me = mage.me;
        drop(mage.ari);
        // For the portals that stay longer
        for scarab in [GOLD_SCARAB, PYREAL_SCARAB] {
            mage.test.give(scarab, 1).await;
        }
        let played = Played {
            ties: Some(ties),
            ..Played::default()
        };
        let store = &mage.test.store.inner;
        store.save_played(me, played).await.unwrap();
        let restarted = Server::with_store(mage.test.store.clone());
        mage.ari = restarted.enter("alice", me).await;
        mage.test.server = restarted;
        mage.ari.send(loaded()).await;
        mage.ari.send(stand_at(1, SPAWN)).await;
        mage.ari.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        mage
    }

    /// Cast this and wait until nothing more comes of it.
    async fn cast_all(&mut self, spell: u32, target: u32) -> Vec<Received> {
        let mut received = self.ari.send(cast(spell, target)).await;
        while self.ari.conn.wakes_in().is_some() {
            received.extend(self.ari.wake().await);
        }
        received
    }

    /// What it says about ties once it's stored.
    async fn ties(&self) -> Option<Ties> {
        let store = &self.test.store.inner;
        let stored = store.save_played(self.me, Played::default()).await;
        stored.unwrap().ties
    }
}

/// The words, the gestures, the times, the order and the error, which says that it worked,
/// are those of 59 captured casts.
#[tokio::test]
async fn portal_ties_link_the_caster_to_a_portal() {
    assert_eq!(WeenieError::YouSuccessfullyLinkWithPortal as u32, 0x4A1);
    for (spell, words, portals) in [
        (PRIMARY_TIE, "Quavosh Thiloi", [Some(CAVE), None]),
        (SECONDARY_TIE, "Quavosh Thiril", [None, Some(CAVE)]),
    ] {
        let cave = portal(CAVE, 10.0);
        let mut mage = Mage::near(std::slice::from_ref(&cave)).await;
        let me = mage.me;
        let begins = [
            Words(me, words.into()),
            Gesture(me, Command::MagicPowerUp04),
        ];
        assert_eq!(mage.cast(spell, cave.id).await, begins);
        let ties = [Gesture(me, Command::MagicPortal)];
        assert_eq!(mage.wait(1.07).await, ties);
        let worked = [
            Vital(CurVitalId::CurrentMana, 450),
            Error(WeenieError::YouSuccessfullyLinkWithPortal),
            Stands(me, StanceMode::Magic),
            Effect(me, 0x10, 0.4),
        ];
        assert_eq!(mage.wait(0.38).await, worked);
        assert_eq!(mage.wait(1.38).await, [Done(WeenieError::None)]);
        let ties = Ties {
            portals,
            ..Ties::default()
        };
        assert_eq!(mage.ties().await, Some(ties));
    }
}

/// Each recall leads through the portal of its own tie, as if the caster had gone into it.
#[tokio::test]
async fn portal_recalls_lead_to_where_the_tied_portal_leads() {
    let portals = [portal(CAVE, 10.0), portal(SURFACE, 14.0)];
    let [cave, surface] = &portals;
    let out = (surface.to_cell, [surface.to_x, surface.to_y, surface.to_z]);
    for (spell, words, to) in [
        (PRIMARY_RECALL, "Shurov Thiloi", (IN_CAVE.0, IN_CAVE.1)),
        (SECONDARY_RECALL, "Shurov Thiril", out),
    ] {
        let mut mage = Mage::near(&portals).await;
        let me = mage.me;
        mage.cast_all(PRIMARY_TIE, cave.id).await;
        mage.cast_all(SECONDARY_TIE, surface.id).await;
        let begins = [
            Words(me, words.into()),
            Gesture(me, Command::MagicPowerUp04),
        ];
        assert_eq!(mage.cast(spell, me).await, begins);
        assert_eq!(mage.wait(1.07).await, [Gesture(me, Command::MagicSelfHead)]);
        let worked = [
            Vital(CurVitalId::CurrentMana, 350),
            Effect(me, 0x10, 0.4),
            Effect(me, HIDE, 1.0),
            Stands(me, StanceMode::Magic),
        ];
        assert_eq!(mage.wait(0.43).await, worked);
        assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
        let (cell, place, heading) = arrival(&mage.ari.wake().await).expect("they're still here");
        assert_eq!((cell, place), to);
        if cell == IN_CAVE_CELL {
            assert_eq!(heading, IN_CAVE.2);
        }
        // Recalling isn't going through a portal, so it's not the last one.
        assert_eq!(mage.ties().await.unwrap().last_portal, None);
    }
}

/// One tie replaces only the same one.
#[tokio::test]
async fn each_tie_is_kept_on_its_own() {
    let portals = [portal(CAVE, 10.0), portal(SURFACE, 14.0)];
    let mut mage = Mage::near(&portals).await;
    mage.cast_all(LIFESTONE_TIE, LIFESTONE).await;
    mage.cast_all(PRIMARY_TIE, portals[0].id).await;
    mage.cast_all(SECONDARY_TIE, portals[0].id).await;
    mage.cast_all(PRIMARY_TIE, portals[1].id).await;
    let ties = Ties {
        lifestone: Some(LIFESTONE),
        portals: [Some(SURFACE), Some(CAVE)],
        last_portal: None,
    };
    assert_eq!(mage.ties().await, Some(ties));
}

/// The client says that it takes them to "the last recallable portal the caster traveled
/// through".
#[tokio::test]
async fn portal_recall_leads_through_the_last_portal_again() {
    let mut mage = Mage::near(&[portal(CAVE, 6.0)]).await;
    let me = mage.me;
    let mut received = Vec::new();
    for (number, north) in [(2, 3.0), (3, 6.0)] {
        mage.test.server.wait(2);
        let [x, y, z] = SPAWN;
        received.extend(mage.ari.send(stand_at(number, [x, y + north, z])).await);
    }
    assert_eq!(arrival(&received).unwrap().0, IN_CAVE_CELL);
    mage.ari.send(loaded()).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let received = mage.cast_all(PORTAL_RECALL, me).await;
    assert!(answers(&received).contains(&Words(me, "Shurov Thipaj".into())));
    assert_eq!(arrival(&received), Some(IN_CAVE));

    // It's kept across logins.
    mage.ari.log_off().await;
    assert_eq!(mage.ties().await.unwrap().last_portal, Some(CAVE));
}

#[tokio::test]
async fn a_portal_that_nobody_can_recall_to_is_not_the_last_one() {
    let ties = Ties {
        last_portal: Some(CAVE),
        ..Ties::default()
    };
    let mut way_out = portal(WAY_OUT, 3.0);
    let [cave, ..] = portals::temporary();
    // It leads to where they stood, so that they can go on.
    let [x, y, z] = SPAWN;
    (way_out.to_cell, way_out.to_x, way_out.to_y, way_out.to_z) = (SPAWN_CELL, x, y - 5.0, z);
    let mut mage = Mage::tied(&[cave, way_out.clone()], ties).await;
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    let used = action(GameAction::InventoryUseEvent, &[way_out.id]);
    let mut received = mage.ari.send(used).await;
    while mage.ari.conn.wakes_in().is_some() {
        received.extend(mage.ari.wake().await);
    }
    assert_eq!(arrival(&received).unwrap().0, SPAWN_CELL);
    mage.ari.send(loaded()).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let received = mage.cast_all(PORTAL_RECALL, mage.me).await;
    assert_eq!(arrival(&received), Some(IN_CAVE));
}

/// In the captures, each of these came twice when a tie failed, once the spell worked
/// otherwise, and nothing else came with it.
#[tokio::test]
async fn some_portals_cannot_be_tied_to() {
    assert_eq!(WeenieError::YouCannotLinkToThatPortal as u32, 0x43D);
    assert_eq!(
        WeenieError::YouAreNotPowerfulEnoughToUsePortal as u32,
        0x4AB
    );
    let hard = |class| PortalRecord {
        min_level: 100,
        ..portal(class, 10.0)
    };
    for (portal, error) in [
        (
            portal(WAY_OUT, 10.0),
            WeenieError::YouCannotLinkToThatPortal,
        ),
        (hard(CAVE), WeenieError::YouAreNotPowerfulEnoughToUsePortal),
        // The level comes first, and alone. ACE also says the other.
        (
            hard(WAY_OUT),
            WeenieError::YouAreNotPowerfulEnoughToUsePortal,
        ),
    ] {
        let mut mage = Mage::near(std::slice::from_ref(&portal)).await;
        let me = mage.me;
        mage.cast(PRIMARY_TIE, portal.id).await;
        mage.wait(1.07).await;
        let refused = [
            Vital(CurVitalId::CurrentMana, 450),
            Error(error),
            Stands(me, StanceMode::Magic),
            Effect(me, 0x10, 0.4),
        ];
        assert_eq!(mage.wait(0.38).await, refused);
        assert_eq!(mage.wait(1.38).await, [Done(WeenieError::None)]);
        let ties = mage.ties().await.unwrap_or_default();
        assert_eq!(ties, Ties::default());
    }
}

/// The way into Hotel Swank only keeps others from summoning it.
#[tokio::test]
async fn a_portal_that_nobody_can_summon_can_be_tied_to() {
    let hotel = portal(HOTEL, 10.0);
    let mut mage = Mage::near(std::slice::from_ref(&hotel)).await;
    mage.cast_all(PRIMARY_TIE, hotel.id).await;
    let received = mage.cast_all(PRIMARY_RECALL, mage.me).await;
    assert_eq!(arrival(&received).unwrap().0, hotel.to_cell);
}

/// Without a tie, that's from the captures, and so is the order. The rest is as in ACE.
#[tokio::test]
async fn some_portals_cannot_be_recalled_to() {
    assert_eq!(WeenieError::YouMustLinkToPortalToRecall as u32, 0x4A3);
    assert_eq!(WeenieError::YouCannotRecallPortal as u32, 0x4AD);
    let hard = PortalRecord {
        min_level: 100,
        ..portal(CAVE, 10.0)
    };
    let portals = [hard, portal(WAY_OUT, 14.0)];
    for (class, error) in [
        (None, WeenieError::YouMustLinkToPortalToRecall),
        (Some(WAY_OUT), WeenieError::YouCannotRecallPortal),
        // The operator removed it.
        (Some(1), WeenieError::YouCannotRecallPortal),
        (Some(CAVE), WeenieError::YouAreNotPowerfulEnoughToUsePortal),
    ] {
        for (spell, ties) in [
            (PRIMARY_RECALL, ([class, None], None)),
            (SECONDARY_RECALL, ([None, class], None)),
            (PORTAL_RECALL, ([None, None], class)),
        ] {
            let ties = Ties {
                lifestone: Some(LIFESTONE),
                portals: ties.0,
                last_portal: ties.1,
            };
            let mut mage = Mage::tied(&portals, ties).await;
            let me = mage.me;
            mage.cast(spell, me).await;
            mage.wait(1.07).await;
            let told = mage.wait(0.43).await;
            let refused = [
                Error(error.clone()),
                Effect(me, 0x10, 0.4),
                Stands(me, StanceMode::Magic),
            ];
            assert!(matches!(told[0], Vital(CurVitalId::CurrentMana, _)));
            assert_eq!(told[1..], refused);
            assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
            assert_eq!(mage.ari.conn.wakes_in(), None);
        }
    }
}

/// As in ACE.
#[tokio::test]
async fn nobody_ties_to_a_portal_after_a_fight_with_a_player() {
    let free = spells(|spell| (spell.loss, spell.mana) = (0.0, 0));
    let cave = portal(CAVE, 10.0);
    let store = MemoryStore::new()
        .with_spells(free)
        .with_portals(vec![cave.clone()]);
    let (mut mage, _bo, id) = Mage::facing_bo_in(store, healthy(500), true).await;
    let me = mage.me;
    mage.cast_all(HARM_OTHER, id).await;
    for (spell, target) in [
        (PRIMARY_TIE, cave.id),
        (SECONDARY_TIE, cave.id),
        (PRIMARY_RECALL, me),
        (SECONDARY_RECALL, me),
        (PORTAL_RECALL, me),
    ] {
        let told = answers(&mage.cast_all(spell, target).await);
        let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
        let errors: Vec<_> = told.iter().filter(|it| matches!(it, Error(_))).collect();
        assert_eq!(errors, [&refused], "{spell}");
        assert!(told.contains(&Effect(me, 0x10, 0.4)), "{told:?}");
    }
    assert_eq!(mage.ties().await.unwrap_or_default(), Ties::default());
}

#[tokio::test]
async fn ties_are_only_for_what_they_are_about() {
    let monster = dummy();
    let store = MemoryStore::new()
        .with_portals(vec![portal(CAVE, 10.0)])
        .with_fixtures(fixtures::temporary())
        .with_monsters(vec![monster.clone()]);
    let mut mage = Mage::lossless(traveler(), store).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let me = mage.me;
    let cave = portal(CAVE, 10.0).id;
    for (spell, target, text) in [
        (
            LIFESTONE_TIE,
            cave,
            "Lifestone Tie cannot be cast on Cave of Alabree.",
        ),
        (
            PRIMARY_TIE,
            LIFESTONE,
            "Primary Portal Tie cannot be cast on Life Stone.",
        ),
        (
            SECONDARY_TIE,
            monster.id,
            "Secondary Portal Tie cannot be cast on Drudge Skulker.",
        ),
        (PRIMARY_TIE, me, "Primary Portal Tie cannot be cast on Ari."),
    ] {
        let wrong = [Status(text.into()), Done(WeenieError::None)];
        assert_eq!(mage.cast(spell, target).await, wrong);
    }
}

/// Skill doesn't help: it's 30 m for everyone.
#[tokio::test]
async fn portals_can_be_tied_to_from_30_m() {
    for (north, is_near) in [(29.5, true), (30.5, false)] {
        let cave = portal(CAVE, north);
        let mut mage = Mage::near(std::slice::from_ref(&cave)).await;
        let told = mage.cast(PRIMARY_TIE, cave.id).await;
        let too_far = [Done(WeenieError::MissileOutOfRange)];
        assert_eq!(told != too_far, is_near, "{told:?}");
        assert_eq!(mage.ari.conn.wakes_in().is_some(), is_near);
    }
}

/// They look at the portal when the spell begins, as with other targets.
#[tokio::test]
async fn casters_turn_to_the_portal() {
    let cave = portal(CAVE, -5.0);
    let mut mage = Mage::near(std::slice::from_ref(&cave)).await;
    let me = mage.me;
    assert_eq!(mage.cast(PRIMARY_TIE, cave.id).await, [Turns(me, cave.id)]);
    let told = mage.wait(std::f64::consts::PI / 1.5).await;
    assert!(told.contains(&Gesture(me, Command::MagicPowerUp04)));
}

/// The gateways that the client is told about.
fn gateways(received: &[Received]) -> Vec<ItemCreateObject> {
    let objects = received
        .iter()
        .filter(|it| it.0 == S2CMessage::ItemCreateObject as u32);
    objects
        .map(|(_, payload)| read::<ItemCreateObject>(payload))
        .filter(|object| object.weenie_description.name == "Gateway")
        .collect()
}

impl Mage {
    /// Tied to the Cave of Alabree with both ties, which is 10 m to the north.
    async fn tied_to_cave() -> Self {
        let ties = Ties {
            portals: [Some(CAVE), Some(CAVE)],
            ..Ties::default()
        };
        Self::tied(&[portal(CAVE, 10.0)], ties).await
    }

    /// Summon a portal, which has to work. Returns the gateway's ID.
    async fn summon(&mut self, spell: u32) -> u32 {
        let received = self.cast_all(spell, self.me).await;
        let [gateway] = &gateways(&received)[..] else {
            panic!("{:?}", answers(&received));
        };
        gateway.object_id.0
    }

    /// Use something and wait until that's done.
    async fn use_all(&mut self, id: u32) -> Vec<Received> {
        let mut received = self
            .ari
            .send(action(GameAction::InventoryUseEvent, &[id]))
            .await;
        while self.ari.conn.wakes_in().is_some() {
            received.extend(self.ari.wake().await);
        }
        received
    }
}

/// The words, the gestures, the times and the order are those of 238 captured casts that opened
/// a gateway, and so is where that stands: 5 m ahead, as high as the caster. The levels only
/// differ in the first gesture, the mana, and how strong the effect looks.
#[tokio::test]
async fn summoning_opens_a_gateway_in_front_of_the_caster() {
    assert_eq!(Command::MagicPowerUp06 as u32, 0x74);
    assert_eq!(Command::MagicPowerUp08 as u32, 0x76);
    assert_eq!(Command::MagicPowerUp10 as u32, 0x78);
    let one = (Command::MagicPowerUp06, 1.5, 70, 0.6);
    let two = (Command::MagicPowerUp08, 1.88, 90, 0.8);
    let three = (Command::MagicPowerUp10, 1.8, 110, 1.0);
    for (spell, words, (power_up, takes, cost, intensity)) in [
        (SUMMON_PRIMARY, "Roiga Thiloi", one.clone()),
        (SUMMON_SECONDARY, "Roiga Thiril", one),
        (SUMMON_PRIMARY_II, "Roiga Thiloi", two.clone()),
        (SUMMON_SECONDARY_II, "Roiga Thiril", two),
        (SUMMON_PRIMARY_III, "Roiga Thiloi", three.clone()),
        (SUMMON_SECONDARY_III, "Roiga Thiril", three),
    ] {
        let mut mage = Mage::tied_to_cave().await;
        let me = mage.me;
        let mut bo = mage.watcher().await;
        let begins = [Words(me, words.into()), Gesture(me, power_up)];
        assert_eq!(mage.cast(spell, me).await, begins);
        let goes_on = [Gesture(me, Command::MagicSelfHead)];
        assert_eq!(mage.wait(takes).await, goes_on);
        let mana = |answers: &[Answer]| match answers[0] {
            Vital(CurVitalId::CurrentMana, mana) => mana,
            _ => panic!("{answers:?}"),
        };
        bo.pushed();
        let received = mage.ari.wake().await;
        let told = answers(&received);
        assert!(mana(&told) <= 500 - cost);
        let last = [
            Effect(me, 0x10, intensity),
            Stands(me, StanceMode::Magic),
            Other(S2CMessage::ItemCreateObject as u32),
        ];
        assert_eq!(told[1..], last);
        assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
        for received in [received, bo.pushed()] {
            let [gateway] = &gateways(&received)[..] else {
                panic!("{:?}", answers(&received));
            };
            let place = gateway.physics_description.position.as_ref().unwrap();
            let there = &place.frame.origin;
            let [x, y, z] = SPAWN;
            assert_eq!(place.landcell.0, SPAWN_CELL);
            assert_eq!([there.x, there.y, there.z], [x, y + 5.0, z]);
        }
    }
}

/// These were in all 6,709 captured messages of the common length: apart from its ID, its place
/// and the numbers of its changes, it's always the same.
#[tokio::test]
async fn a_gateway_looks_as_in_retail() {
    let mut mage = Mage::tied_to_cave().await;
    let received = mage.cast_all(SUMMON_PRIMARY, mage.me).await;
    let [gateway] = &gateways(&received)[..] else {
        panic!("no gateway");
    };
    let physics = &gateway.physics_description;
    assert_eq!(physics.state.bits(), 0x804);
    assert_eq!(physics.setup_id.as_ref().unwrap().0, 0x0200_06F4);
    let weenie = &gateway.weenie_description;
    assert_eq!(weenie.weenie_class_id.0, 1955);
    assert_eq!(weenie.use_radius, Some(0.75));
}

/// In the captures, those of levels I to III were there for 60.03, 180.07 and 300.05 seconds.
#[tokio::test]
async fn gateways_of_higher_levels_stay_longer() {
    for (spell, lasts) in [
        (SUMMON_PRIMARY, 60),
        (SUMMON_PRIMARY_II, 180),
        (SUMMON_SECONDARY_II, 180),
        (SUMMON_PRIMARY_III, 300),
        (SUMMON_SECONDARY_III, 300),
    ] {
        let mut mage = Mage::tied_to_cave().await;
        let gateway = mage.summon(spell).await;
        // It was there for 1 second already.
        let told = mage.pass(lasts - 2);
        assert!(!told.contains(&Gone(gateway)), "{spell}: {told:?}");
        let told = mage.pass(2);
        assert!(told.contains(&Gone(gateway)), "{spell}: {told:?}");
    }
}

#[tokio::test]
async fn one_player_can_have_several_gateways() {
    let mut mage = Mage::tied_to_cave().await;
    let one = mage.summon(SUMMON_PRIMARY).await;
    let two = mage.summon(SUMMON_PRIMARY).await;
    assert_ne!(one, two);
    let told = mage.pass(50);
    assert!(!told.contains(&Gone(one)), "{told:?}");
}

/// The client walks up to 0.75 m, as in the captures. After the teleport, it's only told that
/// this is done, in all of 1,283 captured uses.
#[tokio::test]
async fn others_can_use_a_gateway() {
    let mut mage = Mage::tied_to_cave().await;
    let gateway = mage.summon(SUMMON_PRIMARY).await;
    let [x, y, z] = SPAWN;
    let mut bo = mage.watcher().await;
    // Standing right in it does nothing.
    let mut received = Vec::new();
    for (number, north) in [(1, 2.5), (2, 5.0)] {
        mage.test.server.wait(2);
        received.extend(bo.send(stand_at(number, [x, y + north, z])).await);
    }
    assert_eq!(arrival(&received), None);
    let used = action(GameAction::InventoryUseEvent, &[gateway]);
    let mut received = bo.send(used).await;
    while bo.conn.wakes_in().is_some() {
        received.extend(bo.wake().await);
    }
    assert_eq!(arrival(&received), Some(IN_CAVE));
    let told = answers(&received);
    assert!(told.contains(&Done(WeenieError::None)), "{told:?}");
    let is_error = |it: &Answer| matches!(it, Error(_));
    assert!(!told.iter().any(is_error), "{told:?}");
}

/// The gateway takes no one whom the portal wouldn't take.
#[tokio::test]
async fn a_gateway_has_the_limits_of_its_portal() {
    let cave = PortalRecord {
        min_level: 100,
        ..portal(CAVE, 10.0)
    };
    let ties = Ties {
        portals: [Some(CAVE), None],
        ..Ties::default()
    };
    let mut mage = Mage::tied(std::slice::from_ref(&cave), ties).await;
    // The caster is one of them.
    let told = answers(&mage.cast_all(SUMMON_PRIMARY, mage.me).await);
    let too_weak = Error(WeenieError::YouAreNotPowerfulEnoughToUsePortal);
    assert!(told.contains(&too_weak), "{told:?}");
}

/// The error is from the captures. Like after a teleport, only the end of the use comes after it.
#[tokio::test]
async fn a_gateway_refuses_others_with_too_low_a_level() {
    let cave = PortalRecord {
        min_level: 20,
        ..portal(CAVE, 10.0)
    };
    let ties = Ties {
        portals: [Some(CAVE), None],
        ..Ties::default()
    };
    let stats = CharacterStats {
        level: 20,
        total_experience: 1, // Not a new one, who gets a level
        ..traveler()
    };
    let mut mage = Mage::tied_as(stats, std::slice::from_ref(&cave), ties).await;
    let gateway = mage.summon(SUMMON_PRIMARY).await;
    let mut bo = mage.watcher().await;
    let [x, y, z] = SPAWN;
    mage.test.server.wait(2);
    bo.send(stand_at(1, [x, y + 5.0, z])).await;
    let used = action(GameAction::InventoryUseEvent, &[gateway]);
    let mut received = bo.send(used).await;
    while bo.conn.wakes_in().is_some() {
        received.extend(bo.wake().await);
    }
    assert_eq!(arrival(&received), None);
    let refused = [
        Error(WeenieError::YouAreNotPowerfulEnoughToUsePortal),
        Done(WeenieError::None),
    ];
    assert_eq!(answers(&received), refused);
}

/// Ties to gateways worked in the captures. They're ties to the portal behind it, as in ACE.
#[tokio::test]
async fn players_can_tie_themselves_to_a_gateway() {
    let mut mage = Mage::tied_to_cave().await;
    let gateway = mage.summon(SUMMON_SECONDARY).await;
    let told = answers(&mage.cast_all(PRIMARY_TIE, gateway).await);
    let linked = Error(WeenieError::YouSuccessfullyLinkWithPortal);
    assert!(told.contains(&linked), "{told:?}");
    assert_eq!(mage.ties().await.unwrap().portals[0], Some(CAVE));
    mage.summon(SUMMON_PRIMARY).await;
}

/// Such as one that only a gem opens a way to.
#[tokio::test]
async fn ties_work_for_a_portal_that_stands_nowhere() {
    let nowhere = PortalRecord {
        id: 0,
        ..portal(CAVE, 10.0)
    };
    let ties = Ties {
        portals: [Some(CAVE), None],
        ..Ties::default()
    };
    let mut mage = Mage::tied_as(traveler(), &[nowhere], ties).await;
    mage.summon(SUMMON_PRIMARY).await;
    let me = mage.me;
    let received = mage.cast_all(PRIMARY_RECALL, me).await;
    assert_eq!(arrival(&received), Some(IN_CAVE));
}

#[tokio::test]
async fn going_through_a_gateway_counts_as_going_through_its_portal() {
    let mut mage = Mage::tied_to_cave().await;
    let gateway = mage.summon(SUMMON_PRIMARY).await;
    let [x, y, z] = SPAWN;
    mage.walk(2, [x, y + 5.0, z]).await;
    assert_eq!(arrival(&mage.use_all(gateway).await), Some(IN_CAVE));
    mage.ari.log_off().await;
    assert_eq!(mage.ties().await.unwrap().last_portal, Some(CAVE));
}

/// The first came 3 times in the captures and the second 18 times, in the same place as the
/// error for a recall that doesn't work.
#[tokio::test]
async fn some_portals_cannot_be_summoned() {
    assert_eq!(WeenieError::YouMustLinkToPortalToSummonIt as u32, 0x4A5);
    assert_eq!(WeenieError::YouCannotSummonPortal as u32, 0x4AE);
    for (class, error) in [
        (None, WeenieError::YouMustLinkToPortalToSummonIt),
        (Some(HOTEL), WeenieError::YouCannotSummonPortal),
        // The operator removed it.
        (Some(1), WeenieError::YouCannotSummonPortal),
    ] {
        for (spell, portals) in [
            (SUMMON_PRIMARY, [class, None]),
            (SUMMON_SECONDARY, [None, class]),
        ] {
            let ties = Ties {
                lifestone: Some(LIFESTONE),
                portals,
                last_portal: Some(CAVE),
            };
            let mut mage = Mage::tied(&[portal(HOTEL, 10.0)], ties).await;
            let me = mage.me;
            mage.cast(spell, me).await;
            mage.wait(1.5).await;
            let told = mage.wait(0.43).await;
            let refused = [
                Error(error.clone()),
                Effect(me, 0x10, 0.6),
                Stands(me, StanceMode::Magic),
            ];
            assert_eq!(told[1..], refused);
            assert_eq!(mage.wait(1.09).await, [Done(WeenieError::None)]);
        }
    }
}

/// That came once in the captures, for a spell that would have worked.
#[tokio::test]
async fn nobody_summons_a_portal_after_a_fight_with_a_player() {
    let free = spells(|spell| (spell.loss, spell.mana) = (0.0, 0));
    let store = MemoryStore::new()
        .with_spells(free)
        .with_portals(vec![portal(CAVE, 10.0)]);
    let (mut mage, _bo, id) = Mage::facing_bo_in(store, healthy(500), true).await;
    mage.cast_all(HARM_OTHER, id).await;
    let told = answers(&mage.cast_all(SUMMON_PRIMARY, mage.me).await);
    let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
    assert!(told.contains(&refused), "{told:?}");
}

/// The numbers, the texts and their keys are those of about 3,000 captured answers: -1 is for no
/// limit. The one for a place in a dungeon says no coordinates.
#[tokio::test]
async fn examining_a_gateway_shows_what_its_portal_does() {
    let using =
        "You must use this portal to activate it. Walking through the portal will not activate it.";
    let about = "This is a good adventure for someone who is newly arrived in Dereth.";
    for (class, levels, strings) in [
        (
            CAVE,
            [1, 20],
            vec![
                (PropertyString::Use, using),
                (PropertyString::LongDesc, about),
                (PropertyString::AppraisalPortalDestination, "Gateway"),
            ],
        ),
        (
            SURFACE,
            [-1, -1],
            vec![
                (PropertyString::Use, using),
                (
                    PropertyString::AppraisalPortalDestination,
                    "Gateway (41.8N, 32.0E).",
                ),
            ],
        ),
    ] {
        let ties = Ties {
            portals: [Some(class), None],
            ..Ties::default()
        };
        let mut mage = Mage::tied(&[portal(class, 10.0)], ties).await;
        let gateway = mage.summon(SUMMON_PRIMARY).await;
        let received = mage.ari.send(action(GameAction::ItemAppraise, &[gateway]));
        let received = received.await;
        let info = &events(&received, GameEvent::ItemSetAppraiseInfo as u32)[0];
        let info: ItemSetAppraiseInfo = read(info);
        let ints = [
            (PropertyInt::MinLevel, levels[0]),
            (PropertyInt::MaxLevel, levels[1]),
            (PropertyInt::AccountRequirements, 0),
            (PropertyInt::PortalBitmask, 0x11),
        ];
        assert_eq!(
            info.int_properties.unwrap().table,
            ints.into_iter().collect()
        );
        let strings = strings.into_iter().map(|(key, text)| (key, text.into()));
        assert_eq!(info.string_properties.unwrap().table, strings.collect());
    }
}

/// A door and a chest in the Holtburg Dungeon, and a door without a lock
const LOCKED_DOOR: u32 = 0x701F_6006;
const LOCKED_CHEST: u32 = 0x701F_609B;
const ARMORY_DOOR: u32 = 0x7016_2012;

/// Those three near where characters enter the world, with locks that are this hard to pick.
fn locks(resistance: u32) -> Vec<fixtures::FixtureRecord> {
    let mut north = 0.0;
    let all = [LOCKED_DOOR, LOCKED_CHEST, ARMORY_DOOR].map(|id| {
        let mut fixture = fixtures::temporary()
            .into_iter()
            .find(|it| it.id == id)
            .unwrap();
        north += 1.0;
        let [x, y, z] = SPAWN;
        (fixture.cell, fixture.x, fixture.y, fixture.z) = (SPAWN_CELL, x, y + north, z);
        match &mut fixture.chest {
            Some(chest) => chest.resistance = resistance,
            None if id == LOCKED_DOOR => fixture.resistance = resistance,
            None => {}
        }
        fixture
    });
    all.into()
}

impl Mage {
    /// Ready to cast spells on such locks.
    async fn burglar(resistance: u32) -> Self {
        Self::burglar_as(traveler(), resistance).await
    }

    async fn burglar_as(stats: CharacterStats, resistance: u32) -> Self {
        let store = MemoryStore::new().with_fixtures(locks(resistance));
        let mut mage = Self::lossless(stats, store).await;
        mage.test.give(PYREAL_SCARAB, 1).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        mage
    }

    /// Cast a spell on a lock. Returns what the player reads.
    async fn enchant_lock(&mut self, spell: u32, lock: u32) -> String {
        let mut told = self.cast(spell, lock).await;
        while !told.contains(&Done(WeenieError::None)) {
            assert!(self.ari.conn.wakes_in().is_some(), "{told:?}");
            told.extend(answers(&self.ari.wake().await));
        }
        let mut texts = told.into_iter().filter_map(|it| match it {
            Says(MAGIC, text) => Some(text),
            _ => None,
        });
        let text = texts.next().unwrap();
        assert_eq!(texts.next(), None);
        text
    }

    /// How hard to pick the client shows a lock.
    async fn resistance(&mut self, lock: u32) -> Option<i32> {
        let info = appraise(&mut self.ari, lock).await;
        let ints = info.int_properties?.table;
        ints.get(&PropertyInt::ResistLockpick).copied()
    }
}

/// The words, the times and the order are those of 14 captured casts of Weaken Lock VI and 53 of
/// the levels above it. Nobody cast Strengthen Lock in the captures, so that's from the client's
/// table and ACE. In the captures, those near saw the effect on the lock too.
#[tokio::test]
async fn spells_change_how_hard_a_lock_is_to_pick() {
    assert_eq!(Command::MagicEnchantItem as u32, 0x37);
    for (spell, name, words, mana, power_up, script, intensity, points) in [
        (
            WEAKEN_LOCK,
            "Weaken Lock I",
            "Equin Aeti",
            10,
            None,
            0x3C,
            0.0,
            -10,
        ),
        (
            WEAKEN_LOCK_VI,
            "Weaken Lock VI",
            "Equin Aeti",
            60,
            Some(1.8),
            0x3C,
            1.0,
            -150,
        ),
        (
            STRENGTHEN_LOCK,
            "Strengthen Lock I",
            "Malar Aeti",
            10,
            None,
            0x3B,
            0.0,
            10,
        ),
    ] {
        let mut mage = Mage::burglar(500).await;
        let mut bo = mage.watcher().await;
        let me = mage.me;
        let mut left = 500;
        for (lock, what) in [(LOCKED_DOOR, "Door"), (LOCKED_CHEST, "Sarcophagus")] {
            left -= mana;
            let gesture = Gesture(me, Command::MagicEnchantItem);
            let first = match power_up {
                Some(_) => Gesture(me, Command::MagicPowerUp10),
                None => gesture.clone(),
            };
            let begins = [Words(me, words.into()), first];
            assert_eq!(mage.cast(spell, lock).await, begins, "{name}");
            if let Some(takes) = power_up {
                assert_eq!(mage.wait(takes).await, [gesture], "{name}");
            }
            bo.pushed();
            let effect = Effect(lock, script, intensity);
            let lands = [
                Vital(CurVitalId::CurrentMana, left),
                effect.clone(),
                Says(MAGIC, format!("You cast {name} on {what}")),
                Stands(me, StanceMode::Magic),
            ];
            assert_eq!(mage.wait(0.59).await, lands);
            let seen = answers(&bo.pushed());
            assert!(seen.contains(&effect), "{name}: {seen:?}");
            assert_eq!(mage.wait(0.98).await, [Done(WeenieError::None)]);
            assert_eq!(mage.resistance(lock).await, Some(500 + points));
        }
    }
}

/// In the captures, a lock was as hard to pick as before about when the time of the spell was
/// over, and the same spell again was refreshed. As in ACE, one spell that makes it easier and one
/// that makes it harder both work.
#[tokio::test]
async fn spells_on_a_lock_add_up_and_run_out() {
    let mut mage = Mage::burglar(500).await;
    let text = mage.enchant_lock(WEAKEN_LOCK, LOCKED_DOOR).await;
    assert_eq!(text, "You cast Weaken Lock I on Door");
    let text = mage.enchant_lock(WEAKEN_LOCK, LOCKED_DOOR).await;
    let refreshing = "You cast Weaken Lock I on Door, refreshing Weaken Lock I";
    assert_eq!(text, refreshing);
    let text = mage.enchant_lock(WEAKEN_LOCK_VI, LOCKED_DOOR).await;
    let surpassing = "You cast Weaken Lock VI on Door, surpassing Weaken Lock I";
    assert_eq!(text, surpassing);
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(350));
    let text = mage.enchant_lock(STRENGTHEN_LOCK, LOCKED_DOOR).await;
    assert_eq!(text, "You cast Strengthen Lock I on Door");
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(360));
    assert_eq!(mage.resistance(LOCKED_CHEST).await, Some(500));

    // Weaken Lock VI lasts for 210 seconds, and Strengthen Lock I for 780.
    mage.pass(200);
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(360));
    mage.pass(12);
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(510));
    mage.pass(550);
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(510));
    mage.pass(20);
    assert_eq!(mage.resistance(LOCKED_DOOR).await, Some(500));
}

/// What someone learns from picking a lock is how hard it was, which shows that the spell counts.
#[tokio::test]
async fn a_weakened_lock_is_easier_to_pick() {
    let mut stats = traveler();
    let lockpick = skills::info(SkillId::Lockpick as u32).unwrap();
    stats.gain_experience(1_000_000);
    let price = lockpick.training_cost;
    stats.train_skill(lockpick, price, 1).unwrap();
    for attribute in &mut stats.attributes[3..5] {
        attribute.innate = 4000;
    }
    for (spell, learned) in [(None, 500), (Some(WEAKEN_LOCK_VI), 350)] {
        let mut mage = Mage::burglar_as(stats.clone(), 500).await;
        let pick = mage.test.give(513, 1).await; // Plain Lockpick
        if let Some(spell) = spell {
            mage.enchant_lock(spell, LOCKED_DOOR).await;
        }
        mage.send(change_mode(CombatMode::NON_COMBAT)).await;
        let on = [pick, LOCKED_DOOR];
        mage.send(action(GameAction::InventoryUseWithTargetEvent, &on))
            .await;
        mage.pass(5);
        while mage.ari.conn.wakes_in().is_some() {
            mage.ari.wake().await;
        }
        let stats = mage.test.store.inner.get_stats(mage.me).await.unwrap();
        let skill = stats.unwrap().skills.get(lockpick.id).unwrap().clone();
        assert_eq!(skill.experience_spent, learned, "{spell:?}");
    }
}

/// The captures show the second one with 250 off. ACE leaves such locks as they are.
#[tokio::test]
async fn weaken_lock_works_on_the_easiest_and_the_hardest_locks() {
    for (before, after) in [(122, 0), (9999, 9849)] {
        let mut mage = Mage::burglar(before).await;
        for lock in [LOCKED_DOOR, LOCKED_CHEST] {
            mage.enchant_lock(WEAKEN_LOCK_VI, lock).await;
            assert_eq!(mage.resistance(lock).await, Some(after));
        }
    }
}

/// The captures have such a cast on a door without a lock.
#[tokio::test]
async fn spells_for_locks_work_on_all_doors_and_chests_alone() {
    let mut mage = Mage::burglar(500).await;
    let text = mage.enchant_lock(WEAKEN_LOCK, ARMORY_DOOR).await;
    assert_eq!(text, "You cast Weaken Lock I on Armory Door");
    assert_eq!(mage.resistance(ARMORY_DOOR).await, None);

    let monster = dummy();
    let store = MemoryStore::new()
        .with_fixtures(fixtures::temporary())
        .with_monsters(vec![monster.clone()]);
    let mut mage = Mage::lossless(traveler(), store).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let wrong = |name: &str| {
        let text = format!("Weaken Lock I cannot be cast on {name}.");
        [Status(text), Done(WeenieError::None)]
    };
    let me = mage.me;
    let drudge = mage.cast(WEAKEN_LOCK, monster.id).await;
    assert_eq!(drudge, wrong("Drudge Skulker"));
    assert_eq!(mage.cast(WEAKEN_LOCK, me).await, wrong("Ari"));
    mage.walk(2, BEFORE_LIFESTONE).await;
    mage.ari.pushed();
    let stone = mage.cast(WEAKEN_LOCK, LIFESTONE).await;
    assert_eq!(stone, wrong("Life Stone"));
    let nothing = [Done(WeenieError::TargetNotAcquired)];
    assert_eq!(mage.cast(WEAKEN_LOCK, 0x7000_0001).await, nothing);
}

/// A Buckler's armor against slashing, without spells
const BUCKLER_FACTOR: f32 = 1.0;

/// What a player sees of an item's armor: its level, what it multiplies that by against slashing,
/// the spells that work on it, and which numbers are better because of these.
async fn armor_of(
    player: &mut Player,
    item: u32,
) -> (
    Option<i32>,
    Option<f32>,
    Vec<u16>,
    Option<ArmorHighlightMask>,
) {
    let info = appraise(player, item).await;
    assert_eq!(info.armor_highlight, info.armor_color);
    let level = info.int_properties.unwrap().table;
    let spells = info.spell_book.map_or(Vec::new(), |book| book.list);
    // The highest bit is for those that work on the item.
    let works = spells.iter().filter(|spell| spell.layer == 0x8000);
    (
        level.get(&PropertyInt::ArmorLevel).copied(),
        info.armor_profile.map(|armor| armor.prot_slashing),
        works.map(|spell| spell.id.0).collect(),
        info.armor_highlight,
    )
}

impl Mage {
    /// Ari in a cap and a shirt, whose IDs come next, ready to cast spells.
    async fn dressed() -> (Self, [u32; 2]) {
        let mut mage = Self::new(traveler(), &[]).await;
        let mut worn = [0; 2];
        for (index, (class, slots)) in [(CAP, EquipMask::HEAD), (SHIRT, shirt())]
            .into_iter()
            .enumerate()
        {
            worn[index] = mage.test.give(class, 1).await;
            mage.ari.send(wear(worn[index], slots)).await;
        }
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        (mage, worn)
    }

    /// Cast a spell, and wait until the next one is possible. Returns what the client is told.
    async fn cast_whole(&mut self, spell: u32, target: u32) -> Vec<Answer> {
        let mut told = self.cast(spell, target).await;
        while !told.iter().any(|it| matches!(it, Done(_))) {
            assert!(self.ari.conn.wakes_in().is_some(), "{told:?}");
            told.extend(answers(&self.ari.wake().await));
        }
        told
    }
}

/// What the player reads about spells.
fn magic_texts(told: &[Answer]) -> Vec<&str> {
    let texts = told.iter().filter_map(|it| match it {
        Says(MAGIC, text) => Some(&**text),
        _ => None,
    });
    texts.collect()
}

/// The order, the texts and that clothes get the spells too are those of about 10,000 captured
/// casts of higher levels, and the times those of 41 at level I. Each piece costs 2 more mana.
#[tokio::test]
async fn spells_protect_everything_that_the_caster_wears() {
    for (spell, name, words, script) in [
        (IMPENETRABILITY, "Impenetrability I", "Malar Quasith", 0x8E),
        (BLADE_BANE, "Blade Bane I", "Malar Quaguz", 0x3D),
    ] {
        let (mut mage, [cap, shirt]) = Mage::dressed().await;
        let me = mage.me;
        for (mana, suffix) in [(486, String::new()), (472, format!(", refreshing {name}"))] {
            let begins = [
                Words(me, words.into()),
                Gesture(me, Command::MagicEnchantItem),
            ];
            assert_eq!(mage.cast(spell, me).await, begins);
            let lands = [
                Stands(me, StanceMode::Magic),
                Vital(CurVitalId::CurrentMana, mana),
                Effect(cap, script, 0.0),
                Effect(shirt, script, 0.0),
                Says(MAGIC, format!("You cast {name} on Cloth Cap{suffix}")),
                Says(MAGIC, format!("You cast {name} on Shirt{suffix}")),
            ];
            assert_eq!(mage.wait(0.59).await, lands);
            assert_eq!(mage.wait(0.98).await, [Done(WeenieError::None)]);
        }
    }
}

/// The highlights and the second entry in the spellbook are as captured at higher levels.
#[tokio::test]
async fn examining_shows_what_spells_do_to_armor() {
    let (mut mage, [cap, _]) = Mage::dressed().await;
    let me = mage.me;
    let (level, factor, works, better) = armor_of(&mut mage.ari, cap).await;
    let (level, factor) = (level.unwrap(), factor.unwrap());
    assert_eq!((works, better), (vec![], None));

    mage.cast_whole(IMPENETRABILITY, me).await;
    let mask = ArmorHighlightMask::ARMOR_LEVEL;
    let expected = (Some(level + 20), Some(factor), vec![51], Some(mask));
    assert_eq!(armor_of(&mut mage.ari, cap).await, expected);

    mage.cast_whole(BLADE_BANE, me).await;
    let mask = mask | ArmorHighlightMask::SLASHING_PROTECTION;
    let (new_level, new_factor, works, better) = armor_of(&mut mage.ari, cap).await;
    assert_eq!((new_level, works), (Some(level + 20), vec![51, 37]));
    assert!((new_factor.unwrap() - factor - 0.111).abs() < 1e-5);
    assert_eq!(better, Some(mask));
}

/// In the captures, that took as long as the spell says, as long as the owner was in the world.
#[tokio::test]
async fn spells_on_items_run_out_while_their_owner_plays() {
    let (mut mage, [cap, shirt]) = Mage::dressed().await;
    let me = mage.me;
    let before = armor_of(&mut mage.ari, cap).await;
    mage.cast_whole(IMPENETRABILITY, me).await;
    let after = armor_of(&mut mage.ari, cap).await;
    let told = mage.play_for(1000).await;
    assert_eq!(magic_texts(&told), [""; 0]);

    // Nothing runs out while they're away.
    let Mage { test, ari, .. } = mage;
    drop(ari);
    test.server.wait(100_000);
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    assert_eq!(armor_of(&mut ari, cap).await, after);
    let mut mage = Mage {
        test,
        ari,
        me,
        wand: 0,
    };
    let told = mage.play_for(700).await;
    assert_eq!(magic_texts(&told), [""; 0]);
    let told = mage.play_for(100).await;
    let expired = |name| {
        let text = format!("The spell Impenetrability I on {name} has expired.");
        [Says(MAGIC, text), Sound(me, Sound::SpellExpire)]
    };
    let ends = [expired("Cloth Cap"), expired("Shirt")].concat();
    assert!(told.windows(4).any(|it| *it == ends), "{told:?}");
    assert_eq!(armor_of(&mut mage.ari, cap).await, before);
    assert_eq!(armor_of(&mut mage.ari, shirt).await.2, [0; 0]);
    // They only read it once.
    assert_eq!(magic_texts(&mage.play_for(100).await), [""; 0]);
}

/// The helm has Impenetrability II itself, which works while someone wears it.
#[tokio::test]
async fn the_stronger_spell_works_on_an_item() {
    let mut stats = traveler();
    // Coordination is all that Arcane Lore still needs.
    stats.attributes[3].innate = 1000;
    let mut mage = Mage::new(stats, &[]).await;
    let helm = mage.test.give(HELM, 1).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.cast_whole(IMPENETRABILITY, helm).await;
    assert_eq!(
        magic_texts(&told),
        ["You cast Impenetrability I on Pathwarden Helm"]
    );
    assert_eq!(armor_of(&mut mage.ari, helm).await.0, Some(140));
    mage.ari.send(wear(helm, EquipMask::HEAD)).await;
    assert_eq!(armor_of(&mut mage.ari, helm).await.0, Some(170));
    let told = mage.cast_whole(IMPENETRABILITY, mage.me).await;
    let text = "You cast Impenetrability I on Pathwarden Helm, but it is surpassed by \
                Impenetrability II";
    assert_eq!(magic_texts(&told), [text]);
    assert_eq!(armor_of(&mut mage.ari, helm).await.0, Some(170));
}

/// As in ACE, it has to be armor, clothes or a shield. The text is ACE's too.
#[tokio::test]
async fn armor_spells_work_on_a_single_item_in_the_pack() {
    let mut mage = Mage::new(traveler(), &[]).await;
    let me = mage.me;
    let cap = mage.test.give(CAP, 1).await;
    let dagger = mage.test.give(DAGGER, 1).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    mage.cast(IMPENETRABILITY, cap).await;
    let lands = [
        Stands(me, StanceMode::Magic),
        // One item costs nothing more.
        Vital(CurVitalId::CurrentMana, 490),
        Effect(cap, 0x8E, 0.0),
        Says(MAGIC, "You cast Impenetrability I on Cloth Cap".into()),
    ];
    assert_eq!(mage.wait(0.59).await, lands);
    mage.wait(0.98).await;

    let refused = [
        Status("Impenetrability I cannot be cast on Dagger.".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.cast(IMPENETRABILITY, dagger).await, refused);
    let nothing = mage.cast(IMPENETRABILITY, 0x8000_FFFF).await;
    assert_eq!(nothing, [Done(WeenieError::TargetNotAcquired)]);
    // Spells for creatures still don't work on items.
    let nothing = mage.cast(ARMOR_OTHER, cap).await;
    assert_eq!(nothing, [Done(WeenieError::TargetNotAcquired)]);
}

/// An item can be gone before the spell works, but it can also lie on the ground then.
#[tokio::test]
async fn armor_spells_do_nothing_to_what_the_caster_does_not_have_anymore() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    for (is_given, works) in [(false, vec![51]), (true, vec![])] {
        let cap = mage.test.give(CAP, 1).await;
        mage.cast(IMPENETRABILITY, cap).await;
        let goes = match is_given {
            true => give(id, cap, 1),
            false => drop_item(cap),
        };
        mage.ari.send(goes).await;
        bo.pushed();
        let told = answers(&mage.ari.wake().await);
        let error = Error(WeenieError::ActionCancelled);
        assert_eq!(told.contains(&error), is_given, "{told:?}");
        assert_eq!(magic_texts(&told).is_empty(), is_given);
        assert_eq!(armor_of(&mut bo, cap).await.2, works);
        mage.ari.wake().await;
    }
}

/// In the captures, 18 casts on other players worked on their shields alone. Without a shield, both
/// got these errors.
#[tokio::test]
async fn armor_spells_work_on_the_shields_of_others() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    let me = mage.me;
    let told = mage.ari.send(cast(IMPENETRABILITY, id)).await;
    assert_eq!(refusals(&told), []);
    let told = mage.ari.wake().await;
    let expected = (WeenieErrorWithString::HasNoSpellTargets, "Bo".to_string());
    assert_eq!(expected.0.clone() as u32, 0x509);
    assert_eq!(refusals(&told), [expected]);
    assert_eq!(magic_texts(&answers(&told)), [""; 0]);
    let expected = WeenieErrorWithString::YouHaveNoTargetsForSpellOf;
    assert_eq!(expected.clone() as u32, 0x50A);
    assert_eq!(refusals(&bo.pushed()), [(expected, "Ari".to_string())]);
    mage.ari.wake().await;

    let shield = mage.test.give_to("Bo", BUCKLER, 1).await;
    let cap = mage.test.give_to("Bo", CAP, 1).await;
    bo.send(wear(shield, EquipMask::SHIELD)).await;
    bo.send(wear(cap, EquipMask::HEAD)).await;
    mage.ari.pushed();
    let mut cass = mage.watcher_named("cass", "Cass").await;
    let (level, _, _, _) = armor_of(&mut mage.ari, shield).await;
    let name = "Impenetrability I";
    // Also when the caster selected the shield itself.
    for (target, suffix) in [(id, ""), (shield, ", refreshing Impenetrability I")] {
        mage.cast(IMPENETRABILITY, target).await;
        bo.pushed();
        cass.pushed();
        let told = answers(&mage.ari.wake().await);
        let effect = Effect(shield, 0x8E, 0.0);
        let text = format!("You cast {name} on Buckler{suffix}");
        assert_eq!(told[0], Stands(me, StanceMode::Magic));
        assert_eq!(told[2..], [effect.clone(), Says(MAGIC, text)]);
        let text = format!("Ari cast {name} on your Buckler{suffix}");
        let told = answers(&bo.pushed());
        assert_eq!(told[..2], [effect.clone(), Says(MAGIC, text)], "{told:?}");
        assert!(answers(&cass.pushed()).contains(&effect));
        mage.ari.wake().await;
    }
    let works = armor_of(&mut mage.ari, shield).await;
    let mask = Some(ArmorHighlightMask::ARMOR_LEVEL);
    let expected = (
        level.map(|it| it + 20),
        Some(BUCKLER_FACTOR),
        vec![51],
        mask,
    );
    assert_eq!(works, expected);
    assert_eq!(armor_of(&mut bo, shield).await, expected);
    assert_eq!(armor_of(&mut bo, cap).await.2, [0; 0]);
}

/// The time belongs to the item, as in ACE: it goes on with the new owner, and on the ground. For
/// chests and corpses, see `the_time_of_spells_goes_on_with_whoever_has_the_item`.
#[tokio::test]
async fn spells_stay_on_items_that_change_hands() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    // So that the two haven't been played for the same time
    mage.play_for(5000).await;
    let cap = mage.test.give(CAP, 1).await;
    mage.cast_whole(IMPENETRABILITY, cap).await;
    let after = armor_of(&mut mage.ari, cap).await;
    assert_eq!(after.2, [51]);
    mage.play_for(600).await;

    let given = give(id, cap, 1);
    mage.ari.send(given).await;
    bo.pushed();
    assert_eq!(armor_of(&mut bo, cap).await, after);
    // It lies there for 600 seconds more, a few of which Bo played.
    bo.send(drop_item(cap)).await;
    assert_eq!(armor_of(&mut bo, cap).await, after);
    mage.test.server.wait(100);
    assert_eq!(armor_of(&mut bo, cap).await, after);
    bo.send(put(cap, id, 0)).await;
    assert_eq!(armor_of(&mut bo, cap).await, after);

    // About 1100 of the 1800 seconds are left.
    let mut told = Vec::new();
    let mut waited = 0;
    while magic_texts(&told).is_empty() {
        mage.test.server.wait(50);
        waited += 50;
        assert!(waited < 2000);
        told.extend(answers(&bo.send(loaded()).await));
        if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
            told.extend(answers(&bo.woken().await));
        }
    }
    assert!((1000..=1150).contains(&waited), "{waited}");
    assert_eq!(
        magic_texts(&told),
        ["The spell Impenetrability I on Cloth Cap has expired."]
    );
    assert_eq!(armor_of(&mut bo, cap).await.2, [0; 0]);
}

/// That's from ACE, whose `IsInvalidTarget` only asks what kind of item it is. The order and the
/// effect are as for other single items.
#[tokio::test]
async fn armor_on_the_ground_gets_better_too() {
    let (mut mage, mut bo, _) = Mage::facing_bo(healthy(400), false).await;
    let me = mage.me;
    let cap = mage.test.give(CAP, 1).await;
    let dagger = mage.test.give(DAGGER, 1).await;
    for item in [cap, dagger] {
        mage.ari.send(drop_item(item)).await;
    }
    bo.pushed();
    let name = "Impenetrability I";
    let told = mage.cast(IMPENETRABILITY, dagger).await;
    let text = format!("{name} cannot be cast on Dagger.");
    assert_eq!(told, [Status(text), Done(WeenieError::None)]);

    let (level, ..) = armor_of(&mut bo, cap).await;
    for suffix in ["", ", refreshing Impenetrability I"] {
        mage.cast(IMPENETRABILITY, cap).await;
        bo.pushed();
        let told = answers(&mage.ari.wake().await);
        let effect = Effect(cap, 0x8E, 0.0);
        let text = format!("You cast {name} on Cloth Cap{suffix}");
        assert_eq!(told[0], Stands(me, StanceMode::Magic), "{told:?}");
        assert_eq!(told[2..], [effect.clone(), Says(MAGIC, text)]);
        // Bo sees it, reads nothing, and the cap doesn't come into sight again.
        assert_eq!(answers(&bo.pushed())[..1], [effect]);
        mage.ari.wake().await;
        bo.pushed();
    }
    for player in [&mut mage.ari, &mut bo] {
        let (better, _, works, _) = armor_of(player, cap).await;
        assert_eq!((better, works), (level.map(|it| it + 20), vec![51]));
    }

    // It can be gone before the spell works.
    mage.cast(IMPENETRABILITY, cap).await;
    bo.send(put(cap, mage.test.ari + 1, 0)).await;
    let told = answers(&mage.ari.wake().await);
    assert!(magic_texts(&told).is_empty(), "{told:?}");
    assert_eq!(armor_of(&mut bo, cap).await.2, [51]);
}

/// Their client may not say that they did.
#[tokio::test]
async fn casters_turn_to_what_lies_behind_them_once() {
    let (mut mage, ..) = Mage::facing_bo(healthy(400), false).await;
    let cap = mage.test.give(CAP, 1).await;
    mage.ari.send(drop_item(cap)).await;
    let [x, y, z] = SPAWN;
    mage.ari.send(stand_at(2, [x, y + 1.0, z])).await;
    assert_eq!(mage.cast(IMPENETRABILITY, cap).await, [Turns(mage.me, cap)]);
    while mage.ari.conn.wakes_in().is_some() {
        mage.ari.wake().await;
    }
    let told = mage.cast(IMPENETRABILITY, cap).await;
    assert!(matches!(told[0], Words(..)), "{told:?}");
}

/// Also if they do nothing else with their items.
#[tokio::test]
async fn spells_run_out_on_items_that_someone_just_got() {
    for is_traded in [false, true] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
        let cap = mage.test.give(CAP, 1).await;
        mage.cast_whole(IMPENETRABILITY, cap).await;
        if is_traded {
            let told = tell(&mut mage.ari, trading::open(id)).await;
            let [Told::TradeStarts(_, _, stamp)] = told[..] else {
                panic!("{told:?}");
            };
            mage.ari.send(trading::offer(cap)).await;
            mage.test.server.wait(2);
            mage.ari.send(trading::accept(stamp, &[cap], &[])).await;
            bo.pushed();
            bo.send(trading::accept(stamp, &[], &[cap])).await;
        } else {
            mage.ari.send(give(id, cap, 1)).await;
            bo.pushed();
        }
        assert_eq!(armor_of(&mut bo, cap).await.2, [51], "{is_traded}");

        let mut told = Vec::new();
        for _ in 0..37 {
            mage.test.server.wait(50);
            told.extend(answers(&bo.send(loaded()).await));
            if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
                told.extend(answers(&bo.woken().await));
            }
        }
        assert_eq!(
            magic_texts(&told),
            ["The spell Impenetrability I on Cloth Cap has expired."],
            "{is_traded}"
        );
        assert_eq!(armor_of(&mut bo, cap).await.2, [0; 0], "{is_traded}");
    }
}

/// Spells that harm an item: which, their names, what the target holds, the words and the effect.
const HARMFUL: [(u32, &str, u32, &str, i32); 4] = [
    (BRITTLEMAIL, "Brittlemail I", BUCKLER, "Equin Quasith", 0x8F),
    (BLOOD_LOATHER, "Blood Loather I", AXE, "Equin Aeril", 0x3A),
    (LURE_BLADE, "Lure Blade I", AXE, "Equin Aeguz", 0x3E),
    (LURE_BLADE, "Lure Blade I", WAND, "Equin Aeguz", 0x3E),
];

/// Where someone holds that.
fn slots_of(class: u32) -> EquipMask {
    match class {
        BUCKLER => EquipMask::SHIELD,
        WAND => EquipMask::WAND,
        _ => HAND,
    }
}

/// The texts and errors are from the captures. In 162 of them, someone read "X cast Blood Loather VI
/// on your Stick" or the like. What spells do at level I is from the client's data and ACE.
#[tokio::test]
async fn killers_can_harm_each_others_items() {
    for (spell, name, class, words, script) in HARMFUL {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
        let me = mage.me;
        let begins = [
            Words(me, words.into()),
            Gesture(me, Command::MagicEnchantItem),
        ];
        // Bo's hands are empty at first.
        assert_eq!(mage.cast(spell, id).await, begins, "{name}");
        bo.pushed();
        let told = mage.ari.wake().await;
        let error = WeenieErrorWithString::HasNoSpellTargets;
        assert_eq!(refusals(&told), [(error, "Bo".to_string())], "{name}");
        let error = WeenieErrorWithString::YouHaveNoTargetsForSpellOf;
        assert_eq!(refusals(&bo.pushed()), [(error, "Ari".to_string())]);
        mage.ari.wake().await;

        let item = mage.test.give_to("Bo", class, 1).await;
        let label = match class {
            AXE => "Brogord's Axe",
            WAND => "Training Wand",
            _ => "Buckler",
        };
        bo.send(wear(item, slots_of(class))).await;
        mage.ari.pushed();
        let before = appraise(&mut mage.ari, item).await;
        // Also when the caster selected the item itself, as most did in the captures.
        for (target, mana, suffix) in [
            (id, 30, String::new()),
            (item, 20, format!(", refreshing {name}")),
        ] {
            mage.cast(spell, target).await;
            bo.pushed();
            let effect = Effect(item, script, 0.0);
            let lands = [
                Vital(CurVitalId::CurrentMana, mana),
                effect.clone(),
                Says(MAGIC, format!("You cast {name} on {label}{suffix}")),
                Stands(me, StanceMode::Magic),
            ];
            assert_eq!(mage.wait(0.59).await, lands);
            let text = format!("Ari cast {name} on your {label}{suffix}");
            let told = answers(&bo.pushed());
            assert_eq!(told[..2], [effect, Says(MAGIC, text)], "{told:?}");
            assert_eq!(mage.wait(0.98).await, [Done(WeenieError::None)]);
        }

        // Both see what's worse, which isn't highlighted as better.
        for player in [&mut mage.ari, &mut bo] {
            let info = appraise(player, item).await;
            let works = info.spell_book.as_ref().unwrap();
            let works = works.list.iter().filter(|it| it.layer == 0x8000);
            let works: Vec<_> = works.map(|it| u32::from(it.id.0)).collect();
            assert_eq!(works, [spell]);
            let none = WeaponHighlightMask::empty();
            if spell == BRITTLEMAIL {
                let level = |info: &ItemSetAppraiseInfo| {
                    let ints = info.int_properties.as_ref().unwrap();
                    ints.table[&PropertyInt::ArmorLevel]
                };
                assert_eq!(level(&info), level(&before) - 20);
                let changed = Some(ArmorHighlightMask::ARMOR_LEVEL);
                assert_eq!(info.armor_highlight, changed);
                assert_eq!(info.armor_color, Some(ArmorHighlightMask::empty()));
            } else if spell == BLOOD_LOATHER {
                let damage =
                    |info: &ItemSetAppraiseInfo| info.weapon_profile.as_ref().unwrap().damage;
                assert_eq!(damage(&info), damage(&before) - 2);
                assert_eq!(info.weapon_highlight, Some(WeaponHighlightMask::DAMAGE));
                assert_eq!(info.weapon_color, Some(none));
            } else {
                let defense = |info: &ItemSetAppraiseInfo| {
                    let floats = info.float_properties.as_ref().unwrap();
                    floats.table[&PropertyFloat::WeaponDefense]
                };
                assert!((defense(&before) - defense(&info) - 0.03).abs() < 1e-6);
                let changed = Some(WeaponHighlightMask::MELEE_DEFENSE);
                assert_eq!(info.weapon_highlight, changed);
                assert_eq!(info.weapon_color, Some(none));
            }
        }

        // It's over after a minute, which only the owner reads.
        let mut told = Vec::new();
        for _ in 0..7 {
            mage.test.server.wait(10);
            told.extend(answers(&bo.send(loaded()).await));
            if bo.conn.wakes_in().is_some_and(|time| time.is_zero()) {
                told.extend(answers(&bo.woken().await));
            }
        }
        let text = format!("The spell {name} on {label} has expired.");
        assert_eq!(magic_texts(&told), [text]);
        assert_eq!(appraise(&mut bo, item).await.spell_book, None);
    }
}

/// Both rules are from ACE: the weapon in the right hand comes first, unless the caster selected the
/// other one, and wands do no damage that a spell could change.
#[tokio::test]
async fn only_one_weapon_is_harmed_and_no_wand_loses_damage() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
    let wand = mage.test.give_to("Bo", WAND, 1).await;
    bo.send(wear(wand, EquipMask::WAND)).await;
    mage.ari.pushed();
    mage.cast(BLOOD_LOATHER, id).await;
    let told = mage.ari.wake().await;
    let error = WeenieErrorWithString::HasNoSpellTargets;
    assert_eq!(refusals(&told), [(error, "Bo".to_string())]);
    mage.ari.wake().await;
    bo.send(put(wand, id, 0)).await;

    let left = mage.test.give_to("Bo", DAGGER, 1).await;
    let right = mage.test.give_to("Bo", DAGGER, 1).await;
    bo.send(wear(right, HAND)).await;
    bo.send(wear(left, EquipMask::SHIELD)).await;
    mage.ari.pushed();
    for (target, both) in [(id, false), (left, true)] {
        mage.cast_whole(BLOOD_LOATHER, target).await;
        assert!(appraise(&mut bo, right).await.spell_book.is_some());
        assert_eq!(appraise(&mut bo, left).await.spell_book.is_some(), both);
    }
}

/// In the captures, the text had the name of the item, about 45 of 45 times, and the sound came from
/// the item too. That the holder's Magic Defense counts is from ACE.
#[tokio::test]
async fn an_item_can_resist_with_the_magic_defense_of_its_holder() {
    let mut stats = healthy(400);
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 100_000;
    }
    let (mut mage, mut bo, id) = Mage::facing_bo(stats, true).await;
    let shield = mage.test.give_to("Bo", BUCKLER, 1).await;
    bo.send(wear(shield, EquipMask::SHIELD)).await;
    mage.ari.pushed();
    mage.cast(BRITTLEMAIL, id).await;
    bo.pushed();
    let expected = [
        Vital(CurVitalId::CurrentMana, 40),
        Says(MAGIC, "Buckler resists your spell".into()),
        Stands(mage.me, StanceMode::Magic),
        Sound(shield, Sound::ResistSpell),
    ];
    assert_eq!(mage.wait(0.59).await, expected);
    let told = answers(&bo.pushed());
    assert_eq!(magic_texts(&told), ["You resist the spell cast by Ari"]);
    assert!(
        told.contains(&Sound(shield, Sound::ResistSpell)),
        "{told:?}"
    );
    assert_eq!(armor_of(&mut bo, shield).await.2, [0; 0]);
}

/// That's from ACE (`IsInvalidTarget` in `Player_Magic.cs`): what someone wears resists with their
/// own Magic Defense, and nothing else resists.
#[tokio::test]
async fn players_can_harm_their_own_items_and_those_on_the_ground() {
    let (mut mage, mut bo, _) = Mage::facing_bo(healthy(400), false).await;
    let name = "Brittlemail I";
    let [held, carried, lying] = [
        mage.test.give(BUCKLER, 1).await,
        mage.test.give(BUCKLER, 1).await,
        mage.test.give_to("Bo", BUCKLER, 1).await,
    ];
    mage.ari.send(wear(held, EquipMask::SHIELD)).await;
    bo.send(drop_item(lying)).await;
    mage.ari.pushed();
    bo.pushed();
    // Bo sees it on what's in a hand or on the ground.
    for (item, bo_sees) in [(held, true), (carried, false), (lying, true)] {
        let told = mage.cast_whole(BRITTLEMAIL, item).await;
        let text = format!("You cast {name} on Buckler");
        assert_eq!(magic_texts(&told), [text]);
        assert!(told.contains(&Effect(item, 0x8F, 0.0)), "{told:?}");
        let info = appraise(&mut mage.ari, item).await;
        let changed = Some(ArmorHighlightMask::ARMOR_LEVEL);
        assert_eq!(info.armor_highlight, changed);
        assert_eq!(info.armor_color, Some(ArmorHighlightMask::empty()));
        let seen = answers(&bo.pushed());
        assert_eq!(seen.contains(&Effect(item, 0x8F, 0.0)), bo_sees, "{seen:?}");
    }
}

#[tokio::test]
async fn a_weapons_own_numbers_its_holders_auras_and_spells_on_it_count_together() {
    let change = |spell: &mut SpellRecord| {
        (spell.loss, spell.mana) = (0.0, 1);
        match u32::from(spell.id) {
            BLOOD_LOATHER => spell.points = -5.0,
            LURE_BLADE => spell.points = -0.01,
            _ => {}
        }
    };
    let store = MemoryStore::new().with_spells(spells(change));
    let mut mage = Mage::with(wizard(), store, &[]).await;
    mage.ari.log_off().await;
    let own = Values {
        damage: Some(31),
        melee_defense: Some(5),
        ..Values::default()
    };
    let mut items = vec![NewItem::new(WAND, 1), special(AXE, own)];
    items.extend(COMPONENTS.map(|(class, amount)| NewItem::new(class, amount as u16)));
    let ids = mage.test.fill(&items).await;
    let (wand, axe, me) = (ids[0], ids[1], mage.me);
    mage.ari.enter(me).await;
    for message in [
        loaded(),
        stand_at(1, SPAWN),
        wear(wand, EquipMask::WAND),
        change_mode(CombatMode::MAGIC),
    ] {
        mage.ari.send(message).await;
    }
    let numbers = |info: &ItemSetAppraiseInfo| {
        let floats = &info.float_properties.as_ref().unwrap().table;
        let defense = floats[&PropertyFloat::WeaponDefense];
        let damage = info.weapon_profile.as_ref().unwrap().damage;
        (damage, (defense * 100.0).round())
    };
    let both = Some(WeaponHighlightMask::DAMAGE | WeaponHighlightMask::MELEE_DEFENSE);
    assert_eq!(numbers(&appraise(&mut mage.ari, axe).await), (31, 105.0));
    for (spell, target) in [
        (BLOOD_LOATHER, axe),
        (LURE_BLADE, axe),
        (BLOOD_DRINKER, me),
        (DEFENDER, me),
    ] {
        mage.cast_whole(spell, target).await;
    }
    let info = appraise(&mut mage.ari, axe).await;
    assert_eq!(numbers(&info), (26, 104.0), "nobody holds it");
    let none = Some(WeaponHighlightMask::empty());
    assert_eq!((info.weapon_highlight, info.weapon_color), (both, none));

    for change in [put(wand, me, 0), wear(axe, HAND)] {
        mage.ari.send(change).await;
        mage.ari.wake().await;
    }
    let info = appraise(&mut mage.ari, axe).await;
    assert_eq!(numbers(&info), (28, 107.0));
    let better = Some(WeaponHighlightMask::MELEE_DEFENSE);
    assert_eq!((info.weapon_highlight, info.weapon_color), (both, better));
}

#[tokio::test]
async fn what_someone_wears_can_resist_their_own_spell() {
    let mut stats = wizard();
    // An Item Enchantment of 100, and a much better Magic Defense
    for attribute in [4, 5] {
        stats.attributes[attribute].innate = 200;
    }
    stats.gain_experience(1_000_000_000);
    let defense = skills::info(SkillId::MagicDefense as u32).unwrap();
    stats.raise_skill(defense, 900_000_000).unwrap();
    let mut mage = Mage::ready(stats, &[]).await;
    let shield = mage.test.give(BUCKLER, 1).await;
    mage.ari.send(wear(shield, EquipMask::SHIELD)).await;
    let mut bo = mage.watcher().await;
    // It can always go wrong.
    for _ in 0..10 {
        bo.pushed();
        let told = mage.cast_whole(BRITTLEMAIL, shield).await;
        let texts = magic_texts(&told);
        if texts.contains(&"Buckler resists your spell") {
            let sounds = told
                .iter()
                .filter(|it| **it == Sound(shield, Sound::ResistSpell));
            assert_eq!(sounds.count(), 1, "{told:?}");
            assert!(!told.iter().any(|it| matches!(it, Effect(_, 0x8F, _))));
            let seen = answers(&bo.pushed());
            assert!(
                seen.contains(&Sound(shield, Sound::ResistSpell)),
                "{seen:?}"
            );
            return;
        }
    }
    panic!("it never resisted");
}

/// As after any fight, neither can recall right away.
#[tokio::test]
async fn harming_someones_item_counts_as_a_fight() {
    for harms in [false, true] {
        let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), true).await;
        let shield = mage.test.give_to("Bo", BUCKLER, 1).await;
        bo.send(wear(shield, EquipMask::SHIELD)).await;
        mage.ari.pushed();
        if harms {
            mage.cast_whole(BRITTLEMAIL, id).await;
        }
        for player in [&mut mage.ari, &mut bo] {
            player.pushed();
            let recall = action(GameAction::CharacterTeleToLifestone, &[]);
            let told = answers(&player.send(recall).await);
            let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
            assert_eq!(told.contains(&refused), harms, "{told:?}");
        }
    }
}

/// As with other harmful spells, only killers can do that to others, and nobody to all that they
/// wear. The texts are those for other spells.
#[tokio::test]
async fn items_are_only_harmed_if_they_belong_to_another_killer() {
    let (mut mage, mut bo, id) = Mage::facing_bo(healthy(400), false).await;
    let shield = mage.test.give_to("Bo", BUCKLER, 1).await;
    bo.send(wear(shield, EquipMask::SHIELD)).await;
    let own = mage.test.give(BUCKLER, 1).await;
    mage.ari.send(wear(own, EquipMask::SHIELD)).await;
    mage.ari.pushed();
    let wrong = |spell: &str, name: &str| {
        let text = format!("{spell} cannot be cast on {name}.");
        [Status(text), Done(WeenieError::None)]
    };
    let me = mage.me;
    let told = mage.cast(BRITTLEMAIL, me).await;
    assert_eq!(told, wrong("Brittlemail I", "Ari"));
    for item in [own, shield] {
        let told = mage.cast(BLOOD_LOATHER, item).await;
        assert_eq!(told, wrong("Blood Loather I", "Buckler"));
    }

    for target in [id, shield] {
        mage.cast(BRITTLEMAIL, target).await;
        bo.pushed();
        let told = mage.ari.wake().await;
        let error = WeenieErrorWithString::YouFailToAffectYouAreNotPK;
        assert_eq!(refusals(&told), [(error, "Bo".to_string())]);
        let error = WeenieErrorWithString::FailsToAffectYouTheyAreNotPK;
        assert_eq!(refusals(&bo.pushed()), [(error, "Ari".to_string())]);
        mage.ari.wake().await;
    }
    assert_eq!(armor_of(&mut bo, shield).await.2, [0; 0]);
}

/// Of the monsters here, only the Small Shadow Child holds something.
#[tokio::test]
async fn spells_harm_the_weapon_of_a_monster() {
    let [.., child, _] = temporary();
    let child = MonsterRecord {
        spells: Vec::new(),
        magic_defense: 0,
        melee_attack: 0,
        cell: 0xA9B4_0019,
        x: SPAWN[0],
        y: SPAWN[1] + 4.0,
        z: SPAWN[2],
        ..child
    };
    let mut mage = Mage::ready(wizard(), std::slice::from_ref(&child)).await;
    let mut bow = None;
    for (target, suffix) in [(Some(child.id), ""), (None, ", refreshing Blood Loather I")] {
        let target = target.or(bow).unwrap();
        let told = mage.cast_whole(BLOOD_LOATHER, target).await;
        let text = format!("You cast Blood Loather I on Yumi{suffix}");
        assert_eq!(magic_texts(&told), [text]);
        let mut effects = told.iter().filter_map(|it| match it {
            Effect(on, 0x3A, 0.0) => Some(*on),
            _ => None,
        });
        bow = effects.next();
        assert_ne!(bow, Some(child.id));
    }
    mage.cast(BRITTLEMAIL, child.id).await;
    let mut told = Vec::new();
    while refusals(&told).is_empty() {
        assert!(mage.ari.conn.wakes_in().is_some(), "{told:?}");
        told.extend(mage.ari.wake().await);
    }
    let error = WeenieErrorWithString::HasNoSpellTargets;
    assert_eq!(refusals(&told), [(error, "Small Shadow Child".to_string())]);
}

/// Someone who knows no spell and no magic, but enough Arcane Lore for the staff, which is a third
/// of the focus.
fn layman() -> CharacterStats {
    let mut stats = CharacterStats::new();
    stats.attributes[4].innate = 400;
    stats
}

fn use_on(item: u32, target: u32) -> Vec<u8> {
    action(GameAction::InventoryUseWithTargetEvent, &[item, target])
}

impl Mage {
    /// With the Staff of Frost in the hand, which has this much mana then, and no components.
    async fn with_staff(stats: CharacterStats, store: MemoryStore, mana: u32) -> Self {
        let mut mage = Self::with(stats, store, &[]).await;
        // Putting it on takes a point.
        let values = Values {
            mana: Some(mana + 1),
            ..staff_of_frost()
        };
        let staff = mage.test.fill(&[special(STAFF, values)]).await[0];
        mage.ari.send(put(mage.wand, mage.me, 0)).await;
        mage.ari.send(wear(staff, EquipMask::WAND)).await;
        mage.wand = staff;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();
        mage
    }

    async fn use_staff(&mut self, target: u32) -> Vec<Answer> {
        self.send(use_on(self.wand, target)).await
    }
}

/// The order is that of the only captured cast with this kind of staff, and of those with other
/// wands. Nobody says words, and nothing but the staff's mana is
/// used up.
#[tokio::test]
async fn a_staff_casts_a_spell_of_its_own() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 520).await;
    let mut bo = mage.watcher().await;
    let me = mage.me;
    let gesture = [Gesture(me, Command::UseMagicStaff)];
    assert_eq!(Command::UseMagicStaff as u32, 0xE0);
    assert_eq!(mage.use_staff(monster.id).await, gesture);
    assert_eq!(answers(&bo.pushed()), gesture);

    let told = mage.wait(1.8).await;
    let [Stands(..), Flies(bolt), Effect(..)] = told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(told[0], Stands(me, StanceMode::Magic));
    assert_eq!(told[2], Effect(bolt, 4, 0.0));
    let seen = answers(&bo.pushed());
    assert!(told.iter().all(|it| seen.contains(it)), "{seen:?}");
    // Two and a half times the 5 of the spell, rounded down
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, 508);

    // The next one has to wait. In the captures, it was only told that it's done.
    let busy = [Done(WeenieError::YoureTooBusy)];
    assert_eq!(mage.use_staff(monster.id).await, busy);
    let mut told = Vec::new();
    while !told.contains(&Done(WeenieError::None)) {
        assert!(mage.ari.conn.wakes_in().is_some(), "{told:?}");
        told.extend(answers(&mage.ari.wake().await));
    }
    // Chance decides which of these.
    let arrives = |it: &Answer| {
        let ends = [" points with Frost Bolt I.", " resists your spell"];
        matches!(it, Says(MAGIC, text) if ends.iter().any(|end| text.ends_with(end)))
    };
    assert!(told.iter().any(arrives), "{told:?}");
    assert_eq!(mage.use_staff(monster.id).await, gesture);
}

#[tokio::test]
async fn a_plain_staff_casts_nothing() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with(layman(), store, &[]).await;
    let plain = Values {
        workmanship: Some(1),
        ..Values::default()
    };
    let staff = mage.test.fill(&[special(STAFF, plain)]).await[0];
    mage.ari.send(put(mage.wand, mage.me, 0)).await;
    mage.ari.send(wear(staff, EquipMask::WAND)).await;
    mage.wand = staff;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let told = mage.use_staff(monster.id).await;
    assert!(matches!(told[..], [.., Done(_)]), "{told:?}");
    let casts = |it: &Answer| matches!(it, Gesture(..) | Turns(..) | Flies(_));
    assert!(!told.iter().any(casts), "{told:?}");
}

/// Both the spells that someone knows and the one that the wand has. Without it, a critical hit
/// does half as much again at most.
#[tokio::test]
async fn an_imbued_wand_makes_critical_bolts_stronger() {
    for uses_staff in [false, true] {
        let monster = MonsterRecord {
            health: 1_000_000,
            ..dummy()
        };
        let mut stats = wizard();
        stats.vitals[2].current = 4000;
        let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
        let mut mage = Mage::with(stats, store, &[]).await;
        let staff = Values {
            max_mana: Some(10_000),
            imbue: Some(2),
            ..staff_of_frost()
        };
        let mut items = vec![special(STAFF, staff)];
        items.extend(COMPONENTS.map(|(class, amount)| NewItem::new(class, amount as u16)));
        let staff = mage.test.fill(&items).await[0];
        mage.ari.send(put(mage.wand, mage.me, 0)).await;
        mage.ari.send(wear(staff, EquipMask::WAND)).await;
        mage.wand = staff;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        mage.ari.pushed();

        let (mut hits, mut critical) = (Vec::new(), Vec::new());
        // Only 1 in 20 is critical.
        for _ in 0..1000 {
            let mut told = match uses_staff {
                true => mage.use_staff(monster.id).await,
                false => mage.cast(FLAME_BOLT, monster.id).await,
            };
            told.extend(mage.pass(6));
            while mage.ari.conn.wakes_in().is_some_and(|it| it.as_secs() < 3) {
                told.extend(answers(&mage.ari.wake().await));
            }
            for text in told.iter().filter_map(|it| match it {
                Says(MAGIC, text) => Some(text),
                _ => None,
            }) {
                let Some((before, rest)) = text.split_once(" for ") else {
                    continue;
                };
                let damage: u32 = rest.split(' ').next().unwrap().parse().unwrap();
                match before.starts_with("Critical hit!") {
                    true => critical.push(damage),
                    false => hits.push(damage),
                }
            }
            if hits.len() > 20 && critical.len() > 1 {
                break;
            }
        }
        let most = hits.iter().max().unwrap();
        assert!(critical.len() > 1, "{hits:?}");
        assert!(
            critical.iter().all(|it| *it > most * 2),
            "{hits:?} {critical:?}"
        );
    }
}

/// As in ACE, War and Void Magic also get in each other's way if one of them is from a wand. The
/// wand pays for its spell that fizzles, and the character for their own.
#[tokio::test]
async fn the_spell_of_a_staff_gets_in_the_way_of_void_magic() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
    let mut stats = warlock();
    stats.attributes[4].innate = 400;
    let mut mage = Mage::with_staff(stats, store, 520).await;
    for (class, count) in COMPONENTS {
        mage.test.give(class, count).await;
    }
    let fizzled = Error(WeenieError::YourSpellFizzled);
    mage.use_staff(monster.id).await;
    let mut told = Vec::new();
    while !told.contains(&Done(WeenieError::None)) {
        told.extend(answers(&mage.ari.wake().await));
    }
    assert!(!told.contains(&fizzled), "{told:?}");
    let left = mana_of(&mut mage.ari, mage.wand).await;

    let (begins, told) = throw(&mut mage, NETHER_BOLT, monster.id).await;
    let text = "The Elemental energies permeating your blood cause this Void magic to fail.";
    assert_eq!(begins[0], Says(MAGIC, text.into()), "{begins:?}");
    assert!(told.contains(&fizzled), "{told:?}");
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, left);

    mage.pass(5);
    let (_, told) = throw(&mut mage, NETHER_BOLT, monster.id).await;
    assert!(!told.contains(&fizzled), "{told:?}");
    let left = mana_of(&mut mage.ari, mage.wand).await;
    let text = "The Nether energies permeating your blood cause this War magic to fail.";
    let begins = [
        Says(MAGIC, text.into()),
        Gesture(mage.me, Command::UseMagicStaff),
    ];
    assert_eq!(mage.use_staff(monster.id).await, begins);
    let mut told = Vec::new();
    while !told.contains(&Done(WeenieError::None)) {
        told.extend(answers(&mage.ari.wake().await));
    }
    assert!(told.contains(&fizzled), "{told:?}");
    let is_own = |it: &Answer| matches!(it, Vital(CurVitalId::CurrentMana, _));
    assert!(!told.iter().any(is_own), "{told:?}");
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, left - 5);
}

/// What the staff lost is stored, and it goes on using mana from there.
#[tokio::test]
async fn the_mana_of_a_staff_stays_used() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 100).await;
    mage.use_staff(monster.id).await;
    mage.ari.wake().await;
    mage.ari.log_off().await;
    let mut ari = mage.test.play().await;
    assert_eq!(mana_of(&mut ari, mage.wand).await, 88);
    mage.test.server.wait(40);
    assert_eq!(mana_of(&mut ari, mage.wand).await, 87);
}

/// How far it goes depends on the staff, not on who holds it: without skill, it's 30 m.
#[tokio::test]
async fn the_spell_of_a_staff_is_as_good_as_its_spellcraft() {
    let monster = MonsterRecord {
        cell: 0xA9B4_001A,
        y: SPAWN[1] + 35.0,
        ..dummy()
    };
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 100).await;
    let gesture = [Gesture(mage.me, Command::UseMagicStaff)];
    assert_eq!(mage.use_staff(monster.id).await, gesture);
}

#[tokio::test]
async fn a_staff_needs_enough_mana_for_its_spell() {
    let monster = far_dummy();
    let store = || MemoryStore::new().with_monsters(vec![monster.clone()]);
    let no_mana = [
        Error(WeenieError::ItemDoesntHaveEnoughMana),
        Done(WeenieError::None),
    ];
    let mut mage = Mage::with_staff(layman(), store(), 11).await;
    assert_eq!(mage.use_staff(monster.id).await, no_mana);
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, 11);

    // The last of it works too, and then the player hears that it's gone.
    let mut mage = Mage::with_staff(layman(), store(), 12).await;
    mage.use_staff(monster.id).await;
    let mut told = answers(&mage.ari.wake().await);
    while mage.ari.conn.wakes_in().is_some() && !told.contains(&Done(WeenieError::None)) {
        told.extend(answers(&mage.ari.wake().await));
    }
    assert!(told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
    let is_out = Says(MAGIC, "Your Staff is out of Mana.".into());
    assert!(told.contains(&is_out), "{told:?}");
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, 0);
    assert_eq!(mage.use_staff(monster.id).await, no_mana);
}

/// Someone who has the staff selected sees the bar of its mana go down.
#[tokio::test]
async fn casters_see_what_a_spell_took_from_the_staff_that_they_look_at() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 100).await;
    mage.ari.send(query(mage.wand)).await;
    mage.use_staff(monster.id).await;
    let received = mage.ari.wake().await;
    assert_eq!(share(&received), [(mage.wand, 88.0 / 521.0)]);
}

#[tokio::test]
async fn a_staff_needs_arcane_lore_and_the_stance_for_magic() {
    let monster = far_dummy();
    let store = || MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(CharacterStats::new(), store(), 100).await;
    let too_low = [
        Error(WeenieError::YourArcaneLoreIsTooLowToUseMagic),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.use_staff(monster.id).await, too_low);

    let mut mage = Mage::with_staff(layman(), store(), 100).await;
    let wrong = [
        Status("Frost Bolt I cannot be cast on Ari.".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.use_staff(mage.me).await, wrong);
    mage.send(change_mode(CombatMode::NON_COMBAT)).await;
    let unprepared = [Done(WeenieError::YouAreUnpreparedToCastASpell)];
    assert_eq!(mage.use_staff(monster.id).await, unprepared);
    // The text is ACE's.
    mage.ari.send(put(mage.wand, mage.me, 0)).await;
    let not_held = [
        Status("You must wield the Staff to use it.".into()),
        Done(WeenieError::None),
    ];
    assert_eq!(mage.use_staff(monster.id).await, not_held);
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, 100);
}

/// As with other items that are used up or lose something
#[tokio::test]
async fn a_staff_that_is_offered_in_a_trade_casts_nothing() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 100).await;
    let id = mage.test.server.add("bo", "Bo").await;
    let _bo = mage.test.server.enter("bo", id).await;
    mage.send(trading::open(id)).await;
    mage.send(trading::offer(mage.wand)).await;
    let refused = [Done(WeenieError::TradeItemBeingTraded)];
    assert_eq!(mage.use_staff(monster.id).await, refused);
    mage.send(trading::close()).await;
    assert_ne!(mage.use_staff(monster.id).await, refused);
}

/// As with other spells, that also gives experience at once.
#[tokio::test]
async fn mana_conversion_makes_the_spell_of_a_staff_cheaper() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(thrifty(), store, 100).await;
    let begun = mage.use_staff(monster.id).await;
    let practiced = Other(S2CMessage::QualitiesPrivateUpdateSkill as u32);
    assert!(begun.contains(&practiced), "{begun:?}");
    mage.ari.wake().await;
    let left = mana_of(&mut mage.ari, mage.wand).await;
    assert!((89..100).contains(&left), "{left}");
}

/// As when the caster puts another wand away. The mana is lost, as in ACE.
#[tokio::test]
async fn the_spell_of_a_staff_fizzles_once_its_put_away() {
    let monster = far_dummy();
    let store = MemoryStore::new().with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with_staff(layman(), store, 100).await;
    mage.use_staff(monster.id).await;
    mage.send(put(mage.wand, mage.me, 0)).await;
    let fizzled = Error(WeenieError::YourSpellFizzled);
    let mut told = Vec::new();
    while !told.contains(&fizzled) {
        assert!(mage.ari.conn.wakes_in().is_some(), "{told:?}");
        told.extend(answers(&mage.ari.wake().await));
    }
    assert!(!told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
    assert_eq!(mana_of(&mut mage.ari, mage.wand).await, 88);
}

/// The effect of each tick of a curse: `HealthDownVoid` in ACE's `PlayScript`.
const TICK: i32 = 0xA7;

impl Mage {
    /// Cast the first Destructive Curse. In the captures, the effect on the target was as strong as
    /// for other spells of level I. Returns what the caster is told when it works.
    async fn curse(&mut self, target: u32) -> Vec<Answer> {
        let me = self.me;
        let begins = [
            Words(me, "Slavu Bor".into()),
            Gesture(me, Command::MagicHarm),
        ];
        assert_eq!(self.cast(DESTRUCTIVE_CURSE, target).await, begins);
        self.wait(0.49).await
    }
}

/// After how many seconds there were ticks on `target`, as this player sees them, and what else
/// the player is told.
async fn ticks(
    server: &Server,
    player: &mut Player,
    target: u32,
    seconds: u32,
) -> (Vec<f64>, Vec<Answer>) {
    let mut ticks = Vec::new();
    let mut others = Vec::new();
    for step in 1..=seconds * 10 {
        server.wait_millis(100);
        server.world.expire(server.now());
        let mut told = answers(&player.pushed());
        if player.conn.wakes_in().is_some_and(|time| time.is_zero()) {
            told.extend(answers(&player.woken().await));
        }
        for told in told {
            if told == Effect(target, TICK, 1.0) {
                ticks.push(f64::from(step) / 10.0);
            } else {
                others.push(told);
            }
        }
    }
    (ticks, others)
}

fn is_every_five_seconds(ticks: &[f64]) -> bool {
    let is_five = |pair: &[f64]| (4.8..=5.2).contains(&(pair[1] - pair[0]));
    ticks.windows(2).all(is_five)
}

fn periodic(damage: u32) -> Answer {
    Says(
        MAGIC,
        format!("You receive {damage} points of periodic nether damage."),
    )
}

/// It has a tick on each beat of the target, up to the first one after its end. In the captures,
/// the caster read nothing about them.
#[tokio::test]
async fn a_curse_hurts_a_monster_again_and_again() {
    // It takes 56.
    for (health, survives) in [(57, true), (56, false)] {
        let monster = MonsterRecord { health, ..dummy() };
        let id = monster.id;
        let mut mage = Mage::ready(warlock(), &[monster]).await;
        let told = mage.curse(id).await;
        let expected = [
            Vital(CurVitalId::CurrentMana, 890),
            Says(
                MAGIC,
                "You cast Destructive Curse I on Drudge Skulker".into(),
            ),
            Stands(mage.me, StanceMode::Magic),
            Effect(id, TICK, 0.0),
        ];
        assert_eq!(told, expected);
        let (ticks, others) = ticks(&mage.test.server, &mut mage.ari, id, 45).await;
        assert_eq!(ticks.len(), 7, "{ticks:?}");
        assert!(
            ticks[0] <= 5.2 && is_every_five_seconds(&ticks),
            "{ticks:?}"
        );
        assert_eq!(others.contains(&Dies(id)), !survives, "{others:?}");
        let is_text = |it: &Answer| matches!(it, Says(..) | Kills(_));
        assert!(!others.iter().any(is_text), "{others:?}");
    }
}

/// Another player takes half of it, and everyone's health comes back meanwhile. In the captures, the
/// client heard right after the last tick that the curse ended: 3,575 of 3,576 times.
#[tokio::test]
async fn a_curse_hurts_a_player_until_the_tick_after_its_end() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    // The curse begins between two beats.
    mage.pass(2);
    bo.pushed();
    mage.curse(id).await;
    let stats = mage.test.store.inner.get_stats(id).await.unwrap();
    let stored = serde_json::to_value(stats.unwrap().enchantments).unwrap();
    assert_eq!(stored["spells"][0]["caster_name"], "Ari");
    let expected = [
        Effect(id, TICK, 0.0),
        Enchanted(DESTRUCTIVE_CURSE, 30.0, 0.0),
        Says(MAGIC, "Ari cast Destructive Curse I on you".into()),
    ];
    let seen = answers(&bo.pushed());
    assert_eq!(seen[1..4], expected, "{seen:?}");
    let (ticks, others) = ticks(&mage.test.server, &mut bo, id, 45).await;
    assert_eq!(ticks.len(), 7, "{ticks:?}");
    assert!(is_every_five_seconds(&ticks), "{ticks:?}");
    let texts = others.iter().filter(|it| matches!(it, Says(..)));
    assert_eq!(texts.collect::<Vec<_>>(), vec![&periodic(4); 7]);
    // Health first, then the text.
    let first = others.iter().position(|it| *it == periodic(4)).unwrap();
    assert_eq!(others[first - 1], Vital(CurVitalId::CurrentHealth, 396));
    let end = others
        .iter()
        .position(|it| *it == Expired(DESTRUCTIVE_CURSE));
    let last = others.iter().rposition(|it| *it == periodic(4));
    assert!(end.is_some() && end > last, "{others:?}");
}

/// ACE stops then, but in the captures, 224 of 224 went on.
#[tokio::test]
async fn a_curse_goes_on_without_its_caster() {
    let monster = dummy();
    let id = monster.id;
    let mage = Mage::ready(warlock(), &[monster]).await;
    let (mut mage, mut bo, _) = mage.meet_bo(healthy(400), false).await;
    mage.curse(id).await;
    mage.wait(1.25).await;
    mage.ari.log_off().await;
    bo.pushed();
    let (ticks, _) = ticks(&mage.test.server, &mut bo, id, 45).await;
    assert!(
        ticks.len() >= 5 && is_every_five_seconds(&ticks),
        "{ticks:?}"
    );
}

/// The next cast has a time of its own, but the beat stays.
#[tokio::test]
async fn the_same_curse_again_goes_on_with_the_beat() {
    let monster = dummy();
    let id = monster.id;
    let mut mage = Mage::ready(warlock(), &[monster]).await;
    mage.curse(id).await;
    // There's no beat while the second one is cast, about 4 seconds before the next.
    let mut all = Vec::new();
    let mut seconds = 0;
    while all.len() < 2 {
        let (more, _) = ticks(&mage.test.server, &mut mage.ari, id, 1).await;
        all.extend(more.iter().map(|it| it + f64::from(seconds)));
        seconds += 1;
    }
    let told = mage.curse(id).await;
    let text = "You cast Destructive Curse I on Drudge Skulker, refreshing Destructive Curse I";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
    let (later, _) = ticks(&mage.test.server, &mut mage.ari, id, 45).await;
    assert_eq!(later.len(), 7, "{later:?}");
    assert!(is_every_five_seconds(&later), "{later:?}");
    // The first part of the second cast took 0.49 seconds.
    let start = f64::from(seconds) + 0.49;
    all.extend(later.iter().map(|it| it + start));
    assert!(is_every_five_seconds(&all), "{all:?}");
}

/// Hosts only look at the beats now and then, and the old curse is gone by then.
#[tokio::test]
async fn the_same_curse_again_takes_no_tick_from_the_old_one() {
    for is_player in [false, true] {
        let monster = dummy();
        let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
        let mage = Mage::with(warlock(), store, &COMPONENTS).await;
        let (mut mage, _bo, bo_id) = mage.meet_bo(healthy(400), true).await;
        let id = if is_player { bo_id } else { monster.id };
        mage.curse(id).await;
        let mut first = Vec::new();
        while first.is_empty() {
            (first, _) = ticks(&mage.test.server, &mut mage.ari, id, 1).await;
        }
        // 4.7 seconds after that tick, so the next one is due during the cast.
        let (none, _) = ticks(&mage.test.server, &mut mage.ari, id, 3).await;
        assert!(none.is_empty(), "{none:?}");
        let millis = 700.0 + first[0] * 1000.0;
        mage.test.server.wait_millis(millis.round() as u64);
        mage.test.server.world.expire(mage.test.server.now());
        assert!(!answers(&mage.ari.pushed()).contains(&Effect(id, TICK, 1.0)));
        let mut told = mage.curse(id).await;
        mage.test.server.world.expire(mage.test.server.now());
        told.extend(answers(&mage.ari.pushed()));
        let is_tick = |it: &&Answer| **it == Effect(id, TICK, 1.0);
        assert_eq!(told.iter().filter(is_tick).count(), 1, "{told:?}");
        let (later, _) = ticks(&mage.test.server, &mut mage.ari, id, 45).await;
        assert_eq!(later.len(), 7, "{later:?}");
    }
}

/// While someone is offline, spells on them stand still.
#[tokio::test]
async fn a_curse_waits_for_whoever_logs_off() {
    let mut stats = healthy(400);
    let spell = spells(|_| {});
    let spell = spell
        .iter()
        .find(|it| u32::from(it.id) == DESTRUCTIVE_CURSE);
    let spell = spell.unwrap();
    let cast = serde_json::json!({
        "spell": spell.id, "layer": 1, "category": spell.category, "power": spell.power,
        "caster": 0x7A9B_4001, "duration": 30, "until": 30,
        "change": { "kind": spell.stat, "key": spell.stat_key, "points": spell.points },
    });
    let enchantments = serde_json::json!({ "vitae": 0, "spells": [cast] });
    stats.enchantments = serde_json::from_value(enchantments).unwrap();
    let test = Test::with_store(lossless(MemoryStore::new())).await;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let (before, _) = ticks(&test.server, &mut ari, test.ari, 12).await;
    assert_eq!(before.len(), 2, "{before:?}");
    ari.log_off().await;
    test.server.wait(1000);
    test.server.world.expire(test.server.now());
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let (after, others) = ticks(&test.server, &mut ari, test.ari, 45).await;
    // Logging off took some of its time.
    assert!((3..=5).contains(&after.len()), "{after:?}");
    assert!(is_every_five_seconds(&after), "{after:?}");
    assert!(others.contains(&Expired(DESTRUCTIVE_CURSE)), "{others:?}");
}

/// In the captures, 19 of 19 players who died like this got no text about who did it, but everyone
/// read that they died.
#[tokio::test]
async fn a_curse_can_kill_a_player() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(3), true).await;
    mage.curse(id).await;
    bo.pushed();
    let (ticks, others) = ticks(&mage.test.server, &mut bo, id, 6).await;
    assert_eq!(ticks.len(), 1);
    assert!(others.contains(&Dies(id)), "{others:?}");
    assert!(others.contains(&Vital(CurVitalId::CurrentHealth, 0)));
    let error = |it: &Answer| matches!(it, Error(_));
    assert!(!others.iter().any(error), "{others:?}");
    let seen = mage.ari.pushed();
    let died = S2CMessage::CombatHandlePlayerDeathEvent as u32;
    let (_, payload) = seen.iter().find(|it| it.0 == died).unwrap();
    assert_eq!(
        read::<CombatHandlePlayerDeathEvent>(payload).message,
        "Bo died!"
    );
    let kill = |it: &Answer| matches!(it, Kills(_));
    assert!(!answers(&seen).iter().any(kill), "{seen:?}");
}

/// A dispel between two ticks ends it at once.
#[tokio::test]
async fn a_dispelled_curse_has_no_more_ticks() {
    let mut stats = afflicted(healthy(400), &[DESTRUCTIVE_CURSE]);
    // Another player cast it, and that does nothing to others.
    stats.is_player_killer = true;
    let test = Test::with_store(lossless(MemoryStore::new())).await;
    test.store.inner.save_stats(test.ari, &stats).await.unwrap();
    let gem = test.give(GEM_OF_STILLNESS, 1).await;
    let mut ari = test.play().await;
    ari.send(loaded()).await;
    let (before, _) = ticks(&test.server, &mut ari, test.ari, 12).await;
    assert_eq!(before.len(), 2, "{before:?}");
    let told = answers(
        &ari.send(action(GameAction::InventoryUseEvent, &[gem]))
            .await,
    );
    let ends = Dispelled(vec![(DESTRUCTIVE_CURSE, 1)]);
    assert!(told.contains(&ends), "{told:?}");
    let (after, _) = ticks(&test.server, &mut ari, test.ari, 30).await;
    assert!(after.is_empty(), "{after:?}");
}

/// It counts as a fight when it's cast, but its ticks don't, as in ACE. So nobody has to wait for
/// its end before they can recall.
#[tokio::test]
async fn ticks_keep_nobody_from_recalling() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    mage.curse(id).await;
    bo.pushed();
    let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);

    let recall = || action(GameAction::CharacterTeleToLifestone, &[]);
    let (first, _) = ticks(&mage.test.server, &mut bo, id, 18).await;
    assert!(answers(&bo.send(recall()).await).contains(&refused));
    let (more, _) = ticks(&mage.test.server, &mut bo, id, 3).await;
    assert!(first.len() + more.len() >= 4);
    let told = answers(&bo.send(recall()).await);
    assert!(!told.contains(&refused), "{told:?}");
}

/// How much Corrosion I of `warlock` takes at a tick: 19 points, and a thousandth of that for each
/// point of their skill of 2,000 beyond the spell's power of 1, and 5% more as for every player.
const CORRODES: f32 = 19.0 * 2.999 * 1.05;

impl Mage {
    /// Throw the first Corrosion, and wait until it arrives. Returns what the caster is told then.
    async fn corrode(&mut self, target: u32) -> Vec<Answer> {
        let me = self.me;
        let begins = [
            Words(me, "Zojak Bor".into()),
            Gesture(me, Command::MagicRecoilMissile),
        ];
        assert_eq!(self.cast(CORROSION, target).await, begins);
        let told = answers(&self.ari.wake().await);
        assert!(told.iter().any(|it| matches!(it, Flies(_))), "{told:?}");
        // The next is either that it arrives or the end of the gesture.
        let mut told = Vec::new();
        while !told.iter().any(|it| matches!(it, Bursts(_))) {
            told = answers(&self.ari.wake().await);
        }
        told
    }
}

/// In the captures, it shared an object with Corruption, which was called like that of Nether Bolt:
/// 145 times. The caster read this when it hit, and no damage.
#[tokio::test]
async fn corrosion_flies_and_then_hurts_a_monster_again_and_again() {
    // It has four ticks of 60.
    for (health, survives) in [(241, true), (240, false)] {
        let monster = MonsterRecord {
            health,
            ..far_dummy()
        };
        let id = monster.id;
        let mut mage = Mage::ready(warlock(), &[monster]).await;
        mage.cast(CORROSION, id).await;
        let received = mage.ari.wake().await;
        let is_object = |it: &&Received| it.0 == S2CMessage::ItemCreateObject as u32;
        let (_, payload) = received.iter().find(is_object).unwrap();
        let object: ItemCreateObject = read(payload);
        let body = object.physics_description;
        let about = object.weenie_description;
        assert_eq!(about.name, "Nether Bolt");
        assert_eq!(about.spell_id, Some(SpellId(5332)));
        let looks = [
            about.weenie_class_id.0,
            body.setup_id.unwrap().0,
            body.sound_id.unwrap().0,
            body.physics_script_id.unwrap().0,
        ];
        assert_eq!(looks, [43344, 0x0200_1A29, 0x2000_00D6, 0x3400_00CC]);
        assert_eq!((body.scale, body.state.bits()), (None, 0x0002_8B48));
        let mana = answers(&received);
        assert!(
            mana.contains(&Vital(CurVitalId::CurrentMana, 895)),
            "{mana:?}"
        );

        let mut told = Vec::new();
        while !told.iter().any(|it| matches!(it, Bursts(_))) {
            told = answers(&mage.ari.wake().await);
        }
        let [Bursts(bolt), Effect(burst, 5, 0.0), text] = &told[..] else {
            panic!("{told:?}");
        };
        assert_eq!(bolt, burst);
        let expected = "You cast Corrosion I on Drudge Skulker";
        assert_eq!(*text, Says(MAGIC, expected.into()));
        let (ticks, others) = ticks(&mage.test.server, &mut mage.ari, id, 30).await;
        assert_eq!(ticks.len(), 4, "{ticks:?}");
        assert!(is_every_five_seconds(&ticks), "{ticks:?}");
        assert_eq!(others.contains(&Dies(id)), !survives, "{others:?}");
    }
}

#[tokio::test]
async fn corrosion_again_replaces_the_first() {
    let monster = far_dummy();
    let id = monster.id;
    let mut mage = Mage::ready(warlock(), &[monster]).await;
    mage.corrode(id).await;
    // There's no beat while the second one is on its way, about 4 seconds before the next.
    let mut seen = 0;
    while seen < 2 {
        seen += ticks(&mage.test.server, &mut mage.ari, id, 1).await.0.len();
    }
    let told = mage.corrode(id).await;
    let text = "You cast Corrosion I on Drudge Skulker, refreshing Corrosion I";
    assert!(told.contains(&Says(MAGIC, text.into())), "{told:?}");
    let (ticks, _) = ticks(&mage.test.server, &mut mage.ari, id, 30).await;
    assert_eq!(ticks.len(), 4, "{ticks:?}");
}

#[tokio::test]
async fn monsters_can_resist_corrosion_when_it_arrives() {
    let monster = MonsterRecord {
        magic_defense: 100_000,
        ..far_dummy()
    };
    let id = monster.id;
    let mut mage = Mage::ready(warlock(), &[monster]).await;
    let told = mage.corrode(id).await;
    let expected = [
        Sound(id, Sound::ResistSpell),
        Says(MAGIC, "Drudge Skulker resists your spell".into()),
    ];
    assert_eq!(told[2..], expected, "{told:?}");
    let (ticks, _) = ticks(&mage.test.server, &mut mage.ari, id, 20).await;
    assert!(ticks.is_empty(), "{ticks:?}");
}

/// Half of 59.83 points, and 7% more, since that's a percent for each 8 points.
#[tokio::test]
async fn corrosion_hurts_a_player_until_the_tick_after_its_end() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    // It begins between two beats.
    mage.pass(2);
    bo.pushed();
    let told = mage.corrode(id).await;
    assert!(
        told.contains(&Says(MAGIC, "You cast Corrosion I on Bo".into())),
        "{told:?}"
    );
    let seen = answers(&bo.pushed());
    let is_about = |it: &&Answer| matches!(it, Enchanted(..) | Says(..) | Vital(..) | Effect(..));
    let about: Vec<_> = seen.iter().filter(is_about).collect();
    let [Effect(_, 4, _), Effect(_, 5, _), enchanted, text] = &about[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(**enchanted, Enchanted(CORROSION, 15.0, 0.0));
    assert_eq!(**text, Says(MAGIC, "Ari cast Corrosion I on you".into()));
    let (ticks, others) = ticks(&mage.test.server, &mut bo, id, 30).await;
    assert_eq!(ticks.len(), 4, "{ticks:?}");
    let texts = others.iter().filter(|it| matches!(it, Says(..)));
    assert_eq!(texts.collect::<Vec<_>>(), vec![&periodic(32); 4]);
    assert!(others.contains(&Expired(CORROSION)), "{others:?}");
}

/// The connection of whoever threw it stores it, also if the host let it arrive.
#[tokio::test]
async fn corrosion_works_when_the_host_lets_it_arrive() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    mage.cast(CORROSION, id).await;
    mage.ari.wake().await;
    mage.pass(1);
    assert_eq!(mage.ari.conn.wakes_in(), Some(std::time::Duration::ZERO));
    let told = answers(&mage.ari.wake().await);
    assert!(
        told.contains(&Says(MAGIC, "You cast Corrosion I on Bo".into())),
        "{told:?}"
    );
    let seen = answers(&bo.pushed());
    assert!(seen.contains(&Enchanted(CORROSION, 15.0, 0.0)), "{seen:?}");
    let stats = mage.test.store.inner.get_stats(id).await.unwrap().unwrap();
    let stored = serde_json::to_string(&stats.enchantments).unwrap();
    assert!(stored.contains("5387"), "{stored}");
    // The corpse says who it was, also once they left.
    assert!(stored.contains(r#""caster_name":"Ari""#), "{stored}");
}

/// Two curses have their ticks together, with one text. They're 68.23 points, of which players take
/// half, and 9% more.
#[tokio::test]
async fn two_curses_take_health_at_once() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    mage.curse(id).await;
    mage.wait(1.25).await;
    mage.corrode(id).await;
    bo.pushed();
    let (ticks, others) = ticks(&mage.test.server, &mut bo, id, 40).await;
    assert!((6..=7).contains(&ticks.len()), "{ticks:?}");
    assert!(is_every_five_seconds(&ticks), "{ticks:?}");
    let texts = others.iter().filter(|it| matches!(it, Says(..)));
    let texts: Vec<_> = texts.collect();
    let both = periodic(37);
    assert_eq!(texts[..3], [&both; 3], "{texts:?}");
    assert_eq!(texts.last(), Some(&&periodic(4)), "{texts:?}");
    assert_eq!(texts.len(), ticks.len());
}

/// Like any other harm between Player Killers, for the one who throws it and the one it hits.
#[tokio::test]
async fn corrosion_counts_as_a_fight_when_it_hits() {
    let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
    let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
    mage.corrode(id).await;
    let refused = Error(WeenieError::YouHaveBeenInPKBattleTooRecently);
    let recall = || action(GameAction::CharacterTeleToLifestone, &[]);
    for player in [&mut mage.ari, &mut bo] {
        let told = answers(&player.send(recall()).await);
        assert!(told.contains(&refused), "{told:?}");
    }
}

/// Three bolts that fly for the first time, as the objects that the caster is told about. In the
/// captures, they started 0.9 m from the caster, at the target and at 45 degrees to both sides, the
/// left one first. All of them were turned like the middle one.
#[tokio::test]
async fn corruption_flies_in_three_directions() {
    let monster = far_dummy();
    let mut mage = Mage::ready(warlock(), std::slice::from_ref(&monster)).await;
    let mut bo = mage.watcher().await;
    let begins = [
        Words(mage.me, "Jevak Bor".into()),
        Gesture(mage.me, Command::MagicRecoilMissile),
    ];
    assert_eq!(mage.cast(CORRUPTION, monster.id).await, begins);
    let received = mage.ari.wake().await;
    let told = answers(&received);
    assert!(
        told.contains(&Vital(CurVitalId::CurrentMana, 890)),
        "{told:?}"
    );
    let seen = bo.pushed();
    for received in [&received, &seen] {
        let is_object = |it: &&Received| it.0 == S2CMessage::ItemCreateObject as u32;
        let objects = received.iter().filter(is_object);
        let ways = objects.map(|(_, payload)| {
            let object: ItemCreateObject = read(payload);
            assert_eq!(object.weenie_description.weenie_class_id.0, 43344);
            let body = object.physics_description;
            let frame = body.position.unwrap().frame;
            assert_eq!(rotation(&frame), TO_THE_NORTH);
            let start = frame.origin;
            let speed = body.velocity.unwrap();
            let degrees = |x: f32, y: f32| x.atan2(y).to_degrees().round() as i32;
            let [x, y] = [start.x - SPAWN[0], start.y - SPAWN[1]];
            assert!((x.hypot(y) - 0.896).abs() < 0.005, "{x} {y}");
            assert_eq!(degrees(x, y), degrees(speed.x, speed.y));
            (degrees(x, y), speed.x.hypot(speed.y))
        });
        let ways: Vec<_> = ways.collect();
        assert_eq!(ways.iter().map(|it| it.0).collect::<Vec<_>>(), [0, -45, 45]);
        assert!(
            ways.iter().all(|it| (it.1 - ways[0].1).abs() < 0.001),
            "{ways:?}"
        );
        let launches = answers(received);
        let launches = launches.iter().filter(|it| matches!(it, Effect(_, 4, _)));
        assert_eq!(launches.count(), 3);
    }
}

/// The volleys and blasts of flame: their names, their words, their components and mana, the gesture
/// of the scarab and how long it takes, and how strong the bolts' effects are.
///
/// The words, gestures and times are from the captures, with 39 and 33 casts at level VI. The rest is the
/// client's.
type Several = (u32, &'static str, &'static str, [u32; 3], Command, f64, f32);
#[rustfmt::skip]
const SEVERAL_FLAMES: [Several; 4] = [
    (FLAME_VOLLEY, "Flame Volley III", "Jevak Quaguz", [COPPER_SCARAB, 3, 15], Command::MagicPowerUp04, 1.07, 0.4),
    (146, "Flame Volley VI", "Jevak Quaguz", [PYREAL_SCARAB, 4, 30], Command::MagicPowerUp10, 1.8, 1.0),
    (FLAME_BLAST, "Flame Blast III", "Tugak Quaguz", [COPPER_SCARAB, 3, 15], Command::MagicPowerUp04, 1.07, 0.4),
    (118, "Flame Blast VI", "Tugak Quaguz", [PYREAL_SCARAB, 4, 30], Command::MagicPowerUp10, 1.8, 1.0),
];

/// The W, X, Y and Z of the rotation of what faces north.
const TO_THE_NORTH: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

/// The W, X, Y and Z of the rotation.
fn rotation(frame: &Frame) -> [f32; 4] {
    let turn = &frame.orientation;
    [turn.w, turn.x, turn.y, turn.z]
}

/// Where each of several bolts starts, compared to the caster, and which way it flies, in m/s: to the
/// east and to the north. All of them face north, where the target is.
fn ways(received: &[Received], class: u32) -> Vec<[[f32; 2]; 2]> {
    let is_object = |it: &&Received| it.0 == S2CMessage::ItemCreateObject as u32;
    let objects = received.iter().filter(is_object);
    let ways = objects.map(|(_, payload)| {
        let object: ItemCreateObject = read(payload);
        assert_eq!(object.weenie_description.weenie_class_id.0, class);
        let body = object.physics_description;
        let frame = body.position.unwrap().frame;
        assert_eq!(rotation(&frame), TO_THE_NORTH);
        let start = frame.origin;
        let speed = body.velocity.unwrap();
        [[start.x - SPAWN[0], start.y - SPAWN[1]], [speed.x, speed.y]]
    });
    ways.collect()
}

/// In the captures, the bolts of a volley flew side by side, 1.2 m apart, the right one before the left
/// one. Those of a blast spread like those of Corruption. All of them started about 0.665 m ahead of the
/// caster, and were turned like the middle one.
#[tokio::test]
async fn volleys_fly_side_by_side_and_blasts_spread() {
    let monster = MonsterRecord {
        health: 100_000,
        ..far_dummy()
    };
    for (spell, name, words, [scarab, tapers, mana], power_up, takes, intensity) in SEVERAL_FLAMES {
        let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
        let mut mage = Mage::with(wizard(), store, &just_enough(scarab, tapers)).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let mut bo = mage.watcher().await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, power_up)];
        assert_eq!(mage.cast(spell, monster.id).await, begins, "{name}");
        let goes_on = [Gesture(me, Command::MagicBlast)];
        assert_eq!(mage.wait(takes).await, goes_on, "{name}");
        let received = mage.ari.wake().await;
        let told = answers(&received);
        assert_eq!(told[0], Vital(CurVitalId::CurrentMana, 50 - mana), "{name}");

        let is_volley = name.contains("Volley");
        let seen = bo.pushed();
        for received in [&received, &seen] {
            let ways = ways(received, 1499);
            let [_, forward] = ways[0][1];
            let expected = if is_volley {
                [0.0, 1.2, -1.2].map(|side| [[side, 0.665], [0.0, forward]])
            } else {
                let part = std::f32::consts::FRAC_1_SQRT_2;
                [[0.0, 1.0], [-part, part], [part, part]]
                    .map(|way| [way.map(|it| it * 0.665), way.map(|it| it * forward)])
            };
            assert_eq!(ways.len(), 3, "{name}");
            for (way, expected) in ways.iter().zip(&expected) {
                let both = way.as_flattened().iter().zip(expected.as_flattened());
                for (value, expected) in both {
                    assert!((value - expected).abs() < 0.005, "{name}: {ways:?}");
                }
            }
            let launches = answers(received);
            let launches = launches
                .iter()
                .filter(|it| matches!(it, Effect(_, 4, how) if *how == intensity));
            assert_eq!(launches.count(), 3, "{name}");
        }

        // Only the middle one hits someone who stands alone.
        let bolts = told.iter().filter_map(|it| match it {
            Flies(bolt) => Some(*bolt),
            _ => None,
        });
        let bolts: Vec<_> = bolts.collect();
        let mut told = Vec::new();
        for _ in 0..8 {
            told.extend(mage.pass(1));
        }
        for bolt in bolts {
            assert!(told.contains(&Bursts(bolt)), "{name}: {told:?}");
        }
        let with = format!(" points with {name}.");
        let hits = told
            .iter()
            .filter(|it| matches!(it, Says(MAGIC, text) if text.ends_with(&with)));
        assert_eq!(hits.count(), 1, "{name}: {told:?}");
    }
}

/// In the captures, each bolt had a text of its own, and monsters resisted some bolts of a cast and not
/// others.
#[tokio::test]
async fn each_bolt_of_a_volley_hits_or_is_resisted_by_itself() {
    let at = |id: u32, name: &str, x: f32, magic_defense| MonsterRecord {
        id: dummy().id + id,
        name: name.into(),
        x: SPAWN[0] + x,
        magic_defense,
        ..far_dummy()
    };
    let monsters = [
        at(0, "Middle", 0.0, 0),
        at(1, "Left", -1.6, 1_000_000),
        at(2, "Right", 1.6, 0),
        // The bolt flies past this one.
        at(3, "Farther right", 2.0, 0),
    ];
    let mut mage = Mage::ready(wizard(), &monsters).await;
    mage.cast(FLAME_VOLLEY, monsters[0].id).await;
    mage.ari.wake().await;
    mage.ari.wake().await;
    let mut told = Vec::new();
    for _ in 0..3 {
        told.extend(mage.pass(1));
    }
    let about = |name: &str, with: &str| {
        let is_about = |it: &&Answer| matches!(it, Says(MAGIC, text) if text.contains(name) && text.contains(with));
        told.iter().filter(is_about).count()
    };
    let with = "points with Flame Volley III.";
    assert_eq!(about(" Middle for ", with), 1, "{told:?}");
    assert_eq!(about(" Right for ", with), 1, "{told:?}");
    assert_eq!(about("Left resists your spell", ""), 1, "{told:?}");
    assert_eq!(about("", ""), 3, "{told:?}");
}

/// In the captures, a cast of Corruption often had a text for each of several targets.
#[tokio::test]
async fn corruption_curses_whoever_is_in_the_way_of_each_bolt() {
    let at = |id: u32, name: &str, x: f32, y: f32| MonsterRecord {
        id: dummy().id + id,
        name: name.into(),
        x: SPAWN[0] + x,
        y: SPAWN[1] + y,
        ..dummy()
    };
    let monsters = [
        at(0, "Ahead", 0.0, 12.0),
        // 0.61 m beside the way of the bolt, which grazes this one, as it's 0.25 m wide to each side.
        at(1, "Left", -6.43, 5.57),
        // The first one stops the bolt.
        at(2, "Behind Left", -12.0, 12.0),
        at(3, "Right", 7.2, 7.0),
        at(4, "Between", 3.0, 8.0),
        at(5, "Back", 0.0, -6.0),
    ];
    let mut mage = Mage::ready(warlock(), &monsters).await;
    mage.cast(CORRUPTION, monsters[0].id).await;
    let mut told = Vec::new();
    for _ in 0..24 {
        mage.test.server.wait_millis(100);
        mage.test.server.world.expire(mage.test.server.now());
        told.extend(answers(&mage.ari.pushed()));
        while mage.ari.conn.wakes_in().is_some_and(|time| time.is_zero()) {
            told.extend(answers(&mage.ari.woken().await));
        }
    }
    let texts = told.iter().filter_map(|it| match it {
        Says(MAGIC, text) => Some(text.as_str()),
        _ => None,
    });
    // The nearest first
    let expected = ["Left", "Right", "Ahead"].map(|it| format!("You cast Corruption I on {it}"));
    assert_eq!(texts.collect::<Vec<_>>(), expected, "{told:?}");
    // Some may have had their first tick already.
    for _ in 0..450 {
        mage.test.server.wait_millis(100);
        mage.test.server.world.expire(mage.test.server.now());
        told.extend(answers(&mage.ari.pushed()));
    }
    let mut hurt = std::collections::BTreeMap::new();
    for it in &told {
        if let Effect(on, TICK, _) = it {
            *hurt.entry(*on).or_insert(0) += 1;
        }
    }
    let ids = [0, 1, 3].map(|it| (monsters[it].id, 7));
    assert_eq!(hurt.into_iter().collect::<Vec<_>>(), ids);
}

/// A bolt that hits nobody bursts after 5 seconds, as in the captures.
#[tokio::test]
async fn bolts_that_hit_nobody_are_gone_in_the_end() {
    let monster = far_dummy();
    let mut mage = Mage::ready(warlock(), std::slice::from_ref(&monster)).await;
    mage.cast(CORRUPTION, monster.id).await;
    let told = answers(&mage.ari.wake().await);
    let bolts = told.iter().filter_map(|it| match it {
        Flies(bolt) => Some(*bolt),
        _ => None,
    });
    let bolts: Vec<u32> = bolts.collect();
    assert_eq!(bolts.len(), 3, "{told:?}");
    let mut told = Vec::new();
    for _ in 0..4 {
        told.extend(mage.pass(1));
    }
    assert!(told.contains(&Bursts(bolts[0])), "{told:?}");
    assert!(!told.iter().any(|it| matches!(it, Gone(_))), "{told:?}");
    for bolt in &bolts[1..] {
        assert!(!told.contains(&Bursts(*bolt)), "{told:?}");
    }
    told = Vec::new();
    for _ in 0..10 {
        told.extend(mage.pass(1));
    }
    for bolt in &bolts[1..] {
        assert!(told.contains(&Bursts(*bolt)), "{told:?}");
        assert!(told.contains(&Gone(*bolt)), "{told:?}");
    }
    let is_text = |it: &&Answer| matches!(it, Says(..));
    assert_eq!(told.iter().find(is_text), None);
}

/// They pass through players whom the caster can't harm, without a word.
#[tokio::test]
async fn corruption_only_hits_players_whom_the_caster_can_harm() {
    for are_killers in [true, false] {
        let mage = Mage::with(
            warlock(),
            lossless(MemoryStore::new().with_monsters(vec![far_dummy()])),
            &COMPONENTS,
        )
        .await;
        let (mut mage, mut bo, _) = mage.meet_bo(healthy(400), are_killers).await;
        let [x, y, z] = SPAWN;
        bo.send(stand_at(2, [x + 4.0, y + 4.0, z])).await;
        mage.ari.pushed();
        mage.cast(CORRUPTION, far_dummy().id).await;
        mage.ari.wake().await;
        let mut told = Vec::new();
        for _ in 0..3 {
            told.extend(mage.pass(1));
            told.extend(answers(&mage.ari.wake().await));
        }
        let text = Says(MAGIC, "You cast Corruption I on Bo".into());
        assert_eq!(told.contains(&text), are_killers, "{told:?}");
        // The one in the middle always hits.
        let hits = told.iter().filter(|it| matches!(it, Says(MAGIC, _)));
        assert_eq!(hits.count(), if are_killers { 2 } else { 1 }, "{told:?}");
        let seen = answers(&bo.pushed());
        let is_curse = |it: &Answer| matches!(it, Enchanted(CORRUPTION, ..));
        let is_cursed = seen.iter().any(is_curse);
        assert_eq!(is_cursed, are_killers, "{seen:?}");
        assert!(!seen.iter().any(|it| matches!(it, Error(_))), "{seen:?}");
    }
}

/// Name, words, the effect on the target, and how many seconds it lasts. The words are what the
/// client's formula says, and the effects are those of higher levels in the captures.
const LASTING_CURSES: [(u32, &str, &str, i32, f64); 2] = [
    (
        FESTERING_CURSE,
        "Festering Curse I",
        "Drosta Ves",
        0xA8,
        30.0,
    ),
    (
        WEAKENING_CURSE,
        "Weakening Curse I",
        "Traku Ves",
        0xA9,
        15.0,
    ),
];

#[tokio::test]
async fn festering_and_weakening_curse_work_on_a_monster() {
    for (spell, name, words, script, _) in LASTING_CURSES {
        let monster = dummy();
        let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
        let mut mage = Mage::with(warlock(), store, &COMPONENTS).await;
        mage.send(change_mode(CombatMode::MAGIC)).await;
        let me = mage.me;
        let begins = [Words(me, words.into()), Gesture(me, Command::MagicHarm)];
        assert_eq!(mage.cast(spell, monster.id).await, begins);
        let expected = [
            Vital(CurVitalId::CurrentMana, 890),
            Says(MAGIC, format!("You cast {name} on Drudge Skulker")),
            Stands(me, StanceMode::Magic),
            Effect(monster.id, script, 0.0),
        ];
        assert_eq!(mage.wait(0.49).await, expected);
        assert_eq!(mage.wait(1.25).await, [Done(WeenieError::None)]);
        // They take no health.
        let (_, others) = ticks(&mage.test.server, &mut mage.ari, monster.id, 35).await;
        assert!(!others.contains(&Effect(monster.id, TICK, 1.0)));
    }
}

#[tokio::test]
async fn festering_and_weakening_curse_work_on_another_killer() {
    for (spell, name, _, script, lasts) in LASTING_CURSES {
        let mage = Mage::with(warlock(), lossless(MemoryStore::new()), &COMPONENTS).await;
        let (mut mage, mut bo, id) = mage.meet_bo(healthy(400), true).await;
        mage.cast(spell, id).await;
        bo.pushed();
        mage.wait(0.49).await;
        let expected = [
            Effect(id, script, 0.0),
            Enchanted(spell, lasts, 0.0),
            Says(MAGIC, format!("Ari cast {name} on you")),
        ];
        let seen = answers(&bo.pushed());
        assert_eq!(seen[..3], expected, "{seen:?}");
    }
}

/// So many points that a tenth is left.
const MOST_OF_IT: f32 = 900.0;

/// A rating of 900 leaves a tenth of the 10 to 25 points of these spells, but nothing changes those
/// for stamina.
#[tokio::test]
async fn a_festering_curse_makes_healing_spells_weaker() {
    let cursed = |stats| cursed(stats, FESTERING_CURSE, MOST_OF_IT);
    let mut mage = Mage::ready(cursed(with_vitals([50, 10, 50])), &[]).await;
    let me = mage.me;
    for (spell, start, end, expected) in [
        (
            HEAL_SELF,
            "You cast Heal Self I and restore ",
            " of your health.",
            1..=3,
        ),
        (
            REVITALIZE,
            "You cast Revitalize Self I and restore ",
            " of your stamina.",
            15..=35,
        ),
    ] {
        mage.cast(spell, me).await;
        let told = texts(&mage.ari.wake().await);
        let points = told[0].strip_prefix(start);
        let points = points.and_then(|it| it.strip_suffix(end));
        let points = points.and_then(|it| it.split(' ').next()?.parse().ok());
        assert!(
            points.is_some_and(|it: u32| expected.contains(&it)),
            "{told:?}"
        );
        mage.ari.wake().await;
    }

    // It's the curse on whoever is healed that counts.
    let (mut mage, mut bo, id) = Mage::facing_bo(cursed(healthy(400)), false).await;
    mage.cast(HEAL_OTHER, id).await;
    mage.wait(0.59).await;
    let seen = answers(&bo.pushed());
    let healed = seen.iter().find_map(|it| match it {
        Vital(CurVitalId::CurrentHealth, health) => Some(health - 400),
        _ => None,
    });
    assert!((1..=3).contains(&healed.unwrap()), "{seen:?}");
}

/// Whoever drains health gets less of it, but takes as much.
#[tokio::test]
async fn a_festering_curse_leaves_less_of_drained_health() {
    let monster = MonsterRecord {
        health: 40,
        ..dummy()
    };
    let stats = cursed(wizard(), FESTERING_CURSE, MOST_OF_IT);
    let mut mage = Mage::ready(stats, std::slice::from_ref(&monster)).await;
    mage.cast(DRAIN_HEALTH, monster.id).await;
    let told = mage.wait(0.53).await;
    let text = "You gain 2 points of health due to casting Drain Health Other I on Drudge Skulker";
    let expected = [
        Vital(CurVitalId::CurrentHealth, 52),
        Says(MAGIC, text.into()),
    ];
    assert_eq!(told[1..3], expected);
}

/// As in ACE, turning one's own vitals into each other isn't healing.
#[tokio::test]
async fn a_festering_curse_does_not_change_turned_vitals() {
    let mut told = Vec::new();
    for points in [0.0, MOST_OF_IT] {
        let stats = cursed(with_vitals([10, 50, 50]), FESTERING_CURSE, points);
        let mut mage = Mage::ready(stats, &[]).await;
        mage.cast(STAMINA_TO_HEALTH, mage.me).await;
        let healed = answers(&mage.ari.wake().await).into_iter();
        let health = |it: &Answer| matches!(it, Vital(CurVitalId::CurrentHealth, _));
        told.push(healed.filter(health).collect::<Vec<_>>());
    }
    assert_eq!(told[0].len(), 1);
    assert_eq!(told[0], told[1]);
}

#[tokio::test]
async fn a_weakening_curse_makes_bolts_weaker() {
    let monster = MonsterRecord {
        health: 100_000,
        ..dummy()
    };
    let stats = cursed(warlock(), WEAKENING_CURSE, MOST_OF_IT);
    let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with(stats, store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let damage = strike(&mut mage, FLAME_BOLT, monster.id).await;
    let store = lossless(MemoryStore::new()).with_monsters(vec![monster.clone()]);
    let mut mage = Mage::with(warlock(), store, &COMPONENTS).await;
    mage.send(change_mode(CombatMode::MAGIC)).await;
    let whole = strike(&mut mage, FLAME_BOLT, monster.id).await;
    assert!(damage * 4 < whole, "{damage} {whole}");
}
