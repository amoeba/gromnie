//! Integration tests for moderators, bans, gags and abuse reports.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::moderation::{Action, Role, Sanction};
use gromnie_server_core::store::{MemoryStore, Store};

const CONNECT_RESPONSE: u32 = 0x0008_0000;
const BANNED: u32 = 0xF7C1;
const BOOTED: u32 = 0xF7DC;
const GAME_EVENT: u32 = 0xF7B0;
const TEXTBOX: u32 = 0xF7E0;
const CHANNEL_CHAT: u32 = 0xF7DE;
const EMOTE: u32 = 0x1DF;
const SOUL_EMOTE: u32 = 0x1E1;
const TELL: u32 = 0x5D;
const TELL_BY_ID: u32 = 0x32;
const SET_AFK_MODE: u32 = 0x0F;
const SET_AFK_MESSAGE: u32 = 0x10;
const CREATE_FELLOWSHIP: u32 = 0xA2;
const CHANNEL_BROADCAST: u32 = 0x147;
const REPORT: u32 = 0x140;
const SET_ALLEGIANCE_NAME: u32 = 0x33;
const SET_ALLEGIANCE_MOTD: u32 = 0x254;
const SET_OFFICER_TITLE: u32 = 0x3C;
const ADVOCATE_TELEPORT: u32 = 0xD6;
const ADD_TO_CHANNEL: u32 = 0x145;

const UNKNOWN: &str = "Unknown command.";
const DAY: u64 = 86_400;

/// Read a string and drop it from `bytes`.
fn read_string(bytes: &mut &[u8]) -> String {
    let length = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    let text = bytes[2..2 + length].iter().map(|b| *b as char).collect();
    *bytes = &bytes[(2 + length).next_multiple_of(4)..];
    text
}

/// The lines that the server put in the chat window.
fn lines(received: &[Received]) -> Vec<String> {
    let boxes = received.iter().filter(|(opcode, _)| *opcode == TEXTBOX);
    boxes
        .map(|(_, payload)| read_string(&mut &payload[..]))
        .collect()
}

/// Why this client was booted, if that's all it was told.
fn boot_reason(received: &[Received]) -> String {
    assert_eq!(opcodes(received), [BOOTED]);
    let mut payload = &received[0].1[..];
    let reason = read_string(&mut payload);
    assert!(payload.is_empty());
    reason
}

fn tell(target: &str, text: &str) -> Vec<u8> {
    game_action(TELL, &[string_bytes(text), string_bytes(target)].concat())
}

fn report(name: &str, complaint: &str) -> Vec<u8> {
    let data = [
        string_bytes(name),
        vec![1, 0, 0, 0],
        string_bytes(complaint),
    ];
    game_action(REPORT, &data.concat())
}

/// Something said in the General channel.
fn channel_chat(text: &str) -> Vec<u8> {
    let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    // Context, response, method and channel
    let mut body = [1u32, 2, 2, 2].map(u32::to_le_bytes).concat();
    body.push((units.len() / 2) as u8);
    body.extend(units);
    body.extend([12u32, 1, 0, 1].map(u32::to_le_bytes).concat());
    let mut payload = [body.len() as u32 + 32, 3, 2, 0, 0, 0, 0, 0]
        .map(u32::to_le_bytes)
        .concat();
    payload.extend((body.len() as u32).to_le_bytes());
    payload.extend(body);
    message(CHANNEL_CHAT, &payload)
}

struct Staff {
    server: Server,
    store: Arc<FlakyStore>,
    moderator: Player,
}

/// A server with the player Bob, the moderators Mo and Max, and the admins Ada
/// and Abe. Accounts are called like their only character, in lowercase. Mo is
/// in the world.
async fn staff() -> (Staff, u32) {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let mut ids = Vec::new();
    for name in ["Bob", "Mo", "Max", "Ada", "Abe"] {
        ids.push(server.add(&name.to_lowercase(), name).await);
    }
    for (account, role) in [
        ("mo", Role::Moderator),
        ("max", Role::Moderator),
        ("ada", Role::Admin),
        ("abe", Role::Admin),
    ] {
        assert!(store.inner.set_role(account, role).unwrap());
    }
    let moderator = server.enter("mo", ids[1]).await;
    let staff = Staff {
        server,
        store,
        moderator,
    };
    (staff, ids[0])
}

impl Staff {
    /// Have Mo say something, and return the only line that answers it.
    async fn command(&mut self, text: &str) -> String {
        command(&mut self.moderator, text).await
    }

    fn log(&self) -> Vec<(Action, String, String)> {
        let log = self.store.inner.moderation_log().unwrap();
        let entry = |r: &gromnie_server_core::moderation::Record| {
            (r.action, r.moderator_account.clone(), r.account.clone())
        };
        log.iter().map(entry).collect()
    }
}

async fn command(player: &mut Player, text: &str) -> String {
    settle(player);
    let received = player.send(talk(text)).await;
    let lines = lines(&received);
    assert_eq!(lines.len(), 1, "{text}: {received:x?}");
    lines[0].clone()
}

/// Take everything that the server has for this player. Not all of it has to come
/// at once.
fn settle(player: &mut Player) {
    for _ in 0..5 {
        player.pushed();
    }
}

/// Send a report that takes several fragments.
async fn long_report(player: &mut Player, name: &str, complaint: &str) -> Vec<Received> {
    let datagram = report(name, complaint);
    let data = &datagram[36..]; // Without its headers
    let chunks: Vec<&[u8]> = data.chunks(448).collect();
    let mut received = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let part = fragment(chunks.len() as u16, i as u16, chunk);
        received.extend(player.send(packet(4, &part)).await);
    }
    received
}

/// Send a login request on a new connection.
async fn try_log_in(server: &Server, account: &str) -> (Player, Vec<Received>) {
    let mut player = server.connect(account);
    let received = player.log_in().await;
    (player, received)
}

#[tokio::test]
async fn a_booted_player_is_told_and_cannot_go_on() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    // The same account has another connection, on character select.
    let mut second = staff.server.log_in("bob").await;

    assert_eq!(staff.command("@boot bob, be nice").await, "Booted Bob.");
    for connection in [&mut player, &mut second] {
        assert_eq!(boot_reason(&connection.pushed()), " - be nice");
        assert!(connection.conn.is_over());
        for late in [
            talk("Hi"),
            message(ENTER_WORLD_REQUEST, &[]),
            talk("@boot Mo"),
        ] {
            assert_eq!(connection.send(late).await, []);
        }
    }
    let received = staff.moderator.pushed();
    // The first is on the Audit channel.
    assert_eq!(
        opcodes(&received),
        [GAME_EVENT, DELETE_OBJECT],
        "Bob is gone"
    );
    assert_eq!(staff.log(), [(Action::Boot, "mo".into(), "bob".into())]);

    // It isn't a ban.
    staff.server.enter("bob", bob).await;
}

#[tokio::test]
async fn a_boot_ends_the_logout_animation() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    player.start_log_off().await;
    player.pushed();
    staff.moderator.pushed();
    staff.command("@boot Bob").await;
    assert_eq!(opcodes(&player.pushed()), [BOOTED]);
    assert!(player.conn.is_over());
    let received = staff.moderator.pushed();
    assert_eq!(opcodes(&received), [GAME_EVENT, DELETE_OBJECT]);
}

#[tokio::test]
async fn an_order_comes_before_whatever_the_player_sent() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    staff.moderator.pushed();
    staff.command("@boot Bob").await;
    staff.moderator.pushed();
    // This is handled before the host gets to wait for the order.
    let received = player.send(talk("One last thing")).await;
    assert_eq!(
        boot_reason(&received),
        " because a moderator ended your session"
    );
    assert_eq!(opcodes(&staff.moderator.pushed()), [DELETE_OBJECT]);
    assert_eq!(staff.command("@boot Bob").await, "Bob isn't logged in.");
}

#[tokio::test]
async fn a_banned_account_is_out_until_the_ban_ends() {
    let (mut staff, bob) = staff().await;
    staff.server.add("bob", "Bobby").await;
    let mut player = staff.server.enter("bob", bob).await;

    let answer = staff.command("@ban Bobby, 7d, spam").await; // Another character
    assert_eq!(answer, "Banned the account of Bobby for 7 days.");
    let reason = boot_reason(&player.pushed());
    assert_eq!(reason, " because your account is banned for 7 days - spam");

    staff.server.wait(DAY);
    let (mut player, received) = try_log_in(&staff.server, "bob").await;
    let mut payload = only(&received, BANNED);
    let (left, text) = payload.split_at(4);
    assert_eq!(
        left,
        (6 * DAY as u32).to_le_bytes(),
        "seconds that are left"
    );
    payload = text;
    assert_eq!(read_string(&mut payload), " - spam");
    assert!(player.conn.is_over());
    let connect = packet(CONNECT_RESPONSE, &1u64.to_le_bytes());
    assert_eq!(player.send(connect).await, []);

    staff.server.wait(6 * DAY);
    staff.server.enter("bob", bob).await;
}

#[tokio::test]
async fn a_ban_can_be_forever_and_lifted() {
    let (mut staff, bob) = staff().await;
    let answer = staff.command("/BAN Bob, forever").await; // He isn't here
    assert_eq!(answer, "Banned the account of Bob forever.");
    staff.server.wait(10_000 * DAY);
    let (_, received) = try_log_in(&staff.server, "bob").await;
    assert_eq!(only(&received, BANNED), [0; 8], "no end, and no reason");

    assert_eq!(
        staff.command("@unban Bob").await,
        "Bob isn't banned anymore."
    );
    assert_eq!(staff.command("@unban Bob").await, "Bob isn't banned.");
    staff.server.enter("bob", bob).await;
}

#[tokio::test]
async fn a_wrong_password_does_not_tell_who_is_banned() {
    let (mut staff, _) = staff().await;
    staff.command("@ban Bob, 1d").await;
    let mut player = staff.server.connect("bob");
    let login = login_request_with("bob", "wrong");
    assert_eq!(player.send(login).await, []);
    let connect = packet(CONNECT_RESPONSE, &1u64.to_le_bytes());
    let reason = boot_reason(&player.send(connect).await);
    assert!(reason.contains("password"), "{reason}");
}

/// A login can be halfway when the ban comes.
#[tokio::test]
async fn a_ban_reaches_a_client_that_has_only_logged_in() {
    let (mut staff, _) = staff().await;
    let (mut player, received) = try_log_in(&staff.server, "bob").await;
    assert_eq!(received, []);
    staff.command("@ban Bob, 1d").await;
    let connect = packet(CONNECT_RESPONSE, &1u64.to_le_bytes());
    boot_reason(&player.send(connect).await);
}

#[tokio::test]
async fn nobody_logs_in_while_bans_cannot_be_read() {
    let (staff, _) = staff().await;
    staff.store.failing.store(true, Ordering::Relaxed);
    let (player, received) = try_log_in(&staff.server, "bob").await;
    assert_eq!(received, []);
    assert!(!player.log().contains("LOGIN_REQUEST"));
}

#[tokio::test]
async fn players_cannot_use_or_find_commands() {
    let (staff, bob) = staff().await;
    let max = staff.server.log_in("max").await;
    let mut player = staff.server.enter("bob", bob).await;
    player.pushed();
    let mut watcher = staff.moderator;
    watcher.pushed();
    for text in [
        "@boot Max",
        "/boot Max",
        "@BOOT Max",
        " \t@ban Max, 1d",
        "\u{A0}@gag Max",
        "@boot Nobody", // No such character
        "@boot",        // Not how it's used
        "@reports",
        "@admin",
        "@set-role bob admin",
        "@",
        "/dance", // Not a command
    ] {
        // Windows-1252, like the client sends it
        let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
        let mut data = (bytes.len() as u16).to_le_bytes().to_vec();
        data.extend(bytes);
        data.resize(data.len().next_multiple_of(4), 0);
        let received = player.send(game_action(TALK, &data)).await;
        assert_eq!(opcodes(&received), [TEXTBOX], "{text}");
        assert_eq!(lines(&received), [UNKNOWN], "{text}");
    }
    for opcode in [ADVOCATE_TELEPORT, ADD_TO_CHANNEL] {
        let received = player.send(game_action(opcode, &[2, 0, 0, 0])).await;
        assert_eq!(received, []);
    }
    assert_eq!(watcher.pushed(), [], "nobody hears a command");
    assert!(staff.store.inner.moderation_log().unwrap().is_empty());
    assert!(!max.conn.is_over());
}

#[tokio::test]
async fn a_role_needs_a_login_after_it_was_given() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    staff.store.inner.set_role("bob", Role::Admin).unwrap();
    assert_eq!(command(&mut player, "@boot Mo").await, UNKNOWN);
    drop(player);
    let mut player = staff.server.enter("bob", bob).await;
    assert_eq!(
        command(&mut player, "@gag Max").await,
        "Gagged the account of Max for 5 minutes."
    );

    // The same goes for a higher one.
    staff.store.inner.set_role("mo", Role::Admin).unwrap();
    assert_eq!(
        staff.command("@boot Max").await,
        "You can't do that to Max."
    );
    staff.store.inner.set_role("mo", Role::Moderator).unwrap();

    // Taking it away doesn't.
    staff.store.inner.set_role("bob", Role::Moderator).unwrap();
    assert_eq!(
        command(&mut player, "@boot Mo").await,
        "You can't do that to Mo."
    );
    staff.store.inner.set_role("bob", Role::Player).unwrap();
    assert_eq!(command(&mut player, "@boot Mo").await, UNKNOWN);
    assert_eq!(
        staff.command("@boot Nobody").await,
        "There's no character called \"Nobody\"."
    );
}

#[tokio::test]
async fn nothing_happens_if_the_store_fails() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    player.pushed();
    staff.store.failing.store(true, Ordering::Relaxed);
    for text in ["@boot Bob", "@ban Bob, 1d", "@gag Bob"] {
        let answer = staff.command(text).await;
        assert!(answer.contains("nothing changed"), "{text}: {answer}");
    }
    // Players can't even find out that it fails.
    assert_eq!(lines(&player.send(talk("@boot Mo")).await), [UNKNOWN]);
    let received = player.send(report("Mo", "Mean")).await;
    assert!(lines(&received)[0].contains("couldn't keep your report"));
    staff.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(player.pushed(), []);
    assert_eq!(staff.log(), []);
    let received = player.send(talk("Hi")).await;
    assert_eq!(opcodes(&received), [HEAR_SPEECH]);
}

#[tokio::test]
async fn nobody_acts_on_their_equals_or_superiors() {
    let (mut staff, _) = staff().await;
    for name in ["Mo", "Max", "Ada"] {
        for text in ["boot", "ban", "gag", "unban", "ungag"] {
            let time = if text == "ban" { ", 1d" } else { "" };
            let answer = staff.command(&format!("@{text} {name}{time}")).await;
            assert_eq!(answer, format!("You can't do that to {name}."), "{text}");
        }
    }
    assert_eq!(staff.log(), []);

    // Admins can act on moderators, but no admin can be locked out.
    let ada = staff.store.find("Ada").await;
    let mut admin = staff.server.enter("ada", ada).await;
    for name in ["Abe", "Ada"] {
        let answer = command(&mut admin, &format!("@ban {name}, 1d")).await;
        assert_eq!(answer, format!("You can't do that to {name}."));
    }
    command(&mut admin, "@gag Mo").await;
    let answer = staff.command("@ungag Mo").await;
    assert!(answer.starts_with("Your chat privileges are"), "{answer}");
    command(&mut admin, "@ban Mo, 1d").await;
    boot_reason(&staff.moderator.send(talk("@boot Bob")).await);
}

#[tokio::test]
async fn commands_are_limited() {
    let (mut staff, _) = staff().await;
    for _ in 0..20 {
        assert_eq!(staff.command("@help").await, UNKNOWN);
    }
    assert!(staff.command("@ban Bob, 1d").await.contains("too many"));
    assert_eq!(staff.log(), []);
    staff.server.wait(3);
    staff.command("@ban Bob, 1d").await;
    assert_eq!(staff.log().len(), 1);
}

#[tokio::test]
async fn a_gagged_player_has_no_way_to_talk() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    let away = [
        game_action(SET_AFK_MODE, &1u32.to_le_bytes()),
        game_action(SET_AFK_MESSAGE, &string_bytes("Rude")),
    ];
    for action in away {
        player.send(action).await;
    }
    let fellowship = [string_bytes("Rude"), vec![1, 0, 0, 0]].concat();
    let fellowship_chat = [&0x800u32.to_le_bytes()[..], &string_bytes("Rude")].concat();
    let vassal_chat = [&0x1000u32.to_le_bytes()[..], &string_bytes("Rude")].concat();
    let officer_title = [&1u32.to_le_bytes()[..], &string_bytes("Rude")].concat();
    let staff_id = staff.store.find("Mo").await;
    let tell_by_id = [&string_bytes("Rude")[..], &staff_id.to_le_bytes()].concat();
    let everything = [
        talk("Rude"),
        game_action(TELL_BY_ID, &tell_by_id),
        game_action(EMOTE, &string_bytes("Rude")),
        game_action(SOUL_EMOTE, &string_bytes("Rude")),
        tell("Mo", "Rude"),
        channel_chat("Rude"),
        game_action(CREATE_FELLOWSHIP, &fellowship),
        game_action(CHANNEL_BROADCAST, &fellowship_chat),
        game_action(SET_AFK_MESSAGE, &string_bytes("Ruder")),
        // These reach the members of an allegiance.
        game_action(CHANNEL_BROADCAST, &vassal_chat),
        game_action(SET_ALLEGIANCE_NAME, &string_bytes("Rude")),
        game_action(SET_ALLEGIANCE_MOTD, &string_bytes("Rude")),
        game_action(SET_OFFICER_TITLE, &officer_title),
    ];

    let answer = staff.command("@gag Bob, 1h, rude").await;
    assert_eq!(answer, "Gagged the account of Bob for 60 minutes.");
    let notice = "Your chat privileges are suspended for 60 minutes - rude.";
    assert_eq!(lines(&player.pushed()), [notice]);

    // Logging in again or with another character doesn't help.
    let bobby = staff.server.add("bob", "Bobby").await;
    let other = staff.server.enter("bob", bobby).await;
    drop(player);
    let mut again = staff.server.connect("bob");
    again.log_in().await;
    again.start().await;
    assert_eq!(lines(&again.enter(bob).await).last().unwrap(), notice);
    again
        .send(game_action(SET_AFK_MODE, &1u32.to_le_bytes()))
        .await;
    staff.moderator.pushed();
    for player in [&mut again, &mut { other }] {
        player.pushed();
        for (i, action) in everything.iter().enumerate() {
            let received = player.send(action.clone()).await;
            assert_eq!(lines(&received), [notice], "action {i}");
        }
    }
    // Bobby's connection is gone, but nobody said anything.
    assert_eq!(opcodes(&staff.moderator.pushed()), [DELETE_OBJECT]);

    // Nor does a message that was there before the gag.
    let received = staff.moderator.send(tell("Bob", "Hi")).await;
    let received: Vec<_> = received
        .iter()
        .map(|r| String::from_utf8_lossy(&r.1))
        .collect();
    let received = received.concat();
    assert!(received.contains("Bob is away: I am currently away"));
    assert!(!received.contains("Rude"));

    staff.server.wait(3600);
    let received = again.send(talk("Sorry")).await;
    assert!(opcodes(&received).contains(&HEAR_SPEECH));
}

/// Their reasons would reach other players.
#[tokio::test]
async fn a_gagged_moderator_cannot_use_commands() {
    let (mut staff, bob) = staff().await;
    let mut bob = staff.server.enter("bob", bob).await;
    let ada = staff.store.find("Ada").await;
    let mut admin = staff.server.enter("ada", ada).await;
    command(&mut admin, "@gag Mo, 1h").await;
    bob.pushed();
    staff.moderator.pushed();
    for text in [
        "@boot Bob, hi",
        "@ban Bob, 1d, hi",
        "@gag Bob, 5m, hi",
        "@reports",
    ] {
        let answer = staff.command(text).await;
        assert!(answer.starts_with("Your chat privileges are"), "{answer}");
    }
    assert_eq!(bob.pushed(), []);
    assert_eq!(staff.log().len(), 1);
}

#[tokio::test]
async fn a_gag_can_be_lifted() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    staff.command("@gag Bob, forever").await;
    let received = player.send(talk("Hi")).await;
    let notice = "Your chat privileges are suspended forever.";
    assert_eq!(lines(&received), [notice, notice], "once for each");
    assert_eq!(staff.command("@ungag Bob").await, "Bob can talk again.");
    assert_eq!(
        lines(&player.pushed()),
        ["Your chat privileges have been restored."]
    );
    assert_eq!(opcodes(&player.send(talk("Hi")).await), [HEAR_SPEECH]);
    let actions: Vec<Action> = staff.log().iter().map(|entry| entry.0).collect();
    assert_eq!(actions, [Action::Gag, Action::Ungag]);
    drop(player);
    let mut player = staff.server.enter("bob", bob).await;
    assert_eq!(opcodes(&player.send(talk("Hi")).await), [HEAR_SPEECH]);
}

#[tokio::test]
async fn moderators_can_read_reports() {
    let (mut staff, bob) = staff().await;
    let max = staff.store.find("Max").await;
    let mut player = staff.server.enter("bob", bob).await;
    player.pushed();
    assert_eq!(staff.command("@reports").await, "There are no reports.");
    // The answer doesn't say whether there's such a character.
    for name in ["max", "Nobody"] {
        let received = player.send(report(name, "He's\n[System] mean")).await;
        assert_eq!(
            lines(&received),
            ["Thank you. Moderators can read your report now."]
        );
        staff.server.wait(300);
    }
    let received = staff.moderator.send(talk("@reports")).await;
    let expected = [
        "5 minutes ago, Bob about \"Nobody\" (not found): He's [System] mean",
        "10 minutes ago, Bob about Max: He's [System] mean",
    ];
    assert_eq!(lines(&received), expected);
    assert!(
        !player.log().contains("mean"),
        "the server log is not the place"
    );

    let mut moderator = staff.server.enter("max", max).await;
    assert_eq!(command(&mut moderator, "@boot Bob").await, "Booted Bob.");
}

#[tokio::test]
async fn reports_cannot_flood_the_store() {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    player.pushed();
    for (name, complaint) in [("", "x"), ("Mo", " \n")] {
        let received = player.send(report(name, complaint)).await;
        assert_eq!(
            lines(&received),
            ["Please specify character and complaint."]
        );
    }
    // A length that's a lie
    assert_eq!(
        player
            .send(game_action(REPORT, &[0xFF, 0x7F, b'x', 0]))
            .await,
        []
    );

    let mut kept = 0;
    for _ in 0..50 {
        let received = long_report(&mut player, "Mo", &"x".repeat(4000)).await;
        kept += usize::from(lines(&received)[0].starts_with("Thank you"));
    }
    assert_eq!(kept, 3);
    // Neither does taking one's time, or logging in again.
    for _ in 0..10 {
        staff.server.wait(300);
        drop(player);
        player = staff.server.enter("bob", bob).await;
        player.pushed();
        player.send(report("Mo", "y")).await;
    }
    let reports = staff.store.recent_reports().await.unwrap();
    assert_eq!(reports.len(), 5);
    staff.moderator.pushed();
    staff.server.wait(300);
    long_report(&mut player, "Mo", &"x".repeat(4000)).await;
    let newest = staff.store.recent_reports().await.unwrap().remove(0);
    assert_eq!(newest.complaint, "x".repeat(500));
    assert_eq!(newest.reported_account.as_deref(), Some("mo"));
}

#[tokio::test]
async fn nobody_can_forge_a_log_line() {
    let (staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    player.send(talk("Hi\nMODERATION Record")).await;
    player.send(report("Mo\r\nMODERATION", "Mean")).await;
    player
        .send(channel_chat("Hi\u{2028}MODERATION\u{2029}"))
        .await;
    let log = player.log();
    assert!(log.contains("MODERATION"));
    assert!(!log.lines().any(|line| line.starts_with("MODERATION")));
    assert!(!log.contains(['\u{2028}', '\u{2029}']));
}

#[tokio::test]
async fn messages_outside_of_the_world_do_nothing() {
    let (staff, _) = staff().await;
    let mut moderator = staff.server.log_in("max").await;
    for early in [talk("@boot Mo"), report("Mo", "Mean")] {
        assert_eq!(moderator.send(early).await, []);
    }
    assert_eq!(staff.log(), []);
    assert!(staff.store.recent_reports().await.unwrap().is_empty());
}

/// Everything that takes away the right to use commands, and what the moderator
/// is told if they use one meanwhile.
const LOSSES: [(&str, &str); 4] = [
    ("", UNKNOWN),
    (
        "@gag Mo, 1h",
        "Your chat privileges are suspended for 60 minutes.",
    ),
    ("@boot Mo", UNKNOWN),
    ("@ban Mo, 1h", UNKNOWN),
];

/// Have Mo use a command that waits after it used the store `uses` times, and
/// take away their right to it as Ada types, or as the operator does if that's
/// empty. Returns what Mo is told, and what's in the log apart from that.
async fn lose_right(uses: usize, text: &str, loss: &str) -> (Vec<String>, usize) {
    let (mut staff, bob) = staff().await;
    let mut player = staff.server.enter("bob", bob).await;
    player.send(report("Max", "Rude")).await;
    let ada = staff.store.find("Ada").await;
    let mut admin = staff.server.enter("ada", ada).await;
    settle(&mut staff.moderator);

    let waiting = staff.moderator.send(talk(text));
    let waiting = staff.store.start_after(uses, waiting);
    if loss.is_empty() {
        staff.store.inner.set_role("mo", Role::Player).unwrap();
    } else {
        command(&mut admin, loss).await;
    }
    let told = lines(&waiting.await);
    let by_mo = staff.log().into_iter().filter(|entry| entry.1 == "mo");
    let by_mo = by_mo.count();
    let sanctions = staff.store.get_sanctions("bob").await.unwrap();
    assert_eq!(sanctions.gag.is_some(), by_mo > 0, "{text}, {loss}");
    (told, by_mo)
}

#[tokio::test]
async fn a_command_stops_if_the_moderator_loses_the_right_to_it() {
    // It waits for Bob's role, and then to be stored.
    for uses in [1, 2] {
        for (loss, answer) in LOSSES {
            let (told, by_mo) = lose_right(uses, "@gag Bob, 1h", loss).await;
            // Only the store knows about it then, and a boot isn't in there. It
            // ends the connection, but the moderator still had the right.
            if (uses, loss) == (2, "@boot Mo") {
                continue;
            }
            assert!(
                told.contains(&answer.to_string()),
                "{uses}, {loss}: {told:?}"
            );
            assert_eq!(by_mo, 0, "{uses}, {loss}");
        }
    }
}

#[tokio::test]
async fn nobody_reads_reports_after_losing_the_right_to_it() {
    for (loss, answer) in LOSSES {
        let (told, _) = lose_right(1, "@reports", loss).await;
        assert!(told.contains(&answer.to_string()), "{loss}: {told:?}");
        assert!(!told.iter().any(|line| line.contains("Rude")), "{told:?}");
    }
}

#[tokio::test]
async fn a_command_stops_if_its_target_becomes_an_equal() {
    let (mut staff, bob) = staff().await;
    let _player = staff.server.enter("bob", bob).await;
    settle(&mut staff.moderator);
    let ban = staff.moderator.send(talk("@ban Bob, 1h"));
    let ban = staff.store.start_after(2, ban);
    staff.store.inner.set_role("bob", Role::Moderator).unwrap();
    assert_eq!(lines(&ban.await), ["You can't do that to Bob."]);
    assert_eq!(staff.log(), []);
}

/// Only accounts that exist can have a role, so nobody can register one first.
#[tokio::test]
async fn a_role_needs_an_account() {
    let store = MemoryStore::new();
    assert!(!store.set_role("admin", Role::Admin).unwrap());
    store.create_account("admin", "pw", 0.0).await.unwrap();
    assert_eq!(store.get_role("admin").await.unwrap(), Role::Player);
}

#[tokio::test]
async fn only_an_active_sanction_can_be_lifted() {
    let (mut staff, _) = staff().await;
    staff.command("@gag Bob, 1m").await;
    staff.server.wait(60);
    assert_eq!(staff.command("@ungag Bob").await, "Bob isn't gagged.");
    let sanctions = staff.store.get_sanctions("bob").await.unwrap();
    let until = Some(staff.server.now());
    let reason = String::new();
    assert_eq!(sanctions.gag, Some(Sanction { until, reason }));
}
