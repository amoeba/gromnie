//! SQL for characters that both database adapters use, so that the tests of the
//! SQLite one also cover what D1 runs.
//!
//! As in `store::shard_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use crate::allegiance::{MAX_DEPTH, MAX_VASSALS};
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
    /// Who swore allegiance to whom.
    oaths: String,
}

impl Tables {
    fn new(prefix: Option<&str>) -> Self {
        let prefix = prefix.map_or(String::new(), |prefix| format!("{prefix}."));
        Self {
            characters: format!("{prefix}characters"),
            stats: format!("{prefix}character_stats"),
            deletions: format!("{prefix}character_deletions"),
            last_removed: format!("{prefix}last_removed_character"),
            oaths: format!("{prefix}allegiance_oaths"),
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

pub(crate) fn oath_schema(prefix: Option<&str>) -> String {
    let oaths = Tables::new(prefix).oaths;
    format!(
        "CREATE TABLE IF NOT EXISTS {oaths} (vassal_id INTEGER PRIMARY KEY, patron_id INTEGER NOT NULL, sworn_at REAL NOT NULL); CREATE INDEX IF NOT EXISTS {oaths}_by_patron ON allegiance_oaths (patron_id);"
    )
}

/// Selects the fields of `MemberRecord`, in their order, with the oath as
/// `patron_id` and `sworn_at`. Stats that can't be read must not hide everyone
/// else, so the level is NULL then.
pub fn allegiance_members(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        stats,
        oaths,
        ..
    } = Tables::new(prefix);
    format!(
        "SELECT c.id, c.name, CASE WHEN json_valid(s.stats) THEN json_extract(s.stats, '$.level') END AS level, c.heritage_group, c.gender, o.patron_id, o.sworn_at FROM {characters} c LEFT JOIN {oaths} o ON o.vassal_id = c.id LEFT JOIN {stats} s ON s.character_id = c.id WHERE o.vassal_id IS NOT NULL OR c.id IN (SELECT patron_id FROM {oaths})"
    )
}

/// Parameters: vassal, patron, and the time. Returns the vassal's ID if it did
/// something.
pub fn swear(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        deletions,
        oaths,
        ..
    } = Tables::new(prefix);
    // Each CTE has a member and all of those above or below, with their distance.
    // The limits are for databases that have a loop, which nothing here makes.
    format!(
        "WITH RECURSIVE above (id, level) AS (SELECT ?2, 1 UNION ALL SELECT o.patron_id, level + 1 FROM above JOIN {oaths} o ON o.vassal_id = above.id WHERE level <= {MAX_DEPTH}),          below (id, level) AS (SELECT ?1, 1 UNION SELECT o.vassal_id, level + 1 FROM below JOIN {oaths} o ON o.patron_id = below.id WHERE level <= {MAX_DEPTH})          INSERT INTO {oaths} (vassal_id, patron_id, sworn_at) SELECT ?1, ?2, ?3          WHERE NOT EXISTS (SELECT 1 FROM {oaths} WHERE vassal_id = ?1)          AND (SELECT COUNT(*) FROM {oaths} WHERE patron_id = ?2) < {MAX_VASSALS}          AND EXISTS (SELECT 1 FROM {characters} v JOIN {characters} p ON p.account <> v.account WHERE v.id = ?1 AND p.id = ?2)          AND NOT EXISTS (SELECT 1 FROM {deletions} WHERE character_id IN (?1, ?2))          AND NOT EXISTS (SELECT 1 FROM above WHERE id = ?1)          AND (SELECT MAX(level) FROM above) + (SELECT MAX(level) FROM below) <= {MAX_DEPTH}          RETURNING vassal_id AS id"
    )
}

/// Parameters: vassal and patron. Returns the vassal's ID if it did something.
pub fn break_oath(prefix: Option<&str>) -> String {
    let oaths = Tables::new(prefix).oaths;
    format!("DELETE FROM {oaths} WHERE vassal_id = ?1 AND patron_id = ?2 RETURNING vassal_id AS id")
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

/// Selects the IDs of the characters that `remove_deleted` removes. This has to
/// run in the same transaction, before it. Parameter: the time.
pub fn removable_characters(prefix: Option<&str>) -> String {
    let deletions = Tables::new(prefix).deletions;
    format!("SELECT character_id AS id FROM {deletions} WHERE delete_at <= ?1")
}

/// Statements that have to run in one transaction, in this order. Parameter of
/// each: the time.
pub fn remove_deleted(prefix: Option<&str>) -> [String; 5] {
    let Tables {
        characters,
        stats,
        deletions,
        last_removed,
        oaths,
    } = Tables::new(prefix);
    let removed = removable_characters(prefix);
    [
        format!(
            "INSERT INTO {last_removed} (only_row, id) SELECT 1, character_id FROM {deletions} WHERE delete_at <= ?1 ON CONFLICT (only_row) DO UPDATE SET id = MAX(id, excluded.id)"
        ),
        format!("DELETE FROM {oaths} WHERE vassal_id IN ({removed}) OR patron_id IN ({removed})"),
        format!("DELETE FROM {stats} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {characters} WHERE id IN ({removed})"),
        format!("DELETE FROM {deletions} WHERE delete_at <= ?1"),
    ]
}
