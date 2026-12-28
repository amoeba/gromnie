//! Integration tests for deleting characters and restoring them.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::store::MAX_CHARACTERS;

const CREATE: u32 = 0xF656;
/// Both ways.
const DELETE: u32 = 0xF655;
const RESTORE: u32 = 0xF7D9;
/// The answer to `CREATE` and `RESTORE`.
const VERIFICATION: u32 = 0xF643;

/// How long a deleted character can be restored.
const GRACE: u64 = 3600;

// Codes in `VERIFICATION`.
const OK: u32 = 1;
const NAME_IN_USE: u32 = 3;
const REFUSED: u32 = 5;

// Reasons in Character_CharacterError.
const COULD_NOT_DELETE: u32 = 0x6;
const STILL_IN_WORLD: u32 = 0xD;
const NOT_OWNED: u32 = 0xF;
const TRY_AGAIN: u32 = 0x14;

fn delete(account: &str, slot: u32) -> Vec<u8> {
    let payload = [&string_bytes(account)[..], &slot.to_le_bytes()].concat();
    message(DELETE, &payload)
}

fn restore(id: u32) -> Vec<u8> {
    message(RESTORE, &id.to_le_bytes())
}

fn create(account: &str, name: &str) -> Vec<u8> {
    let mut payload = string_bytes(account);
    payload.extend([1u32, 1, 1].map(u32::to_le_bytes).concat()); // An Aluvian man
    payload.extend([0; 14 * 4 + 6 * 8 + 4]); // Looks and template
    payload.extend([10u32; 6].map(u32::to_le_bytes).concat()); // Attributes
    payload.extend([0; 2 * 4]); // Slot and class
    payload.extend(55u32.to_le_bytes());
    payload.extend([0; 55 * 4]); // Skills
    payload.extend(string_bytes(name));
    payload.extend([0; 4 * 4]); // Town, admin, envoy, checksum
    message(CREATE, &payload)
}

impl Player {
    async fn delete(&mut self, slot: u32) -> Vec<Received> {
        let account = self.account.clone();
        self.send(delete(&account, slot)).await
    }

    /// Ask for a character. Returns the code that answers it.
    async fn create(&mut self, name: &str) -> u32 {
        let account = self.account.clone();
        verification(&self.send(create(&account, name)).await).0
    }
}

/// The code that answers creating or restoring a character, and the rest.
fn verification(received: &[Received]) -> (u32, &[u8]) {
    let (code, rest) = only(received, VERIFICATION).split_at(4);
    (u32::from_le_bytes(code.try_into().unwrap()), rest)
}

/// Each character's name, and the seconds until it's gone if it's deleted.
fn list(received: &[Received]) -> Vec<(String, u32)> {
    let list = roster(received).characters.list.into_iter();
    list.map(|c| (c.name, c.seconds_greyed_out)).collect()
}

fn listed(name: &str, seconds: u32) -> (String, u32) {
    (name.to_string(), seconds)
}

async fn name_of(server: &Server, id: u32) -> Option<String> {
    use gromnie_server_core::store::CharacterKey::Id;
    let found = server.store.find_character(Id(id)).await.unwrap();
    found.map(|character| character.name)
}

#[tokio::test]
async fn a_deleted_character_can_be_restored() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    server.add("one", "Bo").await;
    let mut player = server.enter("one", ari).await;
    player.log_off().await;

    let received = player.delete(0).await;
    assert_eq!(opcodes(&received), [DELETE, CHARACTER_LIST]);
    assert_eq!(received[0].1, [], "the confirmation has no payload");
    let deleted = [listed("Ari", GRACE as u32), listed("Bo", 0)];
    assert_eq!(list(&received), deleted);
    assert_eq!(error(&player.delete(0).await), COULD_NOT_DELETE, "twice");
    assert_eq!(error(&player.enter(ari).await), NOT_OWNED);

    // It counts down.
    server.wait(GRACE - 1);
    let mut player = server.log_in("one").await;
    assert_eq!(error(&player.enter(ari).await), NOT_OWNED);
    let received = player.send(restore(ari)).await;
    let mut expected = ari.to_le_bytes().to_vec();
    expected.extend([&string_bytes("Ari")[..], &[0; 4]].concat());
    assert_eq!(verification(&received), (OK, &expected[..]));
    assert_eq!(opcodes(&received), [VERIFICATION]);
    assert_eq!(error(&player.send(restore(ari)).await), NOT_OWNED, "twice");

    // It's as it was, and stays.
    server.wait(GRACE * 2);
    let stats = server.store.get_stats(ari).await.unwrap().unwrap();
    assert_eq!(stats.total_experience, 1000);
    assert!(entered(&player.enter(ari).await));
    assert_eq!(list(&player.log_off().await)[0], listed("Ari", 0));
}

#[tokio::test]
async fn a_deleted_character_is_gone_after_the_grace_period() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let mut player = server.enter("one", ari).await;
    player.log_off().await;
    player.delete(0).await;
    server.wait(GRACE);

    // Even before anything removes it
    assert_eq!(error(&player.send(restore(ari)).await), NOT_OWNED);
    assert_eq!(error(&player.enter(ari).await), NOT_OWNED);

    let mut other = server.log_in("two").await;
    assert_eq!(name_of(&server, ari).await, None);
    assert_eq!(server.store.get_stats(ari).await.unwrap(), None);
    assert_eq!(server.store.list_characters("one").await.unwrap(), []);

    // Someone else's new character has nothing to do with it.
    assert_eq!(other.create("Ari").await, OK);
    let new = server.store.list_characters("two").await.unwrap()[0].id;
    assert_ne!(new, ari, "others may have squelched the old ID");
    assert_eq!(error(&player.send(restore(ari)).await), NOT_OWNED);
    assert_eq!(error(&player.send(restore(new)).await), NOT_OWNED);
}

/// Nobody can refer to it anymore, even if nothing has removed it so far.
#[tokio::test]
async fn a_character_that_is_gone_cannot_be_squelched() {
    const SQUELCH_CHARACTER: u32 = 0x58;
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut owner = server.log_in("one").await;
    let mut other = server.enter("two", bo).await;
    owner.delete(0).await;
    server.wait(GRACE);
    let squelch = [1u32, ari, 0, 1].map(u32::to_le_bytes).concat(); // No name, and all kinds
    let received = other.send(game_action(SQUELCH_CHARACTER, &squelch)).await;
    let list_of_squelches = received.iter().any(|(opcode, _)| *opcode == GAME_EVENT);
    assert!(!received.is_empty() && !list_of_squelches, "{received:?}");
}

#[tokio::test]
async fn other_accounts_characters_are_safe() {
    let server = Server::new();
    let theirs = server.add("victim", "Theirs").await;
    let deleted = server.add("victim", "Deleted").await;
    let mine = server.add("thief", "Mine").await;
    let mut victim = server.log_in("victim").await;
    victim.delete(1).await;
    let before = server.store.list_characters("victim").await.unwrap();

    let mut thief = server.log_in("thief").await;
    for account in ["victim", "", "THIEF"] {
        let received = thief.send(delete(account, 0)).await;
        assert_eq!(error(&received), COULD_NOT_DELETE, "{account:?}");
    }
    for slot in [1, theirs, deleted, i32::MAX as u32, 1 << 31, u32::MAX] {
        assert_eq!(error(&thief.delete(slot).await), COULD_NOT_DELETE);
    }
    // These look the same, whether they exist or not.
    for id in [theirs, deleted, 0, 99, u32::MAX] {
        assert_eq!(error(&thief.send(restore(id)).await), NOT_OWNED);
    }
    let characters = server.store.list_characters("victim").await.unwrap();
    assert_eq!(characters, before);
    assert!(entered(&thief.enter(mine).await));
}

#[tokio::test]
async fn a_slot_is_a_place_in_the_list_that_the_client_has() {
    let server = Server::new();
    for name in ["Ari", "Bo", "Cy"] {
        server.add("one", name).await;
    }
    let mut old = server.log_in("one").await;
    server.log_in("one").await.delete(0).await;
    server.wait(GRACE);
    server.log_in("one").await; // Ari is gone, and the others move up.

    assert_eq!(error(&old.delete(0).await), COULD_NOT_DELETE);
    let received = old.delete(1).await;
    let left = [listed("Bo", GRACE as u32), listed("Cy", 0)];
    assert_eq!(list(&received), left);
    // From now on, that's the list.
    assert_eq!(list(&old.delete(1).await)[1].0, "Cy");
}

#[tokio::test]
async fn a_character_in_the_world_cannot_be_deleted() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    server.add("one", "Bo").await;
    let mut other = server.log_in("one").await;
    let mut player = server.enter("one", ari).await;

    // By another connection, or by its own
    assert_eq!(error(&other.delete(0).await), COULD_NOT_DELETE);
    for slot in [0, 1] {
        assert_eq!(player.delete(slot).await, []);
    }
    let characters = server.store.list_characters("one").await.unwrap();
    assert!(characters.iter().all(|c| c.delete_at.is_none()));
    assert_eq!(opcodes(&player.send(talk("Hi")).await), [HEAR_SPEECH]);

    player.log_off().await;
    assert_eq!(list(&other.delete(0).await)[0].1, GRACE as u32);
}

#[tokio::test]
async fn deleting_and_entering_at_the_same_time_does_only_one_of_them() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let ari = server.add("one", "Ari").await;
    let bo = server.add("two", "Bo").await;
    let mut first = server.log_in("one").await;
    let mut second = server.log_in("one").await;
    let mut other = server.log_in("two").await;

    {
        let enter = store.start(first.enter(ari));
        assert_eq!(error(&second.delete(0).await), COULD_NOT_DELETE);
        // Nobody else has to wait.
        assert!(entered(&other.enter(bo).await));
        assert!(entered(&enter.await));
    }
    first.log_off().await;
    {
        let delete = store.start(first.delete(0));
        assert_eq!(error(&second.enter(ari).await), STILL_IN_WORLD);
        assert_eq!(opcodes(&delete.await)[0], DELETE);
    }
    assert_eq!(error(&second.enter(ari).await), NOT_OWNED);
}

/// Deleted characters count until they're gone, so restoring them can't lead
/// to too many.
#[tokio::test]
async fn an_account_can_only_have_so_many_characters() {
    let names: Vec<String> = ('A'..='Z').map(|c| format!("Char{c}")).collect();
    let server = Server::new();
    let mut player = server.log_in("one").await;
    for name in &names[..MAX_CHARACTERS] {
        assert_eq!(player.create(name).await, OK);
    }
    assert_eq!(player.create("Extra").await, REFUSED);
    let received = player.delete(3).await;
    let allowed = roster(&received).num_allowed_characters;
    assert_eq!(allowed as usize, MAX_CHARACTERS);
    assert_eq!(player.create("Extra").await, REFUSED);
    let mut other = server.log_in("two").await;
    assert_eq!(other.create("Other").await, OK, "that's per account");

    server.wait(GRACE);
    assert_eq!(player.create("Extra").await, OK);
    assert_eq!(player.create("More").await, REFUSED);
}

#[tokio::test]
async fn the_name_of_a_deleted_character_is_free_once_it_is_gone() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    let mut player = server.log_in("one").await;
    let mut rival = server.log_in("two").await;
    player.delete(0).await;
    assert_eq!(rival.create("ARI").await, NAME_IN_USE);
    assert_eq!(player.create("Ari").await, NAME_IN_USE);
    assert_eq!(verification(&player.send(restore(ari)).await).0, OK);

    player.delete(0).await;
    server.wait(GRACE);
    assert_eq!(rival.create("Ari").await, OK);
    assert_eq!(error(&player.send(restore(ari)).await), NOT_OWNED);
}

/// Each time writes to the store.
#[tokio::test]
async fn an_account_cannot_keep_deleting_and_restoring() {
    let server = Server::new();
    let ari = server.add("one", "Ari").await;
    server.add("two", "Bo").await;
    let mut deletions = 0;
    for _ in 0..100 {
        let mut player = server.log_in("one").await;
        if opcodes(&player.delete(0).await)[0] == DELETE {
            deletions += 1;
        }
        player.send(restore(ari)).await;
    }
    assert!((3..=10).contains(&deletions), "{deletions} deletions");
    let mut player = server.log_in("one").await;
    assert_eq!(error(&player.delete(0).await), COULD_NOT_DELETE);
    assert_eq!(error(&player.send(restore(ari)).await), TRY_AGAIN);

    // That's only for this account, and it passes.
    let mut other = server.log_in("two").await;
    assert_eq!(opcodes(&other.delete(0).await)[0], DELETE);
    server.wait(60);
    player.send(restore(ari)).await;
    assert_eq!(opcodes(&player.delete(0).await)[0], DELETE);
}

/// Someone who wants to get rid of everything isn't stopped.
#[tokio::test]
async fn a_player_can_delete_all_characters_at_once() {
    let server = Server::new();
    for i in 0..MAX_CHARACTERS as u8 {
        let name = format!("Char{}", char::from(b'a' + i));
        server.add("one", &name).await;
    }
    let mut player = server.log_in("one").await;
    for slot in 0..MAX_CHARACTERS as u32 {
        assert_eq!(opcodes(&player.delete(slot).await)[0], DELETE);
    }
}

#[tokio::test]
async fn malformed_and_early_requests_do_nothing() {
    let server = Server::new();
    server.add("one", "Ari").await;
    let before = server.store.list_characters("one").await.unwrap();
    let mut player = server.log_in("one").await;
    for payload in [
        &[][..],
        &[3],
        b"\x03\0one",
        b"\xff\x7fone\0\0\0\0",
        &[0xFF; 9],
    ] {
        for opcode in [DELETE, RESTORE] {
            let received = player.send(message(opcode, payload)).await;
            assert!(!opcodes(&received).contains(&DELETE), "{payload:x?}");
            assert!(!opcodes(&received).contains(&VERIFICATION));
        }
    }

    // Before logging in, and before the server has sent a list
    let mut new = server.connect("one");
    assert_eq!(new.delete(0).await, []);
    new.send(login_request("one")).await;
    assert_eq!(new.delete(0).await, []);
    new.send(packet(0x0008_0000, &1u64.to_le_bytes())).await;
    // The server dropped the two before, and now waits for them to be sent again.
    server.wait(1);
    new.delete(0).await;
    server.wait(120);
    new.woken().await;
    new.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert_eq!(error(&new.delete(0).await), COULD_NOT_DELETE);
    assert_eq!(server.store.list_characters("one").await.unwrap(), before);
}

#[tokio::test]
async fn nothing_changes_if_the_store_fails() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let ari = server.add("one", "Ari").await;
    let mut player = server.log_in("one").await;

    store.failing.store(true, Ordering::Relaxed);
    assert_eq!(error(&player.delete(0).await), COULD_NOT_DELETE);
    store.failing.store(false, Ordering::Relaxed);
    assert!(entered(&player.enter(ari).await));
    player.log_off().await;

    player.delete(0).await;
    store.failing.store(true, Ordering::Relaxed);
    assert_eq!(error(&player.send(restore(ari)).await), TRY_AGAIN);
    store.failing.store(false, Ordering::Relaxed);
    assert_eq!(error(&player.enter(ari).await), NOT_OWNED);
    assert_eq!(verification(&player.send(restore(ari)).await).0, OK);
}
