//! SQL for characters that both database adapters use, so that the tests of the
//! SQLite one also cover what D1 runs.
//!
//! As in `store::shard_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use crate::store::MAX_CHARACTERS;

struct Tables {
    characters: String,
    stats: String,
    /// The characters that players deleted, and when to remove them. This isn't
    /// a column of `characters` because D1 databases that already exist don't
    /// get new columns.
    deletions: String,
    /// One row, with the highest ID that a removed character had.
    last_removed: String,
}

impl Tables {
    fn new(prefix: Option<&str>) -> Self {
        let prefix = prefix.map_or(String::new(), |prefix| format!("{prefix}."));
        Self {
            characters: format!("{prefix}characters"),
            stats: format!("{prefix}character_stats"),
            deletions: format!("{prefix}character_deletions"),
            last_removed: format!("{prefix}last_removed_character"),
        }
    }
}

pub(crate) fn deletion_schema(prefix: Option<&str>) -> String {
    let Tables {
        deletions,
        last_removed,
        ..
    } = Tables::new(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {deletions} (character_id INTEGER PRIMARY KEY, delete_at REAL NOT NULL); CREATE TABLE IF NOT EXISTS {last_removed} (only_row INTEGER PRIMARY KEY CHECK (only_row = 1), id INTEGER NOT NULL);"
    )
}

/// Selects the fields of `CharacterRecord`, in their order. Only conditions on
/// `c`, the characters table, and an order can follow.
pub fn select_characters(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        deletions,
        ..
    } = Tables::new(prefix);
    format!(
        "SELECT c.id, c.account, c.name, c.created_at, c.setup_id, c.heritage_group, c.gender, d.delete_at FROM {characters} c LEFT JOIN {deletions} d ON d.character_id = c.id"
    )
}

/// Parameters: account, name, creation time, setup ID, heritage group and
/// gender. Returns the ID, or nothing if the account is full or the name is in
/// use. Older databases can have the same name more than once, so this can't be
/// a unique index.
pub fn add_character(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        last_removed,
        ..
    } = Tables::new(prefix);
    format!(
        "INSERT INTO {characters} (id, account, name, created_at, setup_id, heritage_group, gender) SELECT 1 + MAX(COALESCE((SELECT MAX(id) FROM {characters}), 0), COALESCE((SELECT id FROM {last_removed}), 0)), ?1, ?2, ?3, ?4, ?5, ?6 WHERE (SELECT COUNT(*) FROM {characters} WHERE account = ?1) < {MAX_CHARACTERS} AND NOT EXISTS (SELECT 1 FROM {characters} WHERE name = ?2 COLLATE NOCASE) RETURNING id"
    )
}

/// Parameter: account.
pub fn count_characters(prefix: Option<&str>) -> String {
    let Tables { characters, .. } = Tables::new(prefix);
    format!("SELECT COUNT(*) AS count FROM {characters} WHERE account = ?1")
}

/// Parameters: account, character ID, and when to remove it. Returns the ID if
/// it did something.
pub fn delete_character(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        deletions,
        ..
    } = Tables::new(prefix);
    format!(
        "INSERT OR IGNORE INTO {deletions} (character_id, delete_at) SELECT id, ?3 FROM {characters} WHERE id = ?2 AND account = ?1 RETURNING character_id AS id"
    )
}

/// Parameters: account, character ID, and the time. Returns the ID if it did
/// something.
pub fn restore_character(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        deletions,
        ..
    } = Tables::new(prefix);
    format!(
        "DELETE FROM {deletions} WHERE character_id = ?2 AND delete_at > ?3 AND EXISTS (SELECT 1 FROM {characters} WHERE id = ?2 AND account = ?1) RETURNING character_id AS id"
    )
}

/// Statements that have to run in one transaction, in this order. Parameter of
/// each: the time.
pub fn remove_deleted(prefix: Option<&str>) -> [String; 4] {
    let Tables {
        characters,
        stats,
        deletions,
        last_removed,
    } = Tables::new(prefix);
    let removed = format!("SELECT character_id FROM {deletions} WHERE delete_at <= ?1");
    [
        format!(
            "INSERT INTO {last_removed} (only_row, id) SELECT 1, character_id FROM {deletions} WHERE delete_at <= ?1 ON CONFLICT (only_row) DO UPDATE SET id = MAX(id, excluded.id)"
        ),
        format!("DELETE FROM {stats} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {characters} WHERE id IN ({removed})"),
        format!("DELETE FROM {deletions} WHERE delete_at <= ?1"),
    ]
}
