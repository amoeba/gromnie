//! Roles, sanctions, the moderation log and reports have to work the same in
//! every store.

use std::path::PathBuf;
use std::sync::Arc;

use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::moderation::{Action, Record, Report, Role, Sanction};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

type SetRole = Box<dyn Fn(&str, Role) -> bool>;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-moderation-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Open auth.db like another program would.
    fn auth(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.0.join("auth.db")).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A store of each kind, and how the operator gives roles in it. Mo is a
/// moderator.
async fn stores_with_roles() -> [(Arc<dyn Store>, SetRole); 2] {
    let sqlite = Arc::new(SqliteStore::in_memory().unwrap());
    let memory = Arc::new(MemoryStore::new());
    let (in_sqlite, in_memory) = (sqlite.clone(), memory.clone());
    let stores: [(Arc<dyn Store>, SetRole); 2] = [
        (
            sqlite,
            Box::new(move |account, role| in_sqlite.set_role(account, role).unwrap()),
        ),
        (
            memory,
            Box::new(move |account, role| in_memory.set_role(account, role).unwrap()),
        ),
    ];
    for (store, set_role) in &stores {
        store.create_account("mo", "pw", 0.0).await.unwrap();
        assert!(set_role("mo", Role::Moderator));
    }
    stores
}

async fn stores() -> [Arc<dyn Store>; 2] {
    stores_with_roles().await.map(|(store, _)| store)
}

fn record(at: f64, action: Action, until: Option<f64>, reason: &str) -> Record {
    Record {
        at,
        moderator_account: "mo".into(),
        moderator: "Mo".into(),
        action,
        account: "bob".into(),
        character: "Bob".into(),
        until,
        reason: reason.into(),
    }
}

fn report(account: &str, at: f64) -> Report {
    Report {
        at,
        account: account.into(),
        character: "Ann".into(),
        reported_account: (at % 2.0 == 0.0).then(|| "bob".into()),
        reported: "Bob'; DROP TABLE accounts; --".into(),
        complaint: "Zoë".into(),
    }
}

#[tokio::test]
async fn sanctions_are_kept_until_they_are_lifted() {
    for store in stores().await {
        let gag = record(1.0, Action::Gag, Some(10.5), "it's rude");
        let ban = record(2.0, Action::Ban, Some(20.0), "");
        assert!(store.moderate(Role::Moderator, &gag).await.unwrap());
        assert!(store.moderate(Role::Moderator, &ban).await.unwrap());
        let forever = record(3.0, Action::Ban, None, "again");
        assert!(store.moderate(Role::Moderator, &forever).await.unwrap());
        let boot = record(4.0, Action::Boot, None, "");
        assert!(store.moderate(Role::Moderator, &boot).await.unwrap());

        let sanctions = store.get_sanctions("bob").await.unwrap();
        let sanction = |until, reason: &str| {
            let reason = reason.into();
            Some(Sanction { until, reason })
        };
        assert_eq!(sanctions.gag, sanction(Some(10.5), "it's rude"));
        assert_eq!(sanctions.ban, sanction(None, "again"));
        for other in ["BOB", "mo", ""] {
            let sanctions = store.get_sanctions(other).await.unwrap();
            assert_eq!(sanctions, Default::default(), "{other}");
        }

        for action in [Action::Unban, Action::Ungag] {
            let lift = record(5.0, action, None, "");
            assert!(store.moderate(Role::Moderator, &lift).await.unwrap());
        }
        let sanctions = store.get_sanctions("bob").await.unwrap();
        assert_eq!(sanctions, Default::default());
    }
}

/// The server checks this too, but a lot can change until the store does it.
#[tokio::test]
async fn the_store_only_does_what_the_moderator_may() {
    use Role::{Admin, Moderator, Player};
    for (store, set_role) in stores_with_roles().await {
        for account in ["ada", "bob"] {
            store.create_account(account, "pw", 0.0).await.unwrap();
        }
        set_role("ada", Admin);
        let gag = record(1.0, Action::Gag, None, "");
        let is_gagged = async || store.get_sanctions("bob").await.unwrap().gag.is_some();
        for (as_role, moderator, target, may) in [
            (Moderator, Player, Player, false),
            (Moderator, Role::Advocate, Player, false),
            (Moderator, Moderator, Moderator, false),
            (Moderator, Moderator, Admin, false),
            // They got a higher role, but need another login for that.
            (Moderator, Admin, Moderator, false),
            (Admin, Moderator, Player, false),
            (Admin, Admin, Admin, false),
            (Moderator, Moderator, Player, true),
            (Moderator, Moderator, Role::Advocate, true),
            (Moderator, Admin, Player, true),
            (Admin, Admin, Moderator, true),
        ] {
            set_role("mo", moderator);
            set_role("bob", target);
            let case = format!("{as_role:?}, {moderator:?}, {target:?}");
            assert_eq!(store.moderate(as_role, &gag).await.unwrap(), may, "{case}");
            assert_eq!(is_gagged().await, may, "{case}");
            if may {
                let ungag = record(1.0, Action::Ungag, None, "");
                assert!(store.moderate(as_role, &ungag).await.unwrap());
            }
        }

        set_role("mo", Moderator);
        set_role("bob", Player);
        for (impose, lift) in [(Action::Ban, Action::Unban), (Action::Gag, Action::Ungag)] {
            let by_ada = |action, until| Record {
                moderator_account: "ada".into(),
                account: "mo".into(),
                ..record(0.0, action, until, "")
            };
            for (until, may) in [(None, false), (Some(1.5), false), (Some(1.0), true)] {
                let impose = by_ada(impose, until);
                assert!(store.moderate(Admin, &impose).await.unwrap());
                assert_eq!(store.moderate(Moderator, &gag).await.unwrap(), may);
                assert_eq!(is_gagged().await, may);
                // Nor can they lift anything.
                let ungag = record(1.0, Action::Ungag, None, "");
                assert_eq!(store.moderate(Moderator, &ungag).await.unwrap(), may);
            }
            assert!(store.moderate(Admin, &by_ada(lift, None)).await.unwrap());
        }
    }
}

#[tokio::test]
async fn an_account_only_keeps_its_latest_reports() {
    for store in stores().await {
        store.add_report(&report("ann", 0.0)).await.unwrap();
        for at in 1..=50 {
            store.add_report(&report("eve", at.into())).await.unwrap();
        }
        let expected: Vec<Report> = (46..=50)
            .rev()
            .map(|at| report("eve", at.into()))
            .chain([report("ann", 0.0)])
            .collect();
        assert_eq!(store.recent_reports().await.unwrap(), expected);
    }
}

/// The limit on all reports is about how many there are, not how many there
/// ever were.
#[tokio::test]
async fn nobody_can_push_out_the_reports_of_others() {
    for store in stores().await {
        store.add_report(&report("ann", 0.0)).await.unwrap();
        for at in 1..=1100 {
            store.add_report(&report("eve", at.into())).await.unwrap();
        }
        let reports = store.recent_reports().await.unwrap();
        assert_eq!(reports.len(), 6);
        assert_eq!(reports[5], report("ann", 0.0));
    }
}

#[tokio::test]
async fn the_log_and_all_reports_are_limited() {
    let dir = TempDir::new("limits");
    let store = SqliteStore::open_file(&dir.0).unwrap();
    store.create_account("mo", "pw", 0.0).await.unwrap();
    assert!(store.set_role("mo", Role::Moderator).unwrap());
    // As if a lot had happened
    dir.auth()
        .execute_batch(
            "INSERT INTO moderation_log SELECT value, 0, 'mo', 'Mo', 'boot', 'bob', 'Bob', NULL, '' FROM (WITH RECURSIVE n(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM n WHERE value < 10000) SELECT value FROM n);
             INSERT INTO abuse_reports SELECT id, 0, 'a' || id, 'A', NULL, 'B', 'C' FROM moderation_log WHERE id <= 1000;",
        )
        .unwrap();
    let kick = record(1.0, Action::Boot, None, "");
    assert!(store.moderate(Role::Moderator, &kick).await.unwrap());
    store.add_report(&report("ann", 1.0)).await.unwrap();
    for (table, expected) in [
        ("moderation_log", (10_000, 2)),
        ("abuse_reports", (1000, 2)),
    ] {
        let sql = format!("SELECT COUNT(*), MIN(id) FROM {table}");
        let found = dir
            .auth()
            .query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?)));
        assert_eq!(found.unwrap(), expected, "{table}");
    }

    let store = MemoryStore::new();
    store.create_account("mo", "pw", 0.0).await.unwrap();
    assert!(store.set_role("mo", Role::Moderator).unwrap());
    for at in 0..10_001 {
        let kick = record(at.into(), Action::Boot, None, "");
        assert!(store.moderate(Role::Moderator, &kick).await.unwrap());
    }
    let log = store.moderation_log().unwrap();
    assert_eq!((log.len(), log[0].at), (10_000, 1.0));
}

/// If the log can't be written, there's no ban either.
#[tokio::test]
async fn a_change_that_cannot_be_logged_does_not_happen() {
    let dir = TempDir::new("atomic");
    let store = SqliteStore::open_file(&dir.0).unwrap();
    store.create_account("mo", "pw", 0.0).await.unwrap();
    assert!(store.set_role("mo", Role::Moderator).unwrap());
    dir.auth()
        .execute_batch("DROP TABLE moderation_log;")
        .unwrap();
    let ban = record(1.0, Action::Ban, None, "");
    assert!(store.moderate(Role::Moderator, &ban).await.is_err());
    let sanctions = store.get_sanctions("bob").await.unwrap();
    assert_eq!(sanctions, Default::default());
}

#[tokio::test]
async fn only_existing_accounts_get_a_role() {
    let store = SqliteStore::in_memory().unwrap();
    assert!(!store.set_role("admin", Role::Admin).unwrap());
    // Whoever registers the name later doesn't get it.
    store.create_account("admin", "pw", 1.0).await.unwrap();
    assert_eq!(store.get_role("admin").await.unwrap(), Role::Player);

    for role in [
        Role::Advocate,
        Role::Admin,
        Role::Moderator,
        Role::Advocate,
        Role::Player,
        Role::Admin,
        Role::Player,
    ] {
        assert!(store.set_role("admin", role).unwrap());
        assert_eq!(store.get_role("admin").await.unwrap(), role);
        // It's the exact name that counts.
        store.create_account("Admin", "pw", 1.0).await.unwrap();
        assert_eq!(store.get_role("Admin").await.unwrap(), Role::Player);
    }
}

#[tokio::test]
async fn a_role_does_not_outlive_its_account() {
    let dir = TempDir::new("roles");
    let store = SqliteStore::open_file(&dir.0).unwrap();
    let auth = dir.auth();
    for role in [Role::Admin, Role::Advocate] {
        store.create_account("admin", "pw", 1.5).await.unwrap();
        assert!(store.set_role("admin", role).unwrap());
        auth.execute_batch("DELETE FROM accounts;").unwrap();
        store.create_account("admin", "other", 2.5).await.unwrap();
        assert_eq!(store.get_role("admin").await.unwrap(), Role::Player);
        auth.execute_batch("DELETE FROM accounts;").unwrap();
    }

    // Mistakes in SQL by hand don't get in.
    for sql in [
        "INSERT INTO account_roles (account, role) VALUES ('eve', 'admin')",
        "INSERT INTO account_roles VALUES ('eve', 1, 'Admin')",
    ] {
        assert!(auth.execute_batch(sql).is_err(), "{sql}");
    }
}

#[tokio::test]
async fn sanctions_that_make_no_sense_are_an_error() {
    let dir = TempDir::new("nonsense");
    let store = SqliteStore::open_file(&dir.0).unwrap();
    dir.auth()
        .execute_batch("INSERT INTO sanctions VALUES ('bob', 'ban', 'tomorrow', '')")
        .unwrap();
    assert!(store.get_sanctions("bob").await.is_err());
}

#[tokio::test]
async fn older_databases_get_the_new_tables() {
    let dir = TempDir::new("old");
    dir.auth()
        .execute_batch(
            "CREATE TABLE accounts (name TEXT PRIMARY KEY, password_hash TEXT NOT NULL, created_at REAL NOT NULL); INSERT INTO accounts VALUES ('bob', 'pw', 1.25);",
        )
        .unwrap();
    let store = SqliteStore::open_file(&dir.0).unwrap();
    assert_eq!(store.get_role("bob").await.unwrap(), Role::Player);
    let sanctions = store.get_sanctions("bob").await.unwrap();
    assert_eq!(sanctions, Default::default());
    assert!(store.recent_reports().await.unwrap().is_empty());
    assert!(store.set_role("bob", Role::Moderator).unwrap());
    drop(store);
    let store = SqliteStore::open_file(&dir.0).unwrap();
    assert_eq!(store.get_role("bob").await.unwrap(), Role::Moderator);
}

/// The first version of the table for roles doesn't allow advocates.
#[tokio::test]
async fn databases_with_roles_can_get_advocates() {
    let dir = TempDir::new("advocates");
    dir.auth()
        .execute_batch(
            "CREATE TABLE accounts (name TEXT PRIMARY KEY, password_hash TEXT NOT NULL, created_at REAL NOT NULL); INSERT INTO accounts VALUES ('bob', 'pw', 1.25), ('mo', 'pw', 1.25);
             CREATE TABLE account_roles (account TEXT PRIMARY KEY, account_created_at REAL NOT NULL, role TEXT NOT NULL CHECK (role IN ('moderator', 'admin'))); INSERT INTO account_roles VALUES ('mo', 1.25, 'moderator');",
        )
        .unwrap();
    let store = SqliteStore::open_file(&dir.0).unwrap();
    assert_eq!(store.get_role("mo").await.unwrap(), Role::Moderator);
    for account in ["bob", "mo"] {
        assert!(store.set_role(account, Role::Advocate).unwrap());
        assert_eq!(store.get_role(account).await.unwrap(), Role::Advocate);
    }
    // What the Worker's README says to run
    let sql = "INSERT OR REPLACE INTO account_roles SELECT name, created_at, 'moderator' FROM accounts WHERE name = 'bob'";
    dir.auth().execute_batch(sql).unwrap();
    assert_eq!(store.get_role("bob").await.unwrap(), Role::Moderator);
}

/// The channels that someone left are stored with the character, and older
/// characters don't have them.
#[test]
fn older_characters_are_on_every_channel() {
    let mut json = serde_json::to_value(CharacterStats::new()).unwrap();
    json.as_object_mut().unwrap().remove("left_staff_channels");
    let stats: CharacterStats = serde_json::from_value(json).unwrap();
    assert_eq!(stats, CharacterStats::new());
}
