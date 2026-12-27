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

/// Enter the world. Returns the names and amounts of the first `count` items
/// that the server tells of.
async fn enter(client: &GromnieClient, name: &str, count: usize) -> Vec<(String, u16)> {
    let mut events = client.subscribe();
    client.enter_world(name).await.expect("enter the world");
    let mut items = Vec::new();
    let all = async {
        while items.len() < count {
            let event = events.recv().await.unwrap();
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::ItemCreateObject {
                name,
                stack_size,
                container_id: Some(_),
                ..
            })) = event
            {
                items.push((name, stack_size.unwrap_or(1)));
            }
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(10), all).await;
    assert!(in_time.is_ok(), "only these came: {items:?}");
    items
}

#[tokio::test]
async fn new_characters_start_with_a_few_items() {
    let server = TestServer::spawn("starting-items", None);
    let client = log_in(&server).await;
    client.create_character("Ari").await.expect("create");
    let items = enter(&client, "Ari", 4).await;
    let expected = [
        ("Apple", 5),
        ("Bread", 5),
        ("Pyreal", 100),
        ("Pathwarden Token", 1),
    ];
    assert_eq!(items, expected.map(|(name, amount)| (name.into(), amount)));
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
    for _ in 0..7 {
        assert!(give(&server, &["Ari", "sack"]).0);
    }
    let (worked, said) = give(&server, &["Ari", "sack"]);
    assert!(!worked && said.contains("has 7 packs"), "{said}");
    let (worked, said) = give(&server, &["ari", "apple", "12"]);
    assert!(worked, "{said}");

    let client = log_in(&server).await;
    let items = enter(&client, "Ari", 12).await;
    let mut expected = vec![
        ("Apple", 5),
        ("Bread", 5),
        ("Pyreal", 100),
        ("Pathwarden Token", 1),
    ];
    expected.extend([("Sack", 1); 7]);
    expected.push(("Apple", 12));
    let expected = expected.into_iter();
    let expected: Vec<_> = expected
        .map(|(name, amount)| (name.to_string(), amount))
        .collect();
    assert_eq!(items, expected);
}
