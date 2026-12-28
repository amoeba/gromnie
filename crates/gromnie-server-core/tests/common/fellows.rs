//! For tests with a fellowship.

use asheron_rs::enums::{ConfirmationType, GameAction, GameEvent};
use asheron_rs::gameevents::{CharacterConfirmationRequest, FellowshipFullUpdate};

use super::allegiance::{events, words};
use super::items::read;
use super::*;

/// Whether the player shares loot, from the next fellowship on.
pub async fn share_loot(player: &mut Player, on: bool) {
    // ShareFellowshipLoot in ACE's CharacterOption, which is off at first
    let option = GameAction::CharacterPlayerOptionChangedEvent as u32;
    let data = words(&[0x11, on.into()]);
    player.send(game_action(option, &data)).await;
}

/// Both are in a fellowship from here on, which `leader` founded.
pub async fn found_fellowship(leader: &mut Player, other: &mut Player, id: u32, shares: bool) {
    // A name with 2 letters, and whether they share experience
    let mut data = vec![2, 0, b'O', b'k'];
    data.extend(words(&[shares.into()]));
    let create = GameAction::FellowshipCreate as u32;
    leader.send(game_action(create, &data)).await;
    // IgnoreFellowshipRequests in ACE's CharacterOption, which is on at first
    let option = GameAction::CharacterPlayerOptionChangedEvent as u32;
    other.send(game_action(option, &words(&[0x02, 0]))).await;
    let recruit = GameAction::FellowshipRecruit as u32;
    leader.send(game_action(recruit, &words(&[id]))).await;
    let asked = events(
        &other.pushed(),
        GameEvent::CharacterConfirmationRequest as u32,
    );
    let context = read::<CharacterConfirmationRequest>(&asked[0]).context_id;
    let kind = ConfirmationType::Fellowship as u32;
    let answer = GameAction::CharacterConfirmationResponse as u32;
    let received = other
        .send(game_action(answer, &words(&[kind, context, 1])))
        .await;
    let update = events(&received, GameEvent::FellowshipFullUpdate as u32);
    let fellowship = read::<FellowshipFullUpdate>(&update[0]).fellowship;
    assert_eq!(fellowship.members.table.len(), 2);
    assert_eq!(fellowship.share_xp, shares);
    assert_eq!(fellowship.even_xp_split, shares);
}
