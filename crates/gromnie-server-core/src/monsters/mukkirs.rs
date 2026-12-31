//! The Small Fledgling Mukkirs northeast of Holtburg, which the Royal Guard there wants dead:
//! see `npc_emotes::royal_guard`.
//!
//! A capture shows the two here at exactly the places that ACE World 0.9.296 has for them.
//! They stay there, as the ground around them isn't flat, and there's a building in between.
//! TODO: The other 25 of that nest are in its rooms.
//!
//! What they look like, how fast they run, and how close they get is from the captures. The
//! rest of how well they fight is from ACE World, with ACE's formulas for what their
//! attributes add. The ways to attack and how long they take are from the client's combat and
//! motion tables. The breath was 37% of their attacks up close in the captures. With the
//! client's tables, it's 39%.
//!
//! They come back after 10 minutes. In a capture from Thistledown, the first of the two did that
//! 600.1 seconds after its corpse appeared. The other one, which had died 15 seconds later, took
//! 644.7, as retail only looked once a minute: see `monsters::temporary`. ACE World has 800 seconds.
//!
//! Their treasure is of type 453 and tier 1. ACE World has 451, which is of tier 2. In the 31
//! corpses that players opened, 8 of 10 lockpicks were Plain, all 4 healing kits Handy and all 3
//! peas of lead, which is about a million times less likely with tier 2. None had anything that
//! wasn't random.
//!
//! TODO: In ACE World, they sometimes cast a spell instead, 2% of the time for each of Frost
//! Bolt I and two others. In the captures, they made a few gestures while they were calm, and
//! ACE World has none.

use asheron_rs::enums::{AttackHeight, Command, DamageType};

use super::{AttackRecord, KillQuestRecord, MonsterRecord, bodies};
use crate::stamps::{MUKKIR_COUNTER, temporary_limit};
use crate::treasure;

/// In the order of their IDs.
pub(super) fn monsters() -> Vec<MonsterRecord> {
    let [high, medium, low] =
        [AttackHeight::High, AttackHeight::Medium, AttackHeight::Low].map(|height| height as u32);
    let claw = |command: Command, height, lands| AttackRecord {
        command: command as u32,
        height,
        target_height: height,
        lands,
        lasts: 1.0,
        damage: 15.0,
        variance: 0.75,
        kind: DamageType::SLASHING.bits(),
    };
    let breath = |height| AttackRecord {
        variance: 0.5,
        kind: DamageType::COLD.bits(),
        ..claw(Command::SpecialAttack1, height, 0.3)
    };
    let first = MonsterRecord {
        id: 0x7EDE_E200,
        class: 33804,
        name: "Small Fledgling Mukkir".into(),
        kind: 89, // Mukkir
        level: 30,
        health: 88,
        stamina: 265,
        mana: 90,
        melee_defense: 150,
        missile_defense: 140,
        magic_defense: 150,
        bludgeon_armor: 0.7,
        bludgeon_resistance: 0.9,
        slash_armor: 0.8,
        slash_resistance: 0.8,
        pierce_armor: 0.7,
        pierce_resistance: 0.9,
        fire_armor: 1.0,
        fire_resistance: 0.8,
        cold_armor: 1.1,
        cold_resistance: 0.5,
        acid_armor: 1.0,
        acid_resistance: 0.8,
        electric_armor: 1.0,
        electric_resistance: 0.8,
        parts: bodies::mukkir(),
        melee_attack: 200,
        war_magic: 60,
        strength: 145,
        coordination: 105,
        quickness: 105,
        run: 105,
        walk_speed: 1.0,
        run_speed: 4.0,
        turn_speed: 3.2,
        radius: 0.707,
        awareness: 17.0,
        stops_at: 0.76,
        peaceful: 0,
        experience: 5000,
        falls_for: 1.0,
        attacks: vec![
            claw(Command::AttackHigh1, high, 0.467),
            claw(Command::AttackMed1, medium, 0.3),
            claw(Command::AttackLow1, low, 0.467),
            claw(Command::AttackMed2, medium, 0.3),
            claw(Command::AttackLow2, low, 0.467),
            breath(high),
            breath(medium),
            breath(low),
        ],
        spells: Vec::new(),
        drops: Vec::new(),
        treasure: 453,
        mundane: treasure::mundane(453),
        plain: treasure::plain(453),
        magic: treasure::magic(453),
        idles_every: 5.0,
        idles: Vec::new(),
        holds: Vec::new(),
        quests: vec![KillQuestRecord {
            quest: MUKKIR_COUNTER.into(),
            silent: 0,
            max_solves: temporary_limit(MUKKIR_COUNTER).unwrap_or_default(),
        }],
        icon: 0x629E,
        setup: 0x0200_14BD,
        motions: 0x0900_0194,
        sounds: 0x2000_00C3,
        effects: 0x3400_00B9,
        height: 1.4275,
        scale: 0.75,
        base_palette: 0x0400_1EE3,
        palette: 0x0400_1EE3,
        translucency: 0.0,
        textures: Vec::new(),
        models: Vec::new(),
        cell: 0xACB5_0027,
        x: 98.7595,
        y: 165.868,
        z: 58.0,
        qw: 0.910204,
        qz: 0.41416,
        respawn: 600,
        home_radius: 0.0,
        floor: 0,
        tiles: Vec::new(),
    };
    let second = MonsterRecord {
        id: 0x7EDE_E201,
        x: 117.176,
        y: 146.742,
        qw: -0.400559,
        qz: 0.916271,
        ..first.clone()
    };
    vec![first, second]
}
