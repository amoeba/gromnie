//! Running an allegiance: its officers, and what they can do.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::allegiance::*;
use common::*;

const QUERY_NAME: u32 = 0x30;
const CLEAR_NAME: u32 = 0x31;
const SET_NAME: u32 = 0x33;
const SET_OFFICER: u32 = 0x3B;
const SET_TITLE: u32 = 0x3C;
const LIST_TITLES: u32 = 0x3D;
const CLEAR_TITLES: u32 = 0x3E;
const LOCK: u32 = 0x3F;
const APPROVE: u32 = 0x40;
const GAG: u32 = 0x41;
const SET_MOTD: u32 = 0x254;
const QUERY_MOTD: u32 = 0x255;
const CLEAR_MOTD: u32 = 0x256;
const BOOT: u32 = 0x277;
const CHAT_BOOT: u32 = 0x2A0;
const BAN: u32 = 0x2A1;
const UNBAN: u32 = 0x2A2;
const LIST_BANS: u32 = 0x2A3;
const REMOVE_OFFICER: u32 = 0x2A5;
const LIST_OFFICERS: u32 = 0x2A6;
const CLEAR_OFFICERS: u32 = 0x2A7;

const ALLEGIANCE_BROADCAST: u32 = 0x0200_0000;

const SPEAKER: u32 = 1;
const SENESCHAL: u32 = 2;
const CASTELLAN: u32 = 3;

const UNLOCK_IT: u32 = 1;
const LOCK_IT: u32 = 2;
const TOGGLE_LOCK: u32 = 3;
const CHECK_LOCK: u32 = 4;
const SHOW_APPROVED: u32 = 5;
const CLEAR_APPROVED: u32 = 6;

const NO_AUTHORITY: &str = "You don't have the authority to do that.";
const NOT_A_MEMBER: &str = "That player isn't in your allegiance.";
const NOT_SAVED: &str = "Couldn't save that. Try again later.";
const TOO_OFTEN: &str = "You can't do that so often. Try again later.";

fn named(name: &str) -> Vec<u8> {
    string_bytes(name)
}

fn named_with(name: &str, value: u32) -> Vec<u8> {
    [string_bytes(name), words(&[value])].concat()
}

impl Player {
    /// Send an action, and return the texts in answer to it.
    async fn order(&mut self, server: &Server, action: u32, data: &[u8]) -> Vec<String> {
        server.wait(60); // Orders are limited, but that's for another test.
        texts(&self.send(game_action(action, data)).await)
    }

    async fn promote(&mut self, server: &Server, name: &str, level: u32) -> Vec<String> {
        self.order(server, SET_OFFICER, &named_with(name, level))
            .await
    }
}

/// An allegiance with a line of members: each one's patron is the next one, and
/// the last one is the monarch.
async fn line(server: &Server, count: u8) -> (Vec<Player>, Vec<u32>) {
    let (mut players, ids) = crowd(server, count).await;
    for index in 1..players.len() {
        let (below, above) = players.split_at_mut(index);
        sworn(&mut below[index - 1], &mut above[0], ids[index]).await;
    }
    quiet(&mut players);
    (players, ids)
}

/// An allegiance whose monarch, the first one, has all others as vassals.
async fn court(server: &Server, count: u8) -> (Vec<Player>, Vec<u32>) {
    let (mut players, ids) = crowd(server, count).await;
    let (monarch, vassals) = players.split_first_mut().unwrap();
    for vassal in vassals {
        sworn(vassal, monarch, ids[0]).await;
    }
    quiet(&mut players);
    (players, ids)
}

/// Try to swear. Returns why not, if it's refused right away.
async fn refused(vassal: &mut Player, patron: &mut Player, patron_id: u32) -> Vec<String> {
    let told = texts(&vassal.swear(patron_id).await);
    assert!(requests(&patron.pushed()).is_empty());
    told
}

#[tokio::test]
async fn officers_get_the_powers_of_their_rank_and_lose_them_again() {
    let server = Server::new();
    let (mut players, _) = court(&server, 3).await;
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    let motd = named("Be nice");
    assert_eq!(b.order(&server, SET_MOTD, &motd).await, [NO_AUTHORITY]);
    let told = monarch.promote(&server, "char B", SPEAKER).await;
    assert_eq!(told, ["Char b is now Speaker."]);
    assert_eq!(
        texts(&b.pushed()),
        ["You are now Speaker of your allegiance."]
    );
    let told = b.order(&server, SET_MOTD, &motd).await;
    assert_eq!(told, ["Your message of the day has been set."]);
    let told = c.order(&server, QUERY_MOTD, &[]).await;
    assert_eq!(told, ["\"Be nice\" -- Char b"]);
    let told = c.order(&server, LIST_OFFICERS, &[]).await;
    assert_eq!(
        told,
        ["Allegiance officers:\nChar a (Monarch)\nChar b (Speaker)"]
    );

    let data = named("Char b");
    let told = monarch.order(&server, REMOVE_OFFICER, &data).await;
    assert_eq!(told, ["Char b isn't an officer anymore."]);
    assert_eq!(
        texts(&b.pushed()),
        ["You aren't an officer of your allegiance anymore."]
    );
    for order in [SET_MOTD, CLEAR_MOTD] {
        assert_eq!(b.order(&server, order, &motd).await, [NO_AUTHORITY]);
    }

    // All at once, too
    monarch.promote(&server, "Char b", CASTELLAN).await;
    monarch.promote(&server, "Char c", SPEAKER).await;
    quiet(&mut players);
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    let told = b.order(&server, CLEAR_OFFICERS, &[]).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = monarch.order(&server, CLEAR_OFFICERS, &[]).await;
    assert_eq!(told, ["There are no more officers."]);
    for player in [b, c] {
        let told = player.order(&server, CLEAR_MOTD, &[]).await;
        assert!(told.contains(&NO_AUTHORITY.to_string()));
    }
}

#[tokio::test]
async fn nobody_has_power_over_equals_and_superiors() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 6).await;
    let levels = [CASTELLAN, CASTELLAN, SENESCHAL, SENESCHAL, SPEAKER];
    for (name, level) in ["b", "c", "d", "e", "f"].iter().zip(levels) {
        let name = format!("Char {name}");
        players[0].promote(&server, &name, level).await;
    }
    quiet(&mut players);
    let officers = players[0].order(&server, LIST_OFFICERS, &[]).await;
    let before = oaths(&*server.store).await;
    for (actor, targets) in [(1, "abc"), (3, "abcde"), (5, "abcdef")] {
        for target in targets.chars() {
            let name = format!("Char {target}");
            let orders = [
                (SET_OFFICER, named_with(&name, SPEAKER)),
                (SET_OFFICER, named_with(&name, CASTELLAN)),
                (REMOVE_OFFICER, named(&name)),
                (GAG, named_with(&name, 1)),
                (GAG, named_with(&name, 0)),
                (CHAT_BOOT, [named(&name), named("because")].concat()),
                (BOOT, named_with(&name, 0)),
                (BOOT, named_with(&name, 1)),
                (BAN, named(&name)),
            ];
            for (order, data) in orders {
                let told = players[actor].order(&server, order, &data).await;
                assert_eq!(told, [NO_AUTHORITY], "{actor} {order:x} {target}");
            }
        }
    }
    // A seneschal only makes speakers, and the monarch can't be made less.
    let told = players[3].promote(&server, "Char f", SENESCHAL).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = players[0].promote(&server, "Char a", SPEAKER).await;
    assert_eq!(told, [NO_AUTHORITY]);
    for level in [0, 4, u32::MAX] {
        let told = players[0].promote(&server, "Char f", level).await;
        assert_eq!(told, ["That isn't a level. Officers have level 1, 2 or 3."]);
    }
    assert_eq!(
        players[0].order(&server, LIST_OFFICERS, &[]).await,
        officers
    );
    assert_eq!(oaths(&*server.store).await, before);
    assert_eq!(before.len(), ids.len() - 1);
}

#[tokio::test]
async fn an_allegiance_has_twelve_officers_at_most() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 11).await;
    for account in ["l", "m", "n"] {
        let id = server.add(account, &format!("Char {account}")).await;
        let mut player = server.enter(account, id).await;
        sworn(&mut player, &mut players[1], ids[1]).await;
        players.push(player);
    }
    for index in 1..=12u8 {
        let name = format!("Char {}", char::from(b'a' + index));
        let told = players[0].promote(&server, &name, SPEAKER).await;
        assert!(told.iter().any(|t| t.contains("is now")), "{told:?}");
    }
    let told = players[0].promote(&server, "Char n", SPEAKER).await;
    assert_eq!(told, ["Your allegiance can't have any more officers."]);
    // Changing one that there is doesn't need another place.
    let told = players[0].promote(&server, "Char b", SENESCHAL).await;
    assert_eq!(told, ["Char b is now Seneschal."]);
}

#[tokio::test]
async fn powers_end_with_the_membership_and_do_not_come_back() {
    let server = Server::new();
    let (mut players, ids) = line(&server, 3).await;
    let [a, b, c] = &mut players[..] else {
        unreachable!()
    };
    c.promote(&server, "Char a", CASTELLAN).await;
    a.pushed();
    // The officer's patron leaves, and takes the officer along.
    b.break_from(ids[2]).await;
    a.pushed();
    let told = a.order(&server, SET_MOTD, &named("Mine now")).await;
    assert_eq!(told, [NO_AUTHORITY], "in the new allegiance");
    server.wait(60);
    sworn(b, c, ids[2]).await;
    a.pushed();
    let told = a.order(&server, SET_MOTD, &named("Mine again")).await;
    assert_eq!(told, [NO_AUTHORITY]);

    // The same if the world ends right after the store ended the oath.
    c.promote(&server, "Char a", CASTELLAN).await;
    drop(players);
    let ended = server.store.break_oath(ids[1], ids[2]).await;
    assert!(ended.unwrap());
    let server = Server::with_store(server.store.clone());
    let mut b = server.enter("b", ids[1]).await;
    let mut c = server.enter("c", ids[2]).await;
    sworn(&mut b, &mut c, ids[2]).await;
    drop((b, c));
    let server = Server::with_store(server.store.clone());
    let mut a = server.enter("a", ids[0]).await;
    let told = a.order(&server, SET_MOTD, &named("Mine again")).await;
    assert_eq!(told, [NO_AUTHORITY]);
}

#[tokio::test]
async fn a_monarch_who_swears_gives_everything_up() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    let [a, b, c] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    b.promote(&server, "Char a", CASTELLAN).await;
    b.order(&server, SET_NAME, &named("The Old Ones")).await;
    b.order(&server, SET_MOTD, &named("Old news")).await;
    b.pushed();
    sworn(b, c, ids[2]).await;
    a.pushed();
    let told = a.order(&server, SET_MOTD, &named("Mine")).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = a.order(&server, QUERY_MOTD, &[]).await;
    assert_eq!(told, ["Your allegiance has no message of the day."]);
    // The name is free again.
    let told = c.order(&server, SET_NAME, &named("The Old Ones")).await;
    assert_eq!(told, ["Your allegiance is called The Old Ones now."]);
    // It isn't theirs again after leaving, either.
    b.break_from(ids[2]).await;
    a.pushed();
    let told = b.order(&server, QUERY_NAME, &[]).await;
    assert_eq!(told, ["Your allegiance has no name."]);
    let told = a.order(&server, SET_MOTD, &named("Mine")).await;
    assert_eq!(told, [NO_AUTHORITY]);
}

#[tokio::test]
async fn allegiances_have_names() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 4).await;
    let [a, b, c, d] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(c, d, ids[3]).await;
    for player in [&mut *a, &mut *b, &mut *d] {
        player.pushed();
    }
    for name in ["", "   ", "Le$$", "A\nB", "Two  Spaces", &"a".repeat(41)] {
        let told = b.order(&server, SET_NAME, &named(name)).await;
        let rules = "Allegiance names have up to 40 letters, spaces, - and '.";
        assert_eq!(told, [rules], "{name:?}");
    }
    let told = b.send(game_action(SET_NAME, &named("Knights of Ni"))).await;
    assert_eq!(
        texts(&told),
        ["Your allegiance is called Knights of Ni now."]
    );
    assert_eq!(update(&told).title, "Knights of Ni");
    assert_eq!(update(&a.pushed()).title, "Knights of Ni");
    let told = a.order(&server, QUERY_NAME, &[]).await;
    assert_eq!(told, ["Your allegiance is called Knights of Ni."]);

    let told = d.order(&server, SET_NAME, &named("knights of NI")).await;
    assert_eq!(told, ["That name is in use."]);
    let told = b.order(&server, SET_NAME, &named("Knights of Ni")).await;
    assert_eq!(told, ["That's the name already."]);
    let once = "You can only do that once per day.";
    let told = b.order(&server, SET_NAME, &named("Others")).await;
    assert_eq!(told, [once]);
    let told = b.order(&server, CLEAR_NAME, &[]).await;
    assert_eq!(told, ["Your allegiance has no name anymore."]);
    let told = b.order(&server, SET_NAME, &named("Others")).await;
    assert_eq!(told, [once], "clearing it doesn't help");
    // Nor does starting over.
    a.break_from(ids[1]).await;
    server.wait(60);
    b.pushed();
    sworn(a, b, ids[1]).await;
    let told = b.order(&server, SET_NAME, &named("Others")).await;
    assert!(told.contains(&once.to_string()), "{told:?}");
    server.wait(24 * 60 * 60);
    let told = b.order(&server, SET_NAME, &named("Others")).await;
    assert_eq!(told, ["Your allegiance is called Others now."]);
}

#[tokio::test]
async fn the_message_of_the_day_greets_members() {
    let server = Server::new();
    let (mut players, ids) = line(&server, 2).await;
    let told = players[1]
        .order(&server, SET_MOTD, &named("two\nlines"))
        .await;
    assert_eq!(told, ["That message can't be shown."]);
    players[1]
        .order(&server, SET_MOTD, &named("Meet at noon"))
        .await;
    drop(players);
    let server = Server::with_store(server.store.clone());
    let mut a = server.log_in("a").await;
    let received = a.enter(ids[0]).await;
    let motd = "\"Meet at noon\" -- Char b";
    assert_eq!(texts(&received).last().unwrap(), motd);
    let mut b = server.enter("b", ids[1]).await;
    let told = b.order(&server, CLEAR_MOTD, &[]).await;
    assert_eq!(told, ["Your allegiance has no message of the day anymore."]);
    a.log_off().await;
    let told = texts(&a.enter(ids[0]).await);
    assert!(!told.iter().any(|text| text.contains("noon")));
}

#[tokio::test]
async fn the_message_of_the_day_waits_for_the_store() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, ids) = line(&server, 2).await;
    let text = named("Meet at noon");
    players[1].order(&server, SET_MOTD, &text).await;
    drop(players);
    let server = Server::with_store(store.clone());
    store.failing_oaths.store(true, Ordering::Relaxed);
    let motd = "\"Meet at noon\" -- Char b".to_string();
    let mut a = server.log_in("a").await;
    let mut b = server.log_in("b").await;
    for (player, id) in [(&mut a, ids[0]), (&mut b, ids[1])] {
        assert!(!texts(&player.enter(id).await).contains(&motd));
    }
    store.failing_oaths.store(false, Ordering::Relaxed);
    // One asks, and the other is told without asking.
    let request = || game_action(UPDATE_REQUEST, &words(&[1]));
    assert_eq!(texts(&a.send(request()).await).concat(), motd);
    assert_eq!(texts(&b.pushed()).concat(), motd);
    // Once is enough.
    for player in [&mut a, &mut b] {
        assert_eq!(texts(&player.send(request()).await), [""; 0]);
    }
}

#[tokio::test]
async fn officer_titles_can_be_changed() {
    let server = Server::new();
    let (mut players, _) = court(&server, 3).await;
    let [monarch, b, _] = &mut players[..] else {
        unreachable!()
    };
    monarch.promote(&server, "Char b", SENESCHAL).await;
    b.pushed();
    let title = |level: u32, title: &str| [words(&[level]), named(title)].concat();
    let told = b.order(&server, SET_TITLE, &title(1, "Herald")).await;
    assert_eq!(told, [NO_AUTHORITY]);
    for bad in ["", "<b>", &"a".repeat(21)] {
        let told = monarch.order(&server, SET_TITLE, &title(1, bad)).await;
        let rules = "Officer titles have up to 20 letters, spaces, - and '.";
        assert_eq!(told, [rules]);
    }
    for level in [0, 4, u32::MAX] {
        let told = monarch
            .order(&server, SET_TITLE, &title(level, "Herald"))
            .await;
        assert_eq!(told, ["That isn't a level. Officers have level 1, 2 or 3."]);
    }
    let told = monarch.order(&server, SET_TITLE, &title(2, "Herald")).await;
    assert_eq!(told, ["Officers of level 2 are called Herald now."]);
    let told = b.order(&server, LIST_TITLES, &[]).await;
    assert_eq!(
        told,
        ["Allegiance officer titles:\n1. Speaker\n2. Herald\n3. Castellan"]
    );
    let told = b.order(&server, LIST_OFFICERS, &[]).await;
    assert!(told[0].ends_with("Char b (Herald)"));
    let told = monarch.order(&server, CLEAR_TITLES, &[]).await;
    assert_eq!(told, ["All officer titles are the usual ones again."]);
    let told = b.order(&server, LIST_TITLES, &[]).await;
    assert!(told[0].contains("2. Seneschal"));
}

#[tokio::test]
async fn a_gagged_member_neither_speaks_nor_hears() {
    let server = Server::new();
    let (mut players, _) = court(&server, 3).await;
    let room = players[0].profile().await.room;
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    monarch.promote(&server, "Char b", SPEAKER).await;
    let told = b.order(&server, GAG, &named_with("Char c", 1)).await;
    let told = told.last().unwrap();
    assert_eq!(told, "Char c is gagged in allegiance chat for 5 minutes.");
    assert_eq!(
        texts(&c.pushed()),
        ["You are gagged in allegiance chat for 5 minutes."]
    );
    let told = b.order(&server, GAG, &named_with("Char c", 1)).await;
    assert_eq!(told, ["That player is gagged already."]);

    let said = c.say(room, "Can you hear me?").await;
    assert_eq!(texts(&said), ["You can't talk in that channel."]);
    assert!(heard(&monarch.pushed()).is_empty());
    monarch.say(room, "No").await;
    assert_eq!(heard(&b.pushed()).len(), 1);
    assert!(heard(&c.pushed()).is_empty());

    // Logging in again doesn't help, and time does.
    c.log_off().await;
    let id = server.store.list_characters("c").await.unwrap()[0].id;
    c.enter(id).await;
    assert!(heard(&c.say(room, "Hello?").await).is_empty());
    server.wait(299 - 60 - 5); // Logging off takes 5.
    server.world.expire(server.now());
    assert!(heard(&c.say(room, "Hello?").await).is_empty());
    server.wait(1);
    server.world.expire(server.now());
    assert_eq!(heard(&c.say(room, "Hello!").await).len(), 1);

    // So does an officer.
    b.pushed();
    b.order(&server, GAG, &named_with("Char c", 1)).await;
    c.pushed();
    let told = b.order(&server, GAG, &named_with("Char c", 0)).await;
    assert_eq!(told, ["Char c isn't gagged in allegiance chat anymore."]);
    assert_eq!(
        texts(&c.pushed()),
        ["You aren't gagged in allegiance chat anymore."]
    );
    assert_eq!(heard(&c.say(room, "Thanks").await).len(), 1);
    let told = b.order(&server, GAG, &named_with("Char c", 0)).await;
    assert_eq!(told, ["That player isn't gagged."]);
}

#[tokio::test]
async fn a_gag_that_is_over_does_not_come_back_with_a_restart() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 2).await;
    let gag = named_with("Char b", 1);
    players[0].order(&server, GAG, &gag).await;
    drop(players);
    let now = server.now() as u64;
    let server = Server::with_store(server.store.clone());
    server.wait(now - server.now() as u64 + 300);
    let mut b = server.enter("b", ids[1]).await;
    let room = b.profile().await.room;
    assert_eq!(heard(&b.say(room, "Hello").await).len(), 1);
}

#[tokio::test]
async fn a_gag_that_is_over_does_not_come_back_with_a_store_failure() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, _) = court(&server, 2).await;
    let [monarch, b] = &mut players[..] else {
        unreachable!()
    };
    let room = monarch.profile().await.room;
    monarch.order(&server, GAG, &named_with("Char b", 1)).await;
    server.wait(300);
    server.world.expire(server.now());
    store.failing.store(true, Ordering::Relaxed);
    monarch.order(&server, LOCK, &words(&[LOCK_IT])).await;
    store.failing.store(false, Ordering::Relaxed);
    monarch.info("Char b").await;
    assert_eq!(heard(&b.say(room, "Hello").await).len(), 1);
}

#[tokio::test]
async fn a_gag_covers_all_channels_of_the_allegiance() {
    let server = Server::new();
    let (mut players, _) = line(&server, 4).await;
    // The second one from below has all kinds of relatives.
    let gag = named_with("Char b", 1);
    players[3].order(&server, GAG, &gag).await;
    quiet(&mut players);
    for channel in [VASSALS, PATRON, MONARCH, CO_VASSALS] {
        let told = players[1].broadcast(channel, "Hey").await;
        assert_eq!(texts(&told), ["You can't talk in that channel."]);
    }
    for index in [0, 2, 3] {
        assert_eq!(broadcasts(&players[index].pushed()), []);
    }
    players[0].broadcast(PATRON, "Hey").await;
    players[2].broadcast(VASSALS, "Hey").await;
    assert_eq!(broadcasts(&players[1].pushed()), []);
}

#[tokio::test]
async fn leaving_and_coming_back_does_not_end_a_gag() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 3).await;
    let room = players[0].profile().await.room;
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    monarch.order(&server, GAG, &named_with("Char b", 1)).await;
    b.break_from(ids[0]).await;
    monarch.pushed();
    sworn(b, monarch, ids[0]).await;
    c.pushed();
    b.say(room, "Ha").await;
    assert!(heard(&c.pushed()).is_empty());
}

#[tokio::test]
async fn someone_booted_from_chat_can_only_rejoin_themselves() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 3).await;
    let room = players[0].profile().await.room;
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    let data = [named("Char c"), named("too loud")].concat();
    let told = b.order(&server, CHAT_BOOT, &data).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = monarch.order(&server, CHAT_BOOT, &data).await;
    assert_eq!(told, ["Char c is booted from allegiance chat."]);
    let received = c.pushed();
    assert_eq!(
        texts(&received),
        [
            "You have been booted from your allegiance chat room. Use \"@allegiance chat on\" to rejoin."
        ],
        "without the reason, because that would be a way around squelches"
    );
    let left = [words(&[0x51C]), string_bytes("Allegiance")].concat();
    assert_eq!(events(&received, ERROR_WITH_STRING), [left]);
    b.say(room, "Finally").await;
    assert!(heard(&c.pushed()).is_empty());
    // They can't talk either, whatever their client sends.
    b.pushed();
    let said = c.say(room, "Hey!").await;
    assert_eq!(texts(&said), ["You can't talk in that channel."]);
    assert!(heard(&b.pushed()).is_empty());
    let told = monarch.order(&server, CHAT_BOOT, &data).await;
    assert_eq!(told, ["That player isn't in allegiance chat."]);
    // Clients also send all options when something else changes. This one still
    // has the one to listen on.
    let options = words(&[0x40, 0x4000_0000, 0, 0]);
    c.send(game_action(0xA1, &[])).await; // Done loading
    c.send(game_action(0x1A1, &options)).await;
    b.say(room, "Really?").await;
    assert!(heard(&c.pushed()).is_empty());
    // Logging in again doesn't help either, even if the server restarts.
    drop(players.pop());
    let server = Server::with_store(server.store.clone());
    let mut c = server.enter("c", ids[2]).await;
    let mut b = server.enter("b", ids[1]).await;
    c.pushed();
    b.say(room, "Gone?").await;
    assert!(heard(&c.pushed()).is_empty());
    c.option(LISTEN, true).await;
    b.say(room, "Oh no").await;
    assert_eq!(heard(&c.pushed()).len(), 1);
    assert_eq!(heard(&c.say(room, "Sorry").await).len(), 1);
}

#[tokio::test]
async fn officers_can_talk_to_the_whole_allegiance() {
    let server = Server::new();
    let (mut players, _) = line(&server, 4).await;
    let mut outsider = {
        let id = server.add("z", "Char z").await;
        server.enter("z", id).await
    };
    players[3].promote(&server, "Char a", SPEAKER).await;
    quiet(&mut players);
    outsider.pushed();
    // Nobody misses it by not listening to chat, but squelches still count.
    players[1].option(LISTEN, false).await;
    players[2].squelch("Char a", 0x12).await;
    let own = players[0].broadcast(ALLEGIANCE_BROADCAST, "Hear ye").await;
    assert_eq!(
        broadcasts(&own),
        [(ALLEGIANCE_BROADCAST, "".into(), "Hear ye".into())]
    );
    let said = (ALLEGIANCE_BROADCAST, "Char a".into(), "Hear ye".into());
    assert_eq!(
        broadcasts(&players[1].pushed()),
        std::slice::from_ref(&said)
    );
    assert_eq!(broadcasts(&players[2].pushed()), []);
    assert_eq!(broadcasts(&players[3].pushed()), [said]);
    assert_eq!(broadcasts(&outsider.pushed()), []);

    let told = players[1].broadcast(ALLEGIANCE_BROADCAST, "Me too").await;
    assert_eq!(texts(&told), ["You can't talk in that channel."]);
    let told = outsider.broadcast(ALLEGIANCE_BROADCAST, "Me too").await;
    assert_eq!(texts(&told), ["You can't talk in that channel."]);
    let gag = named_with("Char a", 1);
    players[3].order(&server, GAG, &gag).await;
    let told = players[0].broadcast(ALLEGIANCE_BROADCAST, "Hey").await;
    assert!(broadcasts(&told).is_empty());
    assert!(broadcasts(&players[3].pushed()).is_empty());
}

#[tokio::test]
async fn members_can_be_booted_with_their_followers() {
    let server = Server::new();
    let (mut players, ids) = line(&server, 4).await;
    let room = players[0].profile().await.room;
    let [a, b, c, d] = &mut players[..] else {
        unreachable!()
    };
    d.promote(&server, "Char c", SENESCHAL).await;
    c.pushed();
    let told = c.order(&server, BOOT, &named_with("Char b", 0)).await;
    assert_eq!(told, ["Char b is booted from the allegiance."]);
    let received = b.pushed();
    assert_eq!(
        texts(&received),
        ["You have been booted from your allegiance!"]
    );
    assert_eq!(update(&received).members, 2);
    assert_ne!(update(&a.pushed()).room, room);
    assert_eq!(
        oaths(&*server.store).await,
        [(ids[0], ids[1]), (ids[2], ids[3])]
    );
    assert_eq!(update(&d.pushed()).members, 2);
    b.say(room, "Let me in").await;
    assert!(heard(&d.pushed()).is_empty());
    d.say(room, "Psst").await;
    assert!(heard(&b.pushed()).is_empty());
    for target in ["Char b", "Nobody"] {
        let told = c.order(&server, BOOT, &named_with(target, 0)).await;
        assert_eq!(told, [NOT_A_MEMBER]);
    }
    // They aren't banned.
    sworn(b, c, ids[2]).await;
}

#[tokio::test]
async fn nobody_can_boot_the_patron_of_a_superior() {
    let server = Server::new();
    // a is under b, who's under c, who's the monarch's vassal like d.
    let (mut players, ids) = line(&server, 4).await;
    let id = server.add("e", "Char e").await;
    let mut e = server.enter("e", id).await;
    sworn(&mut e, &mut players[3], ids[3]).await;
    players[3].promote(&server, "Char e", SENESCHAL).await;
    players[3].promote(&server, "Char a", CASTELLAN).await;
    e.pushed();
    for target in ["Char b", "Char c"] {
        for (order, data) in [
            (BOOT, named_with(target, 0)),
            (BOOT, named_with(target, 1)),
            (BAN, named(target)),
        ] {
            let told = e.order(&server, order, &data).await;
            assert_eq!(told, [NO_AUTHORITY]);
        }
    }
    // Nor their own.
    let told = players[0]
        .order(&server, BOOT, &named_with("Char b", 0))
        .await;
    assert!(told.contains(&NO_AUTHORITY.to_string()));
    assert_eq!(oaths(&*server.store).await.len(), 4);
    let told = players[3].order(&server, LIST_BANS, &[]).await;
    assert_eq!(
        told.last().unwrap(),
        "Nobody is banned from your allegiance."
    );
}

#[tokio::test]
async fn a_ban_is_for_the_whole_account() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 3).await;
    // Another character of b's account, which is below c
    let alt = server.add("b", "Alt").await;
    players[1].log_off().await;
    players[1].enter(alt).await;
    let (first, rest) = players.split_at_mut(1);
    let monarch = &mut first[0];
    let [b, c] = rest else { unreachable!() };
    sworn(b, c, ids[2]).await;
    monarch.promote(&server, "Char c", SENESCHAL).await;
    monarch.pushed();
    c.pushed();

    assert_eq!(
        b.order(&server, BAN, &named("Char c")).await,
        [NO_AUTHORITY]
    );
    let told = c.order(&server, BAN, &named("alt")).await;
    assert_eq!(told, ["Alt is banned from your allegiance."]);
    assert_eq!(oaths(&*server.store).await, [(ids[2], ids[0])]);
    let received = b.pushed();
    let booted = "You have been booted from your allegiance!";
    assert_eq!(texts(&received), [booted]);
    let told = c.order(&server, LIST_BANS, &[]).await;
    assert_eq!(told, ["Banned from your allegiance:\nAlt"]);
    let told = b.order(&server, LIST_BANS, &[]).await;
    assert_eq!(told, ["You aren't in an allegiance."]);

    // Neither of the characters can come back, whoever would take them.
    server.wait(60);
    let banned = "You or one of your followers is banned from that allegiance.";
    assert_eq!(refused(b, monarch, ids[0]).await, [banned]);
    b.log_off().await;
    b.enter(ids[1]).await;
    assert_eq!(refused(b, c, ids[2]).await, [banned]);
    // Not even below someone else.
    let id = server.add("e", "Char e").await;
    let mut e = server.enter("e", id).await;
    sworn(b, &mut e, id).await;
    assert_eq!(refused(&mut e, c, ids[2]).await, [banned]);

    for name in ["Nobody", ""] {
        let told = c.order(&server, BAN, &named(name)).await;
        assert_eq!(told, ["There's no such player."]);
        let told = c.order(&server, UNBAN, &named(name)).await;
        assert_eq!(told, ["That player isn't banned from your allegiance."]);
    }
    let told = c.order(&server, BAN, &named("Alt")).await;
    assert_eq!(told, ["That player is banned already."]);
    let told = c.order(&server, UNBAN, &named("ALT")).await;
    assert_eq!(told, ["Alt isn't banned from your allegiance anymore."]);
    sworn(&mut e, c, ids[2]).await;
}

#[tokio::test]
async fn a_ban_counts_when_an_offer_is_answered() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 3).await;
    let id = server.add("e", "Char e").await;
    let mut e = server.enter("e", id).await;
    quiet(&mut players);
    e.swear(ids[1]).await;
    let context = asked(&mut players[1]);
    let monarch = &mut players[0];
    let told = texts(&monarch.send(game_action(BAN, &named("Char e"))).await);
    assert_eq!(told, ["Char e is banned from your allegiance."]);
    players[1].answer(context, true).await;
    assert_eq!(oaths(&*server.store).await.len(), 2);

    // The same for a lock.
    players[0].order(&server, UNBAN, &named("Char e")).await;
    e.pushed();
    e.swear(ids[2]).await;
    let context = asked(&mut players[2]);
    let lock = words(&[LOCK_IT]);
    players[0].send(game_action(LOCK, &lock)).await;
    players[2].answer(context, true).await;
    assert_eq!(oaths(&*server.store).await.len(), 2);
    let locked = "That allegiance is locked.".to_string();
    assert!(texts(&e.pushed()).contains(&locked));
}

#[tokio::test]
async fn bans_outlast_the_last_vassal_and_a_restart() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 2).await;
    let told = players[0].order(&server, BAN, &named("Char b")).await;
    assert_eq!(told[0], "Char b is banned from your allegiance.");
    assert_eq!(oaths(&*server.store).await, []);
    drop(players);
    let server = Server::with_store(server.store.clone());
    let mut a = server.enter("a", ids[0]).await;
    let mut b = server.enter("b", ids[1]).await;
    let told = refused(&mut b, &mut a, ids[0]).await;
    assert_eq!(told.len(), 1, "{told:?}");
}

#[tokio::test]
async fn a_monarch_without_vassals_can_still_end_bans_and_locks() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 2).await;
    let [monarch, b] = &mut players[..] else {
        unreachable!()
    };
    monarch.order(&server, LOCK, &words(&[LOCK_IT])).await;
    monarch.order(&server, BAN, &named("Char b")).await;
    let told = monarch.order(&server, LIST_BANS, &[]).await;
    assert_eq!(told, ["Banned from your allegiance:\nChar b"]);
    // Nobody would see these.
    let none = "You aren't in an allegiance.";
    for (order, data) in [(SET_NAME, named("Solo")), (SET_MOTD, named("Hi"))] {
        assert_eq!(monarch.order(&server, order, &data).await, [none]);
    }
    let told = b.order(&server, UNBAN, &named("Char b")).await;
    assert!(told.contains(&none.to_string()));
    let told = monarch.order(&server, UNBAN, &named("Char b")).await;
    assert_eq!(told, ["Char b isn't banned from your allegiance anymore."]);
    let told = monarch.order(&server, LOCK, &words(&[UNLOCK_IT])).await;
    assert_eq!(told, ["Your allegiance isn't locked anymore."]);
    sworn(b, monarch, ids[0]).await;
}

#[tokio::test]
async fn an_old_name_leaves_no_allegiance_behind() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 3).await;
    let [monarch, b, c] = &mut players[..] else {
        unreachable!()
    };
    sworn(b, monarch, ids[0]).await;
    monarch.order(&server, SET_NAME, &named("Us")).await;
    b.break_from(ids[0]).await;
    monarch.pushed();
    for order in [LOCK_IT, CHECK_LOCK] {
        let told = monarch.order(&server, LOCK, &words(&[order])).await;
        assert_eq!(told, ["You aren't in an allegiance."]);
    }
    // Another allegiance can have the name.
    sworn(b, c, ids[2]).await;
    let told = c.order(&server, SET_NAME, &named("Us")).await;
    assert_eq!(told, ["Your allegiance is called Us now."]);
}

#[tokio::test]
async fn a_gag_that_is_over_leaves_no_allegiance_behind() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 2).await;
    let [monarch, b] = &mut players[..] else {
        unreachable!()
    };
    monarch.order(&server, GAG, &named_with("Char b", 1)).await;
    b.break_from(ids[0]).await;
    monarch.pushed();
    server.wait(300);
    server.world.expire(server.now());
    let told = monarch.order(&server, LOCK, &words(&[LOCK_IT])).await;
    assert_eq!(told, ["You aren't in an allegiance."]);
    sworn(b, monarch, ids[0]).await;
    let told = monarch.order(&server, LOCK, &words(&[CHECK_LOCK])).await;
    assert_eq!(told.last().unwrap(), "Your allegiance isn't locked.");
}

#[tokio::test]
async fn a_boot_can_be_for_one_character_or_the_whole_account() {
    for account in [false, true] {
        let server = Server::new();
        let (mut players, ids) = court(&server, 4).await;
        // Another character of b's account, which has d as its vassal
        let alt = server.add("b", "Alt").await;
        players[1].log_off().await;
        players[1].enter(alt).await;
        let [monarch, b, c, d] = &mut players[..] else {
            unreachable!()
        };
        sworn(b, c, ids[2]).await;
        d.break_from(ids[0]).await;
        b.pushed();
        sworn(d, b, alt).await;
        monarch.pushed();
        let data = named_with("Char b", account.into());
        let told = monarch.order(&server, BOOT, &data).await;
        assert_eq!(told, ["Char b is booted from the allegiance."]);
        let mut left = vec![(ids[2], ids[0]), (ids[3], alt)];
        if !account {
            left.push((alt, ids[2]));
        }
        left.sort_unstable();
        assert_eq!(oaths(&*server.store).await, left);
        let members = monarch.profile().await.members;
        assert_eq!(members, if account { 2 } else { 4 });
    }
}

#[tokio::test]
async fn an_approval_ends_with_the_character() {
    // Whether or not the world knows the allegiances by then
    for restarts in [false, true] {
        let mut server = Server::new();
        let (mut players, ids) = court(&server, 2).await;
        let e = server.add("e", "Char e").await;
        players[0].order(&server, APPROVE, &named("Char e")).await;
        let deleted = server.store.delete_character("e", e, server.now()).await;
        assert!(deleted.unwrap());
        if restarts {
            players.clear();
            server = Server::with_store(server.store.clone());
        }
        server.wait(24 * 60 * 60);
        server.log_in("z").await;
        let left = server.store.list_characters("e").await.unwrap();
        assert!(left.is_empty());
        let mut monarch = server.enter("a", ids[0]).await;
        let show = words(&[SHOW_APPROVED]);
        let nobody = "Nobody is approved to join your allegiance.";
        assert_eq!(monarch.order(&server, LOCK, &show).await, [nobody]);
    }
}

#[tokio::test]
async fn a_locked_allegiance_only_lets_approved_players_in() {
    let server = Server::new();
    let (mut players, ids) = court(&server, 4).await;
    let e_id = server.add("e", "Char e").await;
    let mut e = server.enter("e", e_id).await;
    quiet(&mut players);
    let [monarch, b, c, d] = &mut players[..] else {
        unreachable!()
    };
    monarch.promote(&server, "Char b", SENESCHAL).await;
    monarch.promote(&server, "Char c", CASTELLAN).await;
    b.pushed();
    c.pushed();
    let lock = |action| words(&[action]);
    for (action, told) in [
        (CHECK_LOCK, "Your allegiance isn't locked."),
        (LOCK_IT, "Your allegiance is locked now."),
        (TOGGLE_LOCK, "Your allegiance isn't locked anymore."),
        (TOGGLE_LOCK, "Your allegiance is locked now."),
        (CHECK_LOCK, "Your allegiance is locked."),
        (SHOW_APPROVED, "Nobody is approved to join your allegiance."),
    ] {
        assert_eq!(b.order(&server, LOCK, &lock(action)).await, [told]);
    }
    for action in [UNLOCK_IT, LOCK_IT, TOGGLE_LOCK, CLEAR_APPROVED] {
        let told = d.order(&server, LOCK, &lock(action)).await;
        assert_eq!(told, [NO_AUTHORITY]);
    }
    for action in [0, 7, u32::MAX] {
        assert!(b.order(&server, LOCK, &lock(action)).await.is_empty());
    }
    let locked = "That allegiance is locked.";
    assert_eq!(refused(&mut e, d, ids[3]).await, [locked]);
    assert_eq!(refused(&mut e, b, ids[1]).await, [locked]);
    // Castellans can still take someone.
    sworn(&mut e, c, ids[2]).await;
    e.break_from(ids[2]).await;

    let approve = named("char E");
    let told = b.order(&server, APPROVE, &approve).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = c.order(&server, APPROVE, &approve).await;
    let told = told.last().unwrap();
    assert_eq!(told, "Char e is approved to join your allegiance.");
    let told = b.order(&server, LOCK, &lock(SHOW_APPROVED)).await;
    assert_eq!(told, ["Char e is approved to join your allegiance."]);
    d.pushed();
    sworn(&mut e, d, ids[3]).await;
    // That was good for once.
    e.break_from(ids[3]).await;
    server.wait(60);
    d.pushed();
    assert_eq!(refused(&mut e, d, ids[3]).await, [locked]);
    c.order(&server, APPROVE, &approve).await;
    let told = c.order(&server, LOCK, &lock(CLEAR_APPROVED)).await;
    assert_eq!(told, ["Nobody is approved to join your allegiance."]);
    assert_eq!(refused(&mut e, d, ids[3]).await, [locked]);
    let told = b.order(&server, LOCK, &lock(UNLOCK_IT)).await;
    assert_eq!(
        told.last().unwrap(),
        "Your allegiance isn't locked anymore."
    );
    sworn(&mut e, d, ids[3]).await;
}

#[tokio::test]
async fn officers_of_other_allegiances_have_no_say() {
    let server = Server::new();
    let (mut players, ids) = crowd(&server, 5).await;
    let [a, b, c, d, outsider] = &mut players[..] else {
        unreachable!()
    };
    sworn(a, b, ids[1]).await;
    sworn(c, d, ids[3]).await;
    d.pushed();
    for (order, data) in [
        (SET_OFFICER, named_with("Char a", 1)),
        (REMOVE_OFFICER, named("Char a")),
        (GAG, named_with("Char a", 1)),
        (CHAT_BOOT, [named("Char a"), named("")].concat()),
        (BOOT, named_with("Char a", 0)),
    ] {
        let told = d.order(&server, order, &data).await;
        assert_eq!(told, [NOT_A_MEMBER], "{order:x}");
        let told = outsider.order(&server, order, &data).await;
        assert_eq!(told, ["You aren't in an allegiance."]);
    }
    // They can ban whom they want from their own.
    let told = d.order(&server, BAN, &named("Char a")).await;
    assert_eq!(told, ["Char a is banned from your allegiance."]);
    assert!(a.pushed().is_empty());
    assert_eq!(oaths(&*server.store).await.len(), 2);
}

#[tokio::test]
async fn seneschals_can_look_up_members() {
    let server = Server::new();
    let (mut players, _) = court(&server, 3).await;
    players[0].promote(&server, "Char b", SENESCHAL).await;
    players[0].promote(&server, "Char c", SPEAKER).await;
    let found = events(&players[1].info("Char c").await, INFO);
    assert_eq!(found.len(), 1);
    assert!(events(&players[2].info("Char b").await, INFO).is_empty());
}

#[tokio::test]
async fn orders_are_limited() {
    let server = Server::new();
    let (mut players, _) = court(&server, 2).await;
    let [monarch, b] = &mut players[..] else {
        unreachable!()
    };
    let (mut done, mut last) = (0, Vec::new());
    for round in 0..100u32 {
        let data = named_with("Char b", 1 + round % 2);
        let told = texts(&monarch.send(game_action(SET_OFFICER, &data)).await);
        done += u32::from(told[0].contains("is now"));
        last = told;
    }
    assert!((5..=12).contains(&done), "{done}");
    assert_eq!(last, [TOO_OFTEN]);
    assert!(texts(&b.pushed()).len() <= 12);
}

#[tokio::test]
async fn a_failing_store_changes_no_charter() {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let (mut players, _) = line(&server, 3).await;
    let [a, _, monarch] = &mut players[..] else {
        unreachable!()
    };
    let orders = [
        (SET_OFFICER, named_with("Char a", CASTELLAN)),
        (SET_NAME, named("Nope")),
        (SET_MOTD, named("Nope")),
        (GAG, named_with("Char a", 1)),
        (BOOT, named_with("Char b", 0)),
        (LOCK, words(&[LOCK_IT])),
    ];
    for (order, data) in orders {
        store.failing.store(true, Ordering::Relaxed);
        let told = monarch.order(&server, order, &data).await;
        assert_eq!(told, [NOT_SAVED], "{order:x}");
        store.failing.store(false, Ordering::Relaxed);
        // Otherwise, the next one would already fail to load the oaths.
        assert_eq!(monarch.profile().await.members, 3);
    }
    assert_eq!(texts(&a.pushed()), [""; 0]);
    assert_eq!(oaths(&*store).await.len(), 2);
    let told = monarch.order(&server, LIST_OFFICERS, &[]).await;
    assert_eq!(told, ["Allegiance officers:\nChar c (Monarch)"]);
    let told = monarch.order(&server, QUERY_NAME, &[]).await;
    assert_eq!(told, ["Your allegiance has no name."]);
    let told = monarch.order(&server, LOCK, &words(&[CHECK_LOCK])).await;
    assert_eq!(told, ["Your allegiance isn't locked."]);
    assert_eq!(monarch.profile().await.members, 3);
}

#[tokio::test]
async fn an_allegiance_ends_with_its_monarch() {
    let server = Server::new();
    let (mut players, ids) = line(&server, 3).await;
    let monarch = &mut players[2];
    monarch.promote(&server, "Char a", CASTELLAN).await;
    let name = named("The Mortals");
    monarch.order(&server, SET_NAME, &name).await;
    monarch.log_off().await;
    let removed = server.store.delete_character("c", ids[2], server.now());
    assert!(removed.await.unwrap());
    server.wait(24 * 60 * 60);
    server.log_in("z").await;
    let removed = server.store.list_characters("c").await.unwrap();
    assert!(removed.is_empty(), "logging in removes it: {removed:?}");
    quiet(&mut players);
    let told = players[0].order(&server, SET_MOTD, &named("Mine")).await;
    assert_eq!(told, [NO_AUTHORITY]);
    let told = players[1].order(&server, SET_NAME, &name).await;
    assert_eq!(told, ["Your allegiance is called The Mortals now."]);
}

#[tokio::test]
async fn nonsense_orders_change_nothing() {
    let server = Server::new();
    let (mut players, _) = court(&server, 2).await;
    let actions = (0x30..=0x41).chain([0x254, 0x277]).chain(0x2A0..=0x2A7);
    for action in actions {
        for data in [&[][..], &[0xFF; 3], b"\xFF\xFF\xFF\x7F", b"\x09\0Hi"] {
            players[0].send(game_action(action, data)).await;
        }
    }
    let told = players[0].order(&server, LIST_OFFICERS, &[]).await;
    assert_eq!(
        told.last().unwrap(),
        "Allegiance officers:\nChar a (Monarch)"
    );
    assert_eq!(oaths(&*server.store).await.len(), 1);
}
