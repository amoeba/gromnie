//! Integration tests for items that the world has for quests: they lie in the same
//! place, come back after someone took one, and make each character wait before
//! they get another. The messages are those that retail servers sent, in the same
//! order.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{GameEvent, PropertyInt, PropertyString, Sound, WeaponType, WeenieError};
use asheron_rs::gameevents::WritingBookPageDataResponse;
use common::examining::*;
use common::items::*;
use common::trading::{offer, open};
use common::*;
use gromnie_server_core::items::placements::{PlacementRecord, temporary};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::world::World;

const AXE: u32 = 5027;
const LETTER: u32 = 30492;
/// How long a character has to wait, in seconds.
const WAIT: u64 = 20 * 60 * 60;
/// How long it takes until another one lies there.
const RETURNS: u64 = 25;

/// An axe one step away from the spawn point, and nothing else.
fn axe() -> PlacementRecord {
    let [axe, _] = temporary();
    let [x, y, z] = SPAWN;
    PlacementRecord {
        cell: SPAWN_CELL,
        x: x + 1.0,
        y,
        z,
        ..axe
    }
}

fn place() -> [f32; 3] {
    [axe().x, axe().y, axe().z]
}

async fn with(placements: Vec<PlacementRecord>) -> Test {
    Test::with_store(MemoryStore::new().with_placements(placements)).await
}

impl Test {
    async fn upkeep(&self) {
        let now = self.server.now();
        let store = &*self.server.store;
        self.server.world.clear_ground(store, now).await.unwrap();
    }

    async fn wait_and_look(&self, seconds: u64, player: &mut Player) -> Vec<Told> {
        self.server.wait(seconds);
        self.upkeep().await;
        about_items(player)
    }

    /// The IDs of what's on the ground.
    async fn on_ground(&self) -> Vec<u32> {
        let rows = self.store.inner.ground_items().await.unwrap();
        rows.iter().map(|row| row.id).collect()
    }
}

/// What a player is told without asking, about items.
fn about_items(player: &mut Player) -> Vec<Told> {
    let about_item = |(opcode, payload): &Received| {
        (CREATE_OBJECT..=0xF74A).contains(opcode) && payload[3] & 0x80 != 0
    };
    let received = player.pushed().into_iter().filter(about_item);
    told(&received.collect::<Vec<_>>())
}

/// Have the axe appear. Returns its ID.
async fn appears(test: &Test, player: &mut Player, seconds: u64) -> u32 {
    match test.wait_and_look(seconds, player).await[..] {
        [Told::Appears(id, 1, at)] if at == place() => id,
        ref other => panic!("{other:?}"),
    }
}

fn taken(item: u32, by: u32) -> Vec<Told> {
    vec![
        Told::Burden(940),
        Told::Hears(by, Sound::PickUpItem),
        Told::Contains(item, by, 0),
        Told::Taken(item),
        Told::ContainerIs(item, by),
    ]
}

fn too_early(item: u32, wait: &str) -> Vec<Told> {
    let reason = WeenieError::YouHaveSolvedThisQuestTooRecently;
    vec![
        Told::Mistake(reason.clone()),
        Told::Text(format!("You may complete this quest again in {wait}.")),
        Told::Refused(item, reason),
    ]
}

#[tokio::test]
async fn a_character_gets_one_and_has_to_wait_for_the_next() {
    let test = with(vec![axe()]).await;
    let mut alice = test.play().await;
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    let first = appears(&test, &mut alice, 0).await;
    about_items(&mut bob);

    assert_eq!(
        tell(&mut alice, put(first, test.ari, 0)).await,
        taken(first, test.ari)
    );
    assert_eq!(about_items(&mut bob), [Told::Vanishes(first)]);

    // Another one comes back, for everyone.
    assert_eq!(test.wait_and_look(RETURNS - 1, &mut alice).await, []);
    let second = appears(&test, &mut alice, 1).await;
    assert_ne!(second, first);
    let refused = tell(&mut alice, put(second, test.ari, 0)).await;
    assert_eq!(refused, too_early(second, "19h 59m 35s"));
    assert_eq!(test.on_ground().await, [second]);
    let slots = asheron_rs::enums::EquipMask::MELEE_WEAPON;
    let refused = tell(&mut alice, wear(second, slots)).await;
    assert_eq!(refused, too_early(second, "19h 59m 35s"));

    // Bo doesn't have to wait for what Ari did.
    about_items(&mut bob);
    assert_eq!(tell(&mut bob, put(second, bo, 0)).await, taken(second, bo));
    let third = {
        about_items(&mut alice);
        appears(&test, &mut alice, RETURNS).await
    };
    // The wait is from when she got it.
    test.server.wait(WAIT - 2 * RETURNS - 1);
    let refused = tell(&mut alice, put(third, test.ari, 0)).await;
    assert_eq!(refused, too_early(third, "1s"));
    test.server.wait(1);
    let told = tell(&mut alice, put(third, test.ari, 0)).await;
    assert_eq!(told[0], Told::Burden(2 * 940));
    assert_eq!(test.has().await.len(), 2);
}

/// Other items disappear after a while.
#[tokio::test]
async fn it_stays_until_someone_takes_it() {
    let mut test = with(vec![axe()]).await;
    let mut alice = test.play().await;
    let axe = appears(&test, &mut alice, 0).await;
    assert_eq!(test.wait_and_look(100_000, &mut alice).await, []);

    // The next server finds the same one, and doesn't add another.
    test.server.world = Arc::new(World::new());
    let mut alice = test.play().await;
    test.upkeep().await;
    assert_eq!(test.on_ground().await, [axe]);

    // The character's wait outlasts it too.
    tell(&mut alice, put(axe, test.ari, 0)).await;
    test.server.world = Arc::new(World::new());
    let mut alice = test.play().await;
    test.upkeep().await;
    about_items(&mut alice);
    let next = test.on_ground().await[0];
    let refused = tell(&mut alice, put(next, test.ari, 0)).await;
    assert_eq!(refused, too_early(next, "20h 0s"));
}

#[tokio::test]
async fn nothing_counts_if_it_cannot_be_stored() {
    let test = with(vec![axe()]).await;
    let mut alice = test.play().await;
    let axe = appears(&test, &mut alice, 0).await;

    test.store.failing_moves.store(true, Ordering::Relaxed);
    let refused = tell(&mut alice, put(axe, test.ari, 0)).await;
    assert_eq!(refused, [Told::Refused(axe, WeenieError::ActionCancelled)]);
    test.store.failing_moves.store(false, Ordering::Relaxed);
    let told = tell(&mut alice, put(axe, test.ari, 0)).await;
    assert_eq!(told, taken(axe, test.ari));

    // While the store fails, nothing comes back. It's tried again later.
    test.server.wait(RETURNS);
    test.store.failing_moves.store(true, Ordering::Relaxed);
    let now = test.server.now();
    let store = &*test.server.store;
    assert!(test.server.world.clear_ground(store, now).await.is_err());
    test.store.failing_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.wait_and_look(1, &mut alice).await, []);
    appears(&test, &mut alice, 10).await;
    assert_eq!(test.on_ground().await.len(), 1);
}

/// If the server never hears whether an item was taken, it finds out.
#[tokio::test]
async fn there_is_never_a_second_one() {
    let test = with(vec![axe()]).await;
    let mut alice = test.play().await;
    let first = appears(&test, &mut alice, 0).await;
    test.store.lost_moves.store(true, Ordering::Relaxed);
    let refused = tell(&mut alice, put(first, test.ari, 0)).await;
    assert_eq!(
        refused,
        [Told::Refused(first, WeenieError::ActionCancelled)]
    );
    test.store.lost_moves.store(false, Ordering::Relaxed);
    assert_eq!(test.has().await.len(), 1, "she has it");
    assert_eq!(test.on_ground().await, [0; 0]);

    // The server looks again, and then knows that it's gone.
    test.upkeep().await;
    assert_eq!(about_items(&mut alice), [Told::Vanishes(first)]);
    test.server.wait(RETURNS);
    test.upkeep().await;
    test.upkeep().await;
    let on_ground = test.on_ground().await;
    assert_eq!(on_ground.len(), 1);
    about_items(&mut alice);
    let refused = tell(&mut alice, put(on_ground[0], test.ari, 0)).await;
    assert_eq!(refused.last(), too_early(on_ground[0], "").last());
}

/// Both are attuned: retail kept them with whoever took them.
#[tokio::test]
async fn players_cannot_part_with_what_is_bound_to_them() {
    let test = with(Vec::new()).await;
    let bo = test.server.add("bob", "Bo").await;
    let axe = test.give(AXE, 1).await;
    let letter = test.give(LETTER, 1).await;
    let mut alice = test.play().await;
    let mut bob = test.server.enter("bob", bo).await;
    alice.pushed();

    for item in [axe, letter] {
        let refused = [Told::Refused(item, WeenieError::AttunedItem)];
        assert_eq!(tell(&mut alice, drop_item(item)).await, refused);
        assert_eq!(tell(&mut alice, give(bo, item, 1)).await, refused);
    }
    alice.send(open(bo)).await;
    alice.pushed();
    let told = tell(&mut alice, offer(axe)).await;
    let reason = WeenieError::AttunedItem as u32;
    assert_eq!(
        told,
        [
            Told::Status("You cannot trade that!".into()),
            Told::CannotOffer(axe, reason),
        ]
    );
    assert_eq!(test.has().await.len(), 2);
    assert_eq!(about_items(&mut bob), []);
}

#[tokio::test]
async fn the_letter_can_be_read_and_both_are_described() {
    let test = with(Vec::new()).await;
    let axe = test.give(AXE, 1).await;
    let letter = test.give(LETTER, 1).await;
    let mut alice = test.play().await;

    let bound = [
        (PropertyInt::Bonded, 1),
        (PropertyInt::Attuned, 1),
        (VALUE, 0),
    ];
    let text = "A rough-hewn forestry axe.";
    let expected = Seen::new(
        &[&bound[..], &[(BURDEN, 940)]].concat(),
        &[(PropertyString::LongDesc, text)],
    );
    let expected = expected.weapon(WeaponType::Axe, 4);
    assert_eq!(examine(&mut alice, axe).await, expected);
    let pages = [
        (PropertyInt::AppraisalPages, 1),
        (PropertyInt::AppraisalMaxPages, 1),
        (BURDEN, 10),
    ];
    let text = "A very old, torn and stained letter, penned in a hasty hand.";
    let expected = Seen::new(
        &[&bound[..], &pages].concat(),
        &[(PropertyString::LongDesc, text)],
    );
    assert_eq!(examine(&mut alice, letter).await, expected);

    let ask = action(
        asheron_rs::enums::GameAction::WritingBookPageData,
        &[letter, 0],
    );
    let received = alice.send(ask).await;
    let page: WritingBookPageDataResponse =
        read(event(&received, GameEvent::WritingBookPageDataResponse));
    assert_eq!(page.page_data.author_name, "Brogord the Forester");
    let text = page.page_data.page_text.unwrap();
    assert!(text.starts_with("\nMy beloved Ryndya,\n\n"), "{text}");
    assert!(text.ends_with("\n\n- B\n"), "{text}");
}

#[tokio::test]
async fn placements_that_make_no_sense_are_left_out() {
    let changes: [fn(&mut PlacementRecord); 4] = [
        |placement| placement.class = 1,        // Unknown
        |placement| placement.min_delta = None, // No such quest
        |placement| placement.cell = 0,
        |placement| placement.x = f32::NAN,
    ];
    let wrong = changes.into_iter().zip(100..).map(|(change, id)| {
        let mut record = PlacementRecord { id, ..axe() };
        change(&mut record);
        record
    });
    let test = with(wrong.chain([axe()]).collect()).await;
    let mut alice = test.play().await;
    appears(&test, &mut alice, 0).await;
    let log = alice.log();
    for id in 100..104 {
        assert!(log.contains(&format!("UNUSABLE_PLACEMENT {id}")), "{log}");
    }
}
