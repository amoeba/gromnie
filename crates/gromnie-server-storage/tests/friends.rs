//! Friends lists have to work the same way in every store.

use std::sync::Arc;

use gromnie_server_core::store::{AddFriend, FriendRecord, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

fn stores() -> [Arc<dyn Store>; 2] {
    [
        Arc::new(SqliteStore::in_memory().unwrap()),
        Arc::new(MemoryStore::new()),
    ]
}

fn friend(id: u32, name: &str) -> FriendRecord {
    FriendRecord {
        id,
        name: name.into(),
    }
}

#[tokio::test]
async fn friends_are_added_and_removed() {
    for store in stores() {
        let [bob, eve] = [friend(9, "Bob"), friend(u32::MAX, "O'Eve")];
        assert_eq!(store.list_friends(1).await.unwrap(), []);
        for new in [&eve, &bob] {
            let added = store.add_friend(1, new, 5).await.unwrap();
            assert_eq!(added, AddFriend::Added);
        }
        store.add_friend(2, &bob, 5).await.unwrap();
        assert_eq!(
            store.list_friends(1).await.unwrap(),
            [bob.clone(), eve.clone()]
        );

        store.remove_friend(1, 9).await.unwrap();
        store.remove_friend(1, 9).await.unwrap();
        store.remove_friend(3, 9).await.unwrap();
        assert_eq!(store.list_friends(1).await.unwrap(), [eve]);
        store.clear_friends(1).await.unwrap();
        assert_eq!(store.list_friends(1).await.unwrap(), []);
        assert_eq!(store.list_friends(2).await.unwrap(), [bob]);
    }
}

#[tokio::test]
async fn a_list_has_a_limit_and_no_duplicates() {
    for store in stores() {
        for id in [2, 3] {
            store.add_friend(1, &friend(id, "Bob"), 2).await.unwrap();
        }
        let again = store.add_friend(1, &friend(3, "Bob"), 2).await.unwrap();
        assert_eq!(again, AddFriend::AlreadyAdded);
        let more = store.add_friend(1, &friend(4, "Bob"), 2).await.unwrap();
        assert_eq!(more, AddFriend::Full);
        assert_eq!(store.list_friends(1).await.unwrap().len(), 2);
    }
}

#[tokio::test]
async fn an_id_that_was_used_again_replaces_the_friend() {
    for store in stores() {
        for id in [2, 3] {
            store.add_friend(1, &friend(id, "Gone"), 2).await.unwrap();
        }
        let added = store.add_friend(1, &friend(3, "New"), 2).await.unwrap();
        assert_eq!(added, AddFriend::Added);
        assert_eq!(
            store.list_friends(1).await.unwrap(),
            [friend(2, "Gone"), friend(3, "New")]
        );
        let again = store.add_friend(1, &friend(3, "New"), 2).await.unwrap();
        assert_eq!(again, AddFriend::AlreadyAdded);
    }
}

#[test]
fn racing_additions_all_count() {
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    };
    for store in stores() {
        let add = &|id| {
            let friend = friend(id, "Bob");
            runtime().block_on(store.add_friend(1, &friend, 25))
        };
        let added: usize = std::thread::scope(|scope| {
            let adding: Vec<_> = (0..40)
                .map(|id| scope.spawn(move || add(id).unwrap()))
                .collect();
            let results = adding.into_iter().map(|thread| thread.join().unwrap());
            results.filter(|added| *added == AddFriend::Added).count()
        });
        assert_eq!(added, 25);
        let friends = runtime().block_on(store.list_friends(1)).unwrap();
        assert_eq!(friends.len(), 25);
    }
}

#[tokio::test]
async fn databases_without_friends_still_open() {
    const ID: u32 = 0x5000_0001;
    let dir = std::env::temp_dir().join(format!("gromnie-friends-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let old = rusqlite::Connection::open(dir.join("shard.db")).unwrap();
    old.execute_batch(
        "CREATE TABLE characters (id INTEGER PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL, created_at REAL NOT NULL);
         INSERT INTO characters VALUES (0x50000001, 'old', 'Old', 0);",
    )
    .unwrap();
    drop(old);

    for _ in 0..2 {
        let store = SqliteStore::open_file(&dir).unwrap();
        assert_eq!(store.list_characters("old").await.unwrap()[0].name, "Old");
        store.add_friend(ID, &friend(2, "Bob"), 50).await.unwrap();
    }
    let store = SqliteStore::open_file(&dir).unwrap();
    assert_eq!(store.list_friends(ID).await.unwrap(), [friend(2, "Bob")]);
    drop(store); // Windows can't delete open files
    std::fs::remove_dir_all(&dir).unwrap();
}
