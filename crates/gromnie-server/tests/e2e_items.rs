//! End-to-end item test: the operator gives a character items with the real
//! binary, and a real `gromnie-client` is told about them.

mod common;

use std::process::Command;
use std::time::Duration;

use common::TestServer;
use gromnie_client::api::GromnieClient;
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};

/// Run `give-item` with `args`. Returns whether it worked, and what it said.
fn give(server: &TestServer, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .arg("give-item")
        .args(args)
        .env("DATA_DIR", &server.dir)
        .output()
        .unwrap();
    let said = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(said).unwrap())
}

async fn log_in(server: &TestServer) -> GromnieClient {
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("ari", "pw")
        .with_connect_timeout(Duration::from_secs(5));
    client.connect().await.expect("login should succeed")
}

#[tokio::test]
async fn a_player_gets_what_the_operator_gave_them() {
    let server = TestServer::spawn("items", None);
    assert!(!give(&server, &["Ari", "apple"]).0, "there's no Ari yet");
    let client = log_in(&server).await;
    client.create_character("Ari").await.expect("create");
    drop(client);

    let (worked, said) = give(&server, &["Ari", "sword of doom"]);
    assert!(!worked && said.contains("Apple, Bread, Pyreal"), "{said}");
    let (worked, said) = give(&server, &["Ari", "apple", "101"]);
    assert!(!worked && said.contains("1 to 100"), "{said}");
    let (worked, said) = give(&server, &["ari", "apple", "12"]);
    assert!(worked, "{said}");

    let client = log_in(&server).await;
    let mut events = client.subscribe();
    client.enter_world("Ari").await.expect("enter the world");
    let apples = async {
        loop {
            let event = events.recv().await.unwrap();
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                name,
                stack_size,
                container_id: Some(_),
                ..
            })) = event
            {
                return (name, stack_size);
            }
        }
    };
    let apples = tokio::time::timeout(Duration::from_secs(10), apples).await;
    assert_eq!(apples.expect("no item"), ("Apple".to_string(), Some(12)));
}
