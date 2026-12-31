//! The Mud Golem Sludge Lord about 2.3 km north of Holtburg.
//!
//! It stands exactly where one did in a capture from Frostfell. The nearest tree is 37 m away.
//! Up to 12 m away, the ground is flat, and up to 15 m away, it's at most 0.1 m lower.
//!
//! All 69 in the captures looked like the Mud Golem, but twice as big as their setup instead of
//! 1.1 times. The 51 hits on some of them show that they had 270 health, and they ran as fast as
//! ACE World 0.9.296 has them run. Both have the same body, armor, resistances and gestures
//! there too, so what's left out here is the same as for the Mud Golem. The rest is from ACE
//! World, with ACE's formulas for what the attributes add.
//!
//! In the captures, they cast Shock Wave II twice and Acid Stream II once, and never anything
//! of level I. ACE World has Shock Wave II, but with 2%, Shock Wave I and Acid Stream I with
//! 6% each, and Drain Stamina Other I. So the spells here are those of the captures, each
//! with the 6% that ACE World has for the ones of level I. TODO: Whether they cast Drain
//! Stamina Other I in retail isn't known, and here, they don't: 16 of their 17 casts threw a
//! bolt, and a player resisted the last one, so nobody read what it was.
//!
//! Two quests count them. For the one of Aun Akuarea, see `npc_emotes::aun_akuarea`: in the
//! captures, only those who had it read how many they killed. The other counts all kills
//! from the first one on, and nobody reads anything about it, but a contract shows it.
//!
//! It comes back after half an hour, which is only the delay of the generator that ACE World has
//! there. ACE looks every 10 minutes whether that's over, see `monsters::temporary`. No capture shows
//! one that came back.
//!
//! Its corpse has the same trophies as that of the Mud Golem, as in ACE World: one of the 9 that players opened
//! had a Mud Golem Heart. Its treasure is that of the Mud Golem too, of type 465: 8 of the 9 had
//! one random item, and all had one or two mundane things, only pyreals, peas and mana stones. ACE
//! World has type 36, which leaves 10 to 20 items. TODO: 9 corpses aren't many.

use super::{KillQuestRecord, KnownSpellRecord, MonsterRecord};
use crate::stamps::{SLUDGE_LORD_COUNTER, SLUDGE_LORD_TOTAL, temporary_limit};

/// The Sludge Lord, from what it has in common with the Mud Golem.
pub(super) fn monster(golem: MonsterRecord) -> MonsterRecord {
    // Acid Stream II and Shock Wave II, like the golem's first two
    let spells = [59, 65].into_iter().zip(golem.spells);
    let spells = spells.map(|(spell, known)| KnownSpellRecord { spell, ..known });
    let quests = [(SLUDGE_LORD_COUNTER, 0), (SLUDGE_LORD_TOTAL, 1)];
    let quests = quests.map(|(quest, silent)| KillQuestRecord {
        quest: quest.into(),
        silent,
        max_solves: temporary_limit(quest).unwrap_or_default(),
    });
    MonsterRecord {
        id: 0x7EDE_E202,
        class: 27255,
        name: "Mud Golem Sludge Lord".into(),
        level: 20,
        health: 270,
        stamina: 290,
        mana: 230,
        melee_defense: 23,
        missile_defense: 34,
        magic_defense: 55,
        // 5, and a third of 100 strength and 40 coordination
        melee_attack: 52,
        war_magic: 70,
        strength: 100,
        coordination: 40,
        quickness: 30,
        run: 40,
        experience: 3500,
        spells: spells.collect(),
        quests: quests.into(),
        scale: 2.0,
        cell: 0xA7BF_0027,
        x: 111.304,
        y: 157.733,
        z: 90.02,
        qw: 0.621,
        qz: -0.784,
        respawn: 1800,
        home_radius: 15.0,
        ..golem
    }
}
