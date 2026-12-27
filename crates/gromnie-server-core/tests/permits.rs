//! Integration tests for who may loot whose corpse: what players read about that, and the
//! option to accept it. That it works is in `player_corpses.rs` and `pvp.rs`. The texts
//! are those that retail servers sent in January 2017, or ACE's where it says so.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{CharacterOptions1, GameAction, GameEvent};
use asheron_rs::gameevents::LoginPlayerDescription;
use common::allegiance::{events, words};
use common::items::{Told, action, read, told};
use common::*;

/// The number is from ACE's CharacterOption (`AcceptCorpseLootingPermissions`).
const ACCEPT: u32 = 0x10;
const NO_PERMITS: &str = "You do not have permission to loot anyone's corpse.";

fn about(what: GameAction, name: &str) -> Vec<u8> {
    game_action(what as u32, &string_bytes(name))
}

fn permit(name: &str) -> Vec<u8> {
    about(GameAction::CharacterAddPlayerPermission, name)
}

fn revoke(name: &str) -> Vec<u8> {
    about(GameAction::CharacterRemovePlayerPermission, name)
}

fn remove(name: &str) -> Vec<u8> {
    about(GameAction::CharacterRemoveFromPlayerConsentList, name)
}

fn who() -> Vec<u8> {
    action(GameAction::CharacterDisplayPlayerConsentList, &[])
}

fn clear() -> Vec<u8> {
    action(GameAction::CharacterClearPlayerConsentList, &[])
}

fn accept(on: bool) -> Vec<u8> {
    action(
        GameAction::CharacterPlayerOptionChangedEvent,
        &[ACCEPT, on.into()],
    )
}

fn text(text: &str) -> Told {
    Told::Text(text.into())
}

async fn enter(server: &Server, name: &str) -> Player {
    let id = server.add(name, name).await;
    let mut player = server.enter(name, id).await;
    player
        .send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    player
}

/// Ari, and Bo who accepts permissions.
async fn two(server: &Server) -> (Player, Player) {
    let (mut ari, mut bo) = (enter(server, "Ari").await, enter(server, "Bo").await);
    bo.send(accept(true)).await;
    ari.pushed();
    bo.pushed();
    (ari, bo)
}

async fn says(player: &mut Player, what: Vec<u8>) -> Vec<Told> {
    told(&player.send(what).await)
}

fn given(name: &str) -> Told {
    text(&format!(
        "You have given permission to {name} to loot one of your corpses. This permission will last one hour."
    ))
}

#[tokio::test]
async fn both_read_about_a_permission() {
    let server = Server::new();
    let (mut ari, mut bo) = two(&server).await;
    assert_eq!(says(&mut ari, permit(" bO ")).await, [given("Bo")]);
    let has = "Ari has given you permission to loot one of his or her corpses. This permission will last one hour.";
    assert_eq!(told(&bo.pushed()), [text(has)]);
    // Until Bo has used it, or an hour is over.
    let again = "Bo has not yet looted your corpse. Please wait until Bo has looted one of your corpses before you @permit him or her again.";
    server.wait(3599);
    assert_eq!(says(&mut ari, permit("Bo")).await, [text(again)]);
    server.wait(1);
    assert_eq!(says(&mut ari, permit("Bo")).await, [given("Bo")]);
}

#[tokio::test]
async fn some_cannot_get_a_permission() {
    let server = Server::new();
    let mut ari = enter(&server, "Ari").await;
    let mut bo = enter(&server, "Bo").await;
    ari.pushed();
    bo.pushed();
    // New characters don't accept any, as in ACE.
    let refuses = [text("Bo is not accepting permissions at this time.")];
    assert_eq!(says(&mut ari, permit("Bo")).await, refuses);
    bo.send(accept(true)).await;
    bo.send(accept(false)).await;
    assert_eq!(says(&mut ari, permit("Bo")).await, refuses);
    let own = Told::Status("You can always loot your own corpse!".into());
    assert_eq!(says(&mut ari, permit("ari")).await, [own]);
    let nobody = [text("That person is not available right now.")];
    assert_eq!(says(&mut ari, permit("Cid")).await, nobody);
    assert_eq!(says(&mut ari, revoke("Cid")).await, nobody);

    // Bo squelches Ari.
    bo.send(accept(true)).await;
    let squelch = [words(&[1, 0]), string_bytes("Ari"), words(&[1])].concat();
    let squelch = game_action(
        GameAction::CommunicationModifyCharacterSquelch as u32,
        &squelch,
    );
    bo.send(squelch).await;
    assert_eq!(says(&mut ari, permit("Bo")).await, refuses);
    assert_eq!(told(&bo.pushed()), []);
}

#[tokio::test]
async fn nobody_has_more_than_twenty_permissions() {
    let server = Server::new();
    let mut bo = enter(&server, "Bo").await;
    bo.send(accept(true)).await;
    let mut others = Vec::new();
    for letter in 'a'..='u' {
        let name = format!("Al{letter}");
        others.push(enter(&server, &name).await);
    }
    let (last, first) = others.split_last_mut().unwrap();
    assert_eq!(first.len(), 20);
    for other in first {
        assert_eq!(says(other, permit("Bo")).await, [given("Bo")]);
    }
    let refuses = [text("Bo is not accepting permissions at this time.")];
    assert_eq!(says(last, permit("Bo")).await, refuses);
    bo.send(remove("Ala")).await;
    assert_eq!(says(last, permit("Bo")).await, [given("Bo")]);
}

/// All of these texts are ACE's.
#[tokio::test]
async fn both_can_end_a_permission() {
    let server = Server::new();
    let (mut ari, mut bo) = two(&server).await;
    let own = [text("You always have permission to loot your corpse.")];
    assert_eq!(says(&mut ari, revoke("Ari")).await, own);
    assert_eq!(says(&mut bo, remove("Bo")).await, own);
    let without = [text("Bo doesn't have permission to loot your corpse.")];
    assert_eq!(says(&mut ari, revoke("Bo")).await, without);
    let without = [text("You don't have permission to loot Ari's corpse.")];
    assert_eq!(says(&mut bo, remove("Ari")).await, without);
    assert_eq!(says(&mut bo, who()).await, [text(NO_PERMITS)]);
    assert_eq!(says(&mut bo, clear()).await, [text(NO_PERMITS)]);

    ari.send(permit("Bo")).await;
    bo.pushed();
    let list = [text(
        "You have permissions to loot a corpse from these players:\nAri",
    )];
    assert_eq!(says(&mut bo, who()).await, list);
    let revoked = [text(
        "Bo's permission to loot your corpse has been revoked.",
    )];
    assert_eq!(says(&mut ari, revoke("bo")).await, revoked);
    let revoked = [text(
        "Ari has revoked permission to loot one of his or her corpses.",
    )];
    assert_eq!(told(&bo.pushed()), revoked);
    assert_eq!(says(&mut bo, who()).await, [text(NO_PERMITS)]);

    ari.send(permit("Bo")).await;
    bo.pushed();
    let removed = [text(
        "You have removed your permissions to loot Ari's corpse.",
    )];
    assert_eq!(says(&mut bo, remove("ari")).await, removed);
    assert_eq!(says(&mut bo, who()).await, [text(NO_PERMITS)]);

    ari.send(permit("Bo")).await;
    bo.pushed();
    let cleared = "You have cleared your consent list. Players will have to permit you again to allow you access to their corpse.";
    assert_eq!(says(&mut bo, clear()).await, [text(cleared)]);
    assert_eq!(says(&mut bo, who()).await, [text(NO_PERMITS)]);
}

#[tokio::test]
async fn permissions_end_when_their_owner_logs_off() {
    let server = Server::new();
    let mut ari = enter(&server, "Ari").await;
    let id = server.add("Bo", "Bo").await;
    let mut bo = server.enter("Bo", id).await;
    bo.send(accept(true)).await;
    assert_eq!(says(&mut ari, permit("Bo")).await, [given("Bo")]);
    bo.log_off().await;
    bo.enter(id).await;
    bo.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
        .await;
    assert_eq!(says(&mut bo, who()).await, [text(NO_PERMITS)]);
    // Bo still accepts them.
    assert_eq!(says(&mut ari, permit("Bo")).await, [given("Bo")]);
}

#[tokio::test]
async fn the_option_to_accept_permissions_is_kept() {
    let server = Server::new();
    let id = server.add("Ari", "Ari").await;
    let mut ari = server.log_in("Ari").await;
    let accepts = |received: &[Received]| {
        let description = events(received, GameEvent::LoginPlayerDescription as u32);
        let description: LoginPlayerDescription = read(&description[0]);
        description
            .player_module
            .options
            .contains(CharacterOptions1::ACCEPT_LOOT_PERMITS)
    };
    assert!(!accepts(&ari.enter(id).await));
    let all_at_once = |options: CharacterOptions1| {
        // Flags for the second set, the first set, no spells, and an empty second set
        action(
            GameAction::CharacterCharacterOptionsEvent,
            &[0x40, options.bits(), 0, 0],
        )
    };
    for (choice, expected) in [
        (accept(true), true),
        (accept(false), false),
        (all_at_once(CharacterOptions1::ACCEPT_LOOT_PERMITS), true),
        (all_at_once(CharacterOptions1::empty()), false),
    ] {
        ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
            .await;
        assert_eq!(ari.send(choice).await, []);
        ari.log_off().await;
        assert_eq!(accepts(&ari.enter(id).await), expected);
    }
}
