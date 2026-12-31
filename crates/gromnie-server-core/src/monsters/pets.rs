//! Pets that players summon with essences. They have no place in the world until then.

use super::{AttackRecord, ModelRecord, MonsterRecord, bodies, temporary};
use crate::items::definitions::MUD_GOLEM_PET;
use crate::treasure::TreasureRecord;

/// All kinds of pets that come with the server.
pub fn pets() -> Vec<MonsterRecord> {
    vec![mud_golem()]
}

/// What the Mud Golem Essence summons. It looks and moves like the Mud Golems of the world, but has
/// body parts that their setup doesn't. All 76 captured messages about such pets were like this,
/// and so are its level, health, stamina and mana.
///
/// ACE World 0.9.296 has the attributes, the armor, the skills and the damage. It says 55 health,
/// 110 stamina and 60 mana. What protects it isn't there, so all of that is ACE's 1.
fn mud_golem() -> MonsterRecord {
    let [_, _, golem, ..] = temporary();
    let attacks = golem.attacks.into_iter().map(|attack| AttackRecord {
        damage: 15.0,
        variance: 0.5,
        ..attack
    });
    let models = [
        (0, 6907),
        (1, 6885),
        (2, 6878),
        (4, 6888),
        (5, 6881),
        (7, 6875),
        (8, 6901),
        (9, 6895),
        (11, 6903),
        (12, 6898),
    ];
    MonsterRecord {
        id: 0,
        class: MUD_GOLEM_PET,
        // Clients read whose it is too.
        name: "Golem".into(),
        level: 15,
        health: 135,
        stamina: 210,
        mana: 160,
        // 50 each, and what the attributes add
        melee_defense: 87,
        missile_defense: 72,
        magic_defense: 67,
        bludgeon_armor: 1.0,
        bludgeon_resistance: 1.0,
        slash_armor: 1.0,
        slash_resistance: 1.0,
        pierce_armor: 1.0,
        pierce_resistance: 1.0,
        fire_armor: 1.0,
        fire_resistance: 1.0,
        cold_armor: 1.0,
        cold_resistance: 1.0,
        acid_armor: 1.0,
        acid_resistance: 1.0,
        electric_armor: 1.0,
        electric_resistance: 1.0,
        parts: bodies::upright([50; 9]),
        melee_attack: 100,
        war_magic: 0,
        strength: 100,
        coordination: 50,
        quickness: 60,
        run: 70,
        experience: 0,
        attacks: attacks.collect(),
        spells: Vec::new(),
        drops: Vec::new(),
        treasure: 0,
        mundane: TreasureRecord::default(),
        plain: TreasureRecord::default(),
        magic: TreasureRecord::default(),
        idles: Vec::new(),
        models: models
            .map(|(part, model)| ModelRecord { part, model })
            .to_vec(),
        cell: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qw: 0.0,
        qz: 0.0,
        respawn: 0,
        home_radius: 0.0,
        ..golem
    }
}
