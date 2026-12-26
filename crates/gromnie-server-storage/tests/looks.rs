//! What characters can look like, in SQLite.

use gromnie_server_core::looks::notice;
use gromnie_server_core::looks::tables::{Changes, Eyes, HairStyle, LookTable, LookTables};
use gromnie_server_core::store::Store;
use gromnie_server_storage::{SqliteStore, look_tables_as_sql};
use rusqlite::Connection;

fn table(base_palette: u32) -> LookTable {
    let changes = Changes {
        textures: vec![(16, 0x0500_0001, u32::MAX)],
        parts: vec![(16, 0x0100_0001)],
    };
    LookTable {
        base_palette,
        body: changes.clone(),
        skins: vec![1, 2],
        hair_colors: vec![vec![3], vec![4, 5]],
        eye_colors: vec![6],
        hair_styles: vec![HairStyle {
            bald: true,
            setup_id: Some(7),
            changes: changes.clone(),
        }],
        eyes: vec![Eyes {
            changes: changes.clone(),
            changes_if_bald: Changes::default(),
        }],
        noses: vec![changes.clone()],
        mouths: vec![changes],
    }
}

#[tokio::test]
async fn importing_replaces_all_tables() {
    let store = SqliteStore::in_memory().unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), None);
    assert!(notice(&store).await.is_some());

    let tables = LookTables::from([((1, 1), table(1)), ((2, 1), table(2))]);
    store.set_look_tables(&tables).unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), Some(table(1)));
    assert_eq!(store.look_table(2, 1).await.unwrap(), Some(table(2)));
    assert_eq!(store.look_table(1, 2).await.unwrap(), None);
    assert_eq!(notice(&store).await, None);

    let tables = LookTables::from([((1, 1), table(3))]);
    store.set_look_tables(&tables).unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), Some(table(3)));
    assert_eq!(store.look_table(2, 1).await.unwrap(), None);
}

#[tokio::test]
async fn a_table_from_another_version_is_an_error() {
    let dir = std::env::temp_dir().join(format!("gromnie-looks-{}", std::process::id()));
    let store = SqliteStore::open_file(&dir).unwrap();
    let world = Connection::open(dir.join("world.db")).unwrap();
    let insert = "INSERT INTO looks (heritage, gender, looks) VALUES (1, 1, '{}')";
    world.execute(insert, []).unwrap();
    let error = store.look_table(1, 1).await.unwrap_err();
    assert!(error.to_string().contains("import it again"), "{error}");
    let notice = notice(&store).await.unwrap();
    assert!(notice.contains("import it again"), "{notice}");
    drop((store, world));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_sql_for_d1_works_more_than_once() {
    let sql = look_tables_as_sql(&LookTables::from([((1, 1), table(1))])).unwrap();
    let world = Connection::open_in_memory().unwrap();
    for _ in 0..2 {
        world.execute_batch(&sql).unwrap();
    }
    let query = "SELECT looks FROM looks WHERE heritage = 1 AND gender = 1";
    let looks: String = world.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<LookTable>(&looks).unwrap(), table(1));
}
