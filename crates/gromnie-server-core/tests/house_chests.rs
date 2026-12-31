//! Integration tests for the chest in a house: putting things in, taking them out, and who
//! may. What isn't said to be ACE's is from the retail captures of January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{
    C2SMessage, Command, EquipMask, GameAction, GameEvent, PropertyInt, PropertyString, Sound,
    WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::types::PackedDWORD;
use common::allegiance::{events, texts, word, words};
use common::houses::*;
use common::items::{read, special};
use common::*;
use gromnie_server_core::items::Move;
use gromnie_server_core::items::own::Values;
use gromnie_server_core::store::Store;

const CHANGE: u32 = GameAction::HouseChangeStoragePermission as u32;
const ADD_ALL: u32 = GameAction::HouseAddAllStoragePermission as u32;
const REMOVE_ALL: u32 = GameAction::HouseRemoveAllStoragePermission as u32;
const ADD_GUEST: u32 = GameAction::HouseAddPermanentGuest as u32;
const REMOVE_GUEST: u32 = GameAction::HouseRemovePermanentGuest as u32;
const LIST: u32 = GameAction::HouseRequestFullGuestList as u32;
const PUT: u32 = GameAction::InventoryPutItemInContainer as u32;
const SPLIT: u32 = GameAction::InventoryStackableSplitToContainer as u32;
const MERGE: u32 = GameAction::InventoryStackableMerge as u32;
const WEAR: u32 = GameAction::InventoryGetAndWieldItem as u32;
const OFFER: u32 = GameAction::TradeAddToTrade as u32;
const CONTENTS: u32 = GameEvent::ItemOnViewContents as u32;
const CLOSED: u32 = GameEvent::ItemStopViewingObjectContents as u32;
const CONTAINS: u32 = GameEvent::ItemServerSaysContainId as u32;
const FAILED: u32 = GameEvent::CharacterServerSaysAttemptFailed as u32;
const STATUS_TEXT: u32 = GameEvent::CommunicationTransientString as u32;
const SOUND: u32 = 0xF750;
const MOTION: u32 = 0xF74C;
const GAME_EVENT: u32 = 0xF7B0;

/// A place at the chest in the cellar.
const AT_CHEST: (u32, [f32; 3]) = (0xB2B3_010F, [80.9, 159.9, 112.005]);
const APPLE: u32 = 258;
const BREAD: u32 = 259;
const PACK: u32 = 166;
/// Lugian Axe, which needs 250 in Heavy Weapons
const AXE: u32 = 540;
/// Attuned
const LETTER: u32 = 30492;

const DENIED: &str = "You do not have permission to access Storage";

async fn go_to_chest(visitor: &mut Visitor, settlement: &Settlement) {
    visitor.pushed();
    visitor.walk(settlement, AT_CHEST.0, AT_CHEST.1).await;
    visitor.pushed();
}

/// What the client is told is in the chest: the IDs, in order.
fn contents(received: &[Received]) -> Option<Vec<u32>> {
    let lists = events(received, CONTENTS);
    let list = lists.iter().find(|it| word(it, 0) == CHEST)?;
    Some(
        (0..word(list, 4) as usize)
            .map(|i| word(list, 8 + 8 * i))
            .collect(),
    )
}

async fn open(visitor: &mut Visitor, settlement: &Settlement) -> Option<Vec<u32>> {
    settlement.server.wait(1);
    contents(&visitor.act(USE, &[CHEST]).await)
}

/// The text of a refusal, if there's one.
fn status(received: &[Received]) -> Vec<String> {
    let texts = events(received, STATUS_TEXT).into_iter();
    texts
        .map(|it| {
            let length = usize::from(u16::from_le_bytes([it[0], it[1]]));
            String::from_utf8(it[2..2 + length].to_vec()).unwrap()
        })
        .collect()
}

fn failures(received: &[Received]) -> Vec<u32> {
    let failures = events(received, FAILED);
    failures.iter().map(|it| word(it, 4)).collect()
}

/// The class and amount of everything that's stored for this character or chest.
async fn stored(settlement: &Settlement, owner: u32) -> Vec<(u32, u32)> {
    let items = settlement.store.list_items(owner).await.unwrap();
    items.iter().map(|it| (it.class, it.amount)).collect()
}

async fn put(visitor: &mut Visitor, settlement: &Settlement, item: u32, to: u32) -> Vec<Received> {
    settlement.server.wait(1);
    visitor.act(PUT, &[item, to, 0]).await
}

/// Put it into their main pack.
async fn take(visitor: &mut Visitor, settlement: &Settlement, item: u32) -> Vec<Received> {
    let own = visitor.id;
    put(visitor, settlement, item, own).await
}

async fn change(
    visitor: &mut Visitor,
    settlement: &Settlement,
    name: &str,
    allowed: bool,
) -> Vec<Received> {
    settlement.server.wait(1);
    visitor.sequence += 1;
    let mut data = words(&[visitor.sequence, CHANGE]);
    data.extend(string_bytes(name));
    data.extend(u32::from(allowed).to_le_bytes());
    visitor.player.send(message(0xF7B1, &data)).await
}

#[tokio::test]
async fn an_owner_finds_what_they_stored_again() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let [apples, bread] = settlement.give("Ari", &[(APPLE, 5), (BREAD, 3)]).await[..] else {
        unreachable!()
    };
    go_to_chest(&mut ari, &settlement).await;
    settlement.server.wait(1);
    let received = ari.act(USE, &[CHEST]).await;
    assert_eq!(contents(&received), Some(vec![]));
    let moves = all(&received, MOTION);
    let on = (Command::On as u16).to_le_bytes();
    assert!(
        moves
            .iter()
            .any(|it| word(it, 0) == CHEST && it.ends_with(&[on[0], 0, 0, 0]))
    );

    let received = put(&mut ari, &settlement, apples, CHEST).await;
    let contains = words(&[apples, CHEST, 0, 0]);
    assert_eq!(events(&received, CONTAINS), [contains]);
    // The client hears where it's shown first, and then what has it.
    let shown = received.iter().position(|(kind, _)| *kind == GAME_EVENT);
    let link = received.iter().position(|(kind, _)| *kind == OWNER);
    assert!(shown.is_some() && shown < link);
    put(&mut ari, &settlement, bread, CHEST).await;
    assert_eq!(stored(&settlement, ari.id).await, []);
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 5), (BREAD, 3)]);

    // Closing it, or walking away, changes nothing.
    for _ in 0..3 {
        settlement.server.wait(1);
        let received = ari.act(USE, &[CHEST]).await;
        assert_eq!(events(&received, CLOSED), [words(&[CHEST])]);
        assert_eq!(open(&mut ari, &settlement).await, Some(vec![bread, apples]));
    }
    ari.walk(&settlement, 0xB2B3_001D, [84.0, 110.0, 116.0])
        .await;
    settlement.server.world.expire(settlement.server.now());
    assert_eq!(stored(&settlement, CHEST).await.len(), 2);

    // It's still there after a restart, and can be taken out.
    let settlement = settlement.restarted();
    settlement.place(ari.id, FRONT).await;
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    go_to_chest(&mut ari, &settlement).await;
    assert_eq!(open(&mut ari, &settlement).await, Some(vec![bread, apples]));
    let received = take(&mut ari, &settlement, apples).await;
    let contains = words(&[apples, ari.id, 0, 0]);
    assert_eq!(events(&received, CONTAINS), [contains]);
    assert_eq!(stored(&settlement, ari.id).await, [(APPLE, 5)]);
    assert_eq!(stored(&settlement, CHEST).await, [(BREAD, 3)]);
}

/// The client asks about items that it knew from somewhere else.
#[tokio::test]
async fn items_in_the_open_chest_are_described_again() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let apples = settlement.give("Ari", &[(APPLE, 5)]).await[0];
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    put(&mut ari, &settlement, apples, CHEST).await;
    let ask = message(C2SMessage::ObjectSendForceObjdesc as u32, &words(&[apples]));
    settlement.server.wait(1);
    ari.act(USE, &[CHEST]).await;
    assert_eq!(ari.player.send(ask.clone()).await, [], "it's closed");
    settlement.server.wait(1);
    let received = ari.act(USE, &[CHEST]).await;
    let is_it = |it: &&Received| it.0 == CREATE_OBJECT && word(&it.1, 0) == apples;
    let shown: Vec<_> = received.iter().filter(is_it).cloned().collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(ari.player.send(ask).await, shown);
}

/// Such as the look that a kit took off armor.
#[tokio::test]
async fn items_in_the_chest_keep_their_own_name_and_icon() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let values = Values {
        name: Some("Studded Leather Girth".into()),
        icon: Some(0x2003),
        ..Values::default()
    };
    let before = settlement.store.list_items(ari.id).await.unwrap();
    let fill = Move::fill(before, &[special(42409, values)]);
    let filled = settlement.store.move_items(ari.id, &fill).await;
    let look = filled.unwrap().unwrap().new_ids[0];
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    put(&mut ari, &settlement, look, CHEST).await;

    let settlement = settlement.restarted();
    settlement.place(ari.id, FRONT).await;
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    go_to_chest(&mut ari, &settlement).await;
    settlement.server.wait(1);
    let received = ari.act(USE, &[CHEST]).await;
    let about = shown(&received, look).weenie_description;
    assert_eq!(about.name, "Studded Leather Girth");
    assert_eq!(about.icon, PackedDWORD(0x2003));
}

#[tokio::test]
async fn stacks_can_be_split_and_merged_across_the_chest() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let apples = settlement.give("Ari", &[(APPLE, 5)]).await[0];
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;

    settlement.server.wait(1);
    let received = ari.act(SPLIT, &[apples, CHEST, 0, 2]).await;
    let created = all(&received, CREATE_OBJECT);
    let inside = shown(&received, word(&created[0], 0));
    assert_eq!(inside.weenie_description.container_id.unwrap().0, CHEST);
    let inside = inside.object_id.0;
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 2)]);
    settlement.server.wait(1);
    ari.act(MERGE, &[apples, inside, 1]).await;
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 3)]);
    assert_eq!(stored(&settlement, ari.id).await, [(APPLE, 2)]);
    settlement.server.wait(1);
    ari.act(MERGE, &[inside, apples, 3]).await;
    assert_eq!(stored(&settlement, CHEST).await, []);
    assert_eq!(stored(&settlement, ari.id).await, [(APPLE, 5)]);
}

/// Retail refused some items with this error, 24 times in the captures.
#[tokio::test]
async fn attuned_items_stay_with_their_owner() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(LETTER, 1), (APPLE, 1)]).await;
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    let received = put(&mut ari, &settlement, items[0], CHEST).await;
    assert_eq!(failures(&received), [WeenieError::AttunedItem as u32]);
    let received = put(&mut ari, &settlement, items[1], CHEST).await;
    assert_eq!(failures(&received), []);
    assert_eq!(stored(&settlement, ari.id).await, [(LETTER, 1)]);
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 1)]);
}

/// No capture shows this for a chest, so it's as for items that someone carries.
#[tokio::test]
async fn what_someone_cannot_wield_stays_in_the_chest() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(AXE, 1), (APPLE, 1), (PACK, 1), (AXE, 1)]);
    let [axe, apple, pack, packed] = items.await[..] else {
        unreachable!()
    };
    put(&mut ari, &settlement, packed, pack).await;
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    for item in [axe, apple, pack] {
        put(&mut ari, &settlement, item, CHEST).await;
    }
    let before = stored(&settlement, CHEST).await;
    assert_eq!(before.len(), 4);
    for (item, container, place) in [(axe, CHEST, 1), (packed, pack, 0)] {
        settlement.server.wait(1);
        let hand = EquipMask::MELEE_WEAPON.bits();
        let received = ari.act(WEAR, &[item, hand]).await;
        assert_eq!(failures(&received), [WeenieError::SkillTooLow as u32]);
        let contains = words(&[item, container, place, 0]);
        assert_eq!(events(&received, CONTAINS), [contains]);
        let links = all(&received, OWNER);
        assert_eq!(links.len(), 1);
        assert!(links[0].ends_with(&container.to_le_bytes()));
        assert_eq!(stored(&settlement, CHEST).await, before);
    }
}

/// In the captures, no chest had more than this.
#[tokio::test]
async fn it_holds_26_items_and_a_pack() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement.give("Ari", &[(APPLE, 1); 27]).await;
    let packs = settlement.give("Ari", &[(PACK, 1); 2]).await;
    go_to_chest(&mut ari, &settlement).await;
    // Not before it's open
    let received = put(&mut ari, &settlement, items[0], CHEST).await;
    assert_eq!(failures(&received).len(), 1);
    open(&mut ari, &settlement).await;
    for item in &items[..26] {
        let received = put(&mut ari, &settlement, *item, CHEST).await;
        assert_eq!(failures(&received).len(), 0);
    }
    let full = [WeenieError::BadContain as u32];
    let received = put(&mut ari, &settlement, items[26], CHEST).await;
    assert_eq!(failures(&received), full);
    let received = put(&mut ari, &settlement, packs[1], CHEST).await;
    assert_eq!(failures(&received).len(), 0);
    let received = put(&mut ari, &settlement, packs[0], CHEST).await;
    assert_eq!(failures(&received), full);
    // What's in the pack doesn't count.
    let received = put(&mut ari, &settlement, items[26], packs[1]).await;
    assert_eq!(failures(&received).len(), 0);
    assert_eq!(stored(&settlement, CHEST).await.len(), 28);
}

/// The lists of what's in containers: which one, and what's there.
fn lists(received: &[Received]) -> Vec<(u32, Vec<u32>)> {
    let lists = events(received, CONTENTS).into_iter();
    let items = |it: &[u8]| {
        (0..word(it, 4) as usize)
            .map(|i| word(it, 8 + 8 * i))
            .collect()
    };
    lists.map(|it| (word(&it, 0), items(&it))).collect()
}

/// In the captures, items moved into packs in containers 595 times and out of them 529
/// times, and packs with something in them moved too. Whoever opened a container was told
/// what's in its packs as well, 571 of 579 times.
#[tokio::test]
async fn packs_in_it_can_be_used_like_others() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = [(PACK, 1), (APPLE, 5), (BREAD, 3), (BREAD, 1)];
    let [pack, apples, bread, crumb] = settlement.give("Ari", &items).await[..] else {
        unreachable!()
    };
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    put(&mut ari, &settlement, pack, CHEST).await;
    let received = put(&mut ari, &settlement, apples, pack).await;
    assert_eq!(failures(&received), []);
    assert_eq!(events(&received, CONTAINS), [words(&[apples, pack, 0, 0])]);
    settlement.server.wait(1);
    let received = ari.act(SPLIT, &[bread, pack, 1, 2]).await;
    let created = all(&received, CREATE_OBJECT);
    let inside = shown(&received, word(&created[0], 0));
    assert_eq!(inside.weenie_description.container_id.unwrap().0, pack);
    let loaf = inside.object_id.0;
    settlement.server.wait(1);
    ari.act(MERGE, &[crumb, loaf, 1]).await;
    assert_eq!(stored(&settlement, ari.id).await, [(BREAD, 1)]);
    let all_of_it = [(PACK, 1), (APPLE, 5), (BREAD, 3)];
    assert_eq!(stored(&settlement, CHEST).await, all_of_it);

    // Those who open it see all of that, also after a restart.
    let settlement = settlement.restarted();
    settlement.place(ari.id, FRONT).await;
    let (mut ari, _) = settlement.enter("Ari", ari.id).await;
    go_to_chest(&mut ari, &settlement).await;
    settlement.server.wait(1);
    let received = ari.act(USE, &[CHEST]).await;
    let expected = [(CHEST, vec![pack]), (pack, vec![apples, loaf])];
    assert_eq!(lists(&received), expected);
    for (item, container) in [(pack, CHEST), (apples, pack), (loaf, pack)] {
        let shown = shown(&received, item).weenie_description;
        assert_eq!(shown.container_id.unwrap().0, container);
    }
    let weighs = shown(&received, pack).weenie_description.burden;
    let received = take(&mut ari, &settlement, apples).await;
    assert_eq!(
        events(&received, CONTAINS),
        [words(&[apples, ari.id, 0, 0])]
    );

    // The whole pack comes with what's in it, and goes back like that.
    let received = take(&mut ari, &settlement, pack).await;
    assert_eq!(failures(&received), []);
    assert_eq!(lists(&received), [(pack, vec![loaf])]);
    assert_eq!(stored(&settlement, CHEST).await, []);
    assert_eq!(stored(&settlement, ari.id).await.len(), 4);
    assert!(weighs > Some(0));
    put(&mut ari, &settlement, apples, pack).await;
    let received = put(&mut ari, &settlement, pack, CHEST).await;
    assert_eq!(failures(&received), []);
    assert_eq!(stored(&settlement, CHEST).await, all_of_it);
    let received = take(&mut ari, &settlement, loaf).await;
    assert_eq!(failures(&received), []);
}

/// Retail refused such packs twice, with the same error as the items themselves.
#[tokio::test]
async fn packs_with_attuned_items_stay_with_their_owner() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let items = settlement
        .give("Ari", &[(PACK, 1), (PACK, 1), (LETTER, 1)])
        .await;
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    put(&mut ari, &settlement, items[1], CHEST).await;
    let attuned = [WeenieError::AttunedItem as u32];
    let received = put(&mut ari, &settlement, items[2], items[1]).await;
    assert_eq!(failures(&received), attuned);
    take(&mut ari, &settlement, items[1]).await;
    put(&mut ari, &settlement, items[2], items[0]).await;
    let received = put(&mut ari, &settlement, items[0], CHEST).await;
    assert_eq!(failures(&received), attuned);
    assert_eq!(stored(&settlement, CHEST).await, []);
}

/// The partner still sees them in the trade.
#[tokio::test]
async fn packs_with_offered_items_stay_with_their_owner() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    ari.act_on(ADD_GUEST, "Bo").await;
    let items = [(PACK, 1), (APPLE, 5), (PACK, 1), (BREAD, 1)];
    let [pack, apples, other, bread] = settlement.give("Ari", &items).await[..] else {
        unreachable!()
    };
    go_to_chest(&mut ari, &settlement).await;
    go_to_chest(&mut bo, &settlement).await;
    put(&mut ari, &settlement, apples, pack).await;
    put(&mut ari, &settlement, bread, other).await;
    open(&mut ari, &settlement).await;
    settlement.server.wait(1);
    ari.act(GameAction::TradeOpenTradeNegotiations as u32, &[bo.id])
        .await;
    let offered = GameEvent::TradeAddToTrade as u32;
    let received = ari.act(OFFER, &[apples, 0]).await;
    assert_eq!(events(&received, offered).len(), 1);
    assert_eq!(events(&bo.pushed(), offered).len(), 1);

    let before = settlement.store.list_items(ari.id).await.unwrap();
    let received = put(&mut ari, &settlement, pack, CHEST).await;
    let refused = [WeenieError::TradeItemBeingTraded as u32];
    assert_eq!(failures(&received), refused);
    assert_eq!(settlement.store.list_items(ari.id).await.unwrap(), before);
    assert_eq!(stored(&settlement, CHEST).await, []);
    // It's still offered, so nothing happens if that's done again.
    assert_eq!(all(&bo.pushed(), GAME_EVENT), Vec::<Vec<u8>>::new());
    assert_eq!(ari.act(OFFER, &[apples, 0]).await.len(), 0);

    // The player can still move it among their own, and store another pack.
    let received = take(&mut ari, &settlement, pack).await;
    assert_eq!(failures(&received), []);
    let received = put(&mut ari, &settlement, other, CHEST).await;
    assert_eq!(failures(&received), []);
    let there = [(PACK, 1), (BREAD, 1)];
    assert_eq!(stored(&settlement, CHEST).await, there);
}

#[tokio::test]
async fn guests_need_the_right_to_use_it() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let mut bo = settlement.visitor("Bo", ROAD).await;
    let apples = settlement.give("Bo", &[(APPLE, 5)]).await[0];
    ari.act_on(ADD_GUEST, "Bo").await;
    // Everyone can come in, but that doesn't open the chest.
    settlement.server.wait(1);
    ari.act(GameAction::HouseSetOpenHouseStatus as u32, &[1])
        .await;
    go_to_chest(&mut bo, &settlement).await;
    settlement.server.wait(1);
    let received = bo.act(USE, &[CHEST]).await;
    assert_eq!(
        (contents(&received), status(&received)),
        (None, vec![DENIED.into()])
    );
    // The sound comes last.
    let (kind, sound) = received.last().unwrap();
    assert_eq!((*kind, word(sound, 0)), (SOUND, CHEST));
    assert_eq!(word(sound, 4), Sound::OpenFailDueToLock as u32);
    assert_eq!(events(&received, USED).len(), 1);

    ari.pushed();
    let received = change(&mut ari, &settlement, "bo", true).await;
    // The two spaces are retail's.
    let granted = "You have granted Bo access to your home's storage.  This is denoted by  the asterisk next to their name in the guest list.";
    assert_eq!(texts(&received), [granted]);
    assert_eq!(all(&received, RESTRICTIONS).len(), 0, "retail sent none");
    // ACE's text
    let news = "Ari has granted you access to their house storage.";
    assert_eq!(texts(&bo.pushed()), [news]);
    let list = events(&ari.act(LIST, &[]).await, GameEvent::HouseUpdateHAR as u32);
    let list: asheron_rs::gameevents::HouseUpdateHAR = read(&list[0]);
    let mut guests = list.guest_list.guest_list.table.into_values();
    assert!(guests.next().unwrap().has_storage_permission);
    assert_eq!(open(&mut bo, &settlement).await, Some(vec![]));
    put(&mut bo, &settlement, apples, CHEST).await;
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 5)]);

    // Who loses the right can't take anything out, even if they still look into it.
    let received = change(&mut ari, &settlement, "Bo", false).await;
    let revoked = "Bo no longer has access to your house storage.";
    assert_eq!(texts(&received), [revoked]);
    let received = take(&mut bo, &settlement, apples).await;
    assert_eq!(failures(&received).len(), 1);
    assert_eq!(open(&mut bo, &settlement).await, None);
    assert_eq!(stored(&settlement, CHEST).await, [(APPLE, 5)]);
}

/// Apart from the text for removing all rights, these are ACE's.
#[tokio::test]
async fn rights_can_be_given_to_all_guests_and_to_new_ones() {
    let settlement = Settlement::new();
    settlement.add("Ari", "Alt", 1, ROAD).await;
    let mut ari = settlement.owner("Ari").await;
    settlement.add("Bo", "Bo", 1, ROAD).await;
    settlement.add("Cy", "Cy", 1, ROAD).await;
    let empty = "Your house guest list is empty.";
    let none = "Your house guests don't have storage access.";
    let every = "Your house guests already have access to your storage.";
    let has_house = |store: Vec<gromnie_server_core::ownership::OwnedHouse>| {
        let access = &store[0].access;
        (access.guests.len(), access.storage.len())
    };
    for (action, text, state) in [(ADD_ALL, empty, (0, 0)), (REMOVE_ALL, empty, (0, 0))] {
        settlement.server.wait(1);
        assert_eq!(texts(&ari.act(action, &[]).await), [text]);
        assert_eq!(
            has_house(settlement.store.owned_houses().await.unwrap()),
            state
        );
    }
    // This also makes them a guest.
    let received = change(&mut ari, &settlement, "Cy", true).await;
    assert_eq!(all(&received, RESTRICTIONS).len(), 1);
    settlement.server.wait(1);
    ari.act_on(ADD_GUEST, "Bo").await;
    for (action, text, state) in [
        (
            ADD_ALL,
            "You grant item storage permission to all your guests",
            (2, 2),
        ),
        (ADD_ALL, every, (2, 2)),
        (
            REMOVE_ALL,
            "You remove item storage permission from all your guests",
            (2, 0),
        ),
        (REMOVE_ALL, none, (2, 0)),
    ] {
        settlement.server.wait(1);
        assert_eq!(texts(&ari.act(action, &[]).await), [text]);
        assert_eq!(
            has_house(settlement.store.owned_houses().await.unwrap()),
            state
        );
    }
    for (name, allowed, text) in [
        ("Nobody", true, "Nobody not found"),
        (
            "Ari",
            true,
            "You have permanent access to your house storage.",
        ),
        (
            "Alt",
            true,
            "Alt already has access to your home's storage.",
        ),
        ("Bo", false, "Bo doesn't have access to your house storage."),
    ] {
        let received = change(&mut ari, &settlement, name, allowed).await;
        assert_eq!(texts(&received), [text]);
    }
    // Who isn't a guest anymore has no rights left either.
    change(&mut ari, &settlement, "Bo", true).await;
    settlement.server.wait(1);
    ari.act_on(REMOVE_GUEST, "Bo").await;
    settlement.server.wait(1);
    ari.act_on(ADD_GUEST, "Bo").await;
    assert_eq!(
        has_house(settlement.store.owned_houses().await.unwrap()),
        (2, 0)
    );
}

#[tokio::test]
async fn the_next_owner_does_not_get_what_the_last_one_stored() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let apples = settlement.give("Ari", &[(APPLE, 5)]).await[0];
    let (mut bo, price) = settlement.buyer("Bo", ROAD).await;
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    put(&mut ari, &settlement, apples, CHEST).await;
    settlement.server.wait(1);
    ari.act(ABANDON, &[]).await;
    // They still look into it, but it isn't theirs anymore.
    let received = take(&mut ari, &settlement, apples).await;
    assert_eq!(failures(&received).len(), 1);
    // Their client still shows it as open, so using it closes it first.
    let uses = [(1, vec![]), (0, vec![DENIED.to_string()])];
    for (closed, refused) in uses {
        settlement.server.wait(1);
        let received = ari.act(USE, &[CHEST]).await;
        assert_eq!(events(&received, CLOSED).len(), closed);
        assert_eq!(status(&received), refused);
    }

    bo.walk(&settlement, YARD.0, YARD.1).await;
    settlement.server.wait(1);
    assert!(bought(&bo.buy(CRYSTAL, &price).await));
    assert_eq!(stored(&settlement, CHEST).await, []);
    go_to_chest(&mut bo, &settlement).await;
    assert_eq!(open(&mut bo, &settlement).await, Some(vec![]));
}

const YARD: (u32, [f32; 3]) = (0xB2B3_001F, [86.0, 150.0, 116.0]);

#[tokio::test]
async fn examining_it_says_whose_it_is() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    go_to_chest(&mut ari, &settlement).await;
    let received = ari.act(EXAMINE, &[CHEST]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    let texts = info.string_properties.unwrap().table;
    assert_eq!(texts[&PropertyString::LongDesc], "Owned by Ari\n");
    let usage = "Use this item to open it and see its contents.";
    assert_eq!(texts[&PropertyString::Use], usage);
    open(&mut ari, &settlement).await;
    let received = ari.act(EXAMINE, &[CHEST]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    let texts = info.string_properties.unwrap().table;
    assert_eq!(texts[&PropertyString::Use], "Use this item to close it.");
}

#[tokio::test]
async fn examining_it_says_how_much_it_weighs_with_its_contents() {
    let settlement = Settlement::new();
    let mut ari = settlement.owner("Ari").await;
    let give = [(APPLE, 5), (PACK, 1), (BREAD, 3)];
    let [apples, pack, bread] = settlement.give("Ari", &give).await[..] else {
        unreachable!()
    };
    go_to_chest(&mut ari, &settlement).await;
    open(&mut ari, &settlement).await;
    assert_eq!(weight(&mut ari).await, 6000);
    put(&mut ari, &settlement, apples, CHEST).await;
    let with_apples = weight(&mut ari).await;
    let burden = |class| {
        let store = &settlement.store;
        async move { store.item_definitions(&[class]).await.unwrap()[0].burden }
    };
    let apples = 5 * burden(APPLE).await;
    assert_eq!(with_apples, 6000 + apples);
    // What's in a pack counts, too.
    put(&mut ari, &settlement, bread, pack).await;
    put(&mut ari, &settlement, pack, CHEST).await;
    let pack = burden(PACK).await + 3 * burden(BREAD).await;
    // Whoever may not use it can see that as well.
    let mut bo = settlement.visitor("Bo", FRONT).await;
    go_to_chest(&mut bo, &settlement).await;
    for visitor in [&mut ari, &mut bo] {
        assert_eq!(weight(visitor).await, 6000 + apples + pack);
    }
}

async fn weight(visitor: &mut Visitor) -> u32 {
    let received = visitor.act(EXAMINE, &[CHEST]).await;
    let info: ItemSetAppraiseInfo = read(&events(&received, EXAMINED)[0]);
    let numbers = info.int_properties.unwrap().table;
    numbers[&PropertyInt::EncumbranceVal].try_into().unwrap()
}
