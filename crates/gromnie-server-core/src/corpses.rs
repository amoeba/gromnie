//! The corpses of players, as they're stored. What's in one is stored as items whose owner
//! is the corpse, so that they're still there after a restart. The corpses of monsters are
//! only in memory.

use serde::Deserialize;

use crate::npcs::table_name;

/// A corpse of a player. One that's gone is removed after what was in it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CorpseRecord {
    pub id: u32,
    /// Whose it is.
    pub character_id: u32,
    pub name: String,
    pub heritage_group: u32,
    pub gender: u32,
    /// The name of who or what did it.
    pub killer: String,
    /// If a player killed a Player Killer: the character that may open it too.
    pub looter: Option<u32>,
    /// `movement::Position::to_text`
    pub place: String,
    /// Since when it's there, in seconds.
    pub since: f64,
    /// When it's gone.
    pub until: f64,
}

pub(crate) fn schema(prefix: Option<&str>) -> String {
    let table = table_name(prefix, "player_corpses");
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (id INTEGER PRIMARY KEY, character_id INTEGER NOT NULL, name TEXT NOT NULL, heritage_group INTEGER NOT NULL, gender INTEGER NOT NULL, killer TEXT NOT NULL, looter INTEGER, place TEXT NOT NULL, since REAL NOT NULL, until REAL NOT NULL);"
    )
}

/// Selects the fields of `CorpseRecord`, in their order.
pub fn list(prefix: Option<&str>) -> String {
    let table = table_name(prefix, "player_corpses");
    format!(
        "SELECT id, character_id, name, heritage_group, gender, killer, looter, place, since, until FROM {table} ORDER BY id"
    )
}

/// Parameters: the fields of `CorpseRecord`, in their order.
pub fn add(prefix: Option<&str>) -> String {
    let table = table_name(prefix, "player_corpses");
    format!(
        "INSERT INTO {table} (id, character_id, name, heritage_group, gender, killer, looter, place, since, until) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
    )
}

/// Parameter: the ID.
pub fn remove(prefix: Option<&str>) -> String {
    let table = table_name(prefix, "player_corpses");
    format!("DELETE FROM {table} WHERE id = ?1")
}
