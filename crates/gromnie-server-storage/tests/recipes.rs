//! Recipes have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::recipes::{RecipeRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-recipes-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open_file(&self.0).unwrap()
    }

    /// The world database, as the operator can open it.
    fn world(&self) -> Connection {
        Connection::open(self.0.join("world.db")).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn recipes(store: &dyn Store) -> Vec<RecipeRecord> {
    let mut recipes = store.recipes().await.unwrap();
    recipes.sort_by_key(|recipe| (recipe.source, recipe.target));
    recipes
}

#[tokio::test]
async fn every_store_has_the_temporary_recipes() {
    let memory = recipes(&MemoryStore::new()).await;
    assert_eq!(memory.len(), 5);
    assert_eq!(recipes(&SqliteStore::in_memory().unwrap()).await, memory);
}

#[tokio::test]
async fn the_operator_can_replace_and_add_recipes() {
    let dir = TempDir::new("replace");
    let [dough, bread, pie, gems, other_gems] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE recipes SET amount = 4, text = 'It''s mine now.', temporary = 0
                 WHERE source = {} AND target = {};
             UPDATE recipes SET text = 'This one is not.' WHERE source = {};
             INSERT INTO recipes (source, target, source_used, target_used, result, amount, text, skill, difficulty, failed_source_used, failed_target_used, failed_text)
                 VALUES (1, 2, 3, 0, 4, 5, 'Mine too.', 38, 250, 0, 6, 'It''s gone.');",
            dough.source, dough.target, bread.source
        ))
        .unwrap();
    drop(world);

    let added = RecipeRecord {
        source: 1,
        target: 2,
        source_used: 3,
        target_used: 0,
        result: 4,
        amount: 5,
        text: "Mine too.".into(),
        skill: 38,
        difficulty: 250,
        failed_source_used: 0,
        failed_target_used: 6,
        failed_text: "It's gone.".into(),
    };
    let mine = RecipeRecord {
        amount: 4,
        text: "It's mine now.".into(),
        ..dough
    };
    let expected = [added, bread, pie, mine, other_gems, gems];
    assert_eq!(recipes(&dir.open()).await, expected);
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE recipes SET source = -1",
        "UPDATE recipes SET target = 4294967296",
        "UPDATE recipes SET source_used = 65536",
        "UPDATE recipes SET target_used = -1",
        "UPDATE recipes SET result = 'bread'",
        "UPDATE recipes SET amount = 0",
        "UPDATE recipes SET text = ''",
        "UPDATE recipes SET text = x'00'",
        "UPDATE recipes SET skill = -1",
        "UPDATE recipes SET difficulty = 4294967296",
        "UPDATE recipes SET failed_source_used = 65536",
        "UPDATE recipes SET failed_target_used = -1",
        "UPDATE recipes SET failed_text = x'00'",
        "INSERT INTO recipes SELECT * FROM recipes",
    ] {
        assert!(world.execute(change, []).is_err(), "{change}");
    }
}
