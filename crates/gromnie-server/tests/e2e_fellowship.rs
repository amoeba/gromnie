//! End-to-end fellowship tests: several real `gromnie-client`s that play
//! together on a real `gromnie-server` over UDP.

mod common;

use std::time::Duration;

use common::TestServer;
use gromnie_client::api::GromnieClient;
use gromnie_client::client::Scene;
use gromnie_events::{
    CHANNEL_FELLOW, CONFIRMATION_TYPE_FELLOWSHIP, ClientEvent, FellowshipInfo, GameEventMsg,
    ProtocolEvent,
};
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;

const TIMEOUT: Duration = Duration::from_secs(10);

/// `WeenieError::YouMustBeLeaderOfFellowship`
const MUST_BE_LEADER: u32 = 0x041D;
/// `WeenieError::CharacterNotAvailable`
const CHARACTER_NOT_AVAILABLE: u32 = 0x052B;

struct Player {
    client: GromnieClient,
    events: Receiver<ClientEvent>,
    id: u32,
    name: String,
    /// What the events so far say about the player's fellowship.
    fellowship: FellowshipInfo,
}

impl Player {
    /// Log in to a new account and enter the world as a new character, which
    /// is named after the account. Others can invite it.
    async fn enter(server: &TestServer, account: &str) -> Self {
        let client = GromnieClient::builder()
            .with_server(format!("127.0.0.1:{}", server.port))
            .with_account(account, "pw")
            .with_connect_timeout(Duration::from_secs(45))
            .connect()
            .await
            .expect("login should succeed");
        let events = client.subscribe();
        let character = client.create_character(account).await.expect("create");
        let name = character.name;
        client.enter_world(&name).await.expect("enter the world");
        assert!(matches!(client.scene(), Scene::InWorld(_)));
        let id = character.character_id.0;
        let mut player = Self {
            client,
            events,
            id,
            name,
            fellowship: FellowshipInfo::default(),
        };
        let client = &player.client;
        client.ignore_fellowship_requests(false).await.unwrap();
        // Once this is answered, the server knows about the option.
        client.tell("Nobody", "Psst").await.unwrap();
        player.error(CHARACTER_NOT_AVAILABLE).await;
        player
    }

    fn follow_fellowship(&mut self, event: &GameEventMsg) {
        match event {
            GameEventMsg::FellowshipUpdated { fellowship } => self.fellowship = fellowship.clone(),
            GameEventMsg::FellowshipMemberUpdated { member, .. } => {
                let members = &mut self.fellowship.members;
                members.retain(|m| m.id != member.id);
                members.push(member.clone());
                members.sort_by_key(|m| m.id);
            }
            _ => {}
        }
    }

    /// Wait for the first game event that `pick` returns something for.
    async fn wait_for<T>(&mut self, what: &str, pick: impl Fn(&GameEventMsg) -> Option<T>) -> T {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let event = tokio::time::timeout_at(deadline, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .expect("event stream");
            if let ClientEvent::Protocol(ProtocolEvent::GameEvent(event)) = event {
                self.follow_fellowship(&event.event);
                if let Some(found) = pick(&event.event) {
                    return found;
                }
            }
        }
    }

    async fn fellowship(
        &mut self,
        what: &str,
        matches: impl Fn(&FellowshipInfo) -> bool,
    ) -> FellowshipInfo {
        loop {
            self.wait_for(what, |event| match event {
                GameEventMsg::FellowshipUpdated { .. }
                | GameEventMsg::FellowshipMemberUpdated { .. } => Some(()),
                _ => None,
            })
            .await;
            if matches(&self.fellowship) {
                return self.fellowship.clone();
            }
        }
    }

    /// Wait for an invitation from `inviter` and return its context ID.
    async fn invitation(&mut self, inviter: &str) -> u32 {
        self.wait_for("a fellowship invitation", |event| match event {
            GameEventMsg::ConfirmationRequested {
                confirmation_type: CONFIRMATION_TYPE_FELLOWSHIP,
                context_id,
                text,
            } => {
                assert_eq!(text, inviter, "the invitation should name the inviter");
                Some(*context_id)
            }
            _ => None,
        })
        .await
    }

    /// Wait until this player sees one called `name`, or doesn't anymore.
    /// Returns the ID.
    async fn sees(&self, name: &str, expected: bool) -> Option<u32> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let players = self.client.nearby_players();
            let found = players.iter().find(|player| player.name == name);
            if found.is_some() == expected {
                return found.map(|player| player.id);
            }
            assert!(
                Instant::now() < deadline,
                "{name} nearby should be {expected}: {players:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn error(&mut self, code: u32) {
        self.wait_for(&format!("error 0x{code:04x}"), |event| match event {
            GameEventMsg::WeenieError { code: got } if *got == code => Some(()),
            _ => None,
        })
        .await
    }

    /// Wait for a line of fellowship chat and return who said it.
    async fn hears(&mut self, text: &str) -> String {
        self.wait_for(text, |event| match event {
            GameEventMsg::ChannelBroadcast {
                channel: CHANNEL_FELLOW,
                sender_name,
                message,
            } if message == text => Some(sender_name.clone()),
            _ => None,
        })
        .await
    }

    /// Wait for a line of local chat or an emote, as a player would read it.
    async fn reads(&mut self, line: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let event = tokio::time::timeout_at(deadline, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("{} never read {line:?}", self.name))
                .expect("event stream");
            if let ClientEvent::Protocol(event) = event
                && event
                    .as_chat_message()
                    .is_some_and(|chat| chat.text == line)
            {
                return;
            }
        }
    }

    async fn join(&mut self, inviter: &mut Player) {
        inviter.client.recruit_fellow(self.id).await.unwrap();
        let context = self.invitation(&inviter.name).await;
        self.client
            .respond_to_fellowship_invite(context, true)
            .await
            .unwrap();
        let id = self.id;
        for player in [self, inviter] {
            player
                .fellowship("the new member", |f| f.members.iter().any(|m| m.id == id))
                .await;
        }
    }
}

#[tokio::test]
async fn players_can_form_open_and_disband_a_fellowship() {
    let server = TestServer::spawn("fellowship", None);
    let mut leader = Player::enter(&server, "fellow-leader").await;
    let mut friend = Player::enter(&server, "fellow-friend").await;
    let mut third = Player::enter(&server, "fellow-third").await;

    // Create.
    leader
        .client
        .create_fellowship("Roadhouse", true)
        .await
        .unwrap();
    let fellowship = leader.fellowship("the new fellowship", |_| true).await;
    assert_eq!(fellowship.name, "Roadhouse");
    assert_eq!(fellowship.leader_id, leader.id);
    assert!(!fellowship.open, "fellowships should start closed");
    assert_eq!(fellowship.members.len(), 1);

    // Invite and join. Both see both members.
    leader.client.recruit_fellow(friend.id).await.unwrap();
    let context = friend.invitation(&leader.name).await;
    friend
        .client
        .respond_to_fellowship_invite(context, true)
        .await
        .unwrap();
    for player in [&mut leader, &mut friend] {
        let two = player.fellowship("two members", |f| f.members.len() == 2);
        assert_eq!(two.await.name, "Roadhouse");
    }

    // Only the leader can recruit for a closed fellowship, or open it.
    friend.client.recruit_fellow(third.id).await.unwrap();
    friend.error(MUST_BE_LEADER).await;
    friend.client.set_fellowship_open(true).await.unwrap();
    friend.error(MUST_BE_LEADER).await;

    // Once it's open, any member can recruit.
    leader.client.set_fellowship_open(true).await.unwrap();
    friend.fellowship("an open fellowship", |f| f.open).await;
    friend.client.recruit_fellow(third.id).await.unwrap();
    let context = third.invitation(&friend.name).await;
    third
        .client
        .respond_to_fellowship_invite(context, true)
        .await
        .unwrap();
    for player in [&mut leader, &mut friend, &mut third] {
        player
            .fellowship("three members", |f| f.members.len() == 3)
            .await;
    }

    // Only the leader can disband.
    third.client.disband_fellowship().await.unwrap();
    third.error(MUST_BE_LEADER).await;
    leader.client.disband_fellowship().await.unwrap();
    for player in [&mut leader, &mut friend, &mut third] {
        player
            .wait_for("the fellowship to disband", |event| {
                matches!(event, GameEventMsg::FellowshipDisbanded).then_some(())
            })
            .await;
    }
}

#[tokio::test]
async fn a_new_leader_takes_over_when_the_leader_disconnects() {
    let server = TestServer::spawn("fellowship-succession", None);
    let mut leader = Player::enter(&server, "succession-leader").await;
    let mut friend = Player::enter(&server, "succession-friend").await;
    leader
        .client
        .create_fellowship("Heirs", false)
        .await
        .unwrap();
    friend.join(&mut leader).await;

    leader.client.disconnect().await.unwrap();

    let friend_id = friend.id;
    let left = friend
        .fellowship("the friend to lead", |f| f.leader_id == friend_id)
        .await;
    assert_eq!(left.members.len(), 1);
}

#[tokio::test]
async fn two_players_share_a_fellowship_and_its_chat() {
    let server = TestServer::spawn("fellowship-chat", None);
    let mut leader = Player::enter(&server, "chat-leader").await;
    let mut friend = Player::enter(&server, "chat-friend").await;
    leader
        .client
        .create_fellowship("Talkers", true)
        .await
        .unwrap();
    leader.client.recruit_fellow(friend.id).await.unwrap();
    let context = friend.invitation(&leader.name).await;
    friend
        .client
        .respond_to_fellowship_invite(context, true)
        .await
        .unwrap();

    // Each is in the other's list.
    let mut both = [leader.id, friend.id];
    both.sort();
    for player in [&mut leader, &mut friend] {
        let list = player.fellowship("both members", |f| f.members.len() == 2);
        let ids: Vec<u32> = list.await.members.iter().map(|m| m.id).collect();
        assert_eq!(ids, both);
    }

    // They can talk both ways. The sender's own copy has no name.
    leader.client.say_to_fellowship("Ready?").await.unwrap();
    assert_eq!(friend.hears("Ready?").await, leader.name);
    assert_eq!(leader.hears("Ready?").await, "");
    friend.client.say_to_fellowship("Ready!").await.unwrap();
    assert_eq!(leader.hears("Ready!").await, friend.name);
    assert_eq!(friend.hears("Ready!").await, "");
}

#[tokio::test]
async fn players_see_each_other_and_can_invite_whom_they_see() {
    let server = TestServer::spawn("fellowship-nearby", None);
    let mut leader = Player::enter(&server, "nearby-leader").await;
    let mut friend = Player::enter(&server, "nearby-friend").await;

    // The one who was there first sees the other arrive, and vice versa.
    assert_eq!(friend.sees(&leader.name, true).await, Some(leader.id));
    let seen = leader.sees(&friend.name, true).await.unwrap();
    assert_eq!(leader.client.nearby_players().len(), 1, "not oneself");

    // What they see is all it takes to invite someone.
    let leader_client = &leader.client;
    leader_client.create_fellowship("Seen", true).await.unwrap();
    leader_client.recruit_fellow(seen).await.unwrap();
    let context = friend.invitation(&leader.name).await;
    let answer = friend.client.respond_to_fellowship_invite(context, true);
    answer.await.unwrap();
    let both = |f: &FellowshipInfo| f.members.len() == 2;
    leader.fellowship("both members", both).await;

    // Whoever leaves the world is gone.
    let name = friend.name.clone();
    friend.client.disconnect().await.unwrap();
    leader.sees(&name, false).await;
}

#[tokio::test]
async fn players_hear_each_other_and_see_emotes() {
    let server = TestServer::spawn("local-chat", None);
    let mut speaker = Player::enter(&server, "local-speaker").await;
    let mut listener = Player::enter(&server, "local-listener").await;
    let name = speaker.name.clone();

    speaker.client.say("Hello").await.unwrap();
    speaker.client.emote("waves").await.unwrap();
    speaker.client.soul_emote("bows").await.unwrap();
    for player in [&mut speaker, &mut listener] {
        player.reads(&format!("{name} says, \"Hello\"")).await;
        player.reads(&format!("{name} waves")).await;
        player.reads(&format!("{name} bows")).await;
    }
}

#[tokio::test]
async fn players_send_each_other_tells() {
    let server = TestServer::spawn("tells", None);
    let mut sender = Player::enter(&server, "tell-sender").await;
    let mut friend = Player::enter(&server, "tell-friend").await;
    let (from, to) = (sender.name.clone(), friend.name.clone());

    sender.client.tell(&to, "Psst").await.unwrap();
    sender.reads(&format!("You tell {to}, \"Psst\"")).await;
    friend.reads(&format!("{from} tells you, \"Psst\"")).await;

    sender.client.tell("Nobody", "Psst").await.unwrap();
    sender.error(CHARACTER_NOT_AVAILABLE).await;
}
