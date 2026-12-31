//! End-to-end test of what the operator can do about quest flags, which the server calls
//! stamps: the real binary lists and resets them, while players use the same databases in a
//! server whose clock the tests control.

#[allow(dead_code, reason = "each test crate uses its own part")]
#[path = "../../gromnie-server-core/tests/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use asheron_rs::enums::{ContractId, S2CMessage};
use common::contracts::*;
use common::items::*;
use common::running::SPAWN;
use common::scripts::*;
use common::{Player, Received, Server, opcodes};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_storage::SqliteStore;

const AXE: &str = "AxeBrogordQuest";
const LETTER: &str = "HoltburgNoteBrogord1204";
const MUKKIRS_KILLED: &str = "KillTaskSmallFledglingMukkir0806";
const MUKKIRS_DONE: &str = "KillTaskSmallFledglingMukkirCompleted0806";
const TEMPLE: &str = "PortalAsugerTemplePermissionGiven";

struct Test {
    server: Server,
    dir: PathBuf,
    ari: u32,
}

impl Test {
    /// These NPCs stand near new characters, and `world` is more SQL for the world database.
    async fn new(tag: &str, npcs: &[&NpcRecord], world: &str) -> Self {
        let name = format!("gromnie-stamps-e2e-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let store = SqliteStore::open_file(&dir).unwrap();
        let database = rusqlite::Connection::open(dir.join("world.db")).unwrap();
        for npc in npcs {
            let sql = "UPDATE npc_placements SET cell = ?1, x = ?2, y = ?3, z = ?4, temporary = 0 WHERE id = ?5";
            let place = (npc.cell, npc.x, npc.y, npc.z, npc.id);
            assert_eq!(database.execute(sql, place), Ok(1));
        }
        database.execute_batch(world).unwrap();
        let server = Server::with_store(Arc::new(store));
        let ari = server.add("alice", "Ari").await;
        Self { server, dir, ari }
    }

    /// Run the server's binary. Returns whether it worked, and what it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
            .args(args)
            .env("DATA_DIR", &self.dir)
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        (output.status.success(), said.trim_end().into())
    }

    fn works(&self, args: &[&str]) -> String {
        let (worked, said) = self.run(args);
        assert!(worked, "{args:?}: {said}");
        said
    }

    fn fails(&self, args: &[&str]) -> String {
        let (worked, said) = self.run(args);
        assert!(!worked, "{args:?}: {said}");
        said
    }

    /// The character did this quest once more just now.
    async fn did(&self, character: u32, quest: &str) {
        let now = self.server.now();
        let store = &self.server.store;
        let did = store.count_kill(character, quest, u32::MAX, true, now);
        did.await.unwrap();
    }

    /// The names of the quests that the character has a stamp for.
    async fn quests(&self, character: u32) -> Vec<String> {
        let tracked = self.server.store.tracked(character).await.unwrap();
        tracked.quests.into_iter().map(|(quest, _)| quest).collect()
    }

    /// Ari leaves the world and enters it again. Returns the contracts that the client gets.
    async fn enter_again(&self, mut player: Player) -> (Player, Option<Vec<(u32, u32)>>) {
        player.log_off().await;
        let mut player = self.server.log_in("alice").await;
        let contracts = contracts(&player.enter(self.ari).await);
        player.pushed();
        (player, contracts)
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Use the NPC, and wait until it's done. Returns what the client hears.
async fn talk(player: &mut Player, npc: &NpcRecord) -> Vec<Told> {
    let mut heard = tell(player, use_npc(npc)).await;
    while player.conn.wakes_in().is_some() {
        heard.extend(next(player).await.1);
    }
    heard
}

/// The same, but only about contracts.
async fn contracts_from(player: &mut Player, npc: &NpcRecord) -> Vec<Told> {
    let mut heard = talk(player, npc).await;
    heard.retain(|told| matches!(told, Told::Contract(..) | Told::ContractChanges(..)));
    heard
}

#[tokio::test]
async fn the_operator_lists_and_resets_the_stamps_of_one_character() {
    let test = Test::new("lists", &[], "").await;
    let bo = test.server.add("bob", "Bo").await;
    assert_eq!(test.works(&["list-stamps", "Ari"]), "\"Ari\" has no stamps");
    test.did(test.ari, LETTER).await;
    test.did(test.ari, MUKKIRS_KILLED).await;
    test.server.wait(3600);
    for _ in 0..2 {
        test.did(test.ari, AXE).await;
    }
    test.did(bo, AXE).await;

    // In any case, as with other commands
    let all = "\"ari\" has these stamps:\n\
        AxeBrogordQuest: 2 times, last on 2023-11-14 at 23:13:20 UTC\n\
        HoltburgNoteBrogord1204: once, on 2023-11-14 at 22:13:20 UTC\n\
        KillTaskSmallFledglingMukkir0806: once, on 2023-11-14 at 22:13:20 UTC";
    assert_eq!(test.works(&["list-stamps", "ari"]), all);

    // Nothing is reset by mistake.
    for command in ["list-stamps", "reset-stamp"] {
        let args = ["Nobody", AXE];
        let count = if command == "list-stamps" { 1 } else { 2 };
        let said = test.fails(&[&[command], &args[..count]].concat());
        assert_eq!(said, "there's no character \"Nobody\"");
    }
    let said = test.fails(&["reset-stamp", "Nobody", "--all"]);
    assert_eq!(said, "there's no character \"Nobody\"");
    let said = test.fails(&["reset-stamp", "Ari"]);
    assert!(
        said.contains("reset-stamp <CHARACTER> <STAMP|--all>"),
        "{said}"
    );
    let said = test.fails(&["reset-stamp", "Ari", AXE, "--all"]);
    assert!(said.contains("cannot be used with"), "{said}");
    // Names count exactly.
    for unknown in ["axebrogordquest", "AxeBrogord%", ""] {
        let said = test.fails(&["reset-stamp", "Ari", unknown]);
        let expected = format!(
            "\"Ari\" has no stamp {unknown:?}. These are there: {AXE}, {LETTER}, {MUKKIRS_KILLED}"
        );
        assert_eq!(said, expected);
    }
    assert_eq!(test.quests(test.ari).await, [AXE, LETTER, MUKKIRS_KILLED]);

    let said = test.works(&["reset-stamp", "ari", AXE]);
    assert!(said.starts_with("\"ari\" lost the stamp AxeBrogordQuest."));
    assert_eq!(test.quests(test.ari).await, [LETTER, MUKKIRS_KILLED]);
    assert_eq!(test.quests(bo).await, [AXE]);
    let said = test.works(&["reset-stamp", "Ari", "--all"]);
    assert!(said.starts_with("\"Ari\" lost these stamps: HoltburgNoteBrogord1204, "));
    assert_eq!(test.quests(test.ari).await, [""; 0]);
    let said = test.fails(&["reset-stamp", "Ari", AXE]);
    assert_eq!(said, "\"Ari\" has no stamps");
    assert_eq!(
        test.works(&["reset-stamp", "Ari", "--all"]),
        "\"Ari\" has no stamps"
    );
    assert_eq!(test.quests(bo).await, [AXE]);
}

/// The README of the worker has SQL for the same.
#[tokio::test]
async fn the_sql_for_cloudflare_does_the_same() {
    let test = Test::new("sql", &[], "").await;
    let bo = test.server.add("bob", "Their Character").await;
    for character in [test.ari, bo] {
        test.did(character, AXE).await;
        test.did(character, LETTER).await;
    }
    let list = "SELECT quest, times, datetime(stamped_at, 'unixepoch') AS last FROM character_stamps WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1) ORDER BY quest";
    let all = "DELETE FROM character_stamps WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1)";
    let one = format!("{all} AND quest = '{AXE}'");
    let readme = include_str!("../../gromnie-server-worker/README.md");
    for sql in [list, all, &one] {
        assert!(readme.contains(&format!("\"{sql}\"")), "{sql}");
    }
    let shard = rusqlite::Connection::open(test.dir.join("shard.db")).unwrap();
    let first: (String, u32, String) = shard
        .query_row(list, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap();
    assert_eq!(first, (AXE.into(), 1, "2023-11-14 22:13:20".into()));
    assert_eq!(shard.execute(&one, []), Ok(1));
    assert_eq!(test.quests(bo).await, [LETTER]);
    assert_eq!(shard.execute(all, []), Ok(1));
    assert_eq!(test.quests(bo).await, [""; 0]);
    assert_eq!(test.quests(test.ari).await, [AXE, LETTER]);
}

/// NPCs heed it at once, also while the player is in the world.
#[tokio::test]
async fn a_quest_with_a_waiting_time_can_be_done_again() {
    let guard = near("Royal Guard");
    let test = Test::new("waits", &[&guard], "").await;
    for _ in 0..15 {
        test.did(test.ari, MUKKIRS_KILLED).await;
    }
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    let title = text("The Royal Guard grants you the \"Small Mukkir Squasher\" Title.");
    assert!(talk(&mut ari, &guard).await.contains(&title));
    // The wait is as in retail.
    test.server.wait(19 * 60 * 60);
    let heard = talk(&mut ari, &guard).await;
    let waits = |told: &Told| matches!(told, Told::Text(it) if it.starts_with("You may complete this quest again in 59m "));
    assert!(heard.iter().any(waits), "{heard:?}");

    test.works(&["reset-stamp", "Ari", MUKKIRS_DONE]);
    let heard = talk(&mut ari, &guard).await;
    assert!(says(&heard, "kill 15"), "{heard:?}");
    assert_eq!(test.quests(test.ari).await, [MUKKIRS_KILLED]);
}

/// How far a contract is follows from the stamps, so it can be done again, or for the first
/// time if nothing is left.
#[tokio::test]
async fn contracts_go_back_to_where_the_stamps_that_are_left_put_them() {
    let [alcott, buckminster] = [near("Alcott"), near("Buckminster")];
    let test = Test::new("contracts", &[&alcott, &buckminster], "").await;
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    contracts_from(&mut ari, &alcott).await;
    contracts_from(&mut ari, &buckminster).await;
    let done = Some(vec![(BARKEEPER, FINISHED), (PATHWARDEN, IN_PROGRESS)]);
    let (ari, has) = test.enter_again(ari).await;
    assert_eq!(has, done);

    test.works(&["reset-stamp", "Ari", "BartenderFound1111"]);
    let (mut ari, has) = test.enter_again(ari).await;
    let begun = vec![(BARKEEPER, IN_PROGRESS), (PATHWARDEN, NEW)];
    assert_eq!(has, Some(begun));
    let finished = [
        Told::Contract(BARKEEPER, FINISHED),
        Told::Contract(PATHWARDEN, IN_PROGRESS),
    ];
    assert_eq!(contracts_from(&mut ari, &buckminster).await, finished);

    test.works(&["reset-stamp", "Ari", "--all"]);
    let (mut ari, has) = test.enter_again(ari).await;
    assert_eq!(has, Some(vec![(BARKEEPER, NEW), (PATHWARDEN, NEW)]));
    let begun = [Told::Contract(BARKEEPER, IN_PROGRESS)];
    assert_eq!(contracts_from(&mut ari, &alcott).await, begun);
    assert_eq!(contracts_from(&mut ari, &buckminster).await, finished);
    let (_, has) = test.enter_again(ari).await;
    assert_eq!(has, done);
}

/// Walk to the portal and back. Returns whether it took the player somewhere.
async fn passes(test: &Test, player: &mut Player, number: u32) -> bool {
    let [x, y, z] = SPAWN;
    test.server.wait(2);
    player.send(stand_at(number, [x + 3.0, y, z])).await;
    test.server.wait(2);
    let received: Vec<Received> = player.send(stand_at(number + 1, [x + 5.0, y, z])).await;
    opcodes(&received).contains(&(S2CMessage::EffectsPlayerTeleport as u32))
}

/// The world keeps which stamps a character had when it entered, as the help says.
#[tokio::test]
async fn portals_heed_it_when_the_character_enters_the_world_again() {
    let [x, y, z] = SPAWN;
    // The way into the Asuger Temple, 6 m east of new characters
    let world = format!(
        "UPDATE portal_placements SET cell = {SPAWN_CELL}, x = {}, y = {y}, z = {z}, temporary = 0 WHERE class = 7198;
         UPDATE portal_definitions SET min_level = 0, temporary = 0 WHERE class = 7198;",
        x + 6.0
    );
    let test = Test::new("portals", &[], &world).await;
    test.did(test.ari, TEMPLE).await;
    let mut ari = test.server.enter("alice", test.ari).await;
    let said = test.works(&["reset-stamp", "Ari", TEMPLE]);
    assert!(said.contains("enter the world again"), "{said}");
    assert!(passes(&test, &mut ari, 100).await);
    let sql = "UPDATE character_played SET place = NULL";
    ari.log_off().await;
    let shard = rusqlite::Connection::open(test.dir.join("shard.db")).unwrap();
    assert_eq!(shard.execute(sql, []), Ok(1));
    test.server.wait(60);
    test.server.world.expire(test.server.now());
    let mut ari = test.server.enter("alice", test.ari).await;
    assert!(!passes(&test, &mut ari, 100).await);
}

fn says(heard: &[Told], words: &str) -> bool {
    let says = |told: &Told| matches!(told, Told::Says(_, line) if line.contains(words));
    heard.iter().any(says)
}

/// mechanics.md and the help say to reset both.
#[tokio::test]
async fn some_quests_only_start_over_without_both_of_their_stamps() {
    const COUNTER: &str = "GolemMudSludgeLordSlayerQuest";
    const HUNTS: &str = "OnGolemMudSludgeLordSlayerQuest";
    const FOUND: &str = "PathwardenFound1111";
    const COMPLETE: &str = "PathwardenComplete";
    let [aun, thorolf] = [near("Aun Akuarea"), near("Pathwarden Thorolf")];
    let test = Test::new("both", &[&aun, &thorolf], "").await;
    for quest in [COUNTER, HUNTS, "BartenderFound1111", FOUND, COMPLETE] {
        test.did(test.ari, quest).await;
    }
    let mut ari = test.server.enter("alice", test.ari).await;
    ari.pushed();
    test.works(&["reset-stamp", "Ari", COUNTER]);
    let heard = talk(&mut ari, &aun).await;
    assert!(says(&heard, "Good luck to you, hunter!"), "{heard:?}");
    test.works(&["reset-stamp", "Ari", HUNTS]);
    let heard = talk(&mut ari, &aun).await;
    assert!(says(&heard, "Kill five of these golems"), "{heard:?}");
    let begun = test.server.store.stamp(test.ari, COUNTER).await.unwrap();
    assert_eq!(begun.unwrap().times, 0);

    test.works(&["reset-stamp", "Ari", FOUND]);
    let heard = talk(&mut ari, &thorolf).await;
    assert!(says(&heard, "I hope that armor"), "{heard:?}");
    test.works(&["reset-stamp", "Ari", COMPLETE]);
    talk(&mut ari, &thorolf).await;
    let found = test.server.store.stamp(test.ari, FOUND).await.unwrap();
    assert_eq!(found.unwrap().times, 1);
}

/// The client shows the number, and it's as if there had never been a kill.
#[tokio::test]
async fn a_contract_that_counts_kills_starts_over() {
    const HUNT: u32 = ContractId::Contract279GolemHuntersMudGolemSludgeLord as u32;
    const TOTAL: &str = "TotalGolemMudSludgeLordDead";
    let test = Test::new("hunt", &[], "").await;
    let shard = rusqlite::Connection::open(test.dir.join("shard.db")).unwrap();
    let sql = "INSERT INTO character_contracts (character_id, contract) VALUES (?1, ?2)";
    assert_eq!(shard.execute(sql, (test.ari, HUNT)), Ok(1));
    for _ in 0..3 {
        test.did(test.ari, TOTAL).await;
    }
    // 4 is none, and each kill adds one: see `contracts`.
    let mut ari = test.server.log_in("alice").await;
    assert_eq!(contracts(&ari.enter(test.ari).await), Some(vec![(HUNT, 7)]));
    ari.pushed();
    test.works(&["reset-stamp", "Ari", TOTAL]);
    let (ari, has) = test.enter_again(ari).await;
    assert_eq!(has, Some(vec![(HUNT, NEW)]));
    test.did(test.ari, TOTAL).await;
    assert_eq!(test.enter_again(ari).await.1, Some(vec![(HUNT, 5)]));
}
