//! The two Hollow Minions of the Holtburg part of the quest Regicide: one in the house of the
//! Reformed Bandit west of Holtburg, and one next to the Storage Chest in the Asuger Temple. See
//! `npc_emotes::rylanan` for the quest.
//!
//! Where they stand, their levels and what they look like is from retail captures of January
//! 2017. The rest of how they are and fight is only from ACE World 0.9.296, with ACE's formulas
//! for what their attributes add, and so is that they always leave the note and the key. The
//! ways to attack, how long those and their fall take, and their speeds and size are from
//! client_portal.dat. ACE World has other chances to hit some parts from the left and from the
//! right. Here, it's the middle of both.
//!
//! They stay where they are, as the server doesn't know about the walls around them. TODO:
//! Retail had many more in both places.
//!
//! TODO: Their random treasure. In ACE World, it's of the types 72 and 86, which `treasure`
//! doesn't have.
//!
//! The one in the house comes back after 30 seconds, and the one in the temple after 3 minutes, as
//! ACE World has it. In five captures, the first one in the house to die was back after 30.0 to
//! 30.2 seconds: see `monsters::temporary`. No capture shows this one in the temple come back, but
//! others there took from 180.0 seconds to 4 minutes.

use asheron_rs::enums::{AttackHeight, Command, DamageType, EmoteType};

use super::{AttackRecord, DropRecord, IdleRecord, MonsterRecord, bodies, numbered};
use crate::items::{CRYPTIC_NOTE, STORAGE_KEY};
use crate::treasure::TreasureRecord;

/// They only hit with their hands.
fn attacks(damage: f32) -> Vec<AttackRecord> {
    [
        (Command::AttackHigh1, AttackHeight::High, 0.8),
        (Command::AttackMed1, AttackHeight::Medium, 1.0),
        (Command::AttackLow1, AttackHeight::Low, 1.0),
    ]
    .map(|(command, height, lasts)| {
        let height = height as u32;
        AttackRecord {
            command: command as u32,
            height,
            target_height: height,
            lands: 0.4667,
            lasts,
            damage,
            variance: 0.75,
            kind: DamageType::BLUDGEONING.bits(),
        }
    })
    .into()
}

/// In the order of their IDs.
pub(super) fn monsters() -> Vec<MonsterRecord> {
    let in_house = MonsterRecord {
        id: 0x7EDE_E203,
        class: 14465,
        name: "Hollow Minion".into(),
        kind: 48, // Hollow Minion
        level: 23,
        health: 110,
        stamina: 300,
        mana: 40,
        melee_defense: 253,
        missile_defense: 230,
        magic_defense: 243,
        bludgeon_armor: 0.68,
        bludgeon_resistance: 0.33,
        slash_armor: 0.76,
        slash_resistance: 0.5,
        pierce_armor: 0.76,
        pierce_resistance: 0.5,
        fire_armor: 0.64,
        fire_resistance: 0.25,
        cold_armor: 0.84,
        cold_resistance: 0.67,
        acid_armor: 0.76,
        acid_resistance: 0.5,
        electric_armor: 0.64,
        electric_resistance: 0.25,
        parts: bodies::hollow_minion(),
        melee_attack: 253,
        war_magic: 0,
        strength: 150,
        coordination: 130,
        quickness: 120,
        run: 150,
        walk_speed: 2.0965,
        run_speed: 6.7311,
        turn_speed: 3.0,
        radius: 0.8485,
        awareness: 22.0,
        stops_at: 0.75, // ACE's `MaxMeleeRange`
        peaceful: 0,
        experience: 1189,
        falls_for: 3.0,
        attacks: attacks(5.0),
        spells: Vec::new(),
        drops: vec![DropRecord::trophy(CRYPTIC_NOTE, 1.0)],
        treasure: 0,
        mundane: TreasureRecord::default(),
        plain: TreasureRecord::default(),
        magic: TreasureRecord::default(),
        idles_every: 5.0,
        idles: numbered(vec![IdleRecord {
            kind: EmoteType::MotionEmoteType as u32,
            chance: 0.075,
            command: Command::Twitch1 as u32,
            ..IdleRecord::default()
        }]),
        holds: Vec::new(),
        quests: Vec::new(),
        icon: 0x1EA4,
        setup: 0x0200_0938,
        motions: 0x0900_00CA,
        sounds: 0x2000_0065,
        effects: 0x3400_0087,
        height: 2.305,
        scale: 1.0,
        base_palette: 0,
        palette: 0,
        translucency: 0.0,
        textures: Vec::new(),
        models: Vec::new(),
        cell: 0xA4B4_010E,
        x: 58.8623,
        y: 189.316,
        z: 92.0025,
        qw: -0.458_318,
        qz: -0.888_788,
        respawn: 30,
        home_radius: 0.0,
        floor: 0,
        tiles: Vec::new(),
    };
    let in_temple = MonsterRecord {
        id: 0x7EDE_E204,
        class: 14430,
        level: 30,
        health: 150,
        melee_defense: 270,
        missile_defense: 244,
        magic_defense: 253,
        melee_attack: 270,
        strength: 160,
        coordination: 140,
        quickness: 130,
        run: 180,
        experience: 5000,
        attacks: attacks(6.0),
        drops: vec![DropRecord::trophy(STORAGE_KEY, 1.0)],
        cell: 0x010B_013C,
        x: 134.357,
        y: -49.4129,
        z: -11.9975,
        qw: 0.7322,
        qz: 0.6811,
        respawn: 180,
        ..in_house.clone()
    };
    vec![in_house, in_temple]
}
