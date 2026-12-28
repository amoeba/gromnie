//! Oaths of allegiance have to work the same in every store.

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::passing_up::Merits;
use gromnie_server_core::store::{
    AddCharacter, Charter, MemoryStore, Oath, PassedUp, Played, Store,
};
use gromnie_server_storage::SqliteStore;

fn stores() -> [Box<dyn Store>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

/// Add this many characters, each with its own account.
async fn add(store: &dyn Store, count: usize) -> Vec<u32> {
    let mut ids = Vec::new();
    for index in 0..count {
        let account = format!("account {index}");
        ids.push(add_to(store, &account, &format!("Char {index}")).await);
    }
    ids
}

async fn add_to(store: &dyn Store, account: &str, name: &str) -> u32 {
    store.create_account(account, "pw", 0.0).await.unwrap();
    let setup = CharacterSetup::from_raw(3, 2);
    let added = store.add_character(account, name, setup, 0.0).await;
    let Ok(AddCharacter::Added(id)) = added else {
        panic!("couldn't add {name}: {added:?}");
    };
    id
}

fn oath_to(patron: u32) -> Oath {
    Oath {
        patron,
        sworn_at: 5.5,
        played_at: 40,
        passes_up: false,
        passed_up: 0,
    }
}

async fn swear(store: &dyn Store, vassal: u32, patron: u32) -> bool {
    let sworn = store.swear(vassal, oath_to(patron)).await;
    sworn.unwrap().is_some()
}

/// The vassals and patrons, in order.
async fn oaths(store: &dyn Store) -> Vec<(u32, u32)> {
    let members = store.allegiance_members().await.unwrap();
    let oaths = members.iter().filter_map(|m| Some((m.id, m.oath?.patron)));
    let mut oaths: Vec<_> = oaths.collect();
    oaths.sort_unstable();
    oaths
}

#[tokio::test]
async fn members_come_with_all_that_others_see() {
    for store in stores() {
        let ids = add(&*store, 3).await;
        assert_eq!(oaths(&*store).await, []);
        let mut stats = CharacterStats::new();
        stats.level = 42;
        store.save_stats(ids[0], &stats).await.unwrap();
        store
            .save_played(ids[0], Played::for_seconds(70))
            .await
            .unwrap();
        assert!(swear(&*store, ids[0], ids[1]).await);

        let mut members = store.allegiance_members().await.unwrap();
        members.sort_by_key(|member| member.id);
        assert_eq!(members.len(), 2, "the third isn't in an allegiance");
        let oath = oath_to(ids[1]);
        for (member, level, oath) in [(&members[0], 42, Some(oath)), (&members[1], 1, None)] {
            assert_eq!((member.level, member.oath), (level, oath));
            assert_eq!((member.heritage_group, member.gender), (3, 2));
        }
        assert_eq!((members[0].id, &*members[0].name), (ids[0], "Char 0"));
        assert_eq!(members[0].merits, Merits::of(&stats, 70));
        assert_eq!(members[0].merits.loyalty, 5);
        assert_eq!(members[1].merits, Merits::of(&CharacterStats::new(), 0));
    }
}

/// How much a vassal passed up, and whether it does.
async fn passed_up(store: &dyn Store, vassal: u32) -> (u32, bool) {
    let members = store.allegiance_members().await.unwrap();
    let oath = members.iter().find(|it| it.id == vassal).unwrap().oath;
    let oath = oath.unwrap();
    (oath.passed_up, oath.passes_up)
}

#[tokio::test]
async fn experience_waits_until_its_patron_collects_it() {
    for store in stores() {
        let [a, b, c] = add(&*store, 3).await[..] else {
            unreachable!()
        };
        let step = |vassal, patron, waits| PassedUp {
            vassal,
            patron,
            generated: 2 * waits,
            waits,
        };
        let waiting = async |id| {
            let waits = store.waiting_experience(id).await.unwrap();
            let members = store.allegiance_members().await.unwrap();
            let member = members.iter().find(|it| it.id == id).unwrap();
            assert_eq!(member.waiting, waits);
            waits
        };
        assert!(swear(&*store, a, b).await);
        assert!(swear(&*store, b, c).await);
        assert_eq!(waiting(b).await, 0);
        store
            .pass_up(&[step(a, b, 100), step(b, c, 0)])
            .await
            .unwrap();
        store.pass_up(&[step(a, b, 11)]).await.unwrap();
        assert_eq!([waiting(b).await, waiting(c).await], [111, 0]);
        assert_eq!(passed_up(&*store, a).await, (222, true));

        let old = CharacterStats::new();
        store.save_stats(b, &old).await.unwrap();
        let mut new = old.clone();
        new.receive_experience(111);
        let stats = async || store.get_stats(b).await.unwrap().unwrap();
        // Neither if there's another amount by now, nor with other stats.
        let collected = store.collect_experience(b, &old, &new, 100).await;
        assert!(!collected.unwrap());
        let collected = store.collect_experience(b, &new, &new, 111).await;
        assert!(!collected.unwrap());
        assert_eq!((stats().await, waiting(b).await), (old.clone(), 111));
        let collect = async || store.collect_experience(b, &old, &new, 111).await;
        assert!(collect().await.unwrap());
        assert_eq!((stats().await, waiting(b).await), (new.clone(), 0));
        assert!(!collect().await.unwrap());

        // As much as clients can show
        let much = u64::from(u32::MAX) + 5;
        store.pass_up(&[step(a, b, much)]).await.unwrap();
        store.pass_up(&[step(a, b, 5)]).await.unwrap();
        assert_eq!(waiting(b).await, u32::MAX);
    }
}

/// In the captures, it started again for another patron, and went on for the same one.
#[tokio::test]
async fn what_vassals_pass_up_adds_up() {
    for store in stores() {
        let [a, b, c] = add(&*store, 3).await[..] else {
            unreachable!()
        };
        let step = |vassal, patron, generated| PassedUp {
            vassal,
            patron,
            generated,
            waits: 0,
        };
        assert!(swear(&*store, a, b).await);
        assert!(swear(&*store, b, c).await);
        assert_eq!(passed_up(&*store, a).await, (0, false));
        let steps = [step(a, b, 100), step(b, c, 7)];
        store.pass_up(&steps).await.unwrap();
        store.pass_up(&steps[..1]).await.unwrap();
        assert_eq!(passed_up(&*store, a).await, (200, true));
        assert_eq!(passed_up(&*store, b).await, (7, true));

        // Only for the patron that they have.
        store.pass_up(&[step(a, c, 100)]).await.unwrap();
        assert_eq!(passed_up(&*store, a).await, (200, true));

        let again = async |patron| store.swear(a, oath_to(patron)).await.unwrap();
        assert_eq!(again(b).await, None, "sworn already");
        store.break_oath(a, b).await.unwrap();
        assert_eq!(again(b).await, Some(200));
        assert_eq!(passed_up(&*store, a).await, (200, false));
        store.break_oath(a, b).await.unwrap();
        assert_eq!(again(c).await, Some(0));
        assert_eq!(passed_up(&*store, a).await, (0, false));

        // It fits in what clients get.
        store
            .pass_up(&[step(a, c, u64::from(u32::MAX) + 5)])
            .await
            .unwrap();
        store.pass_up(&[step(a, c, 5)]).await.unwrap();
        assert_eq!(passed_up(&*store, a).await, (u32::MAX, true));
    }
}

#[tokio::test]
async fn only_an_oath_that_exists_can_be_broken() {
    for store in stores() {
        let ids = add(&*store, 3).await;
        assert!(swear(&*store, ids[0], ids[1]).await);
        assert!(!swear(&*store, ids[0], ids[2]).await, "sworn already");
        assert!(!store.break_oath(ids[0], ids[2]).await.unwrap());
        assert!(!store.break_oath(ids[1], ids[0]).await.unwrap());
        assert_eq!(oaths(&*store).await, [(ids[0], ids[1])]);
        assert!(store.break_oath(ids[0], ids[1]).await.unwrap());
        assert!(!store.break_oath(ids[0], ids[1]).await.unwrap());
        assert_eq!(oaths(&*store).await, []);
        assert!(swear(&*store, ids[0], ids[2]).await);
    }
}

#[tokio::test]
async fn there_are_no_loops() {
    for store in stores() {
        let ids = add(&*store, 4).await;
        assert!(!swear(&*store, ids[0], ids[0]).await);
        for pair in ids.windows(2) {
            assert!(swear(&*store, pair[0], pair[1]).await);
        }
        for id in &ids {
            assert!(!swear(&*store, ids[3], *id).await);
        }
        assert_eq!(oaths(&*store).await.len(), 3);
    }
}

#[tokio::test]
async fn oaths_need_two_characters_of_different_accounts() {
    for store in stores() {
        let ids = add(&*store, 3).await;
        let alt = add_to(&*store, "account 0", "Alt").await;
        assert!(!swear(&*store, ids[0], alt).await);
        assert!(!swear(&*store, ids[0], 99).await);
        assert!(!swear(&*store, 99, ids[0]).await);
        let deleted = store.delete_character("account 1", ids[1], 100.0).await;
        assert!(deleted.unwrap());
        assert!(!swear(&*store, ids[0], ids[1]).await);
        assert!(!swear(&*store, ids[1], ids[0]).await);
        assert_eq!(oaths(&*store).await, []);
        assert!(swear(&*store, ids[0], ids[2]).await);
    }
}

#[tokio::test]
async fn a_patron_has_eleven_vassals_at_most() {
    for store in stores() {
        let ids = add(&*store, 13).await;
        for (index, id) in ids[1..].iter().enumerate() {
            assert_eq!(swear(&*store, *id, ids[0]).await, index < 11);
        }
        assert!(store.break_oath(ids[3], ids[0]).await.unwrap());
        assert!(swear(&*store, ids[12], ids[0]).await);
    }
}

#[tokio::test]
async fn allegiances_have_a_hundred_levels_at_most() {
    for store in stores() {
        let ids = add(&*store, 102).await;
        // Two chains of 50, and some more members
        for chain in [&ids[..50], &ids[50..100]] {
            for pair in chain.windows(2) {
                assert!(swear(&*store, pair[0], pair[1]).await);
            }
        }
        assert!(swear(&*store, ids[100], ids[0]).await);
        assert!(!swear(&*store, ids[49], ids[50]).await, "that's 101");
        assert!(swear(&*store, ids[49], ids[51]).await);
        assert!(!swear(&*store, ids[101], ids[100]).await);
        assert!(!swear(&*store, ids[99], ids[101]).await);
        assert!(swear(&*store, ids[101], ids[0]).await);
    }
}

#[tokio::test]
async fn removed_characters_leave_no_oaths_behind() {
    for store in stores() {
        let ids = add(&*store, 5).await;
        for pair in ids.windows(2) {
            assert!(swear(&*store, pair[0], pair[1]).await);
        }
        let account = "account 2";
        store
            .delete_character(account, ids[2], 100.0)
            .await
            .unwrap();
        assert_eq!(oaths(&*store).await.len(), 4, "it can come back");
        assert!(store.remove_deleted(99.0).await.unwrap().is_empty());
        assert_eq!(store.remove_deleted(100.0).await.unwrap(), [ids[2]]);
        let left = [(ids[0], ids[1]), (ids[3], ids[4])];
        assert_eq!(oaths(&*store).await, left);
        assert_eq!(store.allegiance_members().await.unwrap().len(), 4);
    }
}

/// A charter that a server stored. Only the allegiance's name can be seen here.
fn charter(name: &str) -> Charter {
    let json = serde_json::json!({ "name": name, "officers": { "3": 2 } });
    serde_json::from_value(json).unwrap()
}

async fn charters(store: &dyn Store) -> Vec<(u32, Charter)> {
    let mut charters = store.allegiance_charters().await.unwrap();
    charters.sort_by_key(|(monarch, _)| *monarch);
    charters
}

#[tokio::test]
async fn charters_change_with_oaths_or_not_at_all() {
    for store in stores() {
        let ids = add(&*store, 4).await;
        for vassal in [ids[1], ids[2]] {
            assert!(swear(&*store, vassal, ids[0]).await);
        }
        assert_eq!(charters(&*store).await, []);
        let [first, second] = ["First", "Second"].map(charter);
        let change = async |monarch, charter: &Charter, ended: &[(u32, u32)]| {
            let changed = store.change_allegiance(monarch, charter, ended).await;
            changed.unwrap()
        };
        assert!(change(ids[0], &first, &[]).await);
        assert_eq!(charters(&*store).await, [(ids[0], first.clone())]);
        // One of these isn't an oath.
        let ended = [(ids[1], ids[0]), (ids[3], ids[0])];
        assert!(!change(ids[0], &second, &ended).await);
        assert_eq!(charters(&*store).await, [(ids[0], first.clone())]);
        assert_eq!(oaths(&*store).await.len(), 2);
        // Another allegiance has the name.
        assert!(!change(ids[3], &charter("FIRST"), &[(ids[1], ids[0])]).await);
        assert_eq!(oaths(&*store).await.len(), 2);
        // Any number can have none.
        assert!(change(ids[3], &charter(""), &[]).await);
        assert!(change(ids[2], &Charter::default(), &[]).await);

        let ended = [(ids[1], ids[0]), (ids[2], ids[0])];
        assert!(change(ids[0], &second, &ended).await);
        assert_eq!(oaths(&*store).await, []);
        assert_eq!(charters(&*store).await[0], (ids[0], second));
        assert!(change(ids[3], &first, &[]).await, "it's free");
    }
}

#[tokio::test]
async fn removed_characters_leave_no_charter_behind() {
    for store in stores() {
        let ids = add(&*store, 2).await;
        for (id, name) in ids.iter().zip(["First", "Second"]) {
            let changed = store.change_allegiance(*id, &charter(name), &[]).await;
            assert!(changed.unwrap());
        }
        let deleted = store.delete_character("account 0", ids[0], 5.0).await;
        assert!(deleted.unwrap());
        store.remove_deleted(5.0).await.unwrap();
        assert_eq!(charters(&*store).await, [(ids[1], charter("Second"))]);
    }
}

#[tokio::test]
async fn removed_characters_are_not_approved_anymore() {
    let approving = |id: Option<u32>| -> Charter {
        let approved = id.map(|id| serde_json::json!({ "id": id, "name": "Char" }));
        let json = serde_json::json!({ "locked": true, "approved": approved });
        serde_json::from_value(json).unwrap()
    };
    for store in stores() {
        let ids = add(&*store, 4).await;
        for (monarch, approved) in [(ids[0], ids[2]), (ids[1], ids[3])] {
            let charter = approving(Some(approved));
            let changed = store.change_allegiance(monarch, &charter, &[]).await;
            assert!(changed.unwrap());
        }
        let deleted = store.delete_character("account 2", ids[2], 5.0).await;
        assert!(deleted.unwrap());
        store.remove_deleted(5.0).await.unwrap();
        let expected = [(ids[0], approving(None)), (ids[1], approving(Some(ids[3])))];
        assert_eq!(charters(&*store).await, expected);
    }
}

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn databases_that_exist_already_get_oaths() {
    let name = format!("gromnie-allegiance-{}", std::process::id());
    let dir = TempDir(std::env::temp_dir().join(name));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let shard = || rusqlite::Connection::open(dir.0.join("shard.db")).unwrap();
    let old = "
        CREATE TABLE characters (id INTEGER PRIMARY KEY, account TEXT NOT NULL, name TEXT NOT NULL, created_at REAL NOT NULL, setup_id INTEGER NOT NULL DEFAULT 33554433, heritage_group INTEGER NOT NULL DEFAULT 1, gender INTEGER NOT NULL DEFAULT 1);
        CREATE TABLE character_stats (character_id INTEGER PRIMARY KEY, stats TEXT NOT NULL);
        INSERT INTO characters (id, account, name, created_at) VALUES (0x50000007, 'alice', 'Ari', 1.0), (0x50000008, 'bob', 'Bo', 1.0);
        INSERT INTO character_stats (character_id, stats) VALUES (0x50000008, 'not JSON');";
    shard().execute_batch(old).unwrap();
    let [ari, bo, cy] = [0x5000_0007, 0x5000_0008, 0x5000_0009];
    let open = || SqliteStore::open_file(&dir.0).unwrap();
    assert!(swear(&open(), ari, bo).await);
    // One character that can't be loaded doesn't keep the others from it.
    assert_eq!(oaths(&open()).await, [(ari, bo)]);
    assert!(!swear(&open(), bo, ari).await);

    // Neither do stats from before players had options about allegiances.
    let mut stats = serde_json::to_value(CharacterStats::new()).unwrap();
    assert!(
        stats
            .as_object_mut()
            .unwrap()
            .remove("allegiance")
            .is_some()
    );
    let sql = "INSERT INTO character_stats (character_id, stats) VALUES (0x50000007, ?1)";
    shard().execute(sql, [stats.to_string()]).unwrap();
    let stats = open().get_stats(ari).await.unwrap();
    assert_eq!(stats, Some(CharacterStats::new()));

    // A loop that something else made isn't followed forever.
    let sql = "INSERT INTO allegiance_oaths VALUES (0x50000008, 0x50000007, 0); INSERT INTO characters (id, account, name, created_at) VALUES (0x50000009, 'cy', 'Cy', 1.0);";
    shard().execute_batch(sql).unwrap();
    assert!(!swear(&open(), cy, bo).await);

    // A charter that can't be read doesn't keep the others from it, but it keeps
    // everyone out.
    let sql = "INSERT INTO allegiance_charters VALUES (0x50000007, NULL, 'not JSON'), (0x50000008, NULL, '{}')";
    shard().execute(sql, []).unwrap();
    let expected = [(ari, Charter::unreadable()), (bo, Charter::default())];
    assert_eq!(charters(&open()).await, expected);
    // Nor from removing characters.
    assert!(open().delete_character("cy", cy, 1.0).await.unwrap());
    assert_eq!(open().remove_deleted(1.0).await.unwrap(), [cy]);
}
