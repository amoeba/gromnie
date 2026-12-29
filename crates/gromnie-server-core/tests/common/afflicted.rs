//! Characters with spells on them. This isn't in `mod.rs`, as `serde_json` makes the types of empty
//! arrays unclear for tests that don't need it.

use gromnie_server_core::experience::CharacterStats;

/// Someone else cast these spells on the character. The oldest comes first.
pub fn afflicted(mut stats: CharacterStats, by: &[u32]) -> CharacterStats {
    let all = gromnie_server_core::spells::temporary();
    let cast = by.iter().map(|id| {
        let spell = all.iter().find(|it| u32::from(it.id) == *id).unwrap();
        serde_json::json!({
            "spell": spell.id, "layer": 1, "category": spell.category, "power": spell.power,
            "caster": 0x5000_1234, "duration": 1800, "until": 1800,
            "change": { "kind": spell.stat, "key": spell.stat_key, "points": spell.points },
        })
    });
    let cast: Vec<_> = cast.collect();
    let enchantments = serde_json::json!({ "vitae": 0, "spells": cast });
    stats.enchantments = serde_json::from_value(enchantments).unwrap();
    stats
}
