//! Which rooms can be seen from which, in SQLite.

use gromnie_server_core::rooms::{Rooms, notice};
use gromnie_server_core::store::Store;
use gromnie_server_storage::{SqliteStore, rooms_as_sql};
use rusqlite::Connection;

fn small() -> Rooms {
    Rooms::new([(0x100, false, vec![0x101]), (0x101, true, vec![0x100])])
}

/// More than fits in a row.
fn large() -> Rooms {
    let every_other = |number: u16| (number % 400..60_000).step_by(2).collect();
    Rooms::new((0x100..0x110).map(|number| (number, false, every_other(number))))
}

#[tokio::test]
async fn importing_replaces_all_rooms() {
    let store = SqliteStore::in_memory().unwrap();
    assert_eq!(store.rooms(1).await.unwrap(), None);
    assert!(notice(&store).await.is_some());

    let both = [(1, small()), (0xFEFE, large())];
    store.set_rooms(&both.into()).unwrap();
    assert_eq!(store.rooms(1).await.unwrap(), Some(small()));
    assert_eq!(store.rooms(0xFEFE).await.unwrap(), Some(large()));
    assert_eq!(store.rooms(2).await.unwrap(), None);
    assert_eq!(notice(&store).await, None);

    store.set_rooms(&[(2, small())].into()).unwrap();
    assert_eq!(store.rooms(1).await.unwrap(), None);
    assert_eq!(store.rooms(2).await.unwrap(), Some(small()));
}

#[tokio::test]
async fn rooms_from_another_version_are_an_error() {
    let dir = std::env::temp_dir().join(format!("gromnie-rooms-{}", std::process::id()));
    let store = SqliteStore::open_file(&dir).unwrap();
    let world = Connection::open(dir.join("world.db")).unwrap();
    let insert = "INSERT INTO rooms (landblock, part, rooms) VALUES (1, 0, X'FF')";
    world.execute(insert, []).unwrap();
    let error = store.rooms(1).await.unwrap_err();
    assert!(error.to_string().contains("import them again"), "{error}");
    drop((store, world));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn stores_in_memory_can_take_what_was_imported_from_the_files() {
    let dir = std::env::temp_dir().join(format!("gromnie-imported-{}", std::process::id()));
    let nothing = SqliteStore::in_memory_from(&dir).unwrap();
    assert_eq!(nothing.rooms(1).await.unwrap(), None);
    assert!(!dir.exists(), "it only reads");

    let files = SqliteStore::open_file(&dir).unwrap();
    files.set_rooms(&[(1, small())].into()).unwrap();
    drop(files);
    // A newer server couldn't use the rest of this file.
    let path = dir.join("world.db");
    let world = Connection::open(&path).unwrap();
    let old = "DROP TABLE item_definitions; CREATE TABLE item_definitions (id INTEGER);";
    world.execute_batch(old).unwrap();
    drop(world);
    assert!(SqliteStore::open_file(&dir).is_err());
    let before = std::fs::read(&path).unwrap();
    let store = SqliteStore::in_memory_from(&dir).unwrap();
    assert_eq!(store.rooms(1).await.unwrap(), Some(small()));
    assert!(store.find_definition("Dagger").unwrap().is_some());
    store.set_rooms(&[(2, small())].into()).unwrap();
    drop(store);
    assert!(std::fs::read(&path).unwrap() == before, "it only reads");

    // From before there were any rooms.
    let world = Connection::open(&path).unwrap();
    world.execute_batch("DROP TABLE rooms").unwrap();
    drop(world);
    let store = SqliteStore::in_memory_from(&dir).unwrap();
    assert_eq!(store.rooms(1).await.unwrap(), None);

    std::fs::write(&path, "not a database ".repeat(1000)).unwrap();
    let error = SqliteStore::in_memory_from(&dir).unwrap_err();
    assert!(error.to_string().contains("world.db"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_sql_for_d1_works_more_than_once() {
    let sql: String = rooms_as_sql(&[(1, small()), (2, large())].into()).collect();
    let world = Connection::open_in_memory().unwrap();
    for _ in 0..2 {
        world.execute_batch(&sql).unwrap();
    }
    let query = "SELECT count(*) FROM rooms WHERE landblock = 1";
    let count: u32 = world.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(count, 1);
}
