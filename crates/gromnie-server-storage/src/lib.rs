//! SQLite storage adapter for gromnie-server.
//!
//! Mirrors ACE's three-database layout over a single connection with attached
//! databases:
//!
//!   - **auth**  — `auth.db` (or in-memory): accounts
//!   - **shard** — `shard.db` (or in-memory): characters
//!   - **world** — `world.db` (or in-memory): world info, kinds of items, NPCs
//!
//! `open_file(dir)` attaches three files under `dir` and creates them
//! (recursively creating the directory). `in_memory()` attaches three
//! `:memory:` databases — same queries, no files, wiped on drop. `in_memory_from(dir)`
//! also takes what the operator imported into the files.
//!
//! Both run the same schema migrations (canonical schemas live in
//! `gromnie_server_core::store`). `rusqlite::Connection` is not `Sync`; it is
//! wrapped in a `Mutex` and the trait methods wrap the calls in trivially
//! polled futures, so callers see the same async trait the worker's D1
//! adapter implements.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::contracts::{self, ContractRecord, Tracked, TrackedRow};
use gromnie_server_core::corpses::{self, CorpseRecord};
use gromnie_server_core::experience::{CharacterStats, VITALS_COUNT};
use gromnie_server_core::fixtures::{self, FixtureRecord};
use gromnie_server_core::hand_ins::{self, HandIn};
use gromnie_server_core::items::Position;
use gromnie_server_core::items::books::{self, Page, PageChange};
use gromnie_server_core::items::deals::Deal;
use gromnie_server_core::items::inscriptions::{self, Inscription};
use gromnie_server_core::items::placements::{self, PlacementRecord};
use gromnie_server_core::items::store::{self as item_store, ContainedItem, Moved, MovedRow};
use gromnie_server_core::items::{
    Definition, GiveItem, GroundRow, ItemRecord, Move, NewItem, Stack, definitions,
};
use gromnie_server_core::links;
use gromnie_server_core::looks::clothing::ClothingTables;
use gromnie_server_core::looks::store as look_store;
use gromnie_server_core::looks::tables::{LookTable, Tables as ImportedLooks};
use gromnie_server_core::moderation::store::{self as moderation_store, Statement, Value};
use gromnie_server_core::moderation::{Record, Report, Role, Sanction, Sanctions};
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::{self, NpcRecord};
use gromnie_server_core::ownership::{self, Access, OwnedHouse, Purchase, Rent, RentPayment};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::recipes::{self, RecipeRecord};
use gromnie_server_core::rooms::store as room_store;
use gromnie_server_core::rooms::{AllRooms, Rooms};
use gromnie_server_core::shard_sql;
use gromnie_server_core::spells::{self, SpellRecord};
use gromnie_server_core::stamps::{self, Stamp};
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, Charter, Charters,
    FriendRecord, MemberRecord, MemberRow, OLD_ACCOUNTS, Oath, PassedUp, Played, Store, StoreError,
    WorldInfo, auth_schema, old_accounts_sql, save_played_sql, save_vitals_sql, shard_schema,
    vitals_text, world_schema,
};
use gromnie_server_core::ties::Ties;
use gromnie_server_core::treasure::{self, DetailsRecord};
use rusqlite::backup::Backup;
use rusqlite::limits::Limit;
use rusqlite::types::Value as SqlValue;
use rusqlite::{
    Connection, MAIN_DB, OpenFlags, OptionalExtension, Params, Transaction, TransactionBehavior,
    params_from_iter,
};

/// The alias of the shard database.
const SHARD: Option<&str> = Some("shard");
/// The alias of the world database.
const WORLD: Option<&str> = Some("world");

/// Three attached databases backed by a single SQLite connection.
#[derive(Debug)]
pub struct SqliteStore {
    conn: Mutex<Connection>,
    /// Where the file mode was opened; kept for log lines and tests.
    /// `None` for in-memory mode.
    data_dir: Option<PathBuf>,
}

fn err<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::new(e.to_string())
}

/// Escape a string for safe interpolation into an SQL literal.
fn sql_literal(value: &str) -> String {
    value.replace('\'', "''")
}

fn look_tables_as_json(tables: &ImportedLooks) -> Result<look_store::Rows, StoreError> {
    let mut rows = look_store::Rows::default();
    for (key, table) in &tables.looks {
        let json = serde_json::to_string(table).map_err(err)?;
        rows.looks.insert(*key, json);
    }
    for (id, clothing) in &tables.clothing {
        let json = serde_json::to_string(clothing).map_err(err)?;
        rows.clothing.insert(*id, json);
    }
    Ok(rows)
}

/// SQL that replaces what characters can look like, for a D1 database. SQLite
/// databases have `SqliteStore::set_look_tables`.
pub fn look_tables_as_sql(tables: &ImportedLooks) -> Result<String, StoreError> {
    let statements = look_store::replace(None, &look_tables_as_json(tables)?)?;
    Ok(statements.join("\n") + "\n")
}

/// SQL that replaces which rooms can be seen from which, for a D1 database, in
/// parts. SQLite databases have `SqliteStore::set_rooms`.
pub fn rooms_as_sql(rooms: &AllRooms) -> impl Iterator<Item = String> {
    room_store::replace(None, rooms).map(|statement| statement + "\n")
}

/// Attach the database at `path`, and check that it can be written: SQLite
/// opens read-only files without an error.
fn attach(conn: &Connection, path: &Path, alias: &str) -> rusqlite::Result<()> {
    let literal = sql_literal(&path.to_string_lossy());
    conn.execute_batch(&format!("ATTACH '{literal}' AS {alias};"))?;
    let version: i32 = conn.pragma_query_value(Some(alias), "user_version", |row| row.get(0))?;
    conn.pragma_update(Some(alias), "user_version", version)
}

/// Copy the database at `path` over the attached one. This only reads the file.
fn copy(path: &Path, conn: &mut Connection, alias: &str) -> rusqlite::Result<()> {
    let file = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let backup = Backup::new_with_names(&file, MAIN_DB, conn, alias)?;
    // All pages in one step. If a running server is writing, this waits and tries again.
    backup.run_to_completion(i32::MAX, Duration::from_millis(100), None)
}

/// The tables of the world database that the operator imports from their game client. The
/// server fills the others itself.
const IMPORTED: [&str; 3] = ["looks", "clothing", "rooms"];

/// Take the imported tables from the world database at `path`. The rest of it can be from
/// another version.
fn copy_imported(path: &Path, conn: &mut Connection) -> rusqlite::Result<()> {
    conn.execute_batch("ATTACH ':memory:' AS imported;")?;
    copy(path, conn, "imported")?;
    for table in IMPORTED {
        if conn.table_exists(Some("imported"), table)? {
            conn.execute_batch(&format!(
                "INSERT INTO world.{table} SELECT * FROM imported.{table};"
            ))?;
        }
    }
    conn.execute_batch("DETACH imported;")
}

/// SQLite with the limits that hosted D1 has, so that queries which it would refuse fail
/// here too. From https://developers.cloudflare.com/d1/platform/limits/ in December 2026.
fn connect() -> rusqlite::Result<Connection> {
    let conn = Connection::open_in_memory()?;
    for (limit, most) in [
        (Limit::SQLITE_LIMIT_FUNCTION_ARG, 127),
        (Limit::SQLITE_LIMIT_COLUMN, 100),
        (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 100),
        (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 5),
        (Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 50),
    ] {
        conn.set_limit(limit, most)?;
    }
    Ok(conn)
}

/// What a server tells about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// When the shard database was made, in seconds since 1970. Characters from before that
    /// are gone. If it's from a version that didn't keep that, it's when the oldest character
    /// that it had then was made.
    pub since: u64,
    pub accounts: u64,
}

impl SqliteStore {
    /// Ephemeral store: three `:memory:` databases, no files.
    pub fn in_memory() -> Result<Self, StoreError> {
        let conn = connect().map_err(err)?;
        // A separate attach per database, each a private `:memory:` db.
        conn.execute_batch("ATTACH ':memory:' AS auth;")
            .map_err(err)?;
        conn.execute_batch("ATTACH ':memory:' AS shard;")
            .map_err(err)?;
        conn.execute_batch("ATTACH ':memory:' AS world;")
            .map_err(err)?;
        let store = Self {
            conn: Mutex::new(conn),
            data_dir: None,
        };
        store.migrate()?;
        Ok(store)
    }

    /// The same, but with the looks and rooms that were imported into the `world.db` under
    /// `dir`, if there is one. It never writes there.
    pub fn in_memory_from<P: AsRef<Path>>(dir: P) -> Result<Self, StoreError> {
        let store = Self::in_memory()?;
        let path = dir.as_ref().join("world.db");
        let failed =
            |error: &dyn std::fmt::Display| StoreError::new(format!("{}: {error}", path.display()));
        if path.try_exists().map_err(|error| failed(&error))? {
            copy_imported(&path, &mut *store.lock()?).map_err(|error| failed(&error))?;
        }
        Ok(store)
    }

    /// Persistent store: three files under `dir` (`auth.db`, `shard.db`,
    /// `world.db`), creating the directory if needed. Fails if one of them can't
    /// be read or written.
    pub fn open_file<P: AsRef<Path>>(dir: P) -> Result<Self, StoreError> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)
            .map_err(|error| StoreError::new(format!("{}: {error}", dir.display())))?;
        let conn = connect().map_err(err)?;
        for alias in ["auth", "shard", "world"] {
            let path = dir.join(format!("{alias}.db"));
            attach(&conn, &path, alias)
                .map_err(|error| StoreError::new(format!("{}: {error}", path.display())))?;
        }

        let store = Self {
            conn: Mutex::new(conn),
            data_dir: Some(dir),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Directory the persistent files live in (`None` for in-memory mode).
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Apply the canonical schema to all three databases. Idempotent. If
    /// it fails, such as for databases from an older version, nothing changes.
    pub fn migrate(&self) -> Result<(), StoreError> {
        let mut conn = self.lock()?;
        // One transaction, as each commit waits for the disk several times.
        // Immediate, so that it waits if a running server is writing.
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        self.migrate_in(&transaction)?;
        transaction.commit().map_err(err)
    }

    fn migrate_in(&self, conn: &Transaction<'_>) -> Result<(), StoreError> {
        let mut old_accounts = conn.prepare(&old_accounts_sql(DATABASE)).map_err(err)?;
        if old_accounts.exists([]).map_err(err)? {
            let path = self.data_dir.as_ref().map(|dir| dir.join("auth.db"));
            let path = path.unwrap_or_default();
            return Err(StoreError::new(format!(
                "{}: {OLD_ACCOUNTS}",
                path.display()
            )));
        }
        let old = conn.query_row(&definitions::count_old_tables(WORLD), [], |row| row.get(0));
        definitions::check_old_tables(old.map_err(err)?)?;
        conn.execute_batch(&auth_schema(Some("auth")))
            .map_err(err)?;
        conn.execute_batch(&shard_schema(Some("shard")))
            .map_err(err)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS shard.beginning (only_row INTEGER PRIMARY KEY CHECK (only_row = 1), at INTEGER NOT NULL);
             INSERT OR IGNORE INTO shard.beginning (only_row, at) SELECT 1, coalesce(CAST(min(created_at) AS INTEGER), unixepoch()) FROM shard.characters;",
        )
        .map_err(err)?;
        conn.execute_batch(&world_schema(Some("world")))
            .map_err(err)?;
        // Older databases predate character appearance columns; add them so
        // existing shards keep opening after the setup fields were introduced.
        let mut columns = Vec::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA shard.table_info(characters)")
                .map_err(err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(err)?;
            for row in rows {
                columns.push(row.map_err(err)?);
            }
        }
        for (name, ddl) in [
            (
                "setup_id",
                "ALTER TABLE shard.characters ADD COLUMN setup_id INTEGER NOT NULL DEFAULT 33554433",
            ),
            (
                "heritage_group",
                "ALTER TABLE shard.characters ADD COLUMN heritage_group INTEGER NOT NULL DEFAULT 1",
            ),
            (
                "gender",
                "ALTER TABLE shard.characters ADD COLUMN gender INTEGER NOT NULL DEFAULT 1",
            ),
        ] {
            if !columns.iter().any(|c| c == name) {
                conn.execute_batch(ddl).map_err(err)?;
            }
        }
        let wrong = conn.query_row(&shard_sql::count_wrong_ids(SHARD), [], |row| row.get(0));
        shard_sql::check_ids(wrong.map_err(err)?)?;
        let tables = conn.query_row(&item_store::count_tables(SHARD), [], |row| row.get(0));
        item_store::check_tables(tables.map_err(err)?)
    }

    pub fn summary(&self) -> Result<Summary, StoreError> {
        let sql = "SELECT (SELECT at FROM shard.beginning), (SELECT count(*) FROM auth.accounts)";
        let found = self.lock()?.query_row(sql, [], |row| {
            let [since, accounts]: [i64; 2] = [row.get(0)?, row.get(1)?];
            Ok((since, accounts))
        });
        let (since, accounts) = found.map_err(err)?;
        Ok(Summary {
            since: since.try_into().map_err(err)?,
            accounts: accounts.try_into().map_err(err)?,
        })
    }

    /// Give `account` a role, for the operator. Returns whether there's such an
    /// account.
    pub fn set_role(&self, account: &str, role: Role) -> Result<bool, StoreError> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        execute_all(
            &transaction,
            moderation_store::set_role(DATABASE, account, role),
        )?;
        // In the same transaction, so that nobody can register it in between.
        let exists = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM auth.accounts WHERE name = ?1)",
                [account],
                |row| row.get(0),
            )
            .map_err(err)?;
        transaction.commit().map_err(err)?;
        Ok(exists)
    }

    /// Link `account` to `did`, for the operator. Returns whether there's such an account.
    pub fn link_account(&self, account: &str, did: &str) -> Result<bool, StoreError> {
        self.run(links::link(DATABASE, account, did))
    }

    /// Undo that. Returns whether `account` was linked.
    pub fn unlink_account(&self, account: &str) -> Result<bool, StoreError> {
        self.run(links::unlink(DATABASE, account))
    }

    /// Replace what characters can look like, for the operator. Those who are in
    /// the world keep their look until they enter it again.
    pub fn set_look_tables(&self, tables: &ImportedLooks) -> Result<(), StoreError> {
        let tables = look_tables_as_json(tables)?;
        let statements = look_store::replace(WORLD, &tables)?;
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        for statement in statements {
            transaction.execute_batch(&statement).map_err(err)?;
        }
        transaction.commit().map_err(err)
    }

    /// Replace which rooms can be seen from which, for the operator. A server keeps
    /// what it has read until it's started again.
    pub fn set_rooms(&self, rooms: &AllRooms) -> Result<(), StoreError> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        for statement in room_store::replace(WORLD, rooms) {
            transaction.execute_batch(&statement).map_err(err)?;
        }
        transaction.commit().map_err(err)
    }

    /// Give the character called `name`, in any case, a new item, for the
    /// operator. They see it the next time they enter the world.
    pub fn give_item(&self, name: &str, stack: Stack) -> Result<GiveItem, StoreError> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let is_pack = stack.takes_pack_slot();
        let own = stack.own_text();
        let params = (name, stack.class(), stack.amount(), is_pack, own.as_deref());
        let given = transaction
            .query_row(&item_store::give_item("shard", "world"), params, |row| {
                row.get(0)
            })
            .optional()
            .map_err(err)?;
        let exists: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM shard.characters WHERE name = ?1 COLLATE NOCASE)",
                [name],
                |row| row.get(0),
            )
            .map_err(err)?;
        transaction.commit().map_err(err)?;
        Ok(match given {
            Some(id) => GiveItem::Given(id),
            None if exists => GiveItem::PackFull,
            None => GiveItem::NoCharacter,
        })
    }

    /// Erase the character's stamp for `quest`, or all of theirs, for the operator. Returns
    /// the quests, in order.
    pub fn reset_stamps(
        &self,
        character_id: u32,
        quest: Option<&str>,
    ) -> Result<Vec<String>, StoreError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&stamps::reset(SHARD)).map_err(err)?;
        let quests = stmt.query_map((character_id, quest), |row| row.get(0));
        let quests = quests.map_err(err)?.collect::<Result<Vec<_>, _>>();
        let mut quests = quests.map_err(err)?;
        quests.sort();
        Ok(quests)
    }

    /// The definition of the item called `name`, in any case, or of the class that it says.
    pub fn find_definition(&self, name: &str) -> Result<Option<Definition>, StoreError> {
        let conn = self.lock()?;
        let found = conn.query_row(&definitions::find(WORLD), [name], |row| {
            row.get::<_, String>(0)
        });
        let found = found.optional().map_err(err)?;
        found
            .map(|definition| serde_json::from_str(&definition).map_err(err))
            .transpose()
    }

    /// The names of the first `count` kinds of items.
    pub fn definition_names(&self, count: u32) -> Result<Vec<String>, StoreError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&definitions::names(WORLD)).map_err(err)?;
        let names = stmt.query_map([count], |row| row.get(0)).map_err(err)?;
        names.collect::<Result<_, _>>().map_err(err)
    }

    /// Run all of `statements`, or none.
    /// Returns whether the first statement changed something.
    fn run(&self, statements: Vec<Statement>) -> Result<bool, StoreError> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let is_changed = execute_all(&transaction, statements)?;
        transaction.commit().map_err(err)?;
        Ok(is_changed)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn
            .lock()
            .map_err(|_| StoreError::new("a panic interrupted an earlier use of the database"))
    }
}

fn execute_all(
    transaction: &Transaction<'_>,
    statements: Vec<Statement>,
) -> Result<bool, StoreError> {
    let mut first = None;
    for (sql, values) in statements {
        let values = values.into_iter().map(parameter);
        let changed = transaction
            .execute(&sql, params_from_iter(values))
            .map_err(err)?;
        first.get_or_insert(changed);
    }
    Ok(first.is_some_and(|changed| changed > 0))
}

/// The alias of the database with accounts and what moderators do.
const DATABASE: Option<&str> = Some("auth");

/// Run a query that takes a number and selects pages.
fn list_pages(conn: &Connection, sql: &str, of: u32) -> Result<Vec<Page>, StoreError> {
    let mut stmt = conn.prepare(sql).map_err(err)?;
    let pages = stmt.query_map([of], |row| row.get::<_, String>(0));
    let pages = pages.map_err(err)?;
    pages
        .map(|page| serde_json::from_str(&page.map_err(err)?).map_err(err))
        .collect()
}

fn parameter(value: Value) -> rusqlite::types::Value {
    match value {
        Value::Null => rusqlite::types::Value::Null,
        Value::Number(number) => number.into(),
        Value::Text(text) => text.to_string().into(),
    }
}

impl SqliteStore {
    /// Run a statement that returns the ID of the character it changed, if any.
    /// Returns whether it did.
    fn change_character(&self, sql: &str, params: impl Params) -> Result<bool, StoreError> {
        let conn = self.lock()?;
        let changed = conn.query_row(sql, params, |_| Ok(())).optional();
        Ok(changed.map_err(err)?.is_some())
    }

    /// Change what a character has, completely or not at all.
    /// `vitals` are those that the character has after it, if it changes them.
    fn change_items(
        &self,
        character_id: u32,
        planned: &Move,
        vitals: Option<[u32; VITALS_COUNT]>,
    ) -> Result<Option<Moved>, StoreError> {
        let params = item_store::move_parameters(character_id, planned);
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let [mut change, clean_up] = item_store::move_items(SHARD);
        if let Some(vitals) = vitals {
            let [owners, before, _] = &params;
            let save = save_vitals_sql(SHARD);
            let params = (character_id, vitals_text(vitals), owners, before);
            transaction.execute(&save, params).map_err(err)?;
        }
        let rows: Vec<MovedRow> = {
            let [owners, before, changed] = params;
            let mut params: Vec<SqlValue> = Vec::new();
            if let Some(stamp) = planned.stamp() {
                let [record, change_after, _] = stamps::move_items(SHARD);
                let old = stamp.before;
                let new = stamp.given()?;
                let key = rusqlite::params![
                    character_id,
                    stamp.quest,
                    new.times,
                    new.stamped_at,
                    old.map(|stamp| stamp.times),
                    old.map(|stamp| stamp.stamped_at),
                    owners,
                    before,
                ];
                transaction.execute(&record, key).map_err(err)?;
                change = change_after;
                params.extend([
                    character_id.into(),
                    stamp.quest.clone().into(),
                    new.times.into(),
                    new.stamped_at.into(),
                ]);
            }
            params.extend([owners, before, changed].map(SqlValue::from));
            let mut stmt = transaction.prepare(&change).map_err(err)?;
            let rows = stmt.query_map(params_from_iter(params), moved_row);
            let rows = rows.map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)?
        };
        // An error undoes it.
        let moved = item_store::moved(planned, &rows)?;
        transaction.execute(&clean_up, []).map_err(err)?;
        transaction.commit().map_err(err)?;
        Ok(moved)
    }

    /// Hand in an item, completely or not at all. This runs every statement, also if
    /// the first one did nothing, so that it's the same as D1.
    fn finish_hand_in(
        &self,
        character_id: u32,
        hand_in: &HandIn,
    ) -> Result<Option<Moved>, StoreError> {
        let new = serde_json::to_string(&hand_in.stats).map_err(err)?;
        let marked = hand_ins::marked(&new);
        let [owners, before, changed] = hand_ins::item_parameters(character_id, hand_in);
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let old: Option<String> = transaction
            .query_row(
                "SELECT stats FROM shard.character_stats WHERE character_id = ?1",
                [character_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(err)?;
        let Some(old) = old else {
            return Ok(None);
        };
        // As in `replace_stats`
        let parsed: CharacterStats = serde_json::from_str(&old).map_err(err)?;
        if parsed != hand_in.old_stats {
            return Ok(None);
        }
        let [mark, stamp, erase, give, change, clean_up, unmark] = hand_ins::hand_in(SHARD);
        let stamps = hand_in.stamps();
        let quests = stamps.map(|it| it.map(|stamp| stamp.quest.as_str()));
        let had = stamps.map(|it| it.and_then(|stamp| stamp.before));
        let params = rusqlite::params![
            character_id,
            old,
            marked,
            owners,
            before,
            quests[0],
            had[0].map(|stamp| stamp.times),
            had[0].map(|stamp| stamp.stamped_at),
            quests[1],
            had[1].map(|stamp| stamp.times),
            had[1].map(|stamp| stamp.stamped_at),
        ];
        let is_marked = transaction
            .query_row(&mark, params, |_| Ok(()))
            .optional()
            .map_err(err)?
            .is_some();
        for new in hand_in.new_stamps() {
            let params = rusqlite::params![
                character_id,
                marked,
                new.map(|(quest, _)| quest),
                new.map(|(_, stamp)| stamp.times),
                new.map(|(_, stamp)| stamp.stamped_at),
            ];
            transaction.execute(&stamp, params).map_err(err)?;
        }
        let [first, second] = hand_in.erased();
        let params = (character_id, &marked, first, second);
        transaction.execute(&erase, params).map_err(err)?;
        let params = (character_id, &marked, hand_in.contract);
        transaction.execute(&give, params).map_err(err)?;
        let rows: Vec<MovedRow> = {
            let mut stmt = transaction.prepare(&change).map_err(err)?;
            let params = rusqlite::params![character_id, marked, owners, before, changed];
            let rows = stmt.query_map(params, moved_row).map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)?
        };
        transaction.execute(&clean_up, []).map_err(err)?;
        let params = (character_id, marked, new);
        transaction.execute(&unmark, params).map_err(err)?;
        // An error undoes it.
        let moved = hand_ins::handed_in(hand_in, is_marked, &rows)?;
        transaction.commit().map_err(err)?;
        Ok(moved)
    }

    /// Pay for a house or its rent, completely or not at all. `claim` marks the house,
    /// `after` are the statements that take its number, after the items changed. This runs
    /// every statement, also if the first one did nothing, so that it's the same as D1.
    fn pay_for_house(
        &self,
        house: u32,
        deal: &Deal,
        items: &[String; 3],
        claim: (&str, impl rusqlite::Params),
        [pay, clean_up]: [&str; 2],
        after: &[&str],
    ) -> Result<bool, StoreError> {
        let [owners, before, changed] = items;
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let claimed = transaction.query_row(claim.0, claim.1, |_| Ok(()));
        let is_marked = claimed.optional().map_err(err)?.is_some();
        let rows: Vec<MovedRow> = {
            let mut stmt = transaction.prepare(pay).map_err(err)?;
            let rows = stmt.query_map((house, owners, before, changed), moved_row);
            let rows = rows.map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)?
        };
        transaction.execute(clean_up, []).map_err(err)?;
        for sql in after {
            transaction.execute(sql, [house]).map_err(err)?;
        }
        // An error undoes it.
        let is_paid = ownership::paid(deal, is_marked, &rows)?;
        transaction.commit().map_err(err)?;
        Ok(is_paid)
    }

    fn finish_purchase(&self, buyer: u32, purchase: &Purchase) -> Result<bool, StoreError> {
        let Purchase {
            house,
            now,
            deal,
            storage,
        } = purchase;
        let items = ownership::item_parameters(buyer, deal);
        let [claim, pay, clean_up, empty, note, unmark] = ownership::buy(SHARD, storage);
        let params = (buyer, house, now, &items[0], &items[1]);
        let claim = (&*claim, params);
        self.pay_for_house(
            *house,
            deal,
            &items,
            claim,
            [&pay, &clean_up],
            &[&empty, &note, &unmark],
        )
    }

    fn finish_rent(&self, payer: u32, payment: &RentPayment) -> Result<bool, StoreError> {
        let RentPayment { rent, paid, deal } = payment;
        let items = ownership::item_parameters(payer, deal);
        let [claim, pay, clean_up, unmark] = ownership::pay(SHARD);
        let Rent {
            house,
            owner,
            since,
            paid: before,
        } = rent;
        let params = (house, owner, since, before, paid, &items[0], &items[1]);
        let claim = (&*claim, params);
        self.pay_for_house(*house, deal, &items, claim, [&pay, &clean_up], &[&unmark])
    }

    fn take_house(&self, rent: &Rent) -> Result<bool, StoreError> {
        let Rent {
            house,
            owner,
            since,
            paid,
        } = rent;
        let [note, lose] = ownership::lose(SHARD);
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(err)?;
        let params = (house, owner, since, paid);
        transaction.execute(&note, params).map_err(err)?;
        let lost = transaction.query_row(&lose, params, |_| Ok(()));
        let is_lost = lost.optional().map_err(err)?.is_some();
        transaction.commit().map_err(err)?;
        Ok(is_lost)
    }
}

fn moved_row(row: &rusqlite::Row) -> rusqlite::Result<MovedRow> {
    Ok(MovedRow {
        id: row.get("id")?,
        class: row.get("class")?,
        container: row.get("container")?,
        place: row.get("place")?,
    })
}

/// Read a character from its columns, in the order of the table.
fn character(row: &rusqlite::Row) -> rusqlite::Result<CharacterRecord> {
    Ok(CharacterRecord {
        id: row.get(0)?,
        account: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        setup_id: row.get(4)?,
        heritage_group: row.get(5)?,
        gender: row.get(6)?,
        delete_at: row.get(7)?,
    })
}

/// Read a member of an allegiance from its columns, in the order that
/// `shard_sql::allegiance_members` selects them.
fn member(row: &rusqlite::Row) -> rusqlite::Result<MemberRecord> {
    let row = MemberRow {
        id: row.get(0)?,
        account: row.get(1)?,
        name: row.get(2)?,
        heritage_group: row.get(3)?,
        gender: row.get(4)?,
        stats: row.get(5)?,
        played: row.get(6)?,
        patron_id: row.get(7)?,
        sworn_at: row.get(8)?,
        played_at: row.get(9)?,
        passes_up: row.get(10)?,
        passed_up: row.get(11)?,
        waiting: row.get(12)?,
    };
    Ok(row.into_record(|stats| serde_json::from_str(stats).ok()))
}

impl Store for SqliteStore {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = "SELECT name, password_hash, created_at FROM auth.accounts WHERE name = ?1";
            let account = conn.query_row(sql, [name], |row| {
                Ok(AccountRecord {
                    name: row.get(0)?,
                    password_hash: row.get(1)?,
                    created_at: row.get(2)?,
                })
            });
            account.optional().map_err(err)
        })
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let added = conn.execute(
                "INSERT OR IGNORE INTO auth.accounts (name, password_hash, created_at) VALUES (?1, ?2, ?3)",
                (name, password_hash, created_at),
            );
            Ok(added.map_err(err)? > 0)
        })
    }

    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let hash = password_hash;
            self.run(links::create_account(DATABASE, name, hash, created_at, did))
        })
    }

    fn get_did<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let did = conn.query_row(&links::get_did(DATABASE), [account], |row| row.get(0));
            did.optional().map_err(err)
        })
    }

    fn use_ticket<'a>(
        &'a self,
        id: &'a str,
        expires: f64,
        forget: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = "DELETE FROM auth.used_tickets WHERE expires <= ?1";
            conn.execute(sql, [forget]).map_err(err)?;
            let added = conn.execute(
                "INSERT OR IGNORE INTO auth.used_tickets (id, expires) VALUES (?1, ?2)",
                (id, expires),
            );
            Ok(added.map_err(err)? > 0)
        })
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stats = stats.map(serde_json::to_string).transpose().map_err(err)?;
            let mut conn = self.lock()?;
            // This rolls back unless it's committed.
            let conn = conn.transaction().map_err(err)?;

            let account_exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM auth.accounts WHERE name = ?1)",
                    [account],
                    |row| row.get(0),
                )
                .map_err(err)?;
            if !account_exists {
                return Ok(AddCharacter::NoAccount);
            }

            let added = conn
                .query_row(
                    &shard_sql::add_character(SHARD),
                    (
                        account,
                        name,
                        created_at,
                        setup.setup_id,
                        setup.heritage_group,
                        setup.gender,
                    ),
                    |row| row.get(0),
                )
                .optional()
                .map_err(err)?;
            if let Some(id) = added {
                if let Some(stats) = stats {
                    // The new character can't have any, so replace what's left
                    // over from one that had this ID.
                    conn.execute(
                        "INSERT OR REPLACE INTO shard.character_stats (character_id, stats) VALUES (?1, ?2)",
                        (id, stats),
                    )
                    .map_err(err)?;
                }
                conn.execute(
                    &item_store::add_starting_items(SHARD),
                    (account, name, item_store::new_items(items)),
                )
                .map_err(err)?;
                conn.commit().map_err(err)?;
                return Ok(AddCharacter::Added(id));
            }
            let reason: String = conn
                .query_row(&shard_sql::why_not_added(SHARD), [account, name], |row| {
                    row.get(0)
                })
                .map_err(err)?;
            shard_sql::not_added(&reason)
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare("SELECT stats FROM shard.character_stats WHERE character_id = ?1")
                .map_err(err)?;
            let mut rows = stmt.query([character_id]).map_err(err)?;
            let row = rows.next().map_err(err)?;
            let parsed = match row {
                Some(row) => {
                    let json: String = row.get(0).map_err(err)?;
                    serde_json::from_str(&json).map_err(err)?
                }
                None => return Ok(None),
            };
            Ok(Some(parsed))
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let json = serde_json::to_string(stats).map_err(err)?;
            conn.execute(
                "INSERT OR REPLACE INTO shard.character_stats (character_id, stats) VALUES (?1, ?2)",
                (character_id, json),
            )
            .map_err(err)?;
            Ok(())
        })
    }

    fn replace_stats<'a>(
        &'a self,
        character_id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let new = serde_json::to_string(new).map_err(err)?;
            let conn = self.lock()?;
            let stored: Option<String> = conn
                .query_row(
                    "SELECT stats FROM shard.character_stats WHERE character_id = ?1",
                    [character_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(err)?;
            // Older characters were stored without some fields, so this
            // compares what the text means.
            let parsed: Option<CharacterStats> = stored
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(err)?;
            if parsed.as_ref() != old {
                return Ok(false);
            }
            // Another process can use the same files, so check again.
            let changed = match stored {
                Some(stored) => conn.execute(
                    "UPDATE shard.character_stats SET stats = ?2 WHERE character_id = ?1 AND stats = ?3",
                    (character_id, new, stored),
                ),
                None => conn.execute(
                    "INSERT OR IGNORE INTO shard.character_stats (character_id, stats) VALUES (?1, ?2)",
                    (character_id, new),
                ),
            };
            Ok(changed.map_err(err)? == 1)
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&format!(
                    "{} WHERE c.account = ?1 ORDER BY c.id",
                    shard_sql::select_characters(SHARD)
                ))
                .map_err(err)?;
            let rows = stmt.query_map([account], character).map_err(err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(err)?);
            }
            Ok(out)
        })
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            let conn = self.lock()?;
            let select = shard_sql::select_characters(SHARD);
            let found = match key {
                CharacterKey::Id(id) => {
                    conn.query_row(&format!("{select} WHERE c.id = ?1"), [id], character)
                }
                CharacterKey::Name(name) => conn.query_row(
                    &format!("{select} WHERE c.name = ?1 COLLATE NOCASE ORDER BY c.id LIMIT 1"),
                    [name],
                    character,
                ),
            };
            found.optional().map_err(err)
        })
    }

    fn save_played(
        &self,
        character_id: u32,
        progress: Played,
    ) -> Pin<Box<dyn Future<Output = Result<Played, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let sql = save_played_sql(Some("shard"));
            let place = progress.place.map(Position::to_text);
            let vitals = progress.vitals_text();
            let lifestone = progress.lifestone.map(Position::to_text);
            let ties = progress.ties.map(Ties::to_text);
            let values = (
                character_id,
                progress.seconds,
                place,
                vitals,
                lifestone,
                ties,
            );
            self.lock()?
                .query_row(&sql, values, |row| {
                    let text = |index| row.get::<_, Option<String>>(index);
                    let (place, vitals) = (text(1)?, text(2)?);
                    let (lifestone, ties) = (text(3)?, text(4)?);
                    Ok(Played::from_row(
                        row.get(0)?,
                        place.as_deref(),
                        vitals.as_deref(),
                        lifestone.as_deref(),
                        ties.as_deref(),
                    ))
                })
                .map_err(err)
        })
    }

    fn list_items(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ItemRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&item_store::list_items(SHARD)).map_err(err)?;
            let items = stmt.query_map([character_id], |row| {
                Ok(ItemRecord {
                    id: row.get(0)?,
                    class: row.get(1)?,
                    amount: row.get(2)?,
                    container: row.get(3)?,
                    place: row.get(4)?,
                    uses: row.get(5)?,
                    own: row.get(6)?,
                })
            });
            items.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContainedItem>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let containers = serde_json::to_string(containers).map_err(err)?;
            let conn = self.lock()?;
            let sql = item_store::list_items_of(SHARD);
            let mut stmt = conn.prepare(&sql).map_err(err)?;
            let items = stmt.query_map([containers], |row| {
                let item = ItemRecord {
                    id: row.get(1)?,
                    class: row.get(2)?,
                    amount: row.get(3)?,
                    container: row.get(4)?,
                    place: row.get(5)?,
                    uses: row.get(6)?,
                    own: row.get(7)?,
                };
                Ok((row.get(0)?, item))
            });
            items.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn item_definitions<'a>(
        &'a self,
        classes: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Definition>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let classes = serde_json::to_string(classes).map_err(err)?;
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&definitions::list(WORLD)).map_err(err)?;
            let found = stmt.query_map([classes], |row| row.get::<_, String>(0));
            let found = found.map_err(err)?.collect::<Result<Vec<_>, _>>();
            let found = found.map_err(err)?.into_iter();
            // One that can't be read counts as missing, and must not hide others.
            Ok(found
                .filter_map(|definition| serde_json::from_str(&definition).ok())
                .collect())
        })
    }

    fn book_pages(
        &self,
        class: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            list_pages(&conn, &books::list(WORLD), class)
        })
    }

    fn ground_items(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GroundRow>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = item_store::ground_items(SHARD);
            let mut stmt = conn.prepare(&sql).map_err(err)?;
            let items = stmt.query_map([], |row| {
                Ok(GroundRow {
                    id: row.get(0)?,
                    class: row.get(1)?,
                    amount: row.get(2)?,
                    location: row.get(3)?,
                    dropped_at: row.get(4)?,
                    uses: row.get(5)?,
                    own: row.get(6)?,
                })
            });
            items.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn remove_ground_items<'a>(
        &'a self,
        ids: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let ids = serde_json::to_string(ids).map_err(err)?;
            let sql = item_store::remove_ground_items(SHARD);
            self.lock()?.execute(&sql, [ids]).map_err(err)?;
            Ok(())
        })
    }

    fn inscription(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Inscription>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = inscriptions::get(SHARD);
            let found = conn.query_row(&sql, [item], |row| row.get::<_, String>(0));
            let found = found.optional().map_err(err)?;
            found
                .map(|inscription| serde_json::from_str(&inscription).map_err(err))
                .transpose()
        })
    }

    fn written_items<'a>(
        &'a self,
        owners: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let owners = serde_json::to_string(owners).map_err(err)?;
            let conn = self.lock()?;
            let sql = inscriptions::written_items(SHARD);
            let mut stmt = conn.prepare(&sql).map_err(err)?;
            let ids = stmt.query_map([owners], |row| row.get(0));
            ids.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn inscribe<'a>(
        &'a self,
        item: u32,
        inscription: &'a Inscription,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let (sql, values) = inscriptions::set(SHARD, item, inscription);
            let values = values.into_iter().map(parameter);
            self.change_character(&sql, params_from_iter(values))
        })
    }

    fn item_pages(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            list_pages(&conn, &books::item_pages(SHARD), item)
        })
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let (sql, values) = books::change_page(SHARD, owner, item, page, change);
            let values = values.into_iter().map(parameter);
            self.change_character(&sql, params_from_iter(values))
        })
    }

    fn move_items<'a>(
        &'a self,
        character_id: u32,
        planned: &'a Move,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.change_items(character_id, planned, None) })
    }

    fn make_deal<'a>(
        &'a self,
        character_id: u32,
        deal: &'a Deal,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.change_items(character_id, deal.change(), deal.vitals()) })
    }

    fn item_placements(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PlacementRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&placements::list(WORLD)).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let placements = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(placements.collect())
        })
    }

    fn stamp<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Stamp>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let key = (character_id, quest);
            conn.query_row(&stamps::find(SHARD), key, |row| {
                Ok(Stamp {
                    times: row.get(0)?,
                    stamped_at: row.get(1)?,
                })
            })
            .optional()
            .map_err(err)
        })
    }

    fn count_kill<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let params = (character_id, quest, goal, now, begins);
            conn.query_row(&stamps::count_kill(SHARD), params, |row| row.get(0))
                .optional()
                .map_err(err)
        })
    }

    fn tracked(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Tracked, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&contracts::tracked(SHARD)).map_err(err)?;
            let rows = stmt.query_map([character_id], |row| {
                Ok(TrackedRow {
                    contract: row.get(0)?,
                    quest: row.get(1)?,
                    times: row.get(2)?,
                    stamped_at: row.get(3)?,
                })
            });
            rows.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn abandon_contract(
        &self,
        character_id: u32,
        contract: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(async move {
            let abandoned = self
                .lock()?
                .execute(&contracts::abandon(SHARD), [character_id, contract]);
            abandoned.map(drop).map_err(err)
        })
    }

    fn hand_in<'a>(
        &'a self,
        character_id: u32,
        hand_in: &'a HandIn,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.finish_hand_in(character_id, hand_in) })
    }

    fn list_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FriendRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(
                    "SELECT friend_id, name FROM shard.character_friends WHERE character_id = ?1 ORDER BY friend_id",
                )
                .map_err(err)?;
            let friends = stmt
                .query_map([character_id], |row| {
                    Ok(FriendRecord {
                        id: row.get(0)?,
                        name: row.get(1)?,
                    })
                })
                .map_err(err)?;
            friends.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn add_friend<'a>(
        &'a self,
        character_id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<AddFriend, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            // One statement, because another process can use the same files.
            let added = conn
                .execute(
                    "INSERT INTO shard.character_friends (character_id, friend_id, name) SELECT ?1, ?2, ?3 WHERE (SELECT COUNT(*) FROM shard.character_friends WHERE character_id = ?1 AND friend_id <> ?2) < ?4 ON CONFLICT (character_id, friend_id) DO UPDATE SET name = excluded.name WHERE name <> excluded.name",
                    (character_id, friend.id, &friend.name, limit),
                )
                .map_err(err)?;
            if added > 0 {
                return Ok(AddFriend::Added);
            }
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM shard.character_friends WHERE character_id = ?1 AND friend_id = ?2)",
                    (character_id, friend.id),
                    |row| row.get(0),
                )
                .map_err(err)?;
            Ok(if exists {
                AddFriend::AlreadyAdded
            } else {
                AddFriend::Full
            })
        })
    }

    fn remove_friend<'a>(
        &'a self,
        character_id: u32,
        friend_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            self.lock()?
                .execute(
                    "DELETE FROM shard.character_friends WHERE character_id = ?1 AND friend_id = ?2",
                    (character_id, friend_id),
                )
                .map_err(err)?;
            Ok(())
        })
    }

    fn clear_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            self.lock()?
                .execute(
                    "DELETE FROM shard.character_friends WHERE character_id = ?1",
                    [character_id],
                )
                .map_err(err)?;
            Ok(())
        })
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        delete_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let sql = shard_sql::delete_character(SHARD);
            self.change_character(&sql, (account, character_id, delete_at))
        })
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let sql = shard_sql::restore_character(SHARD);
            self.change_character(&sql, (account, character_id, now))
        })
    }

    fn remove_deleted(
        &self,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let mut conn = self.lock()?;
            let transaction = conn.transaction().map_err(err)?;
            let removed = {
                let sql = shard_sql::removable_characters(SHARD);
                let mut stmt = transaction.prepare(&sql).map_err(err)?;
                let ids = stmt.query_map([now], |row| row.get(0)).map_err(err)?;
                ids.collect::<Result<_, _>>().map_err(err)?
            };
            for sql in shard_sql::remove_deleted(SHARD) {
                transaction.execute(&sql, [now]).map_err(err)?;
            }
            transaction.commit().map_err(err)?;
            Ok(removed)
        })
    }

    fn allegiance_members(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MemberRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = shard_sql::allegiance_members(SHARD);
            let mut stmt = conn.prepare(&sql).map_err(err)?;
            let members = stmt.query_map([], member).map_err(err)?;
            members.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn swear(
        &self,
        vassal: u32,
        oath: Oath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let Oath {
                patron, sworn_at, ..
            } = oath;
            let mut conn = self.lock()?;
            let transaction = conn.transaction().map_err(err)?;
            let [swear, serve] = shard_sql::swear(SHARD);
            let sworn = transaction.query_row(&swear, (vassal, patron, sworn_at), |_| Ok(()));
            if sworn.optional().map_err(err)?.is_none() {
                return Ok(None);
            }
            let params = (vassal, patron, sworn_at, oath.played_at, oath.passes_up);
            let passed_up = transaction.query_row(&serve, params, |row| row.get(0));
            let passed_up = passed_up.map_err(err)?;
            transaction.commit().map_err(err)?;
            Ok(Some(passed_up))
        })
    }

    fn pass_up<'a>(
        &'a self,
        passed: &'a [PassedUp],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let passed = serde_json::to_string(passed).map_err(err)?;
            let mut conn = self.lock()?;
            let transaction = conn.transaction().map_err(err)?;
            for sql in shard_sql::pass_up(SHARD) {
                transaction.execute(&sql, [&passed]).map_err(err)?;
            }
            transaction.commit().map_err(err)
        })
    }

    fn waiting_experience(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<u32, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = shard_sql::waiting_experience(SHARD);
            let waiting = conn.query_row(&sql, [character_id], |row| row.get(0));
            Ok(waiting.optional().map_err(err)?.unwrap_or(0))
        })
    }

    fn collect_experience<'a>(
        &'a self,
        character_id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let new = serde_json::to_string(new).map_err(err)?;
            let mut conn = self.lock()?;
            let transaction = conn.transaction().map_err(err)?;
            let sql = "SELECT stats FROM shard.character_stats WHERE character_id = ?1";
            let stored = transaction.query_row(sql, [character_id], |row| row.get(0));
            let stored: Option<String> = stored.optional().map_err(err)?;
            let Some(stored) = stored else {
                return Ok(false);
            };
            // As in `replace_stats`
            let parsed: CharacterStats = serde_json::from_str(&stored).map_err(err)?;
            if parsed != *old {
                return Ok(false);
            }
            let [collect, clean_up] = shard_sql::collect_experience(SHARD);
            let params = (character_id, &new, experience, stored);
            let collected = transaction.query_row(&collect, params, |_| Ok(()));
            if collected.optional().map_err(err)?.is_none() {
                return Ok(false);
            }
            let params = (character_id, &new, experience);
            transaction.execute(&clean_up, params).map_err(err)?;
            transaction.commit().map_err(err)?;
            Ok(true)
        })
    }

    fn allegiance_charters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Charters, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let sql = shard_sql::allegiance_charters(SHARD);
            let mut stmt = conn.prepare(&sql).map_err(err)?;
            let charters = stmt.query_map([], |row| {
                let json: String = row.get(1)?;
                let charter = serde_json::from_str(&json);
                Ok((
                    row.get(0)?,
                    charter.unwrap_or_else(|_| Charter::unreadable()),
                ))
            });
            charters
                .map_err(err)?
                .collect::<Result<_, _>>()
                .map_err(err)
        })
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let json = serde_json::to_string(charter).map_err(err)?;
            let ended = serde_json::to_string(ended).map_err(err)?;
            let name = Some(charter.name()).filter(|name| !name.is_empty());
            let mut conn = self.lock()?;
            let transaction = conn.transaction().map_err(err)?;
            let [change, end] = shard_sql::change_allegiance(SHARD);
            let params = (monarch, name, &ended, &json);
            let changed = transaction.query_row(&change, params, |_| Ok(()));
            let changed = changed.optional().map_err(err)?.is_some();
            transaction
                .execute(&end, (monarch, name, &ended))
                .map_err(err)?;
            transaction.commit().map_err(err)?;
            Ok(changed)
        })
    }

    fn break_oath(
        &self,
        vassal: u32,
        patron: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(
            async move { self.change_character(&shard_sql::break_oath(SHARD), (vassal, patron)) },
        )
    }

    fn npcs(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<NpcRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&npcs::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let npcs = rows.iter().filter_map(|npc| serde_json::from_str(npc).ok());
            Ok(npcs.collect())
        })
    }

    fn contracts(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContractRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&contracts::list(WORLD)).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let contracts = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(contracts.collect())
        })
    }

    fn recipes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecipeRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&recipes::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let recipes = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(recipes.collect())
        })
    }

    fn spells(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SpellRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&spells::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let spells = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(spells.collect())
        })
    }

    fn monsters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MonsterRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&monsters::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let monsters = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(monsters.collect())
        })
    }

    fn treasure_details(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DetailsRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let list = treasure::list_details(Some("world"));
            let mut stmt = conn.prepare(&list).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let details = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(details.collect())
        })
    }

    fn owned_houses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<OwnedHouse>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&ownership::list(SHARD)).map_err(err)?;
            let houses = stmt.query_map([], |row| {
                Ok(OwnedHouse {
                    house: row.get(0)?,
                    owner: row.get(1)?,
                    owner_name: row.get(2)?,
                    account: row.get(3)?,
                    bought_at: row.get(4)?,
                    rent_since: row.get(5)?,
                    rent_paid: row.get(6)?,
                    access: serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default(),
                })
            });
            houses.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn last_house_purchase<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let sql = ownership::last_purchase(SHARD);
            let conn = self.lock()?;
            let found = conn.query_row(&sql, [account], |row| row.get(0));
            found.optional().map_err(err)
        })
    }

    fn buy_house<'a>(
        &'a self,
        character_id: u32,
        purchase: &'a Purchase,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.finish_purchase(character_id, purchase) })
    }

    fn abandon_house(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let sql = ownership::abandon(SHARD);
            let conn = self.lock()?;
            let house = conn.query_row(&sql, [character_id], |row| row.get(0));
            house.optional().map_err(err)
        })
    }

    fn pay_rent<'a>(
        &'a self,
        payer: u32,
        payment: &'a RentPayment,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.finish_rent(payer, payment) })
    }

    fn collect_rent<'a>(
        &'a self,
        rent: &'a Rent,
        next: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let params = (rent.house, rent.owner, rent.since, rent.paid, next);
            let conn = self.lock()?;
            let collected = conn.query_row(&ownership::collect(SHARD), params, |_| Ok(()));
            Ok(collected.optional().map_err(err)?.is_some())
        })
    }

    fn lose_house<'a>(
        &'a self,
        rent: &'a Rent,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.take_house(rent) })
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let before = serde_json::to_string(before).map_err(err)?;
            let after = serde_json::to_string(after).map_err(err)?;
            let params = (house, owner, before, after);
            let conn = self.lock()?;
            let changed = conn.query_row(&ownership::set_access(SHARD), params, |_| Ok(()));
            Ok(changed.optional().map_err(err)?.is_some())
        })
    }

    fn forget_loss(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let lost = conn.query_row(&ownership::forget_loss(SHARD), [character_id], |_| Ok(()));
            Ok(lost.optional().map_err(err)?.is_some())
        })
    }

    fn corpses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CorpseRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&corpses::list(SHARD)).map_err(err)?;
            let corpses = stmt.query_map([], |row| {
                Ok(CorpseRecord {
                    id: row.get(0)?,
                    character_id: row.get(1)?,
                    name: row.get(2)?,
                    heritage_group: row.get(3)?,
                    gender: row.get(4)?,
                    killer: row.get(5)?,
                    looter: row.get(6)?,
                    place: row.get(7)?,
                    since: row.get(8)?,
                    until: row.get(9)?,
                })
            });
            corpses.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }

    fn add_corpse<'a>(
        &'a self,
        corpse: &'a CorpseRecord,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let fields = rusqlite::params![
                corpse.id,
                corpse.character_id,
                corpse.name,
                corpse.heritage_group,
                corpse.gender,
                corpse.killer,
                corpse.looter,
                corpse.place,
                corpse.since,
                corpse.until,
            ];
            let added = self.lock()?.execute(&corpses::add(SHARD), fields);
            added.map(drop).map_err(err)
        })
    }

    fn remove_corpse(
        &self,
        id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(async move {
            let removed = self.lock()?.execute(&corpses::remove(SHARD), [id]);
            removed.map(drop).map_err(err)
        })
    }

    fn portals(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PortalRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&portals::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let portals = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(portals.collect())
        })
    }

    fn fixtures(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FixtureRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&fixtures::list(Some("world"))).map_err(err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(err)?;
            let rows: Vec<String> = rows.collect::<Result<_, _>>().map_err(err)?;
            let fixtures = rows.iter().filter_map(|row| serde_json::from_str(row).ok());
            Ok(fixtures.collect())
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare("SELECT key, value FROM world.world_info")
                .map_err(err)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(err)?;
            let mut info = WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            };
            for row in rows {
                let (key, value) = row.map_err(err)?;
                match key.as_str() {
                    "name" => info.name = value,
                    "max_connections" => {
                        if let Ok(n) = value.parse() {
                            info.max_connections = n;
                        }
                    }
                    _ => {}
                }
            }
            Ok(info)
        })
    }

    fn rooms(
        &self,
        landblock: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Rooms>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut query = conn.prepare(&room_store::get(WORLD)).map_err(err)?;
            let parts = query
                .query_map([landblock], |row| row.get(0))
                .map_err(err)?;
            let parts: Vec<String> = parts.collect::<Result<_, _>>().map_err(err)?;
            room_store::from_parts(&parts)
        })
    }

    fn has_rooms(&self) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move {
            self.lock()?
                .query_row(&room_store::exist(WORLD), [], |row| row.get(0))
                .map_err(err)
        })
    }

    fn look_table(
        &self,
        heritage: u32,
        gender: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LookTable>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let looks: Option<String> = self
                .lock()?
                .query_row(&look_store::get(WORLD), [heritage, gender], |row| {
                    row.get(0)
                })
                .optional()
                .map_err(err)?;
            let table = looks.map(|looks| serde_json::from_str(&looks));
            table.transpose().map_err(look_store::unreadable)
        })
    }

    fn clothing(
        &self,
        ids: Vec<u32>,
    ) -> Pin<Box<dyn Future<Output = Result<ClothingTables, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let ids = serde_json::to_string(&ids).map_err(err)?;
            let conn = self.lock()?;
            let mut query = conn
                .prepare(&look_store::get_clothing(WORLD))
                .map_err(err)?;
            let rows = query
                .query_map([ids], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(err)?;
            rows.map(|row| {
                let (id, clothing): (u32, String) = row.map_err(err)?;
                let clothing = serde_json::from_str(&clothing);
                Ok((id, clothing.map_err(look_store::unreadable)?))
            })
            .collect()
        })
    }

    fn get_role<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Role, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let name: Option<String> = conn
                .query_row(&moderation_store::get_role(DATABASE), [account], |row| {
                    row.get(0)
                })
                .optional()
                .map_err(err)?;
            let Some(name) = name else {
                return Ok(Role::Player);
            };
            Role::from_name(&name)
                .ok_or_else(|| StoreError::new(format!("there's no role {name:?}")))
        })
    }

    fn get_sanctions<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Sanctions, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&moderation_store::get_sanctions(DATABASE))
                .map_err(err)?;
            let rows = stmt.query_map([account], |row| {
                let sanction = Sanction {
                    until: row.get(1)?,
                    reason: row.get(2)?,
                };
                Ok((row.get::<_, String>(0)?, sanction))
            });
            let rows: Result<Vec<_>, _> = rows.map_err(err)?.collect();
            Ok(moderation_store::to_sanctions(rows.map_err(err)?))
        })
    }

    fn moderate<'a>(
        &'a self,
        role: Role,
        record: &'a Record,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.run(moderation_store::moderate(DATABASE, role, record)) })
    }

    fn add_report<'a>(
        &'a self,
        report: &'a Report,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            self.run(moderation_store::add_report(DATABASE, report))?;
            Ok(())
        })
    }

    fn recent_reports(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Report>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&moderation_store::recent_reports(DATABASE))
                .map_err(err)?;
            let rows = stmt.query_map([], |row| {
                Ok(Report {
                    at: row.get(0)?,
                    account: row.get(1)?,
                    character: row.get(2)?,
                    reported_account: row.get(3)?,
                    reported: row.get(4)?,
                    complaint: row.get(5)?,
                })
            });
            rows.map_err(err)?.collect::<Result<_, _>>().map_err(err)
        })
    }
}
