//! Drives the real Asheron's Call client against a local gromnie-server.
//!
//! Needs macOS, Wine, alembic and an installed client, so it only runs on
//! request: `cargo test -p xtask --test client_harness -- --ignored`

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, PoisonError};

fn client(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("client")
        .args(args)
        .output()
        .expect("xtask should run");
    assert!(
        output.status.success(),
        "client {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The tests share one harness, so they take turns.
static TURN: Mutex<()> = Mutex::new(());

/// Stops the client and server even when an assertion fails.
struct StopOnDrop;

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["client", "stop"])
            .status();
    }
}

fn png_size(path: &PathBuf) -> (u32, u32) {
    let bytes = fs::read(path).expect("screenshot should exist");
    assert_eq!(&bytes[1..4], b"PNG");
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

#[test]
#[ignore = "launches the real game client"]
fn a_player_can_be_driven_from_login_to_chat() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/client-harness");
    client(&["start", "--fresh"]);
    let _stop = StopOnDrop;

    client(&["create-character", "Harness"]);
    client(&["chat", "hello from the harness"]);
    client(&["key", "w", "--hold-ms", "1000"]);

    let shot = dir.join("acceptance.png");
    client(&["screenshot", shot.to_str().unwrap()]);
    // One image pixel is one click coordinate, so the title bar is cropped off.
    assert_eq!(png_size(&shot), (1024, 768));

    let log = fs::read_to_string(dir.join("server.log")).unwrap();
    assert!(log.contains("Talk from Harness (1): hello from the harness"));
    assert!(log.contains("Movement_MoveToState"));

    // The character is still there after a restart.
    client(&["stop"]);
    client(&["start"]);
    client(&["enter-world"]);
    client(&["chat", "back again"]);
    let log = fs::read_to_string(dir.join("server.log")).unwrap();
    assert!(log.contains("Talk from Harness (1): back again"));
}

#[test]
#[ignore = "launches the real game client twice"]
fn two_players_can_be_driven_at_once() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/client-harness");
    client(&["start", "--fresh", "--as", "ann"]);
    let _stop = StopOnDrop;
    client(&["start", "--as", "bob"]);
    client(&["create-character", "Ann", "--as", "ann"]);
    client(&["create-character", "Bob", "--as", "bob"]);

    client(&["chat", "hello from ann", "--as", "ann"]);
    client(&["chat", "hello from bob", "--as", "bob"]);
    for name in ["ann", "bob"] {
        let shot = dir.join(format!("two-players-{name}.png"));
        client(&["screenshot", shot.to_str().unwrap(), "--as", name]);
        assert_eq!(png_size(&shot), (1024, 768));
    }
    let log = fs::read_to_string(dir.join("server.log")).unwrap();
    assert!(log.contains("Talk from Ann (1): hello from ann"));
    assert!(log.contains("Talk from Bob (2): hello from bob"));

    // Stopping one leaves the other and the server alone.
    client(&["stop", "--as", "ann"]);
    client(&["chat", "still here", "--as", "bob"]);
    let log = fs::read_to_string(dir.join("server.log")).unwrap();
    assert!(log.contains("Talk from Bob (2): still here"));
}
