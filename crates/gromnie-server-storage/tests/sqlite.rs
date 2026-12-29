//! Storage-adapter tests: the SQLite adapter must produce the same observable
//! behavior as the in-memory adapter over the shared `Store` trait.

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::Position;
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, CharacterKey, CharacterRecord, MemoryStore, Played, Store,
    WorldInfo,
};
use gromnie_server_core::ties::Ties;
use gromnie_server_storage::SqliteStore;
use std::time::{Duration, SystemTime};

/// The ID of the first character in a new store.
const FIRST_ID: u32 = 0x5000_0001;

#[tokio::test]
async fn accounts_are_created_once_and_remembered() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        let store: Box<dyn Store> = store; // dyn, to keep both branches equal
        assert!(store.create_account("alice", "secret", 1.0).await.unwrap());
        let acct = store.get_account("alice").await.unwrap().unwrap();
        assert_eq!(acct.name, "alice");
        assert_eq!(acct.password_hash, "secret");
        assert_eq!(acct.created_at, 1.0);

        // INSERT OR IGNORE: the original password is kept.
        assert!(!store.create_account("alice", "changed", 2.0).await.unwrap());
        let acct = store.get_account("alice").await.unwrap().unwrap();
        assert_eq!(acct.password_hash, "secret");

        assert!(store.get_account("nobody").await.unwrap().is_none());
    }
}

#[tokio::test]
async fn tickets_are_used_once_until_they_can_be_forgotten() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        assert!(store.use_ticket("a", 100.0, 50.0).await.unwrap());
        assert!(store.use_ticket("b", 200.0, 50.0).await.unwrap());
        assert!(!store.use_ticket("a", 100.0, 99.0).await.unwrap());
        assert!(store.use_ticket("a", 100.0, 100.0).await.unwrap());
        assert!(!store.use_ticket("b", 200.0, 100.0).await.unwrap());
    }
}

#[tokio::test]
async fn accounts_belong_to_an_identity() {
    let sqlite = gromnie_server_storage::SqliteStore::in_memory().unwrap();
    // What the operator does isn't in the trait.
    let link = |account: &str, did: &str| sqlite.link_account(account, did).unwrap();
    check_links(&sqlite, link, |account| {
        sqlite.unlink_account(account).unwrap()
    })
    .await;
    let memory = MemoryStore::new();
    let link = |account: &str, did: &str| memory.link_account(account, did).unwrap();
    check_links(&memory, link, |account| {
        memory.unlink_account(account).unwrap()
    })
    .await;
}

async fn check_links(
    store: &dyn Store,
    link: impl Fn(&str, &str) -> bool,
    unlink: impl Fn(&str) -> bool,
) {
    const DID: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
    let did = async |account| store.get_did(account).await.unwrap();
    store.create_account("bob", "pw", 1.0).await.unwrap();
    for (account, is_new) in [("bob", false), ("ann", true), ("ann", false)] {
        let added = store.create_linked_account(account, "hash", 2.0, DID);
        assert_eq!(added.await.unwrap(), is_new, "{account}");
    }
    assert_eq!(did("ann").await.as_deref(), Some(DID));
    assert_eq!(did("bob").await, None);
    assert_eq!(did("Ann").await, None);
    let bob = store.get_account("bob").await.unwrap().unwrap();
    assert_eq!(bob.password_hash, "pw");

    assert!(link("bob", DID));
    assert_eq!(did("bob").await.as_deref(), Some(DID));
    assert!(link("bob", "did:web:example.org"));
    assert_eq!(did("bob").await.as_deref(), Some("did:web:example.org"));
    assert!(!link("nobody", DID));
    assert_eq!(did("nobody").await, None);
    assert!(unlink("bob"));
    assert!(!unlink("bob"));
    assert_eq!(did("bob").await, None);
}

#[tokio::test]
async fn characters_are_listed_in_id_order() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        store.create_account("bob", "pw", 1.0).await.unwrap();
        let id1 = store
            .add_character("bob", "Hero", CharacterSetup::default(), 1.0)
            .await
            .unwrap();
        let id2 = store
            .add_character("bob", "Hero-2", CharacterSetup::default(), 2.0)
            .await
            .unwrap();
        assert_eq!(
            (id1, id2),
            (
                AddCharacter::Added(FIRST_ID),
                AddCharacter::Added(FIRST_ID + 1)
            )
        );

        let chars = store.list_characters("bob").await.unwrap();
        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].name, "Hero");
        assert_eq!(chars[1].name, "Hero-2");
        assert_eq!(chars[1].id, FIRST_ID + 1);

        assert!(store.list_characters("nobody").await.unwrap().is_empty());
        // Characters cannot be added to an unknown account.
        assert_eq!(
            store
                .add_character("nobody", "Ghost", CharacterSetup::default(), 1.0)
                .await
                .unwrap(),
            AddCharacter::NoAccount
        );
    }
}

#[tokio::test]
async fn world_info_has_defaults_and_reads_back() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        let info = store.world_info().await.unwrap();
        assert_eq!(
            info,
            WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1
            }
        );
    }
}

#[tokio::test]
async fn sqlite_file_mode_round_trips() {
    let dir = std::env::temp_dir().join(format!("gromnie-storage-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    {
        let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
        store.migrate().unwrap();
        store.create_account("files", "pw", 10.0).await.unwrap();
        store
            .add_character("files", "Hero", CharacterSetup::default(), 10.0)
            .await
            .unwrap();
    }

    // Re-open the same directory and read back what was written.
    let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
    store.migrate().unwrap();
    let acct: AccountRecord = store.get_account("files").await.unwrap().unwrap();
    assert_eq!(acct.name, "files");
    let chars: Vec<CharacterRecord> = store.list_characters("files").await.unwrap();
    assert_eq!(chars.len(), 1);
    assert_eq!(chars[0].name, "Hero");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn character_setup_round_trips() {
    use gromnie_server_core::appearance::DEFAULT_SETUP_ID;

    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        store.create_account("setup", "pw", 1.0).await.unwrap();
        store
            .add_character("setup", "Hero", CharacterSetup::default(), 1.0)
            .await
            .unwrap();
        let custom = CharacterSetup::from_raw(3, 2);
        let id = store
            .add_character("setup", "Shade", custom, 2.0)
            .await
            .unwrap();
        assert_eq!(id, AddCharacter::Added(FIRST_ID + 1));

        let chars = store.list_characters("setup").await.unwrap();
        assert_eq!(chars[0].setup_id, DEFAULT_SETUP_ID);
        assert_eq!(chars[0].heritage_group, 1);
        assert_eq!(chars[0].gender, 1);
        assert_eq!(chars[1].setup_id, 0x0200_004e);
        assert_eq!(chars[1].heritage_group, 3);
        assert_eq!(chars[1].gender, 2);
    }
}

#[tokio::test]
async fn character_ids_are_unique_across_accounts() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        store.create_account("alice", "pw", 1.0).await.unwrap();
        store.create_account("bob", "pw", 1.0).await.unwrap();
        let alice = store
            .add_character("alice", "Hero", CharacterSetup::default(), 1.0)
            .await
            .unwrap();
        let bob = store
            .add_character("bob", "Heroine", CharacterSetup::default(), 1.0)
            .await
            .unwrap();
        assert_eq!(
            (alice, bob),
            (
                AddCharacter::Added(FIRST_ID),
                AddCharacter::Added(FIRST_ID + 1)
            )
        );
    }
}

#[tokio::test]
async fn character_names_are_unique_across_accounts() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        store.create_account("alice", "pw", 1.0).await.unwrap();
        store.create_account("bob", "pw", 1.0).await.unwrap();
        let add =
            |account, name| store.add_character(account, name, CharacterSetup::default(), 1.0);
        assert_eq!(
            add("alice", "Mary-Ann").await.unwrap(),
            AddCharacter::Added(FIRST_ID)
        );
        for account in ["alice", "bob"] {
            let again = add(account, "MARY-ann").await.unwrap();
            assert_eq!(again, AddCharacter::NameInUse, "{account}");
        }
        assert_eq!(store.list_characters("alice").await.unwrap().len(), 1);
        assert!(store.list_characters("bob").await.unwrap().is_empty());
        assert_eq!(
            add("bob", "Mary Ann").await.unwrap(),
            AddCharacter::Added(FIRST_ID + 1)
        );
    }
}

#[tokio::test]
async fn characters_are_found_by_id_or_name() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        for (account, name) in [("alice", "Mary-Ann"), ("bob", "Bob")] {
            store.create_account(account, "pw", 1.0).await.unwrap();
            let setup = CharacterSetup::default();
            let added = store.add_character(account, name, setup, 1.0).await;
            assert!(matches!(added, Ok(AddCharacter::Added(_))));
        }
        let bob = store.list_characters("bob").await.unwrap().remove(0);
        for key in [CharacterKey::Id(bob.id), CharacterKey::Name("BOB")] {
            let found = store.find_character(key).await.unwrap();
            assert_eq!(found.as_ref(), Some(&bob), "{key:?}");
        }
        for key in [
            CharacterKey::Id(99),
            CharacterKey::Name("Bo"),
            CharacterKey::Name("B%"),
            CharacterKey::Name("' OR 1=1 --"),
        ] {
            assert_eq!(store.find_character(key).await.unwrap(), None, "{key:?}");
        }
    }
}

#[tokio::test]
async fn chat_settings_are_stored_and_older_characters_have_none() {
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    for field in [
        "squelches",
        "filter",
        "afk_message",
        "muted_channels",
        "appear_offline",
    ] {
        assert!(old.as_object_mut().unwrap().remove(field).is_some());
    }
    let mut stats: CharacterStats = serde_json::from_value(old).unwrap();
    assert_eq!(stats, CharacterStats::new());

    let squelches = serde_json::json!([
        {"character": 2, "name": "Pest", "kinds": 8, "account": null},
        {"character": 3, "name": "Bully", "kinds": u32::MAX, "account": "them"},
    ]);
    stats.squelches = serde_json::from_value(squelches.clone()).unwrap();
    stats.filter = serde_json::from_value(8.into()).unwrap();
    stats.afk_message = Some("Lunch".into());
    stats.muted_channels = [2, 5].into();
    stats.appear_offline = true;
    let store = gromnie_server_storage::SqliteStore::in_memory().unwrap();
    store.save_stats(1, &stats).await.unwrap();
    let loaded = store.get_stats(1).await.unwrap().unwrap();
    assert_eq!(loaded, stats);
    assert_eq!(serde_json::to_value(loaded.squelches).unwrap(), squelches);
}

#[tokio::test]
async fn time_played_adds_up_to_a_limit() {
    use gromnie_server_core::store::MAX_TIME_PLAYED;
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        for (id, seconds, total) in [
            (1, 0, 0),
            (1, 5, 5),
            (2, 7, 7),
            (1, 5, 10),
            (1, MAX_TIME_PLAYED - 1, MAX_TIME_PLAYED),
            (1, u32::MAX, MAX_TIME_PLAYED),
            (1, 0, MAX_TIME_PLAYED),
            (3, u32::MAX, MAX_TIME_PLAYED),
            (2, 0, 7),
        ] {
            assert_eq!(
                store
                    .save_played(id, Played::for_seconds(seconds))
                    .await
                    .unwrap()
                    .seconds,
                total
            );
        }
    }
}

#[tokio::test]
async fn places_and_vitals_stay_until_there_are_newer_ones() {
    let place = |text| Position::from_text(text).unwrap();
    let [town, cave] = ["2847146009 84 7.1 94.005 1 0", "23200209 60 -10 12 0 -1"].map(place);
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        for (id, new, stored) in [
            (1, None, None),
            (1, Some(town), Some(town)),
            (2, Some(cave), Some(cave)),
            (1, None, Some(town)),
            (1, Some(cave), Some(cave)),
        ] {
            let progress = Played {
                place: new,
                ..Played::default()
            };
            assert_eq!(store.save_played(id, progress).await.unwrap().place, stored);
        }
        for (new, stored) in [
            (None, None),
            (Some([0, 5, u32::MAX]), Some([0, 5, u32::MAX])),
            (None, Some([0, 5, u32::MAX])),
            (Some([7, 6, 5]), Some([7, 6, 5])),
        ] {
            let progress = Played {
                vitals: new,
                ..Played::default()
            };
            let played = store.save_played(1, progress).await.unwrap();
            assert_eq!((played.vitals, played.place), (stored, Some(cave)));
        }
        for (new, stored) in [
            (None, None),
            (Some(town), Some(town)),
            (None, Some(town)),
            (Some(cave), Some(cave)),
        ] {
            let progress = Played {
                lifestone: new,
                ..Played::default()
            };
            let played = store.save_played(2, progress).await.unwrap();
            assert_eq!((played.lifestone, played.place), (stored, Some(cave)));
        }
        let ties = Ties {
            lifestone: Some(0x7A9B_404F),
            portals: [Some(4937), None],
            last_portal: Some(6827),
        };
        for (new, stored) in [(None, None), (Some(ties), Some(ties)), (None, Some(ties))] {
            let progress = Played {
                ties: new,
                ..Played::default()
            };
            let played = store.save_played(2, progress).await.unwrap();
            assert_eq!((played.ties, played.lifestone), (stored, Some(cave)));
        }
    }
}

#[tokio::test]
async fn places_and_vitals_that_make_no_sense_count_as_none() {
    use gromnie_server_storage::SqliteStore;
    let dir = std::env::temp_dir().join(format!("gromnie-places-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::open_file(&dir).unwrap());
    let database = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    for (text, vitals) in [
        ("", ""),
        ("home", "50 50"),
        ("2847146009 500 7.1 94.005 1 0", "50 50 50 50"),
        ("0 0 0 0 1 0", "50 -1 50"),
    ] {
        let sql = "INSERT OR REPLACE INTO character_played VALUES (?1, 60, ?2, ?3, ?2, ?2)";
        database.execute(sql, (FIRST_ID, text, vitals)).unwrap();
        let store = SqliteStore::open_file(&dir).unwrap();
        let played = store
            .save_played(FIRST_ID, Played::default())
            .await
            .unwrap();
        assert_eq!(played, Played::for_seconds(60), "{text:?} {vitals:?}");
    }
    drop(database);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_older_database_gets_a_table_for_time_played() {
    use gromnie_server_storage::SqliteStore;
    let dir = std::env::temp_dir().join(format!("gromnie-time-played-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = SqliteStore::open_file(&dir).unwrap();
    store.create_account("one", "pw", 1.0).await.unwrap();
    let setup = CharacterSetup::default();
    let added = store.add_character("one", "Ari", setup, 1.0).await.unwrap();
    assert_eq!(added, AddCharacter::Added(FIRST_ID));
    drop(store);
    let old = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    // This one counted the time elsewhere. That time isn't kept, but the
    // characters are.
    old.execute_batch(
        "DROP TABLE character_played;
        CREATE TABLE time_played (character_id INTEGER PRIMARY KEY, seconds INTEGER NOT NULL);
        INSERT INTO time_played VALUES (1342177281, 500);",
    )
    .unwrap();
    drop(old);

    let store = SqliteStore::open_file(&dir).unwrap();
    assert_eq!(
        store
            .save_played(FIRST_ID, Played::for_seconds(60))
            .await
            .unwrap()
            .seconds,
        60
    );
    drop(store);
    let store = SqliteStore::open_file(&dir).unwrap();
    assert_eq!(
        store
            .save_played(FIRST_ID, Played::default())
            .await
            .unwrap()
            .seconds,
        60
    );
    assert_eq!(store.list_characters("one").await.unwrap().len(), 1);
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn older_characters_load_without_looks() {
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    assert!(old.as_object_mut().unwrap().remove("looks").is_some());
    let stats: CharacterStats = serde_json::from_value(old).unwrap();
    assert_eq!(stats, CharacterStats::new());
    assert_eq!(stats.looks, None);
}

#[test]
fn older_characters_load_without_a_starting_town() {
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    let town = old.as_object_mut().unwrap().remove("starting_town");
    assert_eq!(town, Some("Holtburg".into()));
    let stats: CharacterStats = serde_json::from_value(old).unwrap();
    assert_eq!(stats, CharacterStats::new());
}

#[tokio::test]
async fn titles_are_stored_and_older_characters_have_none() {
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    assert!(old.as_object_mut().unwrap().remove("titles").is_some());
    let mut stats: CharacterStats = serde_json::from_value(old).unwrap();
    assert_eq!(stats, CharacterStats::new());

    let titles = serde_json::json!({"earned": [1, 9], "shown": 9});
    stats.titles = serde_json::from_value(titles.clone()).unwrap();
    let store = gromnie_server_storage::SqliteStore::in_memory().unwrap();
    store.save_stats(1, &stats).await.unwrap();
    let loaded = store.get_stats(1).await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(loaded.titles).unwrap(), titles);
}

#[tokio::test]
async fn shortcuts_are_stored_and_older_characters_have_none() {
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    assert!(old.as_object_mut().unwrap().remove("shortcuts").is_some());
    let mut stats: CharacterStats = serde_json::from_value(old).unwrap();
    assert_eq!(stats, CharacterStats::new());

    stats.shortcuts.set(17, u32::MAX);
    let store = gromnie_server_storage::SqliteStore::in_memory().unwrap();
    store.save_stats(1, &stats).await.unwrap();
    let loaded = store.get_stats(1).await.unwrap().unwrap();
    assert_eq!(loaded.shortcuts, stats.shortcuts);
}

#[tokio::test]
async fn stats_are_only_replaced_if_nobody_else_wrote() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        let first = CharacterStats::new();
        let mut second = first.clone();
        // More than 32 bits
        second.gain_experience(u64::MAX);
        assert_eq!(second.total_experience, 191_226_310_247);
        assert!(!store.replace_stats(1, Some(&first), &second).await.unwrap());
        assert_eq!(store.get_stats(1).await.unwrap(), None);
        assert!(store.replace_stats(1, None, &first).await.unwrap());
        assert!(!store.replace_stats(1, None, &second).await.unwrap());
        assert!(store.replace_stats(1, Some(&first), &second).await.unwrap());
        assert!(!store.replace_stats(1, Some(&first), &first).await.unwrap());
        assert_eq!(store.get_stats(1).await.unwrap(), Some(second));
    }
}

#[tokio::test]
async fn stats_from_before_titles_can_be_replaced() {
    use gromnie_server_storage::SqliteStore;
    let dir = std::env::temp_dir().join(format!("gromnie-titles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::open_file(&dir).unwrap());
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    old.as_object_mut().unwrap().remove("titles");
    let database = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    let insert = "INSERT INTO character_stats (character_id, stats) VALUES (1, ?1)";
    database.execute(insert, [old.to_string()]).unwrap();
    drop(database);

    let store = SqliteStore::open_file(&dir).unwrap();
    let loaded = store.get_stats(1).await.unwrap().unwrap();
    let mut new = loaded.clone();
    new.titles = serde_json::from_str(r#"{"earned": [1], "shown": 1}"#).unwrap();
    assert!(store.replace_stats(1, Some(&loaded), &new).await.unwrap());
    assert_eq!(store.get_stats(1).await.unwrap(), Some(new));
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn characters_from_before_there_were_skills_can_be_loaded_and_changed() {
    let dir = std::env::temp_dir().join(format!("gromnie-old-skills-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
    let mut old = serde_json::to_value(CharacterStats::new()).unwrap();
    assert!(old.as_object_mut().unwrap().remove("skills").is_some());
    rusqlite::Connection::open(dir.join("shard.db"))
        .unwrap()
        .execute(
            "INSERT INTO character_stats (character_id, stats) VALUES (1, ?1)",
            [old.to_string()],
        )
        .unwrap();

    let loaded = store.get_stats(1).await.unwrap().unwrap();
    assert_eq!(loaded, CharacterStats::new());
    assert_eq!(loaded.available_skill_credits(1), 52);

    let mut trained = loaded.clone();
    let healing = gromnie_server_core::skills::info(21).unwrap();
    trained.train_skill(healing, 6, 1).unwrap();
    let replaced = store.replace_stats(1, Some(&loaded), &trained).await;
    assert!(replaced.unwrap());
    let loaded = store.get_stats(1).await.unwrap().unwrap();
    assert_eq!(loaded, trained);
    let healing = serde_json::to_value(loaded.skills.get(21)).unwrap();
    assert_eq!(
        healing,
        serde_json::json!({"advancement": "trained", "experience_spent": 0})
    );
    drop(store); // Windows can't delete files that are open
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn characters_are_created_together_with_their_stats() {
    for store in [
        Box::new(gromnie_server_storage::SqliteStore::in_memory().unwrap()) as Box<dyn Store>,
        Box::new(MemoryStore::new()) as Box<dyn Store>,
    ] {
        store.create_account("bob", "pw", 0.0).await.unwrap();
        let mut stats = CharacterStats::new();
        stats.gain_experience(5000);
        // Left over from a character that had this ID before
        store
            .save_stats(FIRST_ID, &CharacterStats::new())
            .await
            .unwrap();

        let setup = CharacterSetup::default();
        let create = || store.create_character("bob", "Hero", setup, 0.0, Some(&stats), &[]);
        assert_eq!(create().await.unwrap(), AddCharacter::Added(FIRST_ID));
        assert_eq!(
            store.get_stats(FIRST_ID).await.unwrap(),
            Some(stats.clone())
        );
        assert_eq!(create().await.unwrap(), AddCharacter::NameInUse);
        assert_eq!(store.get_stats(FIRST_ID + 1).await.unwrap(), None);
    }
}

#[tokio::test]
async fn a_character_is_not_created_if_its_stats_cannot_be_stored() {
    let dir = std::env::temp_dir().join(format!("gromnie-no-stats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = gromnie_server_storage::SqliteStore::open_file(&dir).unwrap();
    store.create_account("bob", "pw", 0.0).await.unwrap();
    rusqlite::Connection::open(dir.join("shard.db"))
        .unwrap()
        .execute_batch("DROP TABLE character_stats")
        .unwrap();

    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let created = store.create_character("bob", "Hero", setup, 0.0, Some(&stats), &[]);
    assert!(created.await.is_err());
    assert_eq!(store.list_characters("bob").await.unwrap(), []);
    drop(store); // Windows can't delete files that are open
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_database_with_another_schema_is_refused() {
    let dir = std::env::temp_dir().join(format!("gromnie-other-schema-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let other = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    other
        .execute_batch("CREATE VIEW characters AS SELECT 1 AS id")
        .unwrap();
    drop(other);
    gromnie_server_storage::SqliteStore::open_file(&dir).unwrap_err();
    // Nor are there half of the tables.
    for (name, expected) in [("auth", 0), ("shard", 1), ("world", 0)] {
        let file = rusqlite::Connection::open(dir.join(format!("{name}.db"))).unwrap();
        let sql = "SELECT COUNT(*) FROM sqlite_schema";
        let count = file.query_row(sql, [], |row| row.get::<_, u32>(0));
        assert_eq!(count, Ok(expected), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each commit waits for the disk, several times. With one per table, starting
/// new servers took up to half a minute on slow disks.
#[test]
fn a_new_database_is_made_in_one_commit() {
    let dir = std::env::temp_dir().join(format!("gromnie-commits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(gromnie_server_storage::SqliteStore::open_file(&dir).unwrap());
    let commits = ["auth", "shard", "world"].map(|name| {
        let file = std::fs::read(dir.join(format!("{name}.db"))).unwrap();
        // The file change counter, at offset 24 in the header (SQLite's file
        // format, 1.3.7).
        u32::from_be_bytes(file[24..28].try_into().unwrap())
    });
    std::fs::remove_dir_all(&dir).unwrap();
    // The other one checks that the file can be written.
    assert_eq!(commits, [2; 3]);
}

/// Whoever keeps something about the characters elsewhere can tell old ones by this.
#[tokio::test]
async fn a_store_knows_since_when_it_exists() {
    let now = || SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let before = now();
    let dir = std::env::temp_dir().join(format!("gromnie-since-{}", std::process::id()));
    let store = SqliteStore::open_file(&dir).unwrap();
    let first = store.summary().unwrap();
    assert!((before..=now()).contains(&first.since), "{first:?}");
    assert_eq!(first.accounts, 0);
    store.create_account("alice", "secret", 1.0).await.unwrap();
    store.create_account("bob", "secret", 1.0).await.unwrap();
    drop(store);

    std::thread::sleep(Duration::from_millis(1100));
    let store = SqliteStore::open_file(&dir).unwrap();
    let again = store.summary().unwrap();
    assert_eq!(again.since, first.since);
    assert_eq!(again.accounts, 2);
    drop(store); // Windows can't delete open files.
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Its characters still exist, so nobody may take them for old ones.
#[test]
fn an_older_store_is_as_old_as_its_first_character() {
    let dir = std::env::temp_dir().join(format!("gromnie-older-{}", std::process::id()));
    drop(SqliteStore::open_file(&dir).unwrap());
    let shard = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    shard
        .execute_batch(
            "DROP TABLE beginning;
             INSERT INTO characters (id, account, name, created_at) VALUES (1342177281, 'bob', 'Bob', 2000.5), (1342177282, 'bob', 'Bobby', 3000.5);",
        )
        .unwrap();
    drop(shard);
    let store = SqliteStore::open_file(&dir).unwrap();
    assert_eq!(store.summary().unwrap().since, 2000);
    drop(store); // Windows can't delete open files.
    std::fs::remove_dir_all(&dir).unwrap();
}
