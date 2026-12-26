//! Integration tests for what clothes do to a character's look. What they do to
//! the items is in `wearing.rs`.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::{EquipMask, ItemType};
use common::items::{
    APPLE, CAP, DAGGER, PANTS, SHIRT, Told, drop_item, give, put, shirt, tell, told, wear,
};
use common::looks::{
    CAP_MODEL, CHEST, CHOICE, Choice, DRESSED, HEAD, LEG, OBJ_DESC_EVENT, SHIRT_MODEL, changed,
    create, look, server, shown, tables,
};
use common::trading::{accept, offer, open};
use common::vendors::{sell, vendor};
use common::*;
use gromnie_server_core::store::Store;

const HAIR: (u8, u32) = (HEAD, 0x401);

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

    /// Do something that changes the look. Returns the new parts, which everyone
    /// has to see, and the number of the change.
    async fn change(&mut self, message: Vec<u8>) -> (Vec<(u8, u32)>, u16) {
        let own = changed(&self.player.send(message).await);
        assert_eq!(own.0, self.id);
        assert_eq!(changed(&self.watcher.pushed()), own);
        (shown(&own.1).0, own.2)
    }

    /// The same for something that doesn't.
    async fn keep(&mut self, message: Vec<u8>) {
        let mut received = self.player.send(message).await;
        received.extend(self.watcher.pushed());
        assert!(!opcodes(&received).contains(&OBJ_DESC_EVENT));
    }
}

/// What the player chose at creation comes back when they take it off.
#[tokio::test]
async fn everyone_sees_the_clothes_that_a_player_puts_on() {
    let mut test = Dressing::new(DRESSED).await;
    let me = test.id;
    let [cap, shirt_id] = [test.give(CAP).await, test.give(SHIRT).await];
    let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];

    let (parts, first) = test.change(wear(shirt_id, shirt())).await;
    let with_shirt = [(CHEST, SHIRT_MODEL), chosen[1], chosen[2]];
    assert_eq!(parts, with_shirt);
    let (parts, second) = test.change(wear(cap, EquipMask::HEAD)).await;
    let with_both = [with_shirt[0], (HEAD, CAP_MODEL), chosen[2]];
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
    assert_eq!(parts, [chosen[0], with_both[1], chosen[2]]);
    let (parts, _) = test.change(put(cap, me, 0)).await;
    assert_eq!(parts, chosen);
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

/// Not knowing what something looks like doesn't keep anyone from wearing it.
#[tokio::test]
async fn clothes_can_be_worn_without_the_tables() {
    let mut test = Dressing::new(CHOICE).await;
    let cap = test.give(CAP).await;
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    test.keep(wear(cap, EquipMask::HEAD)).await;
    test.store.failing_clothing.store(false, Ordering::Relaxed);
    let me = test.id;
    // The next change to any item tries again.
    let dagger = test.give(DAGGER).await;
    let (parts, _) = test.change(put(dagger, me, 0)).await;
    assert_eq!(parts, [(HEAD, CAP_MODEL)]);
    test.store.failing_looks.store(true, Ordering::Relaxed);
    test.keep(put(cap, me, 0)).await;
    test.store.failing_looks.store(false, Ordering::Relaxed);
    assert_eq!(test.change(put(cap, me, 1)).await.0, [HAIR]);
    test.keep(put(cap, me, 0)).await;
    assert_eq!(
        test.change(wear(cap, EquipMask::HEAD)).await.0,
        [(HEAD, CAP_MODEL)]
    );
}

/// If the operator's import doesn't have them, nothing tries that again and again.
#[tokio::test]
async fn unknown_clothes_change_a_look_only_once() {
    let mut test = Dressing::new(DRESSED).await;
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
    assert_eq!(tell(&mut ari, put(cap, test.ari, 0)).await.len(), 4);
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
    test.watcher.send(agree).await;
    let mut received = moving.await;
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

/// The swap can also happen while the server loads the look for something else.
#[tokio::test]
async fn nobody_sees_clothes_that_a_swap_just_took() {
    for uses in 3..=5 {
        let mut test = Dressing::new(CHOICE).await;
        let [cap, shirt_id] = [test.give(CAP).await, test.give(SHIRT).await];
        test.change(wear(cap, EquipMask::HEAD)).await;
        test.change(wear(shirt_id, shirt())).await;
        let agree = test.last_consent(cap).await;
        let moving = test.player.send(put(shirt_id, test.id, 0));
        let moving = test.store.start_after(uses, moving);
        test.watcher.send(agree).await;
        let mut received = moving.await;
        received.extend(test.player.pushed());
        assert_eq!(looks(&received), 1, "after {uses} uses");
        assert_eq!(shown(&changed(&received).1).0, [HAIR]);
        assert_eq!(looks(&test.watcher.pushed()), 1);
    }
}

/// A store that fails right after the swap only delays that they come off. Nobody
/// sees a look without the other clothes meanwhile.
#[tokio::test]
async fn swapped_clothes_come_off_once_the_store_works_again() {
    for part in ["stats", "looks", "clothing"] {
        let mut test = Dressing::new(DRESSED).await;
        let cap = test.give(CAP).await;
        test.change(wear(cap, EquipMask::HEAD)).await;
        let agree = test.offer(cap).await;
        test.keep(agree).await;
        let store = test.store.clone();
        let failing = match part {
            "stats" => &store.failing,
            "looks" => &store.failing_looks,
            _ => &store.failing_clothing,
        };
        failing.store(true, Ordering::Relaxed);
        for _ in 0..2 {
            assert_eq!(looks(&test.player.pushed()), 0, "{part}");
            assert_eq!(looks(&test.watcher.pushed()), 0, "{part}");
            test.server.wait(10);
        }
        failing.store(false, Ordering::Relaxed);
        let received = test.player.pushed();
        assert_eq!(looks(&received), 1, "{part}");
        let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
        assert_eq!(shown(&changed(&received).1).0, chosen, "{part}");
        assert_eq!(looks(&test.watcher.pushed()), 1, "{part}");
        test.server.wait(10);
        assert_eq!(looks(&test.player.pushed()), 0, "{part}");
    }
}

/// Nobody sees a character without its other clothes because the store failed, and
/// the player doesn't have to do anything for the right look to come.
#[tokio::test]
async fn a_failing_store_undresses_nobody() {
    let mut test = Dressing::new(DRESSED).await;
    let me = test.id;
    let cap = test.give(CAP).await;
    let apple = test.give(APPLE).await;
    let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
    let with_cap = [chosen[0], (HEAD, CAP_MODEL), chosen[2]];
    let changes = [
        (wear(cap, EquipMask::HEAD), with_cap),
        (put(cap, me, 0), chosen),
    ];
    for (message, expected) in changes {
        test.store.failing_clothing.store(true, Ordering::Relaxed);
        test.keep(message).await;
        test.keep(put(apple, me, 0)).await;
        test.server.wait(10);
        assert_eq!(looks(&test.player.pushed()), 0);
        test.store.failing_clothing.store(false, Ordering::Relaxed);
        test.server.wait(10);
        let own = changed(&test.player.pushed());
        assert_eq!(shown(&own.1).0, expected);
        assert_eq!(changed(&test.watcher.pushed()), own);
        test.server.wait(10);
        assert_eq!(looks(&test.player.pushed()), 0);
    }
}

/// Someone has to look like something to enter, but the clothes come later.
#[tokio::test]
async fn clothes_that_failed_to_load_at_login_come_later() {
    let mut test = Dressing::new(DRESSED).await;
    test.player.log_off().await;
    test.server.wait(60);
    test.watcher.pushed();
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    let mut player = test.server.enter("Bones", test.id).await;
    assert_eq!(looks(&player.pushed()), 0);
    assert_eq!(shown(&look(&test.watcher.pushed(), test.id).0).0, [HAIR]);
    test.store.failing_clothing.store(false, Ordering::Relaxed);
    test.server.wait(10);
    let own = changed(&player.pushed());
    let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
    assert_eq!(shown(&own.1).0, chosen);
    assert_eq!(changed(&test.watcher.pushed()), own);
}

/// The same if the server can't even load what the player could choose from.
#[tokio::test]
async fn a_look_that_failed_to_load_at_login_comes_later() {
    let mut test = Dressing::new(DRESSED).await;
    test.player.log_off().await;
    test.server.wait(60);
    test.watcher.pushed();
    test.store.failing_looks.store(true, Ordering::Relaxed);
    let mut player = test.server.enter("Bones", test.id).await;
    assert_eq!(looks(&player.pushed()), 0);
    assert_eq!(shown(&look(&test.watcher.pushed(), test.id).0).0, []);
    test.store.failing_looks.store(false, Ordering::Relaxed);
    test.server.wait(10);
    let own = changed(&player.pushed());
    let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
    assert_eq!(shown(&own.1).0, chosen);
    assert_eq!(changed(&test.watcher.pushed()), own);
    test.server.wait(10);
    assert_eq!(looks(&player.pushed()), 0);
}

/// Hosts often stop waiting for a push, to do something else and wait again.
#[tokio::test]
async fn a_slow_store_only_delays_a_late_look() {
    let mut test = Dressing::new(DRESSED).await;
    let cap = test.give(CAP).await;
    test.change(wear(cap, EquipMask::HEAD)).await;
    let agree = test.offer(cap).await;
    test.keep(agree).await;
    // The other news doesn't wait for it.
    test.store.stick_after(Some(0));
    assert!(test.player.pushed().is_empty());
    test.watcher.send(talk("hello")).await;
    assert_eq!(test.player.pushed().len(), 1);
    // Each time, the store only gets one thing done.
    let mut received = Vec::new();
    for _ in 0..5 {
        test.store.stick_after(Some(1));
        received.extend(test.player.pushed());
    }
    test.store.stick_after(None);
    assert_eq!(looks(&received), 1);
    let chosen = [(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)];
    assert_eq!(shown(&changed(&received).1).0, chosen);
    assert_eq!(looks(&test.watcher.pushed()), 1);
}

/// What the player puts on while a look loads is on in what everyone sees.
#[tokio::test]
async fn a_late_look_has_the_latest_clothes() {
    let mut test = Dressing::new(CHOICE).await;
    let [cap, shirt_id] = [test.give(CAP).await, test.give(SHIRT).await];
    test.change(wear(cap, EquipMask::HEAD)).await;
    let agree = test.offer(cap).await;
    test.keep(agree).await;
    test.store.stick_after(Some(1));
    assert_eq!(looks(&test.player.pushed()), 0);
    test.store.stick_after(None);
    let (parts, _) = test.change(wear(shirt_id, shirt())).await;
    assert_eq!(parts, [HAIR, (CHEST, SHIRT_MODEL)]);
    test.server.wait(10);
    let received = [test.player.pushed(), test.watcher.pushed()].concat();
    assert_eq!(looks(&received), 0);
}

/// Whatever the client sends meanwhile, the store isn't asked again and again.
#[tokio::test]
async fn a_failing_store_is_not_asked_for_a_look_all_the_time() {
    let mut test = Dressing::new(CHOICE).await;
    let cap = test.give(CAP).await;
    test.change(wear(cap, EquipMask::HEAD)).await;
    let agree = test.offer(cap).await;
    test.keep(agree).await;
    test.store.failing_looks.store(true, Ordering::Relaxed);
    for _ in 0..5 {
        test.player.pushed();
    }
    assert_eq!(
        test.player.log().matches("STORE_ERROR look_table").count(),
        1
    );
}
