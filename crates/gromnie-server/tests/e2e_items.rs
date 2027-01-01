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

/// What Ari starts with, who is Aluvian.
const FIRST_ITEMS: [(&str, u16); 7] = [
    ("Sack", 1),
    ("Pyreal", 10_000),
    ("Ust", 1),
    ("Pathwarden Token", 1),
    ("Blackmoor's Favor", 1),
    ("Bread", 1),
    ("Letter From Home", 1),
];

#[tokio::test]
async fn new_characters_start_with_the_items_of_their_heritage() {
    let server = TestServer::spawn("starting-items", None);
    let client = log_in(&server).await;
    client.create_character("Ari").await.expect("create");
    let items = enter(&client, "Ari", FIRST_ITEMS.len()).await;
    assert_eq!(
        items,
        FIRST_ITEMS.map(|(name, amount)| (name.into(), amount))
    );
}

#[tokio::test]
async fn a_player_gets_what_the_operator_gave_them() {
    let server = TestServer::spawn("items", None);
    assert!(!give(&server, &["Ari", "apple"]).0, "there's no Ari yet");
    let client = log_in(&server).await;
    client.create_character("Ari").await.expect("create");
    drop(client);

    let (worked, said) = give(&server, &["Ari", "sword of doom"]);
    assert!(!worked && said.contains("Apple, Bread, Chicken"), "{said}");
    let (worked, said) = give(&server, &["Ari", "apple", "101"]);
    assert!(!worked && said.contains("1 to 100"), "{said}");
    for _ in 0..6 {
        assert!(give(&server, &["Ari", "sack"]).0);
    }
    let (worked, said) = give(&server, &["Ari", "sack"]);
    assert!(!worked && said.contains("has 7 packs"), "{said}");
    let (worked, said) = give(&server, &["ari", "apple", "12"]);
    assert!(worked, "{said}");

    let (worked, said) = give(&server, &["Ari", "staff", "--values", "spell=frost"]);
    assert!(!worked && said.contains("make no sense"), "{said}");
    let (worked, said) = give(&server, &["Ari", "apple", "--values", "value=3"]);
    assert!(!worked && said.contains("stacks"), "{said}");
    // The Staff of Frost, as in the README of the worker
    let values = "value=1398;melee_defense=4;mana_conversion=1;spell=28;spellcraft=103;difficulty=103;max_mana=521;mana_time=40;own_spells=1477 558 3254;description=Staff of Frost";
    let (worked, said) = give(&server, &["Ari", "staff", "--values", values]);
    assert!(worked, "{said}");
    let readme = include_str!("../../gromnie-server-worker/README.md");
    assert!(readme.contains(values));
    let values = "value=4508;material=5;workmanship=9;max_level=3;item_experience=1000000000";
    let (worked, said) = give(&server, &["Ari", "chevron cloak", "--values", values]);
    assert!(worked, "{said}");
    let mechanics = include_str!("../../../docs/server/mechanics.md");
    assert!(mechanics.contains(&format!("\"chevron cloak\" --values \"{values}\"")));
    // What someone needs to try Salvaging and Tinkering, as in the README too
    for (item, values) in [
        (
            "chainmail girth",
            "value=2030;armor=130;material=64;workmanship=3",
        ),
        (
            "war axe",
            "value=583;burden=700;damage=16;melee_defense=2;attack=4;material=76;workmanship=5",
        ),
        (
            "salvaged steel",
            "value=5000;material=64;workmanship=80;items=10",
        ),
        (
            "salvaged pine",
            "value=5000;material=76;workmanship=80;items=10",
        ),
    ] {
        let (worked, said) = give(&server, &["Ari", item, "--values", values]);
        assert!(worked, "{said}");
        let command = format!(
            "gromnie-server give-item \"Their Character\" \"{item}\" --values \"{values}\""
        );
        assert!(readme.contains(&command), "{command}");
    }

    let client = log_in(&server).await;
    let items = enter(&client, "Ari", FIRST_ITEMS.len() + 13).await;
    let mut expected = FIRST_ITEMS.to_vec();
    expected.extend([("Sack", 1); 6]);
    expected.extend([("Apple", 12), ("Staff", 1), ("Chevron Cloak", 1)]);
    // Bags of salvage that are full
    expected.extend([("Chainmail Girth", 1), ("War Axe", 1)]);
    expected.extend([("Salvage (100)", 1); 2]);
    let expected = expected.into_iter();
    let expected: Vec<_> = expected
        .map(|(name, amount)| (name.to_string(), amount))
        .collect();
    assert_eq!(items, expected);
}
