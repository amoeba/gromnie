//! End-to-end moderation test: the operator makes someone a moderator with the
//! real binary, who then bans a real `gromnie-client`.

mod common;

use std::process::{Command, Output};
use std::time::Duration;

use common::TestServer;
use gromnie_client::api::GromnieClient;
use gromnie_client::client::Scene;

async fn log_in(server: &TestServer, account: &str) -> Option<GromnieClient> {
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account(account, "pw")
        .with_connect_timeout(Duration::from_secs(5));
    client.connect().await.ok()
}

async fn enter(server: &TestServer, account: &str) -> GromnieClient {
    let client = log_in(server, account).await.expect("login should succeed");
    if client.character(account).is_none() {
        client.create_character(account).await.expect("create");
    }
    client.enter_world(account).await.expect("enter the world");
    client
}

fn set_role(server: &TestServer, account: &str, role: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .args(["set-role", account, role])
        .env("DATA_DIR", &server.dir)
        .output()
        .unwrap()
}

#[tokio::test]
async fn a_moderator_can_ban_a_player() {
    let server = TestServer::spawn("moderation", None);
    let output = set_role(&server, "mo", "moderator");
    assert!(!output.status.success(), "there's no such account yet");
    drop(enter(&server, "Mo").await);
    let output = set_role(&server, "mo", "moderator");
    assert!(output.status.success(), "{output:?}");

    let player = enter(&server, "Bob").await;
    let moderator = enter(&server, "Mo").await;
    moderator.say("@ban Bob, 1d, spam").await.unwrap();
    let left = async {
        while matches!(player.scene(), Scene::InWorld(_)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let left = tokio::time::timeout(Duration::from_secs(10), left).await;
    left.expect("the player should be booted");
    drop(player);
    assert!(log_in(&server, "Bob").await.is_none(), "Bob is banned");
}
