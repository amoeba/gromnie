//! Drives the real Asheron's Call client against a local gromnie-server.
//!
//! Needs macOS or Linux, Wine, alembic and an installed client, so it only runs on
//! request: `cargo test -p xtask --test client_harness -- --ignored`

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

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

/// The client sends what was typed a moment later.
fn wait_for_log(dir: &Path, text: &str) {
    let log = dir.join("server.log");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !fs::read_to_string(&log).unwrap().contains(text) {
        assert!(Instant::now() < deadline, "the server didn't log {text:?}");
        sleep(Duration::from_millis(250));
    }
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

    wait_for_log(
        &dir,
        "Talk from Harness (1342177281): hello from the harness",
    );

    client(&["stop"]);
    // Wine writes its settings when it ends.
    let settings = fs::read(dir.join("prefixes/harness/user.reg")).unwrap();
    let settings = String::from_utf8_lossy(&settings);
    assert!(settings.contains("\"csmt\"=dword:00000000"));

    // The character is still there after a restart.
    client(&["start"]);
    client(&["enter-world"]);
    client(&["chat", "back again"]);
    wait_for_log(&dir, "Talk from Harness (1342177281): back again");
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
    wait_for_log(&dir, "Talk from Ann (1342177281): hello from ann");
    wait_for_log(&dir, "Talk from Bob (1342177282): hello from bob");

    // Stopping one leaves the other and the server alone.
    client(&["stop", "--as", "ann", "--clean"]);
    assert!(!dir.join("prefixes/ann").exists());
    client(&["chat", "still here", "--as", "bob"]);
    wait_for_log(&dir, "Talk from Bob (1342177282): still here");
}

/// Only this checkout's clones go. Its accounts and characters stay.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn stop_can_delete_the_clones() {
    let name = format!("gromnie-harness-clean-{}", std::process::id());
    let project = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&project);
    let dir = project.join("target/client-harness");
    for folder in ["prefixes/ann", "prefixes/bob", "data"] {
        fs::create_dir_all(dir.join(folder)).unwrap();
    }
    fs::create_dir_all(project.join("crates/xtask")).unwrap();
    let stop = |args: &[&str]| {
        let status = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["client", "stop"])
            .args(args)
            .env("CARGO_MANIFEST_DIR", project.join("crates/xtask"))
            .status();
        status.unwrap().success()
    };
    let left = |args: &[&str]| {
        assert!(stop(args));
        ["prefixes/ann", "prefixes/bob", "data"].map(|folder| dir.join(folder).exists())
    };
    assert_eq!(left(&[]), [true, true, true]);
    // Others still play, but ann stopped earlier.
    let session = dir.join("session.json");
    let playing = r#"{"server_pid": 0, "port": 9100, "wine": "wine", "clients": {}}"#;
    fs::write(&session, playing).unwrap();
    assert_eq!(left(&["--as", "ann", "--clean"]), [false, true, true]);
    assert!(!stop(&["--as", "bbo", "--clean"]), "nobody has that name");
    fs::remove_file(&session).unwrap();
    assert_eq!(left(&["--clean"]), [false, false, true]);
    // There can be nothing to delete.
    assert_eq!(left(&["--clean"]), [false, false, true]);
    fs::remove_dir_all(&project).unwrap();
}

/// Stand-ins for the programs that `start` needs. This cargo has its target
/// folder elsewhere, and can't build what's in `$FAILS`. Wine never works, so that
/// `start` stops before it launches a client.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const PROGRAMS: [(&str, &str); 9] = [
    ("alembic", "exit 0"),
    ("cp", r#"for clone; do :; done; mkdir "$clone""#),
    ("wine-without-settings", r#"[ "$1" = wineboot ]"#),
    // `stop` waits for it on Linux.
    ("wineserver", "exec sleep 60"),
    ("x86_64-w64-mingw32-gcc", "exit 0"),
    ("i686-w64-mingw32-gcc", "exit 0"),
    (
        "Xvfb",
        r#"[ "$1" = -help ] && exit
echo $$ > "$PROJECT/display.pid"
echo 99
while :; do sleep 1; done"#,
    ),
    (
        "rustup",
        r#"case "$1" in
which) echo "$PROJECT/bin/cargo" ;;
target) printf '%s\n' x86_64-pc-windows-gnu i686-pc-windows-gnu ;;
esac"#,
    ),
    (
        "cargo",
        r#"case "$*" in *"$FAILS"*) exit 1 ;; esac
server="$PROJECT/elsewhere/gromnie-server"
mkdir -p "$PROJECT/elsewhere"
cat > "$server" <<'END'
#!/bin/sh
echo $$ > "$PROJECT/server.pid"
echo "listening on"
while :; do sleep 1; done
END
chmod +x "$server"
echo "{\"executable\":\"$server\"}""#,
    ),
];

/// Whether a process has yet to end. `kill` can't tell, as it also works on a zombie.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_running(pid: &str) -> bool {
    let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// Runs `client start` with the stand-ins, in a project of its own. Returns
/// whether the server started, whether it or a display is still running, whether there's a session,
/// and what `start` said.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_with_stand_ins(tag: &str, fails: &str, wine: &str) -> (bool, bool, bool, String) {
    use std::env;
    use std::net::UdpSocket;
    use std::os::unix::fs::PermissionsExt;

    let name = format!("gromnie-harness-{tag}-{}", std::process::id());
    let project = env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&project);
    for dir in ["bin", "crates/xtask", "prefix"] {
        fs::create_dir_all(project.join(dir)).unwrap();
    }
    for (name, script) in PROGRAMS {
        let path = project.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let port = UdpSocket::bind(("127.0.0.1", 0)).unwrap().local_addr();
    let port = port.unwrap().port().min(u16::MAX - 1);
    let path = format!("{}/bin:{}", project.display(), env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("client")
            .args(args)
            .env("CARGO_MANIFEST_DIR", project.join("crates/xtask"))
            .env("PROJECT", &project)
            // Never the files that real clients share.
            .env("XDG_CACHE_HOME", project.join("cache"))
            .env("FAILS", fails)
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    let prefix = project.join("prefix");
    let port = port.to_string();
    let output = run(&[
        "start",
        "--port",
        &port,
        "--wine",
        wine,
        "--wine-prefix",
        prefix.to_str().unwrap(),
    ]);
    assert!(!output.status.success());

    let started = |file| fs::read_to_string(project.join(file)).ok();
    let was_started = started("server.pid").is_some();
    let left = ["server.pid", "display.pid"].map(|file| {
        started(file).is_some_and(|pid| {
            let is_running = is_running(pid.trim());
            if is_running {
                let _ = Command::new("kill").arg(pid.trim()).output();
            }
            is_running
        })
    });
    let is_running = left.contains(&true);
    let has_session = project.join("target/client-harness/session.json").exists();
    fs::remove_dir_all(&project).unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    (was_started, is_running, has_session, said)
}

/// What the harness ended can stay a zombie for a while, until init reaps it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_zombie_is_not_running() {
    let mut program = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = program.id().to_string();
    let was_running = is_running(&pid);
    program.kill().unwrap();
    // It stays a zombie until `wait`.
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(&pid) && Instant::now() < deadline {
        sleep(Duration::from_millis(10));
    }
    let still_running = is_running(&pid);
    program.wait().unwrap();
    assert_eq!((was_running, still_running), (true, false));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_failed_build_leaves_no_server_running() {
    let (was_started, is_running, has_session, said) =
        start_with_stand_ins("failed-build", "gromnie-client-driver", "false");
    assert!(said.contains("gromnie-client-driver"), "{said}");
    assert_eq!(
        (was_started, is_running, has_session),
        (false, false, false)
    );
}

/// `CARGO_TARGET_DIR` and cargo's settings can change where programs go. This Wine
/// can't stop the client either, but nothing may be left running.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn programs_are_found_wherever_cargo_puts_them() {
    let (was_started, is_running, has_session, said) =
        start_with_stand_ins("elsewhere", "nothing", "false");
    assert!(was_started, "{said}");
    assert!(said.contains("couldn't change Wine's settings"), "{said}");
    assert_eq!((is_running, has_session), (false, false));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_wine_that_does_not_end_leaves_nothing_else_running() {
    let start = Instant::now();
    let (was_started, is_running, has_session, said) =
        start_with_stand_ins("endless-wine", "nothing", "wine-without-settings");
    assert!(was_started, "{said}");
    assert!(said.contains("couldn't change Wine's settings"), "{said}");
    assert_eq!((is_running, has_session), (false, false));
    assert!(start.elapsed() < Duration::from_secs(40));
}
