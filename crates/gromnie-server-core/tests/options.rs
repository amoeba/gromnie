//! Integration tests for the options that only matter to the client: the server keeps them.
//! Those that change what the server does are in the tests about that.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{CharacterOptions1, CharacterOptions2, GameAction, GameEvent};
use asheron_rs::gameevents::LoginPlayerDescription;
use common::allegiance::events;
use common::items::{action, read};
use common::*;

type Options = (CharacterOptions1, CharacterOptions2);

/// The options that the client is told when a character enters the world.
fn told(received: &[Received]) -> Options {
    let description = events(received, GameEvent::LoginPlayerDescription as u32);
    let description: LoginPlayerDescription = read(&description[0]);
    let module = description.player_module;
    let second = CharacterOptions2::from_bits_retain(module.option_flags.unwrap());
    (module.options, second)
}

/// The numbers are from ACE's CharacterOption.
fn one(option: u32, on: bool) -> Vec<u8> {
    let kind = GameAction::CharacterPlayerOptionChangedEvent;
    action(kind, &[option, on.into()])
}

fn all_at_once((first, second): Options) -> Vec<u8> {
    // Flags for the second set, the first set, no spells, and the second set
    let data = [0x40, first.bits(), 0, second.bits()];
    action(GameAction::CharacterCharacterOptionsEvent, &data)
}

/// Retail told all 93 new characters in the captures the same: 0x50C4A54A and 0x02948700.
/// One option differs: they didn't listen to the Roleplay channel.
fn defaults() -> Options {
    let first = CharacterOptions1::from_bits_retain(0x50C4_A54A);
    let second = CharacterOptions2::from_bits_retain(0x0294_8700);
    (first, second | CharacterOptions2::HEAR_ROLEPLAY_CHAT)
}

#[tokio::test]
async fn new_characters_have_retails_options() {
    let server = Server::new();
    let id = server.add("Ari", "Ari").await;
    let mut ari = server.log_in("Ari").await;
    let (first, second) = told(&ari.enter(id).await);
    assert!(first.contains(CharacterOptions1::FELLOWSHIP_SHARE_XP));
    assert_eq!((first, second), defaults());
}

#[tokio::test]
async fn options_are_kept() {
    let server = Server::new();
    let id = server.add("Ari", "Ari").await;
    let mut ari = server.log_in("Ari").await;
    ari.enter(id).await;
    let (first, second) = defaults();
    let changed = (
        first - CharacterOptions1::FELLOWSHIP_SHARE_XP,
        second | CharacterOptions2::LOCK_UI,
    );
    let others = (
        CharacterOptions1::DISABLE_MOST_WEATHER_EFFECTS | CharacterOptions1::ALLOW_GIVE,
        CharacterOptions2::PERSISTENT_AT_DAY | CharacterOptions2::HEAR_TRADE_CHAT,
    );
    for (choices, expected) in [
        (vec![one(0x0F, false), one(0x33, true)], changed),
        // There's no such option.
        (vec![one(0x35, true), one(u32::MAX, true)], changed),
        (vec![one(0x0F, true), one(0x33, false)], defaults()),
        (
            vec![one(0x02, false)],
            (
                defaults().0 - CharacterOptions1::IGNORE_FELLOWSHIP_REQUESTS,
                defaults().1,
            ),
        ),
        (vec![all_at_once(others)], others),
        (vec![all_at_once(defaults())], defaults()),
    ] {
        ari.send(action(GameAction::CharacterLoginCompleteNotification, &[]))
            .await;
        for choice in choices {
            assert_eq!(ari.send(choice).await, []);
        }
        ari.log_off().await;
        assert_eq!(told(&ari.enter(id).await), expected);
    }
}
