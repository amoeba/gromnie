//! End-to-end tests of `give-experience` and `reset-augmentations`: the real binary gives a character
//! experience, or takes away what it bought with that, while players use the same databases in a server
//! whose clock the tests control.

#[allow(dead_code, reason = "each test crate uses its own part")]
#[path = "../../gromnie-server-core/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use asheron_rs::enums::{GameEvent, PropertyInt, PropertyInt64};
use asheron_rs::gameevents::LoginPlayerDescription;
use common::allegiance::events;
use common::items::read;
use common::{Server, train};
use gromnie_server_core::augmentations::Augmentation;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::store::Oath;
use gromnie_server_storage::SqliteStore;
use rusqlite::OptionalExtension;

const HIGHEST: u64 = 191_226_310_247;

struct Test {
    server: Server,
    dir: PathBuf,
    ari: u32,
}

impl Test {
    async fn new(tag: &str) -> Self {
        let name = format!("gromnie-experience-e2e-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let server = Server::with_store(Arc::new(SqliteStore::open_file(&dir).unwrap()));
        let ari = server.add("alice", "Ari").await;
        Self { server, dir, ari }
    }

    /// Run `give-experience`. Returns whether it worked, and what it said.
    fn give(&self, args: &[&str]) -> (bool, String) {
        self.run("give-experience", args)
    }

    /// The same for `reset-augmentations`.
    fn reset(&self, args: &[&str]) -> (bool, String) {
        self.run("reset-augmentations", args)
    }

    fn run(&self, command: &str, args: &[&str]) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
            .arg(command)
            .args(args)
            .env("DATA_DIR", &self.dir)
            .output()
            .unwrap();
        let said = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        (output.status.success(), said.trim_end().into())
    }

    fn gives(&self, args: &[&str]) -> String {
        let (worked, said) = self.give(args);
        assert!(worked, "{args:?}: {said}");
        said
    }

    fn fails(&self, args: &[&str]) -> String {
        let (worked, said) = self.give(args);
        assert!(!worked, "{args:?}: {said}");
        said
    }

    async fn stats(&self, character: u32) -> Option<CharacterStats> {
        self.server.store.get_stats(character).await.unwrap()
    }

    /// The character earns 100 each time that a command wants to store something, `times` times. The
    /// database does that just before, as a server could.
    fn interfere(&self, times: u32) {
        let sql = format!(
            "DROP TRIGGER IF EXISTS interfere;
             DROP TABLE IF EXISTS interfered;
             CREATE TABLE interfered (time INTEGER);
             CREATE TRIGGER interfere BEFORE UPDATE ON character_stats
             WHEN (SELECT COUNT(*) FROM interfered) < {times}
             BEGIN
                 INSERT INTO interfered VALUES (1);
                 UPDATE character_stats SET stats = json_set(stats,
                     '$.total_experience', json_extract(stats, '$.total_experience') + 100,
                     '$.available_experience', json_extract(stats, '$.available_experience') + 100)
                 WHERE character_id = OLD.character_id;
                 SELECT RAISE(IGNORE);
             END;"
        );
        let shard = rusqlite::Connection::open(self.dir.join("shard.db")).unwrap();
        shard.execute_batch(&sql).unwrap();
    }

    /// Give Ari this many Mules and the other augmentation, with 5,000 experience left.
    async fn augment(&self, mules: u32) {
        let mut stats = self.stats(self.ari).await.unwrap();
        for _ in 0..mules {
            assert!(stats.augmentations.add(Augmentation::Carrying));
        }
        assert!(stats.augmentations.add(Augmentation::LastingSpells));
        (stats.total_experience, stats.available_experience) = (10_000, 5000);
        self.server
            .store
            .save_stats(self.ari, &stats)
            .await
            .unwrap();
    }

    /// How many augmentations Ari has, and how much experience is left.
    async fn augmentations(&self) -> (u32, u64) {
        let stats = self.stats(self.ari).await.unwrap();
        let count = stats.augmentations.all().map(|(_, count)| count).sum();
        (count, stats.available_experience)
    }

    /// The level, all experience, and what's left of it.
    async fn has(&self, character: u32) -> (u32, u64, u64) {
        let stats = self.stats(character).await.unwrap();
        let experience = (stats.total_experience, stats.available_experience);
        (stats.level, experience.0, experience.1)
    }

    /// Ari enters the world and leaves it again. Returns the level and the experience that the
    /// client gets.
    async fn enters(&self) -> (i32, i64, i64) {
        let mut player = self.server.log_in("alice").await;
        let received = player.enter(self.ari).await;
        let described = events(&received, GameEvent::LoginPlayerDescription as u32);
        let described: LoginPlayerDescription = read(&described[0]);
        let qualities = &described.base_qualities;
        let experience = &qualities.int64_properties.as_ref().unwrap().table;
        let shown = (
            qualities.int_properties.as_ref().unwrap().table[&PropertyInt::Level],
            experience[&PropertyInt64::TotalExperience],
            experience[&PropertyInt64::AvailableExperience],
        );
        player.log_off().await;
        shown
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn it_counts_like_experience_that_the_character_earned() {
    let test = Test::new("gives").await;
    // Ari's patron
    let bo = test.server.add("bob", "Bo").await;
    let oath = Oath {
        patron: bo,
        sworn_at: test.server.now(),
        played_at: 0,
        passes_up: true,
        passed_up: 0,
    };
    let sworn = test.server.store.swear(test.ari, oath).await;
    assert!(sworn.unwrap().is_some());
    let before = test.stats(bo).await;
    // Everyone gets 1,000 for entering the world.
    assert_eq!(test.enters().await, (2, 1000, 1000));

    let said = test.gives(&["ari", "4000000000"]);
    let expected = "\"ari\" has 4,000,000,000 more experience, and is level 124 now. If they're in the world, have them leave and enter the world again";
    assert_eq!(said, expected);
    // More than 32 bits, and nothing is lost if they don't enter the world in between.
    let said = test.gives(&["Ari", "5000000000"]);
    assert!(said.contains("level 146"), "{said}");
    assert_eq!(
        test.has(test.ari).await,
        (146, 9_000_001_000, 9_000_001_000)
    );
    assert_eq!(test.enters().await, (146, 9_000_001_000, 9_000_001_000));
    assert_eq!(test.stats(bo).await, before);
    let waits = test.server.store.waiting_experience(bo).await;
    assert_eq!(waits.unwrap(), 0);

    // It's not cut off at the highest level.
    let left = HIGHEST - 9_000_001_000;
    let said = test.fails(&["Ari", &(left + 1).to_string()]);
    let expected = "nothing changed: \"Ari\" can only get 182,226,309,247 more, which is all until the highest level";
    assert_eq!(said, expected);
    assert_eq!(test.has(test.ari).await.1, 9_000_001_000);
    let said = test.gives(&["Ari", &left.to_string()]);
    assert!(said.contains("level 275"), "{said}");
    let said = test.fails(&["Ari", "1"]);
    let expected =
        "nothing changed: \"Ari\" has all the experience that there is until the highest level";
    assert_eq!(said, expected);
    assert_eq!(test.enters().await, (275, HIGHEST as i64, HIGHEST as i64));
}

#[tokio::test]
async fn mistakes_change_nothing() {
    let test = Test::new("mistakes").await;
    let before = test.stats(test.ari).await;
    let said = test.fails(&["Nobody", "1000"]);
    assert_eq!(said, "there's no character \"Nobody\"");
    for amount in ["0", "-1", "1.5", "much", "99999999999999999999"] {
        let said = test.fails(&["Ari", amount]);
        assert!(said.contains(amount), "{said}");
    }
    test.fails(&["Ari"]);
    assert_eq!(test.stats(test.ari).await, before);
}

/// The welcome isn't lost.
#[tokio::test]
async fn a_character_that_never_entered_the_world_can_get_some() {
    let test = Test::new("new").await;
    let said = test.gives(&["Ari", "5000"]);
    let expected = "\"Ari\" has 5,000 more experience, and the 1,000 for entering the world the first time, and is level 4 now. If they're in the world, have them leave and enter the world again";
    assert_eq!(said, expected);
    assert_eq!(test.enters().await, (4, 6000, 6000));
}

/// The player can spend it already, but the client doesn't know about it yet, as the command says.
#[tokio::test]
async fn nothing_is_lost_while_the_character_is_in_the_world() {
    let test = Test::new("online").await;
    let mut ari = test.server.enter("alice", test.ari).await;
    let said = test.gives(&["Ari", "1000000000"]);
    assert!(said.contains("enter the world again"), "{said}");
    assert!(ari.pushed().is_empty());
    ari.send(train()).await;
    let expected = (92, 1_000_001_000, 1_000_000_900);
    assert_eq!(test.has(test.ari).await, expected);
    ari.log_off().await;
    assert_eq!(test.has(test.ari).await, expected);
    assert_eq!(test.enters().await, (92, 1_000_001_000, 1_000_000_900));
}

#[tokio::test]
async fn it_tries_again_if_the_server_changes_the_character_meanwhile() {
    let test = Test::new("meanwhile").await;
    test.enters().await;
    let interfere = |times| test.interfere(times);
    interfere(1);
    test.gives(&["Ari", "1000000000"]);
    let expected = (92, 1_000_001_100, 1_000_001_100);
    assert_eq!(test.has(test.ari).await, expected);

    // It gives up at some point, and says so.
    interfere(1000);
    let said = test.fails(&["Ari", "5"]);
    let expected = "nothing changed: the server changed \"Ari\" each time. Try again";
    assert_eq!(said, expected);
    let expected = (92, 1_000_001_600, 1_000_001_600);
    assert_eq!(test.has(test.ari).await, expected);
}

/// The README of the worker has SQL for a server on Cloudflare, which can't run the command. It
/// leaves the experience where that from vassals waits.
#[tokio::test]
async fn the_sql_for_cloudflare_lets_it_wait_for_the_character() {
    let test = Test::new("sql").await;
    let bo = test.server.add("bob", "Their Character").await;
    let sql = "INSERT INTO waiting_experience (character_id, experience) SELECT id, amount FROM characters, (SELECT 1000000000 AS amount) WHERE name = 'Their Character' COLLATE NOCASE AND typeof(amount) = 'integer' AND amount BETWEEN 1 AND 4294967295 ORDER BY id LIMIT 1 ON CONFLICT (character_id) DO UPDATE SET experience = experience + excluded.experience WHERE experience + excluded.experience <= 4294967295 RETURNING experience";
    let readme = include_str!("../../gromnie-server-worker/README.md");
    assert!(readme.contains(&format!("\"{sql}\"")));
    let shard = rusqlite::Connection::open(test.dir.join("shard.db")).unwrap();
    let run = |sql: &str| {
        let waits = shard.query_row(sql, [], |row| row.get::<_, i64>(0));
        waits.optional().unwrap()
    };
    let give = |amount: &str| run(&sql.replace("1000000000", amount));
    for amount in ["-1", "0", "1.5", "'much'", "4294967296"] {
        assert_eq!(give(amount), None, "{amount}");
    }
    // The most that can wait
    assert_eq!(give("4294967294"), Some(4_294_967_294));
    assert_eq!(give("2"), None);
    assert_eq!(give("1"), Some(4_294_967_295));
    assert_eq!(give("1"), None);
    let wiped = shard.execute("DELETE FROM waiting_experience", []);
    assert_eq!(wiped, Ok(1));
    assert_eq!(give("4294967295"), Some(4_294_967_295));
    let waits = test.server.store.waiting_experience(bo).await;
    assert_eq!(waits.unwrap(), u32::MAX);
    let wiped = shard.execute("DELETE FROM waiting_experience", []);
    assert_eq!(wiped, Ok(1));
    for times in 1..=4 {
        assert_eq!(run(sql), Some(times * 1_000_000_000));
    }
    // It would be too much together, and what's there stays.
    assert_eq!(run(sql), None);
    let waits = async |id| test.server.store.waiting_experience(id).await.unwrap();
    assert_eq!((waits(bo).await, waits(test.ari).await), (4_000_000_000, 0));
    test.server.enter("bob", bo).await.log_off().await;
    assert_eq!(test.has(bo).await, (124, 4_000_001_000, 4_000_001_000));
    assert_eq!(waits(bo).await, 0);
}

#[tokio::test]
async fn an_operator_takes_augmentations_away_without_a_refund() {
    let test = Test::new("reset").await;
    test.enters().await;
    let nothing = (
        false,
        "nothing changed: \"Ari\" has no augmentations".to_string(),
    );
    assert_eq!(test.reset(&["Ari"]), nothing);
    test.augment(5).await;
    let mut expected = test.stats(test.ari).await.unwrap();
    let (worked, said) = test.reset(&["ari"]);
    assert!(worked, "{said}");
    let expected_text = "\"ari\" had 5 of Might of the Seventh Mule and 1 of Enduring Enchantment, and has none now. They don't get the experience for them back. If they're in the world, have them leave and enter the world again";
    assert_eq!(said, expected_text);
    // Nothing else changed.
    expected.augmentations = Default::default();
    assert_eq!(test.stats(test.ari).await.unwrap(), expected);
    assert_eq!(test.augmentations().await, (0, 5000));
    assert_eq!(test.reset(&["Ari"]), nothing);

    let nobody = (false, "there's no character \"Nobody\"".to_string());
    assert_eq!(test.reset(&["Nobody"]), nobody);
}

/// Neither the augmentations come back, nor is any experience lost.
#[tokio::test]
async fn a_reset_and_the_server_do_not_undo_each_other() {
    let test = Test::new("reset-meanwhile").await;
    test.enters().await;
    test.augment(2).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    test.interfere(1);
    let (worked, said) = test.reset(&["Ari"]);
    assert!(worked, "{said}");
    assert_eq!(test.augmentations().await, (0, 5100));
    // The server stores the character again, also when it leaves.
    ari.send(train()).await;
    assert_eq!(test.augmentations().await, (0, 5000));
    ari.log_off().await;
    assert_eq!(test.augmentations().await, (0, 5000));

    test.augment(1).await;
    test.interfere(1000);
    let (worked, said) = test.reset(&["Ari"]);
    assert!(!worked);
    let expected = "nothing changed: the server changed \"Ari\" each time. Try again";
    assert_eq!(said, expected);
    assert_eq!(test.augmentations().await.0, 2);
}

/// The README of the worker has SQL for a server on Cloudflare, which can't run the command.
#[tokio::test]
async fn the_sql_for_cloudflare_takes_augmentations_away() {
    let test = Test::new("reset-sql").await;
    test.enters().await;
    test.augment(5).await;
    let bo = test.server.add("bob", "Bo").await;
    let mut others = CharacterStats::new();
    assert!(others.augmentations.add(Augmentation::Carrying));
    test.server.store.save_stats(bo, &others).await.unwrap();
    let sql = "UPDATE character_stats SET stats = json_remove(stats, '$.augmentations') WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1) AND json_extract(stats, '$.augmentations') IS NOT NULL";
    let readme = include_str!("../../gromnie-server-worker/README.md");
    assert!(readme.contains(&format!("\"{sql}\"")));
    let mut expected = test.stats(test.ari).await.unwrap();
    expected.augmentations = Default::default();
    let shard = rusqlite::Connection::open(test.dir.join("shard.db")).unwrap();
    let sql = sql.replace("Their Character", "ari");
    assert_eq!(shard.execute(&sql, []), Ok(1));
    assert_eq!(test.stats(test.ari).await.unwrap(), expected);
    assert_eq!(test.stats(bo).await.unwrap(), others);
    assert_eq!(shard.execute(&sql, []), Ok(0));
}
