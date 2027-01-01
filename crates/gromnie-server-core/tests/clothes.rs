//! Integration tests for what clothes do to a character's look. What they do to
//! the items is in `wearing.rs`.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{CharacterOptions2, EquipMask, GameAction, ItemType, Sound, WeenieError};
use asheron_rs::types::ObjDesc;
use common::items::{
    APPLE, CAP, CLOAK_SLOT, DAGGER, PANTS, PLAIN_CLOAK, SHIRT, Told, action, drop_item, give, put,
    shirt, tell, told, wear,
};
use common::looks::{
    BACK, CAP_MODEL, CHEST, CHOICE, CLOAK_MODEL, COWL, Choice, DRESSED, EMPTY, HEAD, LEG, NAKED,
    OBJ_DESC_EVENT, SHIRT_MODEL, all_parts, changed, create, look, server, shown, tables,
};
use common::trading::{accept, offer, open};
use common::vendors::{sell, vendor};
use common::*;
use gromnie_server_core::recipes::RecipeRecord;
use gromnie_server_core::store::{MemoryStore, Store};

const HAIR: (u8, u32) = (HEAD, 0x401);

/// Only with the shoes of `DRESSED`, so there's room for other clothes.
const SHOD: Choice = Choice {
    clothes: [NAKED[0], NAKED[1], NAKED[2], DRESSED.clothes[3]],
    ..DRESSED
};
const SHOE: (u8, u32) = (LEG, 0x804);

struct Dressing {
    server: Server,
    store: Arc<FlakyStore>,
    id: u32,
    player: Player,
    watcher: Player,
}

impl Dressing {
    async fn new(choice: Choice) -> Self {
        let (server, store) = server();
        Self::with(server, store, choice).await
    }

    async fn with(server: Server, store: Arc<FlakyStore>, choice: Choice) -> Self {
        let id = create(&server, "Bones", choice).await;
        let watcher = server.add("watcher", "Watcher").await;
        let mut player = server.enter("Bones", id).await;
        let mut watcher = server.enter("watcher", watcher).await;
        player.pushed();
        watcher.pushed();
        Self {
            server,
            store,
            id,
            player,
            watcher,
        }
    }

    async fn give(&self, class: u32) -> u32 {
        self.store.give("Bones", class, 1).await
    }

    /// Do something that changes the look. Returns the new one, which everyone has to
    /// see, and the number of the change.
    async fn change_look(&mut self, message: Vec<u8>) -> (ObjDesc, u16) {
        let own = changed(&self.player.send(message).await);
        assert_eq!(own.0, self.id);
        assert_eq!(changed(&self.watcher.pushed()), own);
        (own.1, own.2)
    }

    /// The same, but it returns only the parts that have something in them.
    async fn change(&mut self, message: Vec<u8>) -> (Vec<(u8, u32)>, u16) {
        let (look, number) = self.change_look(message).await;
        (shown(&look).0, number)
    }

    /// The same with all parts, in their order.
    async fn all_parts(&mut self, message: Vec<u8>) -> Vec<(u8, u32)> {
        sorted(&self.change_look(message).await.0)
    }

    /// The same for something that doesn't.
    async fn keep(&mut self, message: Vec<u8>) {
        let mut received = self.player.send(message).await;
        received.extend(self.watcher.pushed());
        assert!(!opcodes(&received).contains(&OBJ_DESC_EVENT));
    }
}

fn sorted(look: &ObjDesc) -> Vec<(u8, u32)> {
    let mut parts = all_parts(look);
    parts.sort();
    parts
}

#[tokio::test]
async fn everyone_sees_the_clothes_that_a_player_puts_on() {
    let mut test = Dressing::new(SHOD).await;
    let me = test.id;
    let [cap, shirt_id] = [test.give(CAP).await, test.give(SHIRT).await];

    let (parts, first) = test.change(wear(shirt_id, shirt())).await;
    assert_eq!(parts, [HAIR, (CHEST, SHIRT_MODEL), SHOE]);
    let (parts, second) = test.change(wear(cap, EquipMask::HEAD)).await;
    let with_both = [(CHEST, SHIRT_MODEL), (HEAD, CAP_MODEL), SHOE];
    assert_eq!((&parts[..], second), (&with_both[..], first + 1));
    // The same again changes nothing.
    test.keep(wear(cap, EquipMask::HEAD)).await;

    // It's still on after coming back, for everyone.
    test.player.log_off().await;
    test.server.wait(60);
    test.watcher.pushed();
    let mut player = test.server.log_in("Bones").await;
    let (own, _) = look(&player.enter(me).await, me);
    assert_eq!(shown(&own).0, with_both);
    assert_eq!(look(&test.watcher.pushed(), me).0, own);
    // Both have the color that the item has.
    let palettes = shown(&own).1;
    assert!(palettes.contains(&(0x9022, 40, 24)), "{palettes:x?}");
    assert!(palettes.contains(&(0x9014, 72, 8)), "{palettes:x?}");

    player.pushed();
    test.player = player;
    let (parts, _) = test.change(put(shirt_id, me, 0)).await;
    assert_eq!(parts, with_both[1..]);
    let (parts, _) = test.change(put(cap, me, 0)).await;
    assert_eq!(parts, [HAIR, SHOE]);
}

/// The option to show the helmet, `ShowYourHelmOrHeadGear` in ACE's `CharacterOption`.
fn show_helm(on: bool) -> Vec<u8> {
    let kind = GameAction::CharacterPlayerOptionChangedEvent;
    action(kind, &[0x2F, on.into()])
}

/// The same as part of all options at once.
fn show_helm_with_all(on: bool) -> Vec<u8> {
    let mut second = CharacterOptions2::from_bits_retain(0x0294_8700);
    second.set(CharacterOptions2::SHOW_HELM, on);
    // Flags for the second set, the first set, no spells, and the second set
    let data = [0x40, 0x50C4_A54A, 0, second.bits()];
    action(GameAction::CharacterCharacterOptionsEvent, &data)
}

#[tokio::test]
async fn players_can_hide_their_helmets() {
    let mut test = Dressing::new(DRESSED).await;
    let me = test.id;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    test.player.send(action(loaded.clone(), &[])).await;
    test.watcher.pushed();
    let cap = test.give(CAP).await;
    let [chest, leg] = [(CHEST, 0x802), (LEG, 0x804)];
    let bare = [HAIR, chest, leg];
    // The hat that they chose at creation counts, too.
    assert_eq!(test.change(show_helm(false)).await.0, bare);
    let items = test.store.inner.list_items(me).await.unwrap();
    let cowl = items.iter().find(|item| item.class == COWL).unwrap().id;
    assert_eq!(test.change(put(cowl, me, 0)).await.0, bare);
    assert_eq!(test.change(wear(cap, EquipMask::HEAD)).await.0, bare);
    test.keep(show_helm(false)).await;
    let capped = [chest, (HEAD, CAP_MODEL), leg];
    assert_eq!(test.change(show_helm(true)).await.0, capped);
    test.keep(show_helm_with_all(true)).await;
    assert_eq!(test.change(show_helm_with_all(false)).await.0, bare);

    // It's still hidden after coming back, for everyone.
    test.player.log_off().await;
    test.server.wait(60);
    test.watcher.pushed();
    let mut player = test.server.log_in("Bones").await;
    let (own, _) = look(&player.enter(me).await, me);
    assert_eq!(shown(&own).0, bare);
    assert_eq!(look(&test.watcher.pushed(), me).0, own);
    player.pushed();
    test.player = player;
    assert_eq!(test.change(show_helm(true)).await.0, capped);
}

/// The option to show the cloak, `ShowYourCloak` in ACE's `CharacterOption`.
fn show_cloak(on: bool) -> Vec<u8> {
    let kind = GameAction::CharacterPlayerOptionChangedEvent;
    action(kind, &[0x32, on.into()])
}

/// The same as part of all options at once.
fn show_cloak_with_all(on: bool) -> Vec<u8> {
    let mut second = CharacterOptions2::from_bits_retain(0x0294_8700);
    second.set(CharacterOptions2::SHOW_CLOAK, on);
    let data = [0x40, 0x50C4_A54A, 0, second.bits()];
    action(GameAction::CharacterCharacterOptionsEvent, &data)
}

#[tokio::test]
async fn players_can_hide_their_cloaks() {
    let mut test = Dressing::new(DRESSED).await;
    let me = test.id;
    test.player.log_off().await;
    test.server.wait(60);
    let store = &test.store.inner;
    let mut stats = store.get_stats(me).await.unwrap().unwrap();
    stats.level = 30;
    store.save_stats(me, &stats).await.unwrap();
    test.player = test.server.enter("Bones", me).await;
    let loaded = GameAction::CharacterLoginCompleteNotification;
    test.player.send(action(loaded.clone(), &[])).await;
    test.watcher.pushed();

    let cloak = test.give(PLAIN_CLOAK).await;
    let hat = (HEAD, 0x801);
    // Clients keep the model of a part until they hear of another one.
    let mut without = vec![(CHEST, 0x802), hat, (LEG, 0x804)];
    without.extend([29, 30, 31, 32, 33].map(|part| (part, EMPTY)));
    without.sort();
    let mut cloaked = without.clone();
    *cloaked.iter_mut().find(|(part, _)| *part == BACK).unwrap() = (BACK, CLOAK_MODEL);
    let put_on = wear(cloak, CLOAK_SLOT);
    assert_eq!(test.all_parts(put_on.clone()).await, cloaked);
    assert_eq!(test.all_parts(put(cloak, me, 0)).await, without);
    assert_eq!(test.all_parts(put_on).await, cloaked);
    assert_eq!(test.all_parts(show_cloak(false)).await, without);
    test.keep(show_cloak(false)).await;
    // The helmet has its own option.
    let bare = test.change(show_helm(false)).await.0;
    assert!(!bare.contains(&hat) && !bare.contains(&(BACK, CLOAK_MODEL)));
    let hatless = test.change(show_cloak(true)).await.0;
    assert!(!hatless.contains(&hat) && hatless.contains(&(BACK, CLOAK_MODEL)));
    test.change(show_helm(true)).await;
    test.keep(show_cloak_with_all(true)).await;
    assert_eq!(test.all_parts(show_cloak_with_all(false)).await, without);

    // It's still hidden after coming back, for everyone, and for those who come later.
    test.player.log_off().await;
    test.server.wait(60);
    test.watcher.pushed();
    let mut player = test.server.log_in("Bones").await;
    let (own, _) = look(&player.enter(me).await, me);
    assert_eq!(sorted(&own), without);
    assert_eq!(look(&test.watcher.pushed(), me).0, own);
    player.pushed();
    test.player = player;
    let late = test.server.add("late", "Late").await;
    let mut late_player = test.server.log_in("late").await;
    let mut received = late_player.enter(late).await;
    received.extend(late_player.send(action(loaded.clone(), &[])).await);
    assert_eq!(look(&received, me).0, own);
    test.player.pushed();
    test.watcher.pushed();
    assert_eq!(test.all_parts(show_cloak(true)).await, cloaked);
}

/// However it leaves the player, and wherever it comes from.
#[tokio::test]
async fn clothes_that_are_gone_arent_shown() {
    let mut buyer = vendor();
    let shop = buyer.shop.as_mut().unwrap();
    shop.kinds = ItemType::CLOTHING.bits();
    shop.max_value = 5000;
    let items = common::items::Test::with_npcs(vec![buyer]).await;
    items.store.inner.set_look_tables(tables()).unwrap();
    let common::items::Test { server, store, .. } = items;
    let mut test = Dressing::with(server, store, CHOICE).await;
    let watcher = test.store.find("Watcher").await;
    let caps = [test.give(CAP).await, test.give(CAP).await];
    let on = |cap| wear(cap, EquipMask::HEAD);

    assert_eq!(test.change(on(caps[0])).await.0, [(HEAD, CAP_MODEL)]);
    assert_eq!(test.change(drop_item(caps[0])).await.0, [HAIR]);
    assert_eq!(test.change(on(caps[0])).await.0, [(HEAD, CAP_MODEL)]);
    assert_eq!(test.change(give(watcher, caps[0], 1)).await.0, [HAIR]);
    assert_eq!(test.change(on(caps[1])).await.0, [(HEAD, CAP_MODEL)]);
    assert_eq!(test.change(sell(&[(caps[1], 1)])).await.0, [HAIR]);
    let left = test.store.inner.list_items(test.id).await.unwrap();
    assert!(left.iter().all(|item| !caps.contains(&item.id)));
}

#[tokio::test]
async fn clothes_that_a_recipe_uses_up_come_off() {
    let recipe = RecipeRecord {
        source: APPLE,
        target: CAP,
        source_used: 1,
        target_used: 1,
        result: APPLE,
        amount: 1,
        text: "It's stained.".into(),
        ..Default::default()
    };
    let items = MemoryStore::new().with_recipes(vec![recipe]);
    let items = common::items::Test::with_store(items).await;
    items.store.inner.set_look_tables(tables()).unwrap();
    let common::items::Test { server, store, .. } = items;
    let mut test = Dressing::with(server, store, CHOICE).await;
    let [apple, cap] = [test.give(APPLE).await, test.give(CAP).await];
    test.change(wear(cap, EquipMask::HEAD)).await;
    // It stays on until the clap is over.
    let use_on = action(GameAction::InventoryUseWithTargetEvent, &[apple, cap]);
    test.keep(use_on).await;
    let own = changed(&test.player.wake().await);
    assert_eq!((own.0, shown(&own.1).0), (test.id, vec![HAIR]));
    assert_eq!(changed(&test.watcher.pushed()), own);
}

#[tokio::test]
async fn only_worn_clothes_change_a_look() {
    let mut test = Dressing::new(CHOICE).await;
    let me = test.id;
    let [dagger, cap] = [test.give(DAGGER).await, test.give(CAP).await];
    test.keep(wear(dagger, EquipMask::MELEE_WEAPON)).await;
    test.keep(wear(cap, EquipMask::FEET)).await;
    test.keep(put(cap, me, 0)).await;
    test.keep(drop_item(cap)).await;
    test.keep(put(cap, me, 0)).await;
    // A move that isn't stored doesn't either.
    test.store.failing_moves.store(true, Ordering::Relaxed);
    test.keep(wear(cap, EquipMask::HEAD)).await;
}

/// Nothing changes if the server can't load what something looks like.
#[tokio::test]
async fn clothes_that_fail_to_load_cant_be_put_on() {
    let mut test = Dressing::new(SHOD).await;
    let cap = test.give(CAP).await;
    let on = || wear(cap, EquipMask::HEAD);
    let before = test.store.inner.list_items(test.id).await.unwrap();
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    let told = tell(&mut test.player, on()).await;
    assert_eq!(told, [Told::Refused(cap, WeenieError::ActionCancelled)]);
    assert!(test.watcher.pushed().is_empty());
    let items = test.store.inner.list_items(test.id).await.unwrap();
    assert_eq!(items, before);
    // It's not about a weapon, which has no clothing.
    let dagger = test.give(DAGGER).await;
    let told = tell(&mut test.player, wear(dagger, EquipMask::MELEE_WEAPON)).await;
    assert!(!told.contains(&Told::Refused(dagger, WeenieError::ActionCancelled)));
    test.watcher.pushed();
    test.store.failing_clothing.store(false, Ordering::Relaxed);
    assert_eq!(test.change(on()).await.0, [(HEAD, CAP_MODEL), SHOE]);
}

/// Everything that a look can go back to is loaded when the character enters.
#[tokio::test]
async fn clothes_come_off_without_loading_anything() {
    let mut test = Dressing::new(SHOD).await;
    let me = test.id;
    let cap = test.give(CAP).await;
    test.change(wear(cap, EquipMask::HEAD)).await;
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    test.store.failing_looks.store(true, Ordering::Relaxed);
    assert_eq!(test.change(put(cap, me, 0)).await.0, [HAIR, SHOE]);
    // The same clothes don't have to be loaded again either.
    test.change(wear(cap, EquipMask::HEAD)).await;
}

/// If the operator's import doesn't have them, nothing tries that again and again.
#[tokio::test]
async fn unknown_clothes_change_a_look_only_once() {
    let mut test = Dressing::new(SHOD).await;
    let [pants, apple] = [test.give(PANTS).await, test.give(APPLE).await];
    let trousers = EquipMask::ABDOMEN_UNDERWEAR
        | EquipMask::UPPER_LEGS_UNDERWEAR
        | EquipMask::LOWER_LEGS_UNDERWEAR;
    test.change(wear(pants, trousers)).await;
    test.keep(put(apple, test.id, 0)).await;
    test.keep(drop_item(apple)).await;
}

/// Those without a look wear things like everyone else.
#[tokio::test]
async fn characters_without_looks_wear_clothes_too() {
    let test = common::items::Test::new().await;
    let cap = test.give(CAP, 1).await;
    let mut ari = test.play().await;
    let received = ari.send(wear(cap, EquipMask::HEAD)).await;
    assert!(!opcodes(&received).contains(&OBJ_DESC_EVENT));
    let head = EquipMask::HEAD.bits();
    assert_eq!(told(&received)[0], Told::Wears(cap, head));
    let told = tell(&mut ari, put(cap, test.ari, 0)).await;
    assert_eq!(told[0], Told::Hears(test.ari, Sound::UnwieldObject));
    assert_eq!(told.len(), 5);
}

/// Whoever agrees last has the store swap the items, but both looks can change.
#[tokio::test]
async fn swapped_clothes_come_off() {
    for wearer_is_last in [false, true] {
        let mut test = Dressing::new(CHOICE).await;
        let watcher = test.store.find("Watcher").await;
        let cap = test.give(CAP).await;
        let on = test.change(wear(cap, EquipMask::HEAD)).await;
        assert_eq!(on.0, [(HEAD, CAP_MODEL)]);
        let started = told(&test.player.send(open(watcher)).await);
        let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
            panic!("{started:?}");
        };
        test.player.send(offer(cap)).await;
        test.watcher.pushed();
        test.server.wait(2);
        let agree = [accept(*stamp, &[cap], &[]), accept(*stamp, &[], &[cap])];
        let [wearer, other] = agree;
        let mut received = Vec::new();
        if wearer_is_last {
            test.watcher.send(other).await;
            received.extend(test.player.send(wearer).await);
        } else {
            test.player.send(wearer).await;
            test.watcher.send(other).await;
        }
        received.extend(test.player.pushed());
        let (id, look, _) = changed(&received);
        assert_eq!((id, shown(&look).0), (test.id, vec![HAIR]));
        assert_eq!(shown(&changed(&test.watcher.pushed()).1).0, [HAIR]);
        assert!(test.player.pushed().is_empty());
    }
}

/// How often a player was told about a look.
fn looks(received: &[Received]) -> usize {
    let opcodes = opcodes(received).into_iter();
    opcodes.filter(|opcode| *opcode == OBJ_DESC_EVENT).count()
}

impl Dressing {
    /// The player offers this to the watcher, who agrees. Returns what the player
    /// has to say.
    async fn offer(&mut self, item: u32) -> Vec<u8> {
        let watcher = self.store.find("Watcher").await;
        let started = told(&self.player.send(open(watcher)).await);
        let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
            panic!("{started:?}");
        };
        self.player.send(offer(item)).await;
        self.watcher.pushed();
        self.server.wait(2);
        self.watcher.send(accept(*stamp, &[], &[item])).await;
        self.player.pushed();
        accept(*stamp, &[item], &[])
    }
}

#[tokio::test]
async fn a_swapped_weapon_does_not_change_the_look() {
    let mut test = Dressing::new(CHOICE).await;
    let dagger = test.give(DAGGER).await;
    test.keep(wear(dagger, EquipMask::MELEE_WEAPON)).await;
    let agree = test.offer(dagger).await;
    test.keep(agree).await;
    let received = [test.player.pushed(), test.watcher.pushed()].concat();
    assert_eq!(looks(&received), 0);
    let left = test.store.inner.list_items(test.id).await.unwrap();
    assert!(left.iter().all(|item| item.id != dagger), "it was swapped");
}

/// A move of the player brings the news of the swap, so it also changes the look.
#[tokio::test]
async fn swapped_clothes_come_off_only_once() {
    let mut test = Dressing::new(CHOICE).await;
    let [cap, apple] = [test.give(CAP).await, test.give(APPLE).await];
    test.change(wear(cap, EquipMask::HEAD)).await;
    let agree = test.last_consent(cap).await;
    // The watcher agrees while the player's move is being stored.
    let moving = test.player.send(put(apple, test.id, 0));
    let moving = test.store.start_after(3, moving);
    let (mut received, ..) = interrupt(moving, test.watcher.send(agree)).await;
    received.extend(test.player.pushed());
    assert_eq!(looks(&received), 1);
    assert_eq!(shown(&changed(&received).1).0, [HAIR]);
    assert_eq!(looks(&test.watcher.pushed()), 1);
}

impl Dressing {
    /// The same as `offer`, but the player agrees first. Returns what the watcher
    /// has to say.
    async fn last_consent(&mut self, item: u32) -> Vec<u8> {
        let watcher = self.store.find("Watcher").await;
        let started = told(&self.player.send(open(watcher)).await);
        let Some(Told::TradeStarts(_, _, stamp)) = started.last() else {
            panic!("{started:?}");
        };
        self.player.send(offer(item)).await;
        self.server.wait(2);
        self.player.send(accept(*stamp, &[item], &[])).await;
        self.watcher.pushed();
        accept(*stamp, &[], &[item])
    }
}

/// The swap can happen at any time while the player's move uses the store. It's once
/// one that takes something off, and once one that has to load what it puts on.
#[tokio::test]
async fn nobody_sees_clothes_that_a_swap_just_took() {
    for (takes_off, uses) in [(true, 0..4), (false, 0..5)] {
        for uses in uses {
            let mut test = Dressing::new(CHOICE).await;
            let [cap, shirt_id] = [test.give(CAP).await, test.give(SHIRT).await];
            test.change(wear(cap, EquipMask::HEAD)).await;
            let mut message = wear(shirt_id, shirt());
            if takes_off {
                test.change(message).await;
                message = put(shirt_id, test.id, 0);
            }
            let agree = test.last_consent(cap).await;
            let moving = test.player.send(message);
            let moving = test.store.start_after(uses, moving);
            let agree = test.watcher.send(agree);
            let (mut received, _, waited) = interrupt(moving, agree).await;
            received.extend(test.player.pushed());
            let seen = test.watcher.pushed();
            // A move that the swap made outdated does nothing.
            let refused = Told::Refused(shirt_id, WeenieError::ActionCancelled);
            let mut others = received.clone();
            others.retain(|it| it.0 != OBJ_DESC_EVENT);
            let refused = told(&others).contains(&refused);
            let mut expected = vec![HAIR];
            if takes_off == refused {
                expected.insert(0, (CHEST, SHIRT_MODEL));
            }
            for received in [received, seen] {
                let all = received.iter().filter(|it| it.0 == OBJ_DESC_EVENT);
                let all: Vec<_> = all
                    .map(|it| shown(&changed(std::slice::from_ref(it)).1).0)
                    .collect();
                let mut last = all.last().unwrap().clone();
                last.sort_unstable();
                assert_eq!(last, expected, "{takes_off} after {uses} uses");
                let cap = (HEAD, CAP_MODEL);
                // If the swap had to wait, the player still had it.
                assert!(
                    waited || !all.concat().contains(&cap),
                    "{takes_off} after {uses} uses"
                );
            }
        }
    }
}

/// The player who loses them may not even be the one who agreed last.
#[tokio::test]
async fn swapped_clothes_come_off_without_the_store() {
    let mut test = Dressing::new(SHOD).await;
    let cap = test.give(CAP).await;
    test.change(wear(cap, EquipMask::HEAD)).await;
    let agree = test.last_consent(cap).await;
    test.watcher.send(agree).await;
    test.store.failing.store(true, Ordering::Relaxed);
    let own = changed(&test.player.pushed());
    assert_eq!(shown(&own.1).0, [HAIR, SHOE]);
    assert_eq!(changed(&test.watcher.pushed()), own);
}
