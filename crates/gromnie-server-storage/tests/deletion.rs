//! Deleting characters has to work the same in every store.

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::store::{
    AddCharacter, AddFriend, CharacterKey, FIRST_CHARACTER_ID, FriendRecord, MAX_CHARACTERS,
    MemoryStore, Played, Store,
};
use gromnie_server_storage::SqliteStore;

async fn add(store: &dyn Store, account: &str, name: &str) -> AddCharacter {
    store.create_account(account, "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::default();
    let added = store.add_character(account, name, setup, 0.0).await;
    added.unwrap()
}

async fn add_with_stats(store: &dyn Store, account: &str, name: &str) -> u32 {
    let AddCharacter::Added(id) = add(store, account, name).await else {
        panic!("couldn't add {name}");
    };
    store.save_stats(id, &CharacterStats::new()).await.unwrap();
    id
}

fn stores() -> [Box<dyn Store>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

#[tokio::test]
async fn only_the_owner_can_delete_and_restore_and_only_once() {
    for store in stores() {
        let id = add_with_stats(&*store, "alice", "Ari").await;
        add(&*store, "bob", "Bo").await;
        let delete = |account, id, at| store.delete_character(account, id, at);
        let restore = |account, now| store.restore_character(account, id, now);
        let deadline = async || {
            let by_id = store.find_character(CharacterKey::Id(id)).await.unwrap();
            let listed = store.list_characters("alice").await.unwrap().remove(0);
            assert_eq!(by_id.unwrap(), listed);
            listed.delete_at
        };

        assert!(!restore("alice", 0.0).await.unwrap(), "it isn't deleted");
        assert!(!delete("bob", id, 100.0).await.unwrap());
        assert!(!delete("alice", 99, 100.0).await.unwrap());
        assert_eq!(deadline().await, None);

        assert!(delete("alice", id, 100.0).await.unwrap());
        assert!(!delete("alice", id, 200.0).await.unwrap());
        assert_eq!(deadline().await, Some(100.0));

        assert!(!restore("bob", 50.0).await.unwrap());
        assert!(!restore("alice", 100.0).await.unwrap(), "it's too late");
        assert_eq!(deadline().await, Some(100.0));
        assert!(restore("alice", 99.0).await.unwrap());
        assert_eq!(deadline().await, None);
        store.remove_deleted(1000.0).await.unwrap();
        assert_eq!(deadline().await, None);
    }
}

#[tokio::test]
async fn deleted_characters_are_removed_with_all_they_had() {
    for store in stores() {
        let kept = add_with_stats(&*store, "alice", "Ari").await;
        let later = add_with_stats(&*store, "alice", "Bo").await;
        let first = add_with_stats(&*store, "bob", "Cy").await;
        let last = add_with_stats(&*store, "alice", "Di").await;
        let friend = FriendRecord {
            id: kept,
            name: "Ari".to_string(),
        };
        for id in [later, first, last] {
            let added = store.add_friend(id, &friend, 50).await.unwrap();
            assert_eq!(added, AddFriend::Added);
            store.save_played(id, Played::for_seconds(5)).await.unwrap();
        }
        let gone = FriendRecord {
            id: first,
            name: "Cy".to_string(),
        };
        store.add_friend(kept, &gone, 50).await.unwrap();
        store.delete_character("alice", later, 101.0).await.unwrap();
        store.delete_character("bob", first, 90.0).await.unwrap();
        store.delete_character("alice", last, 100.0).await.unwrap();

        store.remove_deleted(100.0).await.unwrap();
        for (id, exists) in [(kept, true), (later, true), (first, false), (last, false)] {
            let found = store.find_character(CharacterKey::Id(id)).await.unwrap();
            assert_eq!(found.is_some(), exists);
            let stats = store.get_stats(id).await.unwrap();
            assert_eq!(stats.is_some(), exists);
            let friends = store.list_friends(id).await.unwrap();
            assert_eq!(friends.is_empty(), !exists, "{id}");
            let played = store
                .save_played(id, Played::default())
                .await
                .unwrap()
                .seconds;
            assert_eq!(played, if id == later { 5 } else { 0 }, "{id}");
        }
        // Someone else's friend stays on their list until they remove it.
        assert_eq!(store.list_friends(kept).await.unwrap(), [gone]);
        store.remove_friend(kept, first).await.unwrap();
        assert!(store.list_friends(kept).await.unwrap().is_empty());

        // IDs aren't used again, even if none are left.
        store.delete_character("alice", kept, 102.0).await.unwrap();
        store.remove_deleted(200.0).await.unwrap();
        assert!(store.list_characters("alice").await.unwrap().is_empty());
        let added = add(&*store, "bob", "Cy").await;
        assert_eq!(added, AddCharacter::Added(last + 1));
        let added = add(&*store, "bob", "Di").await;
        assert_eq!(added, AddCharacter::Added(last + 2));
    }
}

#[tokio::test]
async fn deleted_characters_count_until_they_are_removed() {
    for store in stores() {
        for i in 0..MAX_CHARACTERS {
            let added = add(&*store, "alice", &format!("Char {i}")).await;
            assert!(matches!(added, AddCharacter::Added(_)));
        }
        let more = || add(&*store, "alice", "More");
        assert_eq!(more().await, AddCharacter::AccountFull);
        store
            .delete_character("alice", FIRST_CHARACTER_ID, 100.0)
            .await
            .unwrap();
        assert_eq!(more().await, AddCharacter::AccountFull);
        let taken = add(&*store, "bob", "CHAR 0").await;
        assert_eq!(taken, AddCharacter::NameInUse);
        store.remove_deleted(100.0).await.unwrap();
        assert!(matches!(more().await, AddCharacter::Added(_)));
        assert_eq!(more().await, AddCharacter::AccountFull);
    }
}

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-deletion-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn shard(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.0.join("shard.db")).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn databases_from_before_deletion_keep_working() {
    let dir = TempDir::new("old");
    let old = "
        CREATE TABLE characters (id INTEGER PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL, created_at REAL NOT NULL, setup_id INTEGER NOT NULL DEFAULT 33554433, heritage_group INTEGER NOT NULL DEFAULT 1, gender INTEGER NOT NULL DEFAULT 1);
        CREATE TABLE character_stats (character_id INTEGER PRIMARY KEY, stats TEXT NOT NULL);
        INSERT INTO characters (id, account, name, created_at) VALUES (0x50000007, 'alice', 'Ari', 1.0);";
    dir.shard().execute_batch(old).unwrap();

    {
        let store = SqliteStore::open_file(&dir.0).unwrap();
        let character = store.list_characters("alice").await.unwrap().remove(0);
        assert_eq!((character.id, character.delete_at), (0x5000_0007, None));
        assert!(
            store
                .delete_character("alice", 0x5000_0007, 100.0)
                .await
                .unwrap()
        );
    }
    // It's remembered, and so is which IDs were used.
    {
        let store = SqliteStore::open_file(&dir.0).unwrap();
        let character = store.list_characters("alice").await.unwrap().remove(0);
        assert_eq!(character.delete_at, Some(100.0));
        store.remove_deleted(100.0).await.unwrap();
    }
    let store = SqliteStore::open_file(&dir.0).unwrap();
    assert_eq!(
        add(&store, "bob", "Bo").await,
        AddCharacter::Added(0x5000_0008)
    );
}

#[tokio::test]
async fn characters_are_removed_completely_or_not_at_all() {
    let dir = TempDir::new("atomic");
    let store = SqliteStore::open_file(&dir.0).unwrap();
    let id = add_with_stats(&store, "alice", "Ari").await;
    store.delete_character("alice", id, 100.0).await.unwrap();
    let fail =
        "CREATE TRIGGER fail BEFORE DELETE ON characters BEGIN SELECT RAISE(ABORT, 'no'); END;";
    dir.shard().execute_batch(fail).unwrap();
    assert!(store.remove_deleted(100.0).await.is_err());
    assert!(store.get_stats(id).await.unwrap().is_some());
    let character = store.list_characters("alice").await.unwrap().remove(0);
    assert_eq!(character.delete_at, Some(100.0));

    dir.shard().execute_batch("DROP TRIGGER fail").unwrap();
    store.remove_deleted(100.0).await.unwrap();
    assert!(store.list_characters("alice").await.unwrap().is_empty());
}
