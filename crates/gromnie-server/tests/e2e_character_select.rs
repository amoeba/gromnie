//! End-to-end tests for character select over real UDP, with the real client.

mod common;

use std::time::Duration;

use common::TestServer;
use gromnie_client::api::GromnieClient;
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};

#[tokio::test]
async fn a_player_can_log_off_and_enter_with_another_character() {
    let server = TestServer::spawn("log-off", None);
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("e2e-log-off", "pw")
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");
    for name in ["Ari", "Bo"] {
        client.create_character(name).await.expect("create");
    }
    client.enter_world("Ari").await.expect("enter as Ari");

    let mut events = client.subscribe();
    client.log_off().expect("log off should queue");
    let mut confirmed = false;
    let log_off = async {
        loop {
            match events.recv().await.expect("the client should keep running") {
                ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::CharacterLogOff)) => {
                    confirmed = true;
                }
                ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::LoginCharacterSet {
                    characters,
                    ..
                })) if confirmed => break characters,
                _ => {}
            }
        }
    };
    let characters = tokio::time::timeout(Duration::from_secs(10), log_off)
        .await
        .expect("the server should confirm it and send the list");
    let names: Vec<&str> = characters.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Ari", "Bo"]);

    client.enter_world("Bo").await.expect("enter as Bo");
}
