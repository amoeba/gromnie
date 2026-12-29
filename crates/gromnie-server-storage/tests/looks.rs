//! What characters can look like, in SQLite.

use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::notice;
use gromnie_server_core::looks::tables::{Changes, Eyes, HairStyle, LookTable, Tables};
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
        hat_classes: vec![8],
        shirt_classes: vec![9, 10],
        trousers_classes: vec![11],
        shoes_classes: vec![12],
        clothing_colors: vec![2, 93],
    }
}

fn clothing(model: u32) -> Clothing {
    let changes = Changes {
        textures: Vec::new(),
        parts: vec![(9, model)],
    };
    let dye = Dye {
        palettes: vec![1, 2],
        ranges: vec![(40, 24)],
    };
    Clothing {
        fits: [(0x0200_0001, changes)].into(),
        colors: [(
            93,
            Color {
                icon: 0,
                dyes: vec![dye],
            },
        )]
        .into(),
    }
}

fn tables<const N: usize>(looks: [((u32, u32), LookTable); N]) -> Tables {
    Tables {
        looks: looks.into(),
        clothing: [(8, clothing(1)), (9, clothing(2)), (10, clothing(3))].into(),
    }
}

#[tokio::test]
async fn stores_in_memory_can_take_the_tables_from_the_files() {
    let dir = std::env::temp_dir().join(format!("gromnie-looks-copy-{}", std::process::id()));
    let files = SqliteStore::open_file(&dir).unwrap();
    files
        .set_look_tables(&tables([((1, 1), table(1))]))
        .unwrap();
    drop(files);
    let store = SqliteStore::in_memory_from(&dir).unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), Some(table(1)));
    let found = store.clothing(vec![9]).await.unwrap();
    assert_eq!(found, [(9, clothing(2))].into());
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn importing_replaces_all_tables() {
    let store = SqliteStore::in_memory().unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), None);
    assert!(notice(&store).await.is_some());

    let both = tables([((1, 1), table(1)), ((2, 1), table(2))]);
    store.set_look_tables(&both).unwrap();
    assert_eq!(store.look_table(1, 1).await.unwrap(), Some(table(1)));
    assert_eq!(store.look_table(2, 1).await.unwrap(), Some(table(2)));
    assert_eq!(store.look_table(1, 2).await.unwrap(), None);
    assert_eq!(notice(&store).await, None);
    let found = store.clothing(vec![10, 8, 99]).await.unwrap();
    assert_eq!(found, [(8, clothing(1)), (10, clothing(3))].into());

    let mut one = tables([((1, 1), table(3))]);
    one.clothing.remove(&10);
    store.set_look_tables(&one).unwrap();
    let found = store.clothing(vec![8, 10]).await.unwrap();
    assert_eq!(found, [(8, clothing(1))].into());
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
    assert!(error.to_string().contains("import them again"), "{error}");
    let notice = notice(&store).await.unwrap();
    assert!(notice.contains("import them again"), "{notice}");
    let insert = "INSERT INTO clothing (id, clothing) VALUES (1, '{}')";
    world.execute(insert, []).unwrap();
    let error = store.clothing(vec![1]).await.unwrap_err();
    assert!(error.to_string().contains("import them again"), "{error}");
    drop((store, world));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_sql_for_d1_works_more_than_once() {
    let sql = look_tables_as_sql(&tables([((1, 1), table(1))])).unwrap();
    let world = Connection::open_in_memory().unwrap();
    for _ in 0..2 {
        world.execute_batch(&sql).unwrap();
    }
    let query = "SELECT looks FROM looks WHERE heritage = 1 AND gender = 1";
    let looks: String = world.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<LookTable>(&looks).unwrap(), table(1));
    let query = "SELECT count(*) FROM clothing";
    let count: u32 = world.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(count, 3);
}
