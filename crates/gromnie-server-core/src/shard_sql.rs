//! SQL for characters that both database adapters use, so that the tests of the
//! SQLite one also cover what D1 runs.
//!
//! As in `store::shard_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use crate::allegiance::{MAX_DEPTH, MAX_VASSALS};
use crate::store::{
    AddCharacter, FIRST_CHARACTER_ID, LAST_CHARACTER_ID, MAX_CHARACTERS, StoreError,
};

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
    /// What each vassal did for the patron that it swore to last, even if that oath ended.
    /// Older oaths have none until the vassal passes up experience.
    service: String,
    /// Experience from vassals for characters that weren't in the world.
    waiting: String,
    /// What each monarch's allegiance decided, as JSON.
    charters: String,
    /// Whom each character has as a friend.
    friends: String,
    /// How long each character has been played, and where it is.
    progress: String,
    /// What they carry.
    items: String,
    /// Which quests they did, and when.
    stamps: String,
    /// Which houses they own.
    houses: String,
    /// Who still has to be told that they lost their house.
    lost_houses: String,
    /// Which contracts they have.
    contracts: String,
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
            service: format!("{prefix}allegiance_service"),
            waiting: format!("{prefix}waiting_experience"),
            charters: format!("{prefix}allegiance_charters"),
            friends: format!("{prefix}character_friends"),
            progress: format!("{prefix}character_played"),
            items: format!("{prefix}items"),
            stamps: format!("{prefix}character_stamps"),
            houses: format!("{prefix}owned_houses"),
            lost_houses: format!("{prefix}lost_houses"),
            contracts: format!("{prefix}character_contracts"),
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
    let Tables {
        oaths,
        charters,
        service,
        waiting,
        ..
    } = Tables::new(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {charters} (monarch_id INTEGER PRIMARY KEY, name TEXT UNIQUE COLLATE NOCASE, charter TEXT NOT NULL); CREATE TABLE IF NOT EXISTS {oaths} (vassal_id INTEGER PRIMARY KEY, patron_id INTEGER NOT NULL, sworn_at REAL NOT NULL); CREATE TABLE IF NOT EXISTS {service} (vassal_id INTEGER PRIMARY KEY, patron_id INTEGER NOT NULL, played_at INTEGER NOT NULL, passes_up INTEGER NOT NULL, passed_up INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS {waiting} (character_id INTEGER PRIMARY KEY, experience INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS {oaths}_by_patron ON allegiance_oaths (patron_id);"
    )
}

/// Selects the fields of `MemberRow`, in their order.
pub fn allegiance_members(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        stats,
        oaths,
        progress,
        service,
        waiting,
        ..
    } = Tables::new(prefix);
    format!(
        "SELECT c.id, c.account, c.name, c.heritage_group, c.gender, CASE WHEN json_valid(s.stats) THEN json_object('level', json_extract(s.stats, '$.level'), 'skills', json_extract(s.stats, '$.skills'), 'enchantments', json_extract(s.stats, '$.enchantments')) END AS stats, p.seconds AS played, o.patron_id, o.sworn_at, v.played_at, v.passes_up, v.passed_up, w.experience AS waiting FROM {characters} c LEFT JOIN {oaths} o ON o.vassal_id = c.id LEFT JOIN {stats} s ON s.character_id = c.id LEFT JOIN {progress} p ON p.character_id = c.id LEFT JOIN {service} v ON v.vassal_id = c.id AND v.patron_id = o.patron_id LEFT JOIN {waiting} w ON w.character_id = c.id WHERE o.vassal_id IS NOT NULL OR c.id IN (SELECT patron_id FROM {oaths})"
    )
}

/// Statements that have to run in one transaction. Parameter of each: a list of
/// `PassedUp` as JSON.
pub fn pass_up(prefix: Option<&str>) -> [String; 2] {
    let Tables {
        service, waiting, ..
    } = Tables::new(prefix);
    let most = u32::MAX;
    let serve = format!(
        "INSERT INTO {service} (vassal_id, patron_id, played_at, passes_up, passed_up) SELECT json_extract(value, '$.vassal'), json_extract(value, '$.patron'), 0, 1, MIN(json_extract(value, '$.generated'), {most}) FROM json_each(?1) WHERE TRUE ON CONFLICT (vassal_id) DO UPDATE SET passes_up = 1, passed_up = MIN(passed_up + excluded.passed_up, {most}) WHERE patron_id = excluded.patron_id"
    );
    let wait = format!(
        "INSERT INTO {waiting} (character_id, experience) SELECT json_extract(value, '$.patron'), MIN(json_extract(value, '$.waits'), {most}) FROM json_each(?1) WHERE json_extract(value, '$.waits') > 0 ON CONFLICT (character_id) DO UPDATE SET experience = MIN(experience + excluded.experience, {most})"
    );
    [serve, wait]
}

/// Selects the `experience` that waits for a character. Parameter: its ID.
pub fn waiting_experience(prefix: Option<&str>) -> String {
    let waiting = Tables::new(prefix).waiting;
    format!("SELECT experience FROM {waiting} WHERE character_id = ?1")
}

/// Statements that have to run in one transaction, in this order. Either both do something
/// or neither does. Parameters: the character, its stats with the experience, and
/// how much that is. The first also has the stats without it, and returns the character's
/// ID if it did something.
pub fn collect_experience(prefix: Option<&str>) -> [String; 2] {
    let Tables { stats, waiting, .. } = Tables::new(prefix);
    [
        format!(
            "UPDATE {stats} SET stats = ?2 WHERE character_id = ?1 AND stats = ?4 AND EXISTS (SELECT 1 FROM {waiting} WHERE character_id = ?1 AND experience = ?3) RETURNING character_id AS id"
        ),
        format!(
            "DELETE FROM {waiting} WHERE character_id = ?1 AND experience = ?3 AND EXISTS (SELECT 1 FROM {stats} WHERE character_id = ?1 AND stats = ?2)"
        ),
    ]
}

/// Statements that have to run in one transaction, in this order. Parameters: vassal,
/// patron, and the time. The first returns the vassal's ID if it did something. The second
/// also has how long the vassal had been played by then and whether it passes up
/// experience, and returns `passed_up`.
pub fn swear(prefix: Option<&str>) -> [String; 2] {
    let Tables {
        characters,
        deletions,
        oaths,
        service,
        ..
    } = Tables::new(prefix);
    // Each CTE has a member and all of those above or below, with their distance.
    // The limits are for databases that have a loop, which nothing here makes.
    let swear = format!(
        "WITH RECURSIVE above (id, level) AS (SELECT ?2, 1 UNION ALL SELECT o.patron_id, level + 1 FROM above JOIN {oaths} o ON o.vassal_id = above.id WHERE level <= {MAX_DEPTH}),          below (id, level) AS (SELECT ?1, 1 UNION SELECT o.vassal_id, level + 1 FROM below JOIN {oaths} o ON o.patron_id = below.id WHERE level <= {MAX_DEPTH})          INSERT INTO {oaths} (vassal_id, patron_id, sworn_at) SELECT ?1, ?2, ?3          WHERE NOT EXISTS (SELECT 1 FROM {oaths} WHERE vassal_id = ?1)          AND (SELECT COUNT(*) FROM {oaths} WHERE patron_id = ?2) < {MAX_VASSALS}          AND EXISTS (SELECT 1 FROM {characters} v JOIN {characters} p ON p.account <> v.account WHERE v.id = ?1 AND p.id = ?2)          AND NOT EXISTS (SELECT 1 FROM {deletions} WHERE character_id IN (?1, ?2))          AND NOT EXISTS (SELECT 1 FROM above WHERE id = ?1)          AND (SELECT MAX(level) FROM above) + (SELECT MAX(level) FROM below) <= {MAX_DEPTH}          RETURNING vassal_id AS id"
    );
    let serve = format!(
        "INSERT INTO {service} (vassal_id, patron_id, played_at, passes_up, passed_up) SELECT ?1, ?2, ?4, ?5, 0 WHERE EXISTS (SELECT 1 FROM {oaths} WHERE vassal_id = ?1 AND patron_id = ?2 AND sworn_at = ?3) ON CONFLICT (vassal_id) DO UPDATE SET passed_up = CASE WHEN patron_id = excluded.patron_id THEN passed_up ELSE 0 END, patron_id = excluded.patron_id, played_at = excluded.played_at, passes_up = excluded.passes_up RETURNING passed_up"
    );
    [swear, serve]
}

/// Selects monarchs and their charters.
pub fn allegiance_charters(prefix: Option<&str>) -> String {
    let charters = Tables::new(prefix).charters;
    format!("SELECT monarch_id, charter FROM {charters}")
}

/// Statements that have to run in one transaction, in this order. Either both
/// do something or neither does. Parameters: the monarch, the allegiance's name
/// or NULL, and the vassals and patrons whose oaths end, as JSON like
/// `[[1,2],[3,4]]`. The first statement also has the charter, and returns the
/// monarch's ID if it did something.
pub fn change_allegiance(prefix: Option<&str>) -> [String; 2] {
    let Tables {
        oaths, charters, ..
    } = Tables::new(prefix);
    let ended =
        "SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]') FROM json_each(?3)";
    let allowed = format!(
        "NOT EXISTS (SELECT 1 FROM {charters} WHERE name = ?2 COLLATE NOCASE AND monarch_id <> ?1) AND (SELECT COUNT(*) FROM {oaths} WHERE (vassal_id, patron_id) IN ({ended})) = json_array_length(?3)"
    );
    [
        format!(
            "INSERT INTO {charters} (monarch_id, name, charter) SELECT ?1, ?2, ?4 WHERE {allowed} ON CONFLICT (monarch_id) DO UPDATE SET name = excluded.name, charter = excluded.charter RETURNING monarch_id AS id"
        ),
        format!("DELETE FROM {oaths} WHERE (vassal_id, patron_id) IN ({ended}) AND {allowed}"),
    ]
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

/// Selects `count`: how many characters have an ID that isn't one of a player.
pub fn count_wrong_ids(prefix: Option<&str>) -> String {
    let characters = Tables::new(prefix).characters;
    format!(
        "SELECT COUNT(*) AS count FROM {characters} WHERE id NOT BETWEEN {FIRST_CHARACTER_ID} AND {LAST_CHARACTER_ID}"
    )
}

/// Refuse a database that has some of those.
pub fn check_ids(wrong: u32) -> Result<(), StoreError> {
    if wrong == 0 {
        return Ok(());
    }
    Err(StoreError::new(format!(
        "the shard database is from an older version: the IDs of {wrong} characters aren't in the range of players. Delete that database to start with an empty one"
    )))
}

/// Selects the `id` that the next character gets. It's after
/// `LAST_CHARACTER_ID` if none are left.
fn next_id(prefix: Option<&str>) -> String {
    let Tables {
        characters,
        last_removed,
        ..
    } = Tables::new(prefix);
    format!(
        "SELECT MAX({FIRST_CHARACTER_ID}, 1 + COALESCE((SELECT MAX(id) FROM {characters}), 0), 1 + COALESCE((SELECT id FROM {last_removed}), 0)) AS id"
    )
}

/// Parameters: account, name, creation time, setup ID, heritage group and
/// gender. Returns the ID, or nothing if the account is full, the name is in
/// use, or no IDs are left. Older databases can have the same name more than
/// once, so this can't be a unique index.
pub fn add_character(prefix: Option<&str>) -> String {
    let Tables { characters, .. } = Tables::new(prefix);
    let next = next_id(prefix);
    format!(
        "INSERT INTO {characters} (id, account, name, created_at, setup_id, heritage_group, gender) SELECT id, ?1, ?2, ?3, ?4, ?5, ?6 FROM ({next}) WHERE id <= {LAST_CHARACTER_ID} AND (SELECT COUNT(*) FROM {characters} WHERE account = ?1) < {MAX_CHARACTERS} AND NOT EXISTS (SELECT 1 FROM {characters} WHERE name = ?2 COLLATE NOCASE) RETURNING id"
    )
}

/// Parameters: account and name. Selects `reason`: why `add_character` didn't
/// add this character, for `not_added`.
pub fn why_not_added(prefix: Option<&str>) -> String {
    let Tables { characters, .. } = Tables::new(prefix);
    let next = next_id(prefix);
    format!(
        "SELECT CASE WHEN (SELECT COUNT(*) FROM {characters} WHERE account = ?1) >= {MAX_CHARACTERS} THEN 'full' WHEN ({next}) > {LAST_CHARACTER_ID} AND NOT EXISTS (SELECT 1 FROM {characters} WHERE name = ?2 COLLATE NOCASE) THEN 'no IDs' ELSE 'name' END AS reason"
    )
}

/// What to return for the `reason` that `why_not_added` selected.
pub fn not_added(reason: &str) -> Result<AddCharacter, StoreError> {
    match reason {
        "full" => Ok(AddCharacter::AccountFull),
        "no IDs" => Err(StoreError::no_ids_left()),
        _ => Ok(AddCharacter::NameInUse),
    }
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
/// each: the time. Those who have a removed character as a friend keep it on
/// their list until they remove it.
pub fn remove_deleted(prefix: Option<&str>) -> [String; 16] {
    let Tables {
        characters,
        stats,
        deletions,
        last_removed,
        oaths,
        service,
        waiting,
        charters,
        friends,
        progress,
        items,
        stamps,
        houses,
        lost_houses,
        contracts,
    } = Tables::new(prefix);
    let removed = removable_characters(prefix);
    [
        format!(
            "INSERT INTO {last_removed} (only_row, id) SELECT 1, character_id FROM {deletions} WHERE delete_at <= ?1 ON CONFLICT (only_row) DO UPDATE SET id = MAX(id, excluded.id)"
        ),
        format!("DELETE FROM {oaths} WHERE vassal_id IN ({removed}) OR patron_id IN ({removed})"),
        format!("DELETE FROM {service} WHERE vassal_id IN ({removed}) OR patron_id IN ({removed})"),
        format!("DELETE FROM {waiting} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {charters} WHERE monarch_id IN ({removed})"),
        format!(
            "UPDATE {charters} SET charter = json_set(charter, '$.approved', NULL) WHERE CASE WHEN json_valid(charter) THEN json_extract(charter, '$.approved.id') END IN ({removed})"
        ),
        format!("DELETE FROM {stats} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {friends} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {progress} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {items} WHERE owner IN ({removed})"),
        format!("DELETE FROM {stamps} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {houses} WHERE owner IN ({removed})"),
        format!("DELETE FROM {lost_houses} WHERE owner IN ({removed})"),
        format!("DELETE FROM {contracts} WHERE character_id IN ({removed})"),
        format!("DELETE FROM {characters} WHERE id IN ({removed})"),
        format!("DELETE FROM {deletions} WHERE delete_at <= ?1"),
    ]
}
