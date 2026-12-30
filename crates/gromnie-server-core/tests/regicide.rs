//! Integration tests for the Holtburg part of the quest Regicide: a note from the house of the
//! Reformed Bandit opens the portal to the Asuger Temple, until Sir Rylanan has the Glass
//! Spherule from there. The messages, their order and the pauses are those that retail servers
//! sent in January 2017, apart from what `npc_emotes::rylanan` says is only from ACE World.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, GameAction, GameEvent, S2CMessage, Sound, WeenieError,
};
use asheron_rs::gameevents::{CommunicationWeenieError, WritingBookPageDataResponse};
use asheron_rs::messages::s2c::ItemCreateObject;
use common::allegiance::events;
use common::items::*;
use common::scripts::*;
use common::*;
use gromnie_server_core::fixtures::{self, FixtureRecord};
use gromnie_server_core::items::NewItem;
use gromnie_server_core::looks::clothing::Clothing;
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::NpcRecord;
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::stamps::Stamp;
use gromnie_server_core::store::{MemoryStore, Store};

const NOTE: u32 = 14445;
const KEY: u32 = 14436;
const SPHERULE: u32 = 14424;
const LETTER: u32 = 14439;
const WOOD_HEART: u32 = 3673;
const CHEST: u32 = 0x7010_B031;
const PORTAL_QUEST: &str = "PortalAsugerTemplePermissionGiven";
const NOTE_QUEST: &str = "NoteRegicideHoltburgPickUp";
const SPHERULE_QUEST: &str = "SpheruleRegicidePickUp";
const HOLTBURG_QUEST: &str = "HoltburgComplete";
const DONE: Told = Told::Used(WeenieError::None);

/// This Hollow Minion, 1 m north of where characters enter the world. It dies of a single hit
/// and doesn't fight back.
fn minion(class: u32) -> MonsterRecord {
    let minion = monsters::all().into_iter().find(|it| it.class == class);
    let [x, y, z] = SPAWN;
    MonsterRecord {
        cell: SPAWN_CELL,
        x,
        y: y + 1.0,
        z,
        health: 1,
        melee_defense: 0,
        attacks: Vec::new(),
        idles: Vec::new(),
        experience: 0,
        ..minion.unwrap()
    }
}

/// The way into the temple, 6 m east of there and for everyone's level.
fn portal() -> PortalRecord {
    let portal = portals::temporary().into_iter().find(|it| it.class == 7198);
    let [x, y, z] = SPAWN;
    PortalRecord {
        cell: SPAWN_CELL,
        x: x + 6.0,
        y,
        z,
        min_level: 0,
        ..portal.unwrap()
    }
}

/// The chest from the temple, half a meter south.
fn chest() -> FixtureRecord {
    let chest = fixtures::temporary().into_iter().find(|it| it.id == CHEST);
    let [x, y, z] = SPAWN;
    FixtureRecord {
        cell: SPAWN_CELL,
        x,
        y: y - 0.5,
        z,
        ..chest.unwrap()
    }
}

async fn world(minion: MonsterRecord) -> (Test, NpcRecord) {
    let rylanan = near("Sir Rylanan");
    let store = MemoryStore::new()
        .with_npcs(vec![rylanan.clone(), near("Reformed Bandit")])
        .with_portals(vec![portal()])
        .with_fixtures(vec![chest()])
        .with_monsters(vec![minion]);
    (Test::with_store(store).await, rylanan)
}

async fn enter(test: &Test) -> Player {
    let mut ari = test.play().await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    ari.send(action(loaded, &[])).await;
    ari
}

/// Kill the monster. Returns the ID of its corpse.
async fn slay(test: &Test, player: &mut Player, id: u32) -> u32 {
    let mode = [CombatMode::MELEE.bits()];
    let mode = action(GameAction::CombatChangeCombatMode, &mode);
    player.send(mode).await;
    let attack = [id, AttackHeight::Medium as u32, 0.0f32.to_bits()];
    let attack = action(GameAction::CombatTargetedMeleeAttack, &attack);
    let mut received = player.send(attack).await;
    for _ in 0..60 {
        test.server.wait(1);
        test.server.world.expire(test.server.now());
        while player.conn.wakes_in().is_some_and(|it| it.is_zero()) {
            received.extend(player.wake().await);
        }
        received.extend(player.pushed());
        let objects = received
            .iter()
            .filter(|(it, _)| *it == S2CMessage::ItemCreateObject as u32);
        let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
        let corpse = objects.find(|it| it.weenie_description.name == "Corpse of Hollow Minion");
        if let Some(corpse) = corpse {
            return corpse.object_id.0;
        }
    }
    panic!("there's no corpse");
}

/// Open a corpse or chest. Returns what's in it.
async fn open(player: &mut Player, id: u32) -> Vec<u32> {
    let told = tell(player, action(GameAction::InventoryUseEvent, &[id])).await;
    let items = told.iter().find_map(|told| match told {
        Told::Holds(container, items) if *container == id => Some(items.clone()),
        _ => None,
    });
    items.unwrap_or_else(|| panic!("{told:?}"))
}

/// The steps that the player takes to the portal and back, so it's touched again each time.
async fn touch(test: &Test, player: &mut Player, number: u32) -> Vec<Received> {
    let [x, y, z] = SPAWN;
    test.server.wait(2);
    player.send(stand_at(number, [x + 3.0, y, z])).await;
    test.server.wait(2);
    player.send(stand_at(number + 1, [x + 5.0, y, z])).await
}

/// Whether the portal says why. Otherwise it has to take the player somewhere.
fn is_refused(received: &[Received]) -> bool {
    let errors = events(received, GameEvent::CommunicationWeenieError as u32);
    let errors = errors.iter().map(|it| read(it));
    let errors: Vec<WeenieError> = errors
        .map(|error: CommunicationWeenieError| error.type_)
        .collect();
    if opcodes(received).contains(&(S2CMessage::EffectsPlayerTeleport as u32)) {
        assert_eq!(errors, []);
        return false;
    }
    assert_eq!(errors, [WeenieError::YouMustCompleteQuestToUsePortal]);
    true
}

impl Test {
    async fn stamp(&self, quest: &str) -> Option<Stamp> {
        self.store.inner.stamp(self.ari, quest).await.unwrap()
    }

    /// Ari did this just now.
    async fn did(&self, quest: &str) {
        let now = self.server.now();
        let did = self.store.inner.count_kill(self.ari, quest, 1, true, now);
        did.await.unwrap();
    }

    async fn classes(&self) -> Vec<u32> {
        let items = self.store.inner.list_items(self.ari).await.unwrap();
        items.iter().map(|item| item.class).collect()
    }

    async fn total_experience(&self) -> u64 {
        let stats = self.store.inner.get_stats(self.ari).await.unwrap();
        stats.unwrap().total_experience
    }
}

fn says(npc: &NpcRecord, line: &str) -> Told {
    Told::Says(npc.id, line.into())
}

/// What the player hears after giving something, line by line, with the seconds since then.
/// What they learn about levels is left out.
async fn heard_after(player: &mut Player, request: Vec<u8>) -> Vec<(f64, Told)> {
    let mut at = 0.0;
    let mut heard: Vec<_> = tell(player, request).await;
    let mut all = Vec::new();
    loop {
        use Told::*;
        heard.retain(|it| {
            !matches!(
                it,
                Experience(_) | Unspent(_) | Level(_) | Credits(_) | Advanced(_) | Effect(..)
            )
        });
        all.extend(heard.drain(..).map(|told| (at, told)));
        if player.conn.wakes_in().is_none() {
            return all;
        }
        let (pause, told) = next(player).await;
        at += pause;
        heard = told;
    }
}

#[tokio::test]
async fn the_note_from_the_bandits_house_opens_the_portal() {
    let minion = minion(14465);
    let (test, rylanan) = world(minion.clone()).await;
    let mut ari = enter(&test).await;
    assert!(is_refused(&touch(&test, &mut ari, 100).await));
    ari.send(stand_at(102, SPAWN)).await;

    let corpse = slay(&test, &mut ari, minion.id).await;
    let items = open(&mut ari, corpse).await;
    let [note] = items[..] else {
        panic!("{items:?}");
    };
    tell(&mut ari, put(note, test.ari, 0)).await;
    assert_eq!(test.classes().await, [NOTE]);
    assert_eq!(test.stamp(NOTE_QUEST).await.unwrap().times, 1);

    let before = ari.send(give(rylanan.id, note, 1)).await;
    let line = "You say you found this note in that bandit's house? Surrounded by a pack of Hollow Minions? I knew that fellow was up to no good! Look here...it refers to Asuger Temple, up to the north. Last I heard, the temple was just a Banderling hideout...harmless really. I wonder what sort of trouble might be brewing up there? Find out what is going on, and I'm sure I could find something in the Guard's coffers to reward you with.";
    assert_eq!(
        told(&before),
        [
            Told::Burden(0),
            Told::Contains(note, rylanan.id, 0),
            text("You give Sir Rylanan A Cryptic Note."),
            Told::Gone(note),
            says(&rylanan, line),
        ]
    );
    assert_eq!(test.stamp(PORTAL_QUEST).await.unwrap().times, 1);
    // They don't have to log in again for that.
    assert!(!is_refused(&touch(&test, &mut ari, 103).await));
}

/// It's all there only once in 20 hours, however many Hollow Minions a player kills.
#[tokio::test]
async fn nobody_gets_another_note_too_early() {
    let minion = minion(14465);
    let (test, _) = world(minion.clone()).await;
    test.did(NOTE_QUEST).await;
    let mut ari = enter(&test).await;
    let corpse = slay(&test, &mut ari, minion.id).await;
    let note = open(&mut ari, corpse).await[0];
    let told = tell(&mut ari, put(note, test.ari, 0)).await;
    let reason = WeenieError::YouHaveSolvedThisQuestTooRecently;
    assert_eq!(told[0], Told::Mistake(reason.clone()));
    assert_eq!(told[2], Told::Refused(note, reason));
    assert_eq!(test.classes().await, [0; 0]);
}

/// The seconds are those of a capture, without the parts of one.
#[tokio::test]
async fn the_spherule_from_the_temple_closes_the_portal_again() {
    let minion = minion(14430);
    let (test, rylanan) = world(minion.clone()).await;
    test.did(PORTAL_QUEST).await;
    let mut ari = enter(&test).await;

    let locked = [
        Told::Status("The Storage Chest is locked!".into()),
        Told::Hears(CHEST, Sound::OpenFailDueToLock),
        DONE,
    ];
    let use_chest = action(GameAction::InventoryUseEvent, &[CHEST]);
    assert_eq!(tell(&mut ari, use_chest.clone()).await, locked);
    let corpse = slay(&test, &mut ari, minion.id).await;
    let key = open(&mut ari, corpse).await[0];
    tell(&mut ari, put(key, test.ari, 0)).await;
    assert_eq!(test.classes().await, [KEY]);
    let unlock = action(GameAction::InventoryUseWithTargetEvent, &[key, CHEST]);
    let unlocked = tell(&mut ari, unlock).await;
    for expected in [
        text("The Storage Chest has been unlocked.\nYour key is used up."),
        DONE,
        Told::Gone(key),
        Told::Hears(CHEST, Sound::LockSuccess),
    ] {
        assert!(unlocked.contains(&expected), "{unlocked:?}");
    }
    let items = open(&mut ari, CHEST).await;
    let [spherule] = items[..] else {
        panic!("{items:?}");
    };
    tell(&mut ari, put(spherule, test.ari, 0)).await;
    assert_eq!(test.classes().await, [SPHERULE]);
    assert_eq!(test.stamp(SPHERULE_QUEST).await.unwrap().times, 1);
    let closed = tell(&mut ari, use_chest).await;
    assert!(closed.contains(&Told::Moves(CHEST, Command::Off)));

    let before = test.total_experience().await;
    let heard = heard_after(&mut ari, give(rylanan.id, spherule, 1)).await;
    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let id = |class| -> Vec<u32> {
        let items = items.iter().filter(|it| it.class == class);
        items.map(|it| it.id).collect()
    };
    let (letters, hearts) = (id(LETTER), id(WOOD_HEART));
    assert_eq!((letters.len(), hearts.len(), items.len()), (1, 3, 4));
    let gift = |at: f64, item: u32, burden: i32, name: &str| {
        let line = format!("Sir Rylanan gives you {name}.");
        [
            Told::Burden(burden),
            text(&line),
            Told::Hears(test.ari, Sound::ReceiveItem),
            Told::New(item, test.ari, 1),
        ]
        .map(|told| (at, told))
    };
    let line = |at: f64, line: &str| (at, says(&rylanan, line));
    let mut expected = vec![
        (0.0, Told::Burden(0)),
        (0.0, Told::Contains(spherule, rylanan.id, 0)),
        (0.0, text("You give Sir Rylanan Glass Spherule.")),
        (0.0, Told::Gone(spherule)),
        line(
            0.0,
            "What a strange object! Perfectly round, and perfectly smooth!",
        ),
        (
            2.0,
            text("Sir Rylanan holds the spherule up to the light and stares into the milky glass."),
        ),
        line(
            4.0,
            "What substance could possibly be swirling around in there? Looks like portal space energy, doesn't it?",
        ),
        (
            6.0,
            text("Sir Rylanan starts to shake the spherule but suddenly thinks better of it."),
        ),
        line(
            8.0,
            "I am out of my depth here...the mages of the Arcanum might be able to fathom this object's purpose. I will send it to the Arcanum for analysis.",
        ),
        line(
            10.0,
            "I believe Sir Tenshin would be very interested to hear about your discoveries. He is heading up the garrision down in Shoushi. This letter will serve as your introduction to him--I have chronicled your discoveries, as well as the contents of the note you found earlier.",
        ),
    ];
    expected.extend(gift(
        11.0,
        letters[0],
        5,
        "Sir Rylanan's Letter to Sir Tenshin",
    ));
    expected.push(line(
        12.0,
        "I should now reward you for your aid in investigating this matter.",
    ));
    expected.push((13.0, text("You've earned 50,000 experience.")));
    for (number, heart) in (0..).zip(&hearts) {
        let burden = 155 + number * 150;
        expected.extend(gift(14.0 + f64::from(number), *heart, burden, "Wood Heart"));
    }
    for (heard, expected) in heard.iter().zip(&expected) {
        assert_eq!(heard, expected);
    }
    assert_eq!(heard.len(), expected.len());
    assert_eq!(test.total_experience().await - before, 50_000);
    assert_eq!(test.stamp(PORTAL_QUEST).await, None);
    assert_eq!(test.stamp(HOLTBURG_QUEST).await.unwrap().times, 1);
    assert!(is_refused(&touch(&test, &mut ari, 100).await));
}

/// This is from ACE World.
#[tokio::test]
async fn he_gives_the_note_back_to_those_who_helped_him_lately() {
    let (test, rylanan) = world(minion(14465)).await;
    test.did(HOLTBURG_QUEST).await;
    let note = test.give(NOTE, 1).await;
    let mut ari = enter(&test).await;
    let heard = heard_after(&mut ari, give(rylanan.id, note, 1)).await;
    let busy = "Thank you, but my hands are full with administrative affairs at the moment. I shall have to ask you to return at another time--perhaps two weeks from now.";
    assert!(heard.contains(&(0.0, says(&rylanan, busy))), "{heard:?}");
    let back = text("Sir Rylanan gives you A Cryptic Note.");
    assert!(heard.contains(&(1.0, back)), "{heard:?}");
    assert_eq!(test.classes().await, [NOTE]);
    assert_eq!(test.stamp(PORTAL_QUEST).await, None);
}

/// What he says depends on how far they are. When he says which line is from ACE World.
#[tokio::test]
async fn he_asks_everyone_how_it_goes() {
    for (did, start) in [
        (None, "I've recently been assigned to Holtburg"),
        (Some(NOTE_QUEST), "You're back! How did your interview"),
        (Some(SPHERULE_QUEST), "I see you've returned from Asuger"),
        (Some(HOLTBURG_QUEST), "You have helped me a great deal"),
    ] {
        let (test, rylanan) = world(minion(14465)).await;
        if let Some(quest) = did {
            test.did(quest).await;
        }
        let mut ari = enter(&test).await;
        let heard = heard_after(&mut ari, use_npc(&rylanan)).await;
        let [(_, DONE), (_, Told::Says(id, line))] = &heard[..] else {
            panic!("{heard:?}");
        };
        assert_eq!(*id, rylanan.id);
        assert!(line.starts_with(start), "{line}");
    }
}

/// That it depends on the note is from ACE World.
#[tokio::test]
async fn the_bandit_knows_who_has_the_note() {
    let bandit = near("Reformed Bandit");
    let (test, _) = world(minion(14465)).await;
    let mut ari = enter(&test).await;
    let heard = heard_after(&mut ari, use_npc(&bandit)).await;
    assert!(matches!(&heard[1].1, Told::Says(_, line) if line.starts_with("Greetings, stranger.")));
    ari.log_off().await;
    test.did(NOTE_QUEST).await;
    let mut ari = enter(&test).await;
    let guilty = "The \"reformed\" bandit has an extremely guilty look on his face. He even looks as if he might run for the hills.";
    let expected = [
        (0.0, DONE),
        (0.0, text(guilty)),
        (
            2.0,
            says(&bandit, "Look! Behind you! Is that the white bunny?!"),
        ),
    ];
    assert_eq!(heard_after(&mut ari, use_npc(&bandit)).await, expected);
}

/// The client's file gives the chest other textures and parts than its setup has.
#[tokio::test]
async fn the_chest_has_a_look_of_its_own() {
    let (test, _) = world(minion(14430)).await;
    let changes = Changes {
        textures: vec![(0, 0x0500_0A6E, 0x0500_1E6E)],
        parts: vec![(1, 0x0100_0592)],
    };
    let clothing = Clothing {
        fits: [(0x0200_007C, changes)].into(),
        ..Clothing::default()
    };
    let tables = Tables {
        clothing: [(0x1000_0358, clothing)].into(),
        ..Tables::default()
    };
    test.store.inner.set_look_tables(tables).unwrap();
    let mut ari = test.server.log_in("alice").await;
    let received = ari.enter(test.ari).await;
    let objects = received
        .iter()
        .filter(|(it, _)| *it == S2CMessage::ItemCreateObject as u32);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let chest = objects.find(|it| it.object_id.0 == CHEST).unwrap();
    let looks = chest.object_description;
    let textures = looks.tm_changes.iter();
    let textures = textures.map(|it| (it.part_index, it.old_tex_id.0, it.new_tex_id.0));
    assert_eq!(textures.collect::<Vec<_>>(), [(0, 0xA6E, 0x1E6E)]);
    let parts = looks
        .ap_changes
        .iter()
        .map(|it| (it.part_index, it.part_id.0));
    assert_eq!(parts.collect::<Vec<_>>(), [(1, 0x592)]);
    assert_eq!(chest.physics_description.scale, Some(1.8));
}

#[tokio::test]
async fn the_note_and_the_letter_can_be_read() {
    let (test, _) = world(minion(14465)).await;
    let ids = test
        .fill(&[NOTE, LETTER].map(|it| NewItem::new(it, 1)))
        .await;
    let mut ari = enter(&test).await;
    for (book, page, start) in [
        (ids[0], 0, "(The creases in the parchment"),
        (ids[1], 0, "Sir Tenshin,"),
        (ids[1], 1, "The adventurer you see"),
    ] {
        let request = action(GameAction::WritingBookPageData, &[book, page]);
        let received = ari.send(request).await;
        let pages = events(&received, GameEvent::WritingBookPageDataResponse as u32);
        let page: WritingBookPageDataResponse = read(&pages[0]);
        assert!(page.page_data.page_text.unwrap().starts_with(start));
    }
}

/// All of these totals.
fn burdens(told: Vec<Told>) -> Vec<i32> {
    let burdens = told.into_iter().filter_map(|told| match told {
        Told::Burden(burden) => Some(burden),
        _ => None,
    });
    burdens.collect()
}

/// Everything is stored before Sir Rylanan speaks of it. Until then, it doesn't count for the
/// client, whatever else the player does. It can also be lost before that, such as when the
/// player dies.
#[tokio::test]
async fn gifts_weigh_nothing_before_they_are_told() {
    let (test, rylanan) = world(minion(14430)).await;
    let spherule = test.give(SPHERULE, 1).await;
    let sack = test.give(SACK, 1).await;
    let mut ari = enter(&test).await;
    let weight = burdens(tell(&mut ari, give(rylanan.id, spherule, 1)).await);
    let [sack_burden] = weight[..] else {
        panic!("{weight:?}");
    };
    assert!(sack_burden > 0);
    assert_eq!(burdens(tell(&mut ari, drop_item(sack)).await), [0]);

    let items = test.store.inner.list_items(test.ari).await.unwrap();
    let mut hearts = items.iter().filter(|it| it.class == WOOD_HEART);
    let last = hearts.next_back().unwrap().id;
    assert_eq!(burdens(tell(&mut ari, drop_item(last)).await), [0]);
    let mut later = Vec::new();
    while ari.conn.wakes_in().is_some() {
        later.extend(burdens(next(&mut ari).await.1));
    }
    // The letter weighs 5, and each of the other two hearts 150.
    assert_eq!(later, [5, 155, 305]);
}
