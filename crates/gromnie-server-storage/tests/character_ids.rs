//! Character IDs have to be in retail's range, or the client doesn't take
//! those who have them for players.

use std::path::PathBuf;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store, StoreError};
use gromnie_server_storage::SqliteStore;

const LAST: u32 = 0x5FFF_FFFF;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-character-ids-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> Result<SqliteStore, StoreError> {
        SqliteStore::open_file(&self.0)
    }

    /// Give the account "old" a character with this ID.
    fn insert(&self, id: u32) {
        let shard = rusqlite::Connection::open(self.0.join("shard.db")).unwrap();
        let sql =
            "INSERT INTO characters (id, account, name, created_at) VALUES (?1, 'old', 'Ari', 0)";
        shard.execute(sql, [id]).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn add(store: &dyn Store, name: &str) -> Result<AddCharacter, StoreError> {
    store.create_account("new", "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::default();
    store.add_character("new", name, setup, 0.0).await
}

#[tokio::test]
async fn new_characters_get_ids_in_the_range_of_retail() {
    let stores: [Box<dyn Store>; 2] = [
        Box::new(MemoryStore::new()),
        Box::new(SqliteStore::in_memory().unwrap()),
    ];
    for store in stores {
        for (name, id) in [("Ari", 0x5000_0001), ("Bo", 0x5000_0002)] {
            let added = add(&*store, name).await.unwrap();
            assert_eq!(added, AddCharacter::Added(id));
        }
    }
}

#[tokio::test]
async fn no_more_characters_can_be_added_once_all_ids_are_used() {
    let dir = TempDir::new("last");
    let store = dir.open().unwrap();
    dir.insert(LAST - 1);
    let added = add(&store, "Bo").await.unwrap();
    assert_eq!(added, AddCharacter::Added(LAST));
    let error = add(&store, "Cy").await.unwrap_err().to_string();
    assert!(error.contains("no character IDs are left"), "{error}");
    assert_eq!(add(&store, "Bo").await.unwrap(), AddCharacter::NameInUse);

    // Not even if the last ones are gone.
    store.delete_character("new", LAST, 1.0).await.unwrap();
    store.remove_deleted(1.0).await.unwrap();
    assert!(add(&store, "Cy").await.is_err());
    drop(store);
    assert!(add(&dir.open().unwrap(), "Cy").await.is_err());
}

#[tokio::test]
async fn databases_with_other_ids_are_refused_and_kept() {
    for id in [1, 0x5000_0000, LAST + 1] {
        let dir = TempDir::new("refused");
        drop(dir.open().unwrap());
        dir.insert(id);
        for _ in 0..2 {
            let error = dir.open().expect_err("it should refuse").to_string();
            assert!(error.contains("Delete that database"), "{error}");
        }
        let kept = rusqlite::Connection::open(dir.0.join("shard.db")).unwrap();
        let sql = "SELECT id FROM characters";
        let found: u32 = kept.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(found, id);
    }
}
