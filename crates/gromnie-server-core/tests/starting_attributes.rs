//! Integration tests for the attributes and vitals of new characters. The values are those of
//! retail captures from January 2017.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use asheron_rs::enums::{CharGenResponseType, GameEvent, HeritageGroup};
use asheron_rs::gameevents::LoginPlayerDescription;
use asheron_rs::types::{AttributeInfo, SecondaryAttributeInfo};
use common::items::read;
use common::looks::*;
use common::*;

/// The code that answers a message for creating a character.
fn answer(received: &[Received]) -> u32 {
    let payload = only(received, 0xF643);
    u32::from_le_bytes(payload[..4].try_into().unwrap())
}

/// The innate strength, endurance, coordination, quickness, focus and self that the client is
/// told, and for each vital the innate points and what it's at.
async fn told(choice: Choice) -> ([u32; 6], [[u32; 2]; 3]) {
    let (server, _) = server();
    let id = create(&server, "ari", choice).await;
    let received = server.log_in("ari").await.enter(id).await;
    let kind = (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
    let mut events = received.iter().filter(|(opcode, _)| *opcode == 0xF7B0);
    let (_, payload) = events.find(|(_, it)| it[8..12] == kind).unwrap();
    let description: LoginPlayerDescription = read(&payload[12..]);
    let all = description.qualities.attributes.unwrap();
    let innate = |it: Option<AttributeInfo>| it.unwrap().innate_points;
    let vital = |it: Option<SecondaryAttributeInfo>| {
        let it = it.unwrap();
        [it.attribute.innate_points, it.current]
    };
    (
        [
            innate(all.strength),
            innate(all.endurance),
            innate(all.coordination),
            innate(all.quickness),
            innate(all.focus),
            innate(all.self_),
        ],
        [all.health, all.stamina, all.mana].map(vital),
    )
}

/// What Bow Hunters start with. Their coordination and quickness are the same, so the other one
/// is a Swashbuckler. Vitals follow from endurance and self alone, and are full.
#[tokio::test]
async fn new_characters_have_the_attributes_that_they_chose() {
    for (attributes, vitals) in [
        ([40, 30, 100, 100, 50, 10], [15, 30, 10]),
        ([100, 60, 100, 50, 10, 10], [30, 60, 10]),
        // Half of 25 is rounded up. Not all points have to be spent.
        ([25, 25, 100, 100, 50, 10], [13, 25, 10]),
    ] {
        let choice = Choice {
            attributes,
            ..CHOICE
        };
        let vitals = vitals.map(|current| [0, current]);
        assert_eq!(told(choice).await, (attributes, vitals));
    }
}

/// The client sends 10 for each of theirs.
#[tokio::test]
async fn olthoi_have_attributes_of_their_own() {
    for (heritage, attributes, vitals) in [
        (
            HeritageGroup::Olthoi,
            [350, 350, 350, 300, 200, 200],
            [[325, 500], [325, 675], [0, 200]],
        ),
        (
            HeritageGroup::OlthoiAcid,
            [200, 200, 250, 300, 400, 400],
            [[400, 500], [400, 600], [400, 800]],
        ),
    ] {
        let choice = Choice {
            heritage: heritage as u32,
            ..CHOICE
        };
        assert_eq!(told(choice).await, (attributes, vitals));
    }
}

/// As in ACE. The client can't choose any of these.
#[tokio::test]
async fn nobody_gets_attributes_that_the_client_does_not_offer() {
    let (server, _) = server();
    let mut player = server.log_in("ari").await;
    for attributes in [
        [9, 10, 10, 10, 10, 10],
        [10, 10, 10, 10, 10, 101],
        [u32::MAX, 10, 10, 10, 10, 10],
        // 331 points
        [100, 100, 100, 11, 10, 10],
    ] {
        let choice = Choice {
            attributes,
            ..CHOICE
        };
        let received = player.send(choice.message("ari", "Ari")).await;
        assert_eq!(answer(&received), CharGenResponseType::Corrupt as u32);
    }
    let received = player.send(CHOICE.message("ari", "Ari")).await;
    assert_eq!(answer(&received), CharGenResponseType::OK as u32);
}
