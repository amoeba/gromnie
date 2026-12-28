//! Integration tests for changing looks at the barber.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{EquipMask, PropertyDataId};
use asheron_rs::gameevents::CharacterStartBarber;
use asheron_rs::messages::s2c::QualitiesPrivateUpdateDataId;
use asheron_rs::readers::ACDataType;
use common::items::{CAP, DAGGER, Told, told, wear};
use common::looks::*;
use common::trading::{accept, offer, open};
use common::*;
use gromnie_server_core::looks::Looks;
use gromnie_server_core::looks::tables::{LookTable, Tables};
use gromnie_server_core::npcs::temporary;
use gromnie_server_core::store::MemoryStore;

const START_BARBER: u32 = 0x75;
const FINISH_BARBER: u32 = 0x311;
const PRIVATE_UPDATE_DATA_ID: u32 = 0x2D7;
const TEXTBOX_STRING: u32 = 0xF7E0;

const REFUSED: &str = "The barber can't do that.";
const TOO_OFTEN: &str = "The barber needs a break. Try again in a moment.";
const NOT_SAVED: &str = "Your new look couldn't be saved. Try again.";
const NO_BARBER: &str = "The barber isn't available, as this server has no looks to choose from. Its operator can import them.";

/// The IDs in both of the barber's messages, and its two options.
type Form = [u32; 16];

/// `CHOICE` as the barber says it.
const FORM: Form = [
    0x0400_007E, // Base palette
    0x0100_0401, // Head
    0x0500_0401, // Each texture, and the one that it replaces
    0x0500_0010,
    0x0500_0501,
    0x0500_0020,
    0x0500_0600,
    0x0500_0030,
    0x0500_0701,
    0x0500_0040,
    0x0400_0101, // Skin, hair and eyes
    0x0400_0211,
    0x0400_0301,
    SKELETON_SETUP,
    0,
    0,
];
/// Everything else that there is to choose.
const NEW_FORM: Form = [
    0x0400_007E,
    0x0100_0400,
    0x0500_0400,
    0x0500_0010,
    0x0500_0510, // For someone who's bald
    0x0500_0020,
    0x0500_0600,
    0x0500_0030,
    0x0500_0700,
    0x0500_0040,
    0x0400_0102,
    0x0400_0200,
    0x0400_0300,
    UNDEAD_SETUP,
    0,
    0,
];
const SETUP: usize = 13;
const OPTION: usize = 14;

/// A skeleton whose head isn't on fire. The client knows it, and so does ACE as
/// `UndeadMaleSkeletonNoFlame`.
const FLAMELESS_SETUP: u32 = 0x0200_1A9E;

/// `NEW_FORM` as a look.
fn new_look() -> Shown {
    (
        vec![(HEAD, 0x400)],
        vec![(0x102, 0, 24), (0x200, 24, 8), (0x300, 32, 8)],
        vec![
            (HEAD, 0x10, 0x400),
            (HEAD, 0x20, 0x510),
            (HEAD, 0x30, 0x600),
            (HEAD, 0x40, 0x700),
        ],
    )
}

fn finish(form: Form) -> Vec<u8> {
    let data = form.iter().flat_map(|id| id.to_le_bytes());
    game_action(FINISH_BARBER, &data.collect::<Vec<_>>())
}

/// What the barber starts with, if that's all that the client was told.
fn started(received: &[Received]) -> Form {
    assert_eq!(opcodes(received), [GAME_EVENT]);
    let payload = only(received, GAME_EVENT);
    assert_eq!(payload[8..12], START_BARBER.to_le_bytes());
    let mut reader = Cursor::new(&payload[12..]);
    let start = CharacterStartBarber::read(&mut reader).unwrap();
    assert_eq!(reader.position(), payload[12..].len() as u64);
    [
        start.base_palette.0,
        start.head_object.0,
        start.head_texture.0,
        start.default_head_texture.0,
        start.eyes_texture.0,
        start.default_eyes_texture.0,
        start.nose_texture.0,
        start.default_nose_texture.0,
        start.mouth_texture.0,
        start.default_mouth_texture.0,
        start.skin_palette.0,
        start.hair_palette.0,
        start.eyes_palette.0,
        start.setup_id.0,
        start.option1 as u32,
        start.option2 as u32,
    ]
}

/// The only thing that the client was told.
fn text(received: &[Received]) -> String {
    let payload = only(received, TEXTBOX_STRING);
    assert_eq!(opcodes(received), [TEXTBOX_STRING]);
    let length = u16::from_le_bytes([payload[0], payload[1]]) as usize;
    String::from_utf8(payload[2..2 + length].to_vec()).unwrap()
}

async fn stored(server: &Server, id: u32) -> Looks {
    let stats = server.store.get_stats(id).await.unwrap();
    stats.unwrap().looks.unwrap()
}

/// Someone at the barber, and someone who watches.
struct Shop {
    server: Server,
    store: Arc<FlakyStore>,
    id: u32,
    player: Player,
    watcher: Player,
}

impl Shop {
    async fn new(choice: Choice) -> Self {
        let (server, store) = server();
        Self::on(server, store, choice).await
    }

    async fn on(server: Server, store: Arc<FlakyStore>, choice: Choice) -> Self {
        let watcher_id = server.add("watcher", "Watcher").await;
        let mut watcher = server.enter("watcher", watcher_id).await;
        let id = create(&server, "Bones", choice).await;
        let player = server.enter("Bones", id).await;
        watcher.pushed();
        Self {
            server,
            store,
            id,
            player,
            watcher,
        }
    }

    async fn open(&mut self) -> Vec<Received> {
        self.player.send(talk("@barber")).await
    }

    async fn finish(&mut self, form: Form) -> Vec<Received> {
        self.player.send(finish(form)).await
    }
}

#[tokio::test]
async fn the_barber_changes_a_look_for_everyone_who_sees_it() {
    let mut shop = Shop::new(CHOICE).await;
    let opened = shop.open().await;
    assert_eq!(started(&opened), FORM);
    assert_eq!(shop.watcher.pushed(), [], "nobody else hears this");

    let (id, own, number) = changed(&shop.finish(NEW_FORM).await);
    assert_eq!((id, number), (shop.id, 1));
    assert_eq!(shown(&own), new_look());
    let (id, others, number) = changed(&shop.watcher.pushed());
    assert_eq!((id, number), (shop.id, 1));
    assert_eq!(others, own);

    // Someone who comes later sees it at once, and knows its number.
    let late_id = shop.server.add("late", "Late").await;
    let received = shop.server.log_in("late").await.enter(late_id).await;
    let object = object(&received, shop.id).unwrap();
    assert_eq!(object.object_description, own);
    let physics = object.physics_description;
    assert_eq!(physics.object_visual_desc_sequence, 1);
    assert_eq!(physics.setup_id.unwrap().0, UNDEAD_SETUP);

    // It's also there the next time.
    shop.player.log_off().await;
    let received = shop.server.log_in("Bones").await.enter(shop.id).await;
    assert_eq!(look(&received, shop.id), (own, UNDEAD_SETUP));
}

#[tokio::test]
async fn nothing_that_isnt_a_choice_is_accepted() {
    let mut shop = Shop::new(CHOICE).await;
    let before = stored(&shop.server, shop.id).await;
    // Each of them on its own, and both options
    for index in 0..FORM.len() {
        shop.server.wait(60);
        shop.open().await;
        let mut form = NEW_FORM;
        form[index] += 0x99;
        assert_eq!(text(&shop.finish(form).await), REFUSED, "{index}");
    }
    // The eyes of someone with hair, a head with the hair of another one, and
    // the body of another one or of nobody's choice
    let mix = |index: usize, value| {
        let mut form = NEW_FORM;
        form[index] = value;
        form
    };
    for form in [
        mix(4, 0x0500_0500),
        mix(2, 0x0500_0401),
        mix(SETUP, SKELETON_SETUP),
        mix(SETUP, FLAMELESS_SETUP),
        mix(SETUP, 0x0200_0001),
        mix(OPTION, 1),
        [0; 16],
        [u32::MAX; 16],
    ] {
        shop.server.wait(60);
        shop.open().await;
        assert_eq!(text(&shop.finish(form).await), REFUSED, "{form:x?}");
    }
    shop.server.wait(60);
    shop.open().await;
    let short = game_action(FINISH_BARBER, &[0; 60]);
    assert_eq!(shop.player.send(short).await, []);
    assert!(shop.player.log().contains("UNPARSEABLE_BARBER"));

    assert_eq!(shop.watcher.pushed(), []);
    assert_eq!(stored(&shop.server, shop.id).await, before);
}

#[tokio::test]
async fn each_visit_is_for_one_change() {
    let mut shop = Shop::new(CHOICE).await;
    assert_eq!(shop.finish(NEW_FORM).await, [], "there was no visit");
    shop.open().await;
    let mut wrong = NEW_FORM;
    wrong[1] = 0;
    assert_eq!(text(&shop.finish(wrong).await), REFUSED);
    assert_eq!(shop.finish(NEW_FORM).await, []);

    shop.open().await;
    changed(&shop.finish(NEW_FORM).await);
    assert_eq!(shop.finish(FORM).await, []);

    // Leaving the world ends it.
    shop.server.wait(60);
    shop.open().await;
    shop.player.log_off().await;
    shop.player.enter(shop.id).await;
    assert_eq!(shop.finish(FORM).await, []);
}

#[tokio::test]
async fn looks_cant_change_all_the_time() {
    let mut shop = Shop::new(CHOICE).await;
    for form in [NEW_FORM, FORM, NEW_FORM] {
        shop.open().await;
        changed(&shop.finish(form).await);
    }
    assert_eq!(text(&shop.open().await), TOO_OFTEN);
    assert_eq!(shop.finish(FORM).await, []);
    // Another connection doesn't help.
    shop.player.log_off().await;
    shop.player = shop.server.enter("Bones", shop.id).await;
    assert_eq!(text(&shop.open().await), TOO_OFTEN);
    shop.server.wait(20);
    assert_eq!(started(&shop.open().await), NEW_FORM);
}

#[tokio::test]
async fn a_visit_counts_even_if_nothing_changes() {
    let mut shop = Shop::new(CHOICE).await;
    for _ in 0..3 {
        assert_eq!(started(&shop.open().await), FORM);
    }
    assert_eq!(text(&shop.open().await), TOO_OFTEN);
    shop.server.wait(20);
    assert_eq!(started(&shop.open().await), FORM);
}

#[tokio::test]
async fn a_look_that_isnt_saved_isnt_shown() {
    let mut shop = Shop::new(CHOICE).await;
    shop.open().await;
    shop.store.failing_saves.store(true, Ordering::Relaxed);
    assert_eq!(text(&shop.finish(NEW_FORM).await), NOT_SAVED);
    assert_eq!(shop.watcher.pushed(), []);
    shop.store.failing_saves.store(false, Ordering::Relaxed);
    assert_eq!(started(&shop.open().await), FORM);
}

#[tokio::test]
async fn a_saved_look_is_shown_even_if_the_tables_cant_be_read_again() {
    let mut shop = Shop::new(CHOICE).await;
    shop.open().await;
    // It reads the tables and the stats, and then waits to save.
    let finishing = shop
        .store
        .start_after(2, shop.player.send(finish(NEW_FORM)));
    shop.store.failing_looks.store(true, Ordering::Relaxed);
    let (_, own, _) = changed(&finishing.await);
    assert_eq!(shown(&own), new_look());
    assert_eq!(changed(&shop.watcher.pushed()).1, own);
}

#[tokio::test]
async fn someone_who_was_replaced_changes_nothing() {
    let mut shop = Shop::new(CHOICE).await;
    shop.open().await;
    let before = stored(&shop.server, shop.id).await;
    let finishing = shop.store.start(shop.player.send(finish(NEW_FORM)));
    let mut other = shop.server.log_in("Bones").await;
    assert!(entered(&other.enter(shop.id).await));
    let received = opcodes(&finishing.await);
    assert!(!received.contains(&OBJ_DESC_EVENT));
    assert!(!received.contains(&TEXTBOX_STRING), "it's not about saving");
    assert_eq!(stored(&shop.server, shop.id).await, before);
}

/// Whenever another connection takes over, its client shows what's stored.
#[tokio::test]
async fn a_new_client_shows_the_look_that_was_stored() {
    let mut has_waited = false;
    for uses in 0.. {
        let mut shop = Shop::new(CHOICE).await;
        shop.open().await;
        let mut other = shop.server.log_in("Bones").await;
        let finishing = shop.player.send(finish(NEW_FORM));
        let Ok(finishing) = shop.store.pause_after(uses, finishing) else {
            assert!(has_waited);
            return;
        };
        let (_, received, waited) = interrupt(finishing, other.enter(shop.id)).await;
        has_waited |= waited;
        let mut later = shop.server.log_in("Bones").await;
        let stored = look(&later.enter(shop.id).await, shop.id);
        assert_eq!(look(&received, shop.id), stored, "after {uses} uses");
    }
}

#[tokio::test]
async fn the_barber_doesnt_open_for_someone_who_was_replaced() {
    let mut shop = Shop::new(CHOICE).await;
    let opening = shop.store.start(shop.player.send(talk("@barber")));
    let mut other = shop.server.log_in("Bones").await;
    assert!(entered(&other.enter(shop.id).await));
    assert!(!opcodes(&opening.await).contains(&GAME_EVENT));
}

#[tokio::test]
async fn someone_who_was_replaced_doesnt_hear_that_the_store_failed() {
    let mut shop = Shop::new(CHOICE).await;
    for message in [talk("@barber"), finish(NEW_FORM)] {
        shop.open().await;
        let sending = shop.store.start(shop.player.send(message));
        let mut other = shop.server.log_in("Bones").await;
        assert!(entered(&other.enter(shop.id).await));
        shop.store.failing.store(true, Ordering::Relaxed);
        assert!(!opcodes(&sending.await).contains(&TEXTBOX_STRING));
        shop.store.failing.store(false, Ordering::Relaxed);
        shop.player = other;
    }
}

#[tokio::test]
async fn the_barber_does_nothing_for_someone_who_logs_off() {
    let mut shop = Shop::new(CHOICE).await;
    let before = stored(&shop.server, shop.id).await;
    shop.open().await;
    shop.player.start_log_off().await;
    shop.watcher.pushed();
    assert_eq!(shop.finish(NEW_FORM).await, []);
    for text in ["@barber", "/Barber "] {
        assert_eq!(shop.player.send(talk(text)).await, [], "{text}");
    }
    assert_eq!(shop.watcher.pushed(), []);
    assert_eq!(stored(&shop.server, shop.id).await, before);
}

#[tokio::test]
async fn clothes_stay_on_at_the_barber() {
    let mut shop = Shop::new(DRESSED).await;
    assert_eq!(
        started(&shop.open().await),
        FORM,
        "it's only about the body"
    );
    let (_, own, _) = changed(&shop.finish(NEW_FORM).await);
    // The hat doesn't fit this body.
    let parts = [(HEAD, 0x400), (CHEST, 0x802), (LEG, 0x804)];
    assert_eq!(shown(&own).0, parts);
}

#[tokio::test]
async fn the_dead_can_put_out_their_flames() {
    let mut shop = Shop::new(CHOICE).await;
    let mut form = FORM;
    form[SETUP] = FLAMELESS_SETUP;
    shop.open().await;
    changed(&shop.finish(form).await);
    assert_eq!(started(&shop.open().await), form);
    let received = shop.server.log_in("Bones").await.enter(shop.id).await;
    assert_eq!(look(&received, shop.id).1, FLAMELESS_SETUP);

    // And light them again
    shop.server.wait(60);
    shop.player = shop.server.enter("Bones", shop.id).await;
    shop.open().await;
    changed(&shop.finish(FORM).await);
    assert_eq!(started(&shop.open().await), FORM);
}

const EMPYREAN: u32 = 9;
const FEMALE: u32 = 2;
/// From the client: `EmpyreanFemaleFloatMotionDID` and `EmpyreanFemaleMotionDID`
const FLOATING: u32 = 0x0900_020A;
const EARTHBOUND: u32 = 0x0900_020D;

#[tokio::test]
async fn empyreans_can_walk_instead_of_floating() {
    let (server, store) = server();
    let mut looks = table();
    for hair in &mut looks.hair_styles {
        hair.setup_id = None;
    }
    let tables = Tables {
        looks: [((EMPYREAN, FEMALE), looks)].into(),
        ..Tables::default()
    };
    store.inner.set_look_tables(tables.clone()).unwrap();
    let choice = Choice {
        heritage: EMPYREAN,
        gender: FEMALE,
        ..CHOICE
    };
    let mut shop = Shop::on(server, store, choice).await;
    let mut form = started(&shop.open().await);
    assert_eq!(form[SETUP], 0x0200_1A10);
    assert_eq!(form[OPTION], 0);

    let motion = |received: &[Received]| {
        let payload = only(received, PRIVATE_UPDATE_DATA_ID);
        let update = QualitiesPrivateUpdateDataId::read(&mut Cursor::new(payload)).unwrap();
        assert_eq!(update.key, PropertyDataId::MotionTable);
        update.value
    };
    form[OPTION] = 1;
    let received = shop.finish(form).await;
    // As in retail's captures
    assert_eq!(opcodes(&received), [PRIVATE_UPDATE_DATA_ID, OBJ_DESC_EVENT]);
    assert_eq!(motion(&received), EARTHBOUND);
    assert_eq!(opcodes(&shop.watcher.pushed()), [OBJ_DESC_EVENT]);
    assert_eq!(started(&shop.open().await), form);

    let late_id = shop.server.add("late", "Late").await;
    let received = shop.server.log_in("late").await.enter(late_id).await;
    let object = object(&received, shop.id).unwrap();
    assert_eq!(object.physics_description.motion_id.unwrap().0, EARTHBOUND);

    // Someone who entered without a look floats, whatever is stored.
    shop.player.log_off().await;
    shop.server.wait(60);
    shop.store.inner.set_look_tables(Tables::default()).unwrap();
    shop.player = shop.server.enter("Bones", shop.id).await;
    shop.store.inner.set_look_tables(tables).unwrap();
    assert_eq!(started(&shop.open().await), form);
    assert_eq!(motion(&shop.finish(form).await), EARTHBOUND);

    shop.open().await;
    form[OPTION] = 0;
    assert_eq!(motion(&shop.finish(form).await), FLOATING);
}

#[tokio::test]
async fn a_barber_needs_the_tables() {
    let mut shop = Shop::new(CHOICE).await;
    shop.store.inner.set_look_tables(Tables::default()).unwrap();
    assert_eq!(text(&shop.open().await), NO_BARBER);
    assert_eq!(shop.finish(NEW_FORM).await, []);

    let looks = [((UNDEAD, MALE), LookTable::default())].into();
    let clothing = Default::default();
    let empty = Tables { looks, clothing };
    shop.store.inner.set_look_tables(empty).unwrap();
    assert_eq!(text(&shop.open().await), NO_BARBER);
}

#[tokio::test]
async fn characters_without_a_look_can_get_one() {
    let wrong = Choice {
        nose: 77,
        ..DRESSED
    };
    let mut shop = Shop::new(wrong).await;
    let start = started(&shop.open().await);
    // The first of everything
    assert_eq!(start[1], 0x0100_0400);
    assert_eq!(start[10..13], [0x0400_0100, 0x0400_0200, 0x0400_0300]);
    let (_, own, _) = changed(&shop.finish(NEW_FORM).await);
    assert_eq!(shown(&own).0.len(), 3, "it keeps its clothes");
}

#[tokio::test]
async fn slashes_work_and_other_commands_are_as_before() {
    let mut shop = Shop::new(CHOICE).await;
    let received = shop.player.send(talk("/Barber ")).await;
    assert_eq!(started(&received), FORM);
    let received = shop.player.send(talk("@barbers")).await;
    assert!(text(&received).contains("command"));
}

#[tokio::test]
async fn others_see_a_new_look_next_to_an_npc() {
    let mut store = FlakyStore::default();
    store.inner = MemoryStore::new().with_npcs(temporary().to_vec());
    store.inner.set_look_tables(tables()).unwrap();
    let store = Arc::new(store);
    let server = Server::with_store(store.clone());
    let mut shop = Shop::on(server, store, CHOICE).await;
    shop.open().await;
    shop.finish(NEW_FORM).await;
    let received = shop.watcher.pushed();
    assert_eq!(opcodes(&received), [OBJ_DESC_EVENT], "nothing about NPCs");
    let (id, look, _) = changed(&received);
    assert_eq!((id, shown(&look)), (shop.id, new_look()));
}

/// The barber only changes the body, not what's worn over it.
#[tokio::test]
async fn worn_items_stay_on_at_the_barber() {
    let mut shop = Shop::new(CHOICE).await;
    let cap = shop.store.give("Bones", CAP, 1).await;
    shop.player.send(wear(cap, EquipMask::HEAD)).await;
    shop.watcher.pushed();
    shop.open().await;
    let received = shop.player.send(finish(NEW_FORM)).await;
    let (_, own, _) = changed(&received);
    let (parts, palettes, _) = shown(&own);
    assert_eq!(parts, [(HEAD, CAP_MODEL)]);
    assert_eq!(palettes[1..], new_look().1, "the rest is new");
    assert_eq!(changed(&shop.watcher.pushed()).1, own);
}

/// The new look only shows up once, and without what a swap took meanwhile.
#[tokio::test]
async fn a_swap_can_take_clothes_during_a_visit() {
    for uses in 0..=2 {
        let mut shop = Shop::new(CHOICE).await;
        let watcher = shop.store.find("Watcher").await;
        let cap = shop.store.give("Bones", CAP, 1).await;
        shop.player.send(wear(cap, EquipMask::HEAD)).await;
        let started = told(&shop.player.send(open(watcher)).await);
        let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
            panic!("{started:?}");
        };
        shop.player.send(offer(cap)).await;
        shop.open().await;
        shop.server.wait(2);
        shop.player.send(accept(*stamp, &[cap], &[])).await;
        shop.watcher.pushed();
        let finishing = shop.player.send(finish(NEW_FORM));
        let finishing = shop.store.start_after(uses, finishing);
        let swap = shop.watcher.send(accept(*stamp, &[], &[cap]));
        let (mut received, _, waited) = interrupt(finishing, swap).await;
        received.extend(shop.player.pushed());
        let looks = opcodes(&received).into_iter();
        let looks = looks.filter(|opcode| *opcode == OBJ_DESC_EVENT);
        // If the swap had to wait, the new look came first, still with the cap.
        assert_eq!(looks.count(), 1 + usize::from(waited), "after {uses} uses");
        let last = received.iter().rfind(|it| it.0 == OBJ_DESC_EVENT);
        let last = std::slice::from_ref(last.unwrap());
        assert_eq!(shown(&changed(last).1), new_look());
    }
}

/// Only the visit shows the new look then, as a weapon isn't part of it.
#[tokio::test]
async fn a_swap_can_take_a_weapon_during_a_visit() {
    for uses in 0..=2 {
        let mut shop = Shop::new(CHOICE).await;
        let watcher = shop.store.find("Watcher").await;
        let dagger = shop.store.give("Bones", DAGGER, 1).await;
        let hold = wear(dagger, EquipMask::MELEE_WEAPON);
        shop.player.send(hold).await;
        let started = told(&shop.player.send(open(watcher)).await);
        let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
            panic!("{started:?}");
        };
        shop.player.send(offer(dagger)).await;
        shop.open().await;
        shop.server.wait(2);
        shop.player.send(accept(*stamp, &[dagger], &[])).await;
        shop.watcher.pushed();
        let finishing = shop.player.send(finish(NEW_FORM));
        let finishing = shop.store.start_after(uses, finishing);
        let swap = shop.watcher.send(accept(*stamp, &[], &[dagger]));
        let (mut received, ..) = interrupt(finishing, swap).await;
        received.extend(shop.player.pushed());
        let looks = opcodes(&received).into_iter();
        let looks = looks.filter(|opcode| *opcode == OBJ_DESC_EVENT);
        assert_eq!(looks.count(), 1, "after {uses} uses");
        assert_eq!(shown(&changed(&received).1), new_look());
    }
}

/// The same with clothes if the player heard of the swap right before.
#[tokio::test]
async fn a_swap_can_take_clothes_right_before_a_new_look() {
    let mut shop = Shop::new(CHOICE).await;
    let watcher = shop.store.find("Watcher").await;
    let cap = shop.store.give("Bones", CAP, 1).await;
    shop.player.send(wear(cap, EquipMask::HEAD)).await;
    let started = told(&shop.player.send(open(watcher)).await);
    let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
        panic!("{started:?}");
    };
    shop.player.send(offer(cap)).await;
    shop.open().await;
    shop.server.wait(2);
    shop.watcher.send(accept(*stamp, &[], &[cap])).await;
    shop.player.send(accept(*stamp, &[cap], &[])).await;
    shop.watcher.pushed();
    let received = shop.finish(NEW_FORM).await;
    assert_eq!(shown(&changed(&received).1), new_look());
    assert!(!opcodes(&shop.player.pushed()).contains(&OBJ_DESC_EVENT));
}

/// It's only needed for someone who entered before the operator imported it.
#[tokio::test]
async fn a_look_whose_clothes_fail_to_load_isnt_saved() {
    let mut shop = Shop::new(DRESSED).await;
    shop.player.log_off().await;
    shop.server.wait(60);
    shop.store.inner.set_look_tables(Tables::default()).unwrap();
    shop.player = shop.server.enter("Bones", shop.id).await;
    shop.store.inner.set_look_tables(tables()).unwrap();
    shop.watcher.pushed();
    let before = stored(&shop.server, shop.id).await;
    shop.open().await;
    shop.store.failing_clothing.store(true, Ordering::Relaxed);
    assert_eq!(text(&shop.finish(NEW_FORM).await), NOT_SAVED);
    assert_eq!(stored(&shop.server, shop.id).await, before);
    shop.store.failing_clothing.store(false, Ordering::Relaxed);
    shop.open().await;
    let own = changed(&shop.finish(NEW_FORM).await);
    let parts = shown(&own.1).0;
    assert!(parts.contains(&(CHEST, 0x802)), "{parts:x?}");
    assert_eq!(changed(&shop.watcher.pushed()), own);
}
