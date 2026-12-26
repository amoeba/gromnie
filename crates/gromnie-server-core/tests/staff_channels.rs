//! Integration tests for advocates and the channels for staff.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::moderation::Role;

const GAME_EVENT: u32 = 0xF7B0;
const TEXTBOX: u32 = 0xF7E0;

// Game actions
const MODIFY_ACCOUNT_SQUELCH: u32 = 0x59;
const JOIN: u32 = 0x145;
const LEAVE: u32 = 0x146;
/// Also a game event.
const BROADCAST: u32 = 0x147;
/// Also a game event.
const LIST: u32 = 0x148;
/// Also a game event.
const INDEX: u32 = 0x149;

// Game events
const WEENIE_ERROR: u32 = 0x28A;
const WEENIE_ERROR_WITH_STRING: u32 = 0x28B;

const CANT_USE_CHANNEL: u32 = 0x423;
const ENTERED: u32 = 0x51B;
const LEFT: u32 = 0x51C;

const ABUSE: u32 = 0x1;
const ADMIN: u32 = 0x2;
const AUDIT: u32 = 0x4;
const ADVOCATE_1: u32 = 0x8;
const ADVOCATE_2: u32 = 0x10;
const ADVOCATE_3: u32 = 0x20;
const SENTINEL: u32 = 0x200;
const CHANNELS: [u32; 7] = [
    ABUSE, ADMIN, AUDIT, ADVOCATE_1, ADVOCATE_2, ADVOCATE_3, SENTINEL,
];

/// What a client shows in its chat window.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    /// A line on a channel. Who said it is empty for the player.
    Line(u32, String, String),
    Listeners(Vec<String>),
    Channels(Vec<String>),
    Error(u32),
    Notice(u32, String),
    Text(String),
}

fn line(channel: u32, speaker: &str, text: &str) -> Shown {
    Shown::Line(channel, speaker.into(), text.into())
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> u32 {
        let (number, rest) = self.0.split_first_chunk().unwrap();
        self.0 = rest;
        u32::from_le_bytes(*number)
    }

    fn string(&mut self) -> String {
        let length = u16::from_le_bytes([self.0[0], self.0[1]]) as usize;
        let text = self.0[2..2 + length].iter().map(|b| *b as char).collect();
        self.0 = &self.0[(2 + length).next_multiple_of(4)..];
        text
    }

    fn strings(&mut self) -> Vec<String> {
        (0..self.number()).map(|_| self.string()).collect()
    }
}

fn shown(received: &[Received]) -> Vec<Shown> {
    let mut all = Vec::new();
    for (opcode, payload) in received {
        let mut reader = Reader(payload);
        if *opcode == TEXTBOX {
            all.push(Shown::Text(reader.string()));
            continue;
        }
        if *opcode != GAME_EVENT {
            continue;
        }
        reader.number(); // Character
        reader.number(); // Sequence
        all.push(match reader.number() {
            BROADCAST => Shown::Line(reader.number(), reader.string(), reader.string()),
            LIST => Shown::Listeners(reader.strings()),
            INDEX => Shown::Channels(reader.strings()),
            WEENIE_ERROR => Shown::Error(reader.number()),
            WEENIE_ERROR_WITH_STRING => Shown::Notice(reader.number(), reader.string()),
            _ => continue,
        });
        assert!(reader.0.is_empty(), "bytes left in {payload:x?}");
    }
    all
}

/// Everything that the server has for this player.
fn heard(player: &mut Player) -> Vec<Shown> {
    (0..5).flat_map(|_| shown(&player.pushed())).collect()
}

fn say(channel: u32, text: &str) -> Vec<u8> {
    let data = [&channel.to_le_bytes()[..], &string_bytes(text)].concat();
    game_action(BROADCAST, &data)
}

fn about(action: u32, channel: u32) -> Vec<u8> {
    game_action(action, &channel.to_le_bytes())
}

struct Staff {
    server: Server,
    store: Arc<FlakyStore>,
    player: Player,
    advocate: Player,
    moderator: Player,
    admin: Player,
}

/// The player Bob, the advocate Avi, the moderator Mo and the admin Ada, all in
/// the world. Accounts are called like their only character, in lowercase.
async fn staff() -> Staff {
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    let mut players = Vec::new();
    for (name, role) in [
        ("Bob", Role::Player),
        ("Avi", Role::Advocate),
        ("Mo", Role::Moderator),
        ("Ada", Role::Admin),
    ] {
        let account = name.to_lowercase();
        let id = server.add(&account, name).await;
        assert!(store.inner.set_role(&account, role).unwrap());
        players.push(server.enter(&account, id).await);
    }
    for player in &mut players {
        heard(player);
    }
    let [player, advocate, moderator, admin] = players.try_into().ok().unwrap();
    Staff {
        server,
        store,
        player,
        advocate,
        moderator,
        admin,
    }
}

impl Staff {
    fn everyone(&mut self) -> [(&'static str, &mut Player); 4] {
        [
            ("Bob", &mut self.player),
            ("Avi", &mut self.advocate),
            ("Mo", &mut self.moderator),
            ("Ada", &mut self.admin),
        ]
    }

    /// What Bob, Avi, Mo and Ada have waiting.
    fn heard(&mut self) -> [Vec<Shown>; 4] {
        self.everyone().map(|(_, player)| heard(player))
    }

    fn set_role(&self, account: &str, role: Role) {
        assert!(self.store.inner.set_role(account, role).unwrap());
    }
}

/// Who is on a channel, by their place in `Staff::everyone`.
fn members(channel: u32) -> std::ops::Range<usize> {
    match channel {
        ADMIN => 3..4,
        AUDIT | SENTINEL => 2..4,
        _ => 1..4,
    }
}

#[tokio::test]
async fn a_channel_is_for_those_with_the_role_only() {
    let mut staff = staff().await;
    for channel in CHANNELS {
        for speaker in 0..4 {
            let (name, player) = staff.everyone().into_iter().nth(speaker).unwrap();
            let answer = shown(&player.send(say(channel, "Psst")).await);
            let may_speak = members(channel).contains(&speaker);
            let expected = if may_speak {
                line(channel, "", "Psst")
            } else {
                Shown::Error(CANT_USE_CHANNEL)
            };
            assert_eq!(answer, [expected], "{name} on 0x{channel:x}");
            for (listener, heard) in staff.heard().into_iter().enumerate() {
                let hears =
                    may_speak && listener != speaker && members(channel).contains(&listener);
                let expected = hears.then(|| line(channel, name, "Psst"));
                let expected: Vec<Shown> = expected.into_iter().collect();
                assert_eq!(heard, expected, "{name} to {listener} on 0x{channel:x}");
            }
        }
        staff.server.wait(60);
    }
}

#[tokio::test]
async fn players_learn_nothing_about_the_channels() {
    let mut staff = staff().await;
    for failing in [false, true] {
        staff.store.failing.store(failing, Ordering::Relaxed);
        for channel in CHANNELS {
            for action in [JOIN, LEAVE, LIST, INDEX] {
                let received = staff.player.send(about(action, channel)).await;
                assert_eq!(received, [], "0x{action:x} for 0x{channel:x}");
            }
            // It's the same for each channel, and however often they try.
            let received = staff.player.send(say(channel, "Hi")).await;
            assert_eq!(shown(&received), [Shown::Error(CANT_USE_CHANNEL)]);
        }
    }
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);
}

/// The client's numbers are flags, but only one channel at a time makes sense.
#[tokio::test]
async fn only_channels_that_exist_count() {
    let mut staff = staff().await;
    for channel in [0, 0x3, 0x40, 0x100, 0x400, 0x401, 0x73F, 0x8000, u32::MAX] {
        for action in [
            about(JOIN, channel),
            about(LEAVE, channel),
            about(LIST, channel),
            say(channel, "Hi"),
        ] {
            assert_eq!(staff.admin.send(action).await, [], "0x{channel:x}");
        }
    }
    for action in [JOIN, LEAVE, LIST, BROADCAST] {
        let received = staff.admin.send(game_action(action, &[2, 0])).await;
        assert_eq!(received, [], "cut off 0x{action:x}");
    }
    // A length that's a lie
    let lie = [&ADMIN.to_le_bytes()[..], &[0xFF, 0x7F, b'x', 0]].concat();
    assert_eq!(staff.admin.send(game_action(BROADCAST, &lie)).await, []);
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);
}

#[tokio::test]
async fn staff_can_see_which_channels_they_have() {
    let mut staff = staff().await;
    for (player, expected) in [
        (&mut staff.advocate, &["Abuse", "Av1", "Av2", "Av3"][..]),
        (
            &mut staff.moderator,
            &["Abuse", "Audit", "Av1", "Av2", "Av3", "Sentinel"],
        ),
        (
            &mut staff.admin,
            &["Abuse", "Admin", "Audit", "Av1", "Av2", "Av3", "Sentinel"],
        ),
    ] {
        let received = player.send(game_action(INDEX, &[])).await;
        let expected = expected.iter().map(|name| name.to_string()).collect();
        assert_eq!(shown(&received), [Shown::Channels(expected)]);
    }
}

fn listeners(names: &[&str]) -> [Shown; 1] {
    [Shown::Listeners(
        names.iter().map(|name| name.to_string()).collect(),
    )]
}

#[tokio::test]
async fn staff_can_leave_a_channel_until_they_join_it_again() {
    let mut staff = staff().await;
    let received = staff.admin.send(about(LIST, ABUSE)).await;
    assert_eq!(shown(&received), listeners(&["Ada", "Avi", "Mo"]));

    let received = staff.moderator.send(about(LEAVE, ABUSE)).await;
    assert_eq!(shown(&received), [Shown::Notice(LEFT, "Abuse".into())]);
    let received = staff.moderator.send(about(LEAVE, ABUSE)).await;
    assert_eq!(shown(&received), [], "they had left already");

    // It lasts until the next time.
    let id = staff.store.find("Mo").await;
    staff.moderator = staff.server.enter("mo", id).await;
    staff.heard();
    let received = staff.advocate.send(say(ABUSE, "Hi")).await;
    assert_eq!(shown(&received), [line(ABUSE, "", "Hi")]);
    let hi = vec![line(ABUSE, "Avi", "Hi")];
    assert_eq!(staff.heard(), [vec![], vec![], vec![], hi]);
    let received = staff.admin.send(about(LIST, ABUSE)).await;
    assert_eq!(shown(&received), listeners(&["Ada", "Avi"]));
    // Who doesn't listen can't talk either.
    assert_eq!(staff.moderator.send(say(ABUSE, "Hi")).await, []);
    // The others are still on.
    let received = staff.moderator.send(say(ADVOCATE_1, "Hi")).await;
    assert_eq!(shown(&received), [line(ADVOCATE_1, "", "Hi")]);
    staff.heard();

    let received = staff.moderator.send(about(JOIN, ABUSE)).await;
    assert_eq!(shown(&received), [Shown::Notice(ENTERED, "Abuse".into())]);
    staff.advocate.send(say(ABUSE, "Welcome")).await;
    let welcome = [line(ABUSE, "Avi", "Welcome")];
    assert_eq!(heard(&mut staff.moderator), welcome);
}

#[tokio::test]
async fn staff_cannot_join_or_list_a_channel_above_their_role() {
    let mut staff = staff().await;
    for action in [JOIN, LEAVE, LIST] {
        for channel in [ADMIN, AUDIT, SENTINEL] {
            let received = staff.advocate.send(about(action, channel)).await;
            assert_eq!(received, [], "0x{action:x} for 0x{channel:x}");
        }
        assert_eq!(staff.moderator.send(about(action, ADMIN)).await, []);
    }
    let received = staff.admin.send(about(LIST, ADMIN)).await;
    assert_eq!(shown(&received), listeners(&["Ada"]));
}

/// The operator changes the store, not the server that runs.
#[tokio::test]
async fn losing_a_role_counts_at_once() {
    let mut staff = staff().await;
    staff.set_role("mo", Role::Player);
    staff.set_role("ada", Role::Advocate);

    // They don't hear anything, even if they haven't tried to do anything.
    staff.advocate.send(say(ABUSE, "Secret")).await;
    let secret = vec![line(ABUSE, "Avi", "Secret")];
    assert_eq!(staff.heard(), [vec![], vec![], vec![], secret]);
    let received = staff.advocate.send(about(LIST, ABUSE)).await;
    assert_eq!(shown(&received), listeners(&["Ada", "Avi"]));

    for action in [
        about(JOIN, ABUSE),
        about(LEAVE, ABUSE),
        about(LIST, ABUSE),
        about(INDEX, 0),
    ] {
        assert_eq!(staff.moderator.send(action).await, []);
    }
    for (player, channel) in [(&mut staff.moderator, ABUSE), (&mut staff.admin, SENTINEL)] {
        let received = player.send(say(channel, "Hi")).await;
        assert_eq!(shown(&received), [Shown::Error(CANT_USE_CHANNEL)]);
    }
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);

    // A new one needs another login, and so the password.
    staff.set_role("bob", Role::Admin);
    let received = staff.player.send(say(ADMIN, "Hi")).await;
    assert_eq!(shown(&received), [Shown::Error(CANT_USE_CHANNEL)]);
    staff.set_role("ada", Role::Admin);
    let id = staff.store.find("Ada").await;
    staff.admin = staff.server.enter("ada", id).await;
    staff.heard();
    let received = staff.admin.send(say(ADMIN, "Hi")).await;
    assert_eq!(shown(&received), [line(ADMIN, "", "Hi")]);
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);
}

#[tokio::test]
async fn whoever_loses_the_right_while_speaking_is_not_heard() {
    let mut staff = staff().await;
    // The roles of those who listen come first, and then the speaker's own.
    let speak = staff.moderator.send(say(SENTINEL, "Hi"));
    let speak = staff.store.start_after(2, speak);
    assert!(staff.store.inner.set_role("mo", Role::Player).unwrap());
    let received = speak.await;
    assert_eq!(shown(&received), [Shown::Error(CANT_USE_CHANNEL)]);
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);

    let speak = staff.advocate.send(say(ABUSE, "Rude"));
    let speak = staff.store.start_after(1, speak);
    staff.admin.send(talk("@gag Avi, 1h")).await;
    let received = shown(&speak.await);
    let notice = "Your chat privileges are suspended for 60 minutes.";
    assert_eq!(received, [Shown::Text(notice.into())]);
    let heard = staff.heard().concat();
    assert!(!format!("{heard:?}").contains("Rude"), "{heard:?}");
}

#[tokio::test]
async fn a_replaced_session_only_learns_that() {
    let notice = "Your character has entered the world from somewhere else.";
    for action in [about(LIST, ABUSE), about(JOIN, ABUSE), about(INDEX, 0)] {
        let mut staff = staff().await;
        let id = staff.store.find("Ada").await;
        let ask = staff.store.start_after(0, staff.admin.send(action));
        let _new = staff.server.enter("ada", id).await;
        assert_eq!(shown(&ask.await), [Shown::Text(notice.into())]);
    }
}

#[tokio::test]
async fn nobody_speaks_while_roles_cannot_be_read() {
    let mut staff = staff().await;
    staff.store.failing.store(true, Ordering::Relaxed);
    for action in [say(ADMIN, "Hi"), about(LIST, ADMIN), about(LEAVE, ADMIN)] {
        let received = shown(&staff.admin.send(action).await);
        assert!(
            matches!(&received[..], [Shown::Text(text)] if text.contains("couldn't")),
            "{received:?}"
        );
    }
    staff.store.failing.store(false, Ordering::Relaxed);
    let received = staff.admin.send(about(LIST, ADMIN)).await;
    assert_eq!(shown(&received), listeners(&["Ada"]));
}

#[tokio::test]
async fn gagged_staff_cannot_speak() {
    let mut staff = staff().await;
    staff.admin.send(talk("@gag Mo, 1h")).await;
    staff.heard();
    let notice = "Your chat privileges are suspended for 60 minutes.";
    for channel in [ABUSE, ADMIN, SENTINEL] {
        let received = staff.moderator.send(say(channel, "Hi")).await;
        assert_eq!(shown(&received), [Shown::Text(notice.into())]);
    }
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);
}

#[tokio::test]
async fn staff_do_not_hear_those_they_squelched() {
    let mut staff = staff().await;
    let squelch = [&1u32.to_le_bytes()[..], &string_bytes("Avi")].concat();
    let squelch = game_action(MODIFY_ACCOUNT_SQUELCH, &squelch);
    staff.moderator.send(squelch).await;
    staff.heard();
    staff.advocate.send(say(ABUSE, "Hi")).await;
    let hi = vec![line(ABUSE, "Avi", "Hi")];
    assert_eq!(staff.heard(), [vec![], vec![], vec![], hi]);
}

#[tokio::test]
async fn messages_are_limited() {
    let mut staff = staff().await;
    assert_eq!(staff.advocate.send(say(ABUSE, " ")).await, []);
    let text = "x".repeat(1001);
    let datagram = say(ABUSE, &text);
    let mut received = Vec::new();
    let chunks: Vec<&[u8]> = datagram[36..].chunks(448).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let part = fragment(chunks.len() as u16, i as u16, chunk);
        received.extend(staff.advocate.send(packet(4, &part)).await);
    }
    let too_long = Shown::Text("That message is too long.".into());
    assert_eq!(shown(&received), [too_long]);
    assert_eq!(staff.heard(), [const { Vec::new() }; 4]);

    // Each message uses the store for everyone who listens.
    staff.server.wait(60);
    let mut said = 0;
    for _ in 0..100 {
        let received = shown(&staff.advocate.send(say(ABUSE, "Spam")).await);
        said += usize::from(received == [line(ABUSE, "", "Spam")]);
    }
    assert_eq!(said, 20);
    let heard = shown(&staff.advocate.send(about(LIST, ABUSE)).await);
    assert!(matches!(&heard[..], [Shown::Text(_)]), "{heard:?}");
    // That's about one account, and doesn't keep moderators from their work.
    let received = staff.moderator.send(say(ABUSE, "Stop")).await;
    assert!(shown(&received).contains(&line(ABUSE, "", "Stop")));
    staff.server.wait(3);
    let received = staff.advocate.send(say(ABUSE, "Sorry")).await;
    assert!(shown(&received).contains(&line(ABUSE, "", "Sorry")));
}

#[tokio::test]
async fn what_moderators_do_is_on_the_audit_channel() {
    let mut staff = staff().await;
    let received = staff.moderator.send(talk("@gag Bob, 5m, rude")).await;
    let text = "Gagged the account of Bob for 5 minutes. Reason: rude";
    let mut own = shown(&received);
    own.extend(heard(&mut staff.moderator));
    assert!(own.contains(&line(AUDIT, "", text)), "{own:?}");
    assert_eq!(heard(&mut staff.admin), [line(AUDIT, "Mo", text)]);
    assert_eq!(heard(&mut staff.advocate), []);
    let told = heard(&mut staff.player);
    assert!(!format!("{told:?}").contains("Mo"), "{told:?}");

    // Also if they left the channel, but not if nothing happened.
    staff.moderator.send(about(LEAVE, AUDIT)).await;
    staff.moderator.send(talk("@gag Ada")).await;
    staff.moderator.send(talk("@ungag Bob")).await;
    let done = [line(AUDIT, "Mo", "Bob can talk again.")];
    assert_eq!(heard(&mut staff.admin), done);
    assert!(!format!("{:?}", heard(&mut staff.moderator)).contains("Line"));
}

#[tokio::test]
async fn advocates_cannot_moderate() {
    let mut staff = staff().await;
    for text in ["@boot Bob", "@gag Bob", "@reports", "@unban Bob"] {
        let received = staff.advocate.send(talk(text)).await;
        let unknown = [Shown::Text("Unknown command.".into())];
        assert_eq!(shown(&received), unknown, "{text}");
    }
    let received = staff.moderator.send(talk("@boot Avi")).await;
    assert!(shown(&received).contains(&Shown::Text("Booted Avi.".into())));
    staff.advocate.pushed();
    assert!(staff.advocate.conn.is_over());
}

#[tokio::test]
async fn what_staff_say_is_not_logged() {
    let mut staff = staff().await;
    staff.admin.send(say(ADMIN, "Secret")).await;
    staff.player.send(say(ADMIN, "Secret")).await;
    for (name, player) in staff.everyone() {
        assert!(!player.log().contains("Secret"), "{name}");
    }
}

#[tokio::test]
async fn nobody_is_on_a_channel_outside_of_the_world() {
    let mut staff = staff().await;
    staff.moderator.log_off().await;
    staff.heard();
    for action in [say(ABUSE, "Hi"), about(LIST, ABUSE), about(INDEX, 0)] {
        assert_eq!(staff.moderator.send(action).await, []);
    }
    staff.advocate.send(say(ABUSE, "Hi")).await;
    assert_eq!(heard(&mut staff.moderator), []);
    let received = staff.advocate.send(about(LIST, ABUSE)).await;
    assert_eq!(shown(&received), listeners(&["Ada", "Avi"]));
}
