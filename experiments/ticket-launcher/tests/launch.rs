//! Runs the program with a shell script in place of Wine.
#![cfg(unix)]

use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};

/// Launch with these arguments and this standard input, with no client selected.
fn launch(script: &str, args: &[&str], input: &str) -> Output {
    launch_with(
        json!({ "version": 1, "is_configured": true }),
        script,
        args,
        input,
    )
}

/// The same with this state. The settings have two clients, `first` and `second`, which
/// each have a DLL of that name.
fn launch_with(state: Value, script: &str, args: &[&str], input: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("Alembic");
    fs::create_dir(&folder).unwrap();
    let client = |name: &str| {
        json!({
            "type": "wine",
            "name": name,
            "client_path": format!(r"C:\{name}\acclient.exe"),
            "launch_command": { "program": "sh", "args": ["-c", script, "sh"], "env": {} },
            "dlls": [{
                "dll_path": format!(r"C:\{name}.dll"),
                "dll_type": "Decal",
                "startup_function": null,
            }],
        })
    };
    let config = json!({
        "version": 1,
        "clients": [client("first"), client("second")],
        "servers": [],
        "accounts": [],
    });
    fs::write(folder.join("config.json"), config.to_string()).unwrap();
    fs::write(folder.join("state.json"), state.to_string()).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ticket-launcher"))
        .args([
            "--cork",
            "/cork.exe",
            "--host",
            "example.org",
            "--account",
            "me",
        ])
        .args(args)
        .env("XDG_CONFIG_HOME", home.path())
        .env("XDG_STATE_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It doesn't read this if something else is wrong first.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn expect(client: &str, port: &str, ticket: &str) -> String {
    format!(
        r#"[ "$*" = '/cork.exe launch --client C:\{client}\acclient.exe --hostname example.org --port {port} --account me --ticket {ticket}' ] && echo PID 32"#
    )
}

#[test]
fn launches_the_client_with_the_ticket() {
    let script = expect("second", "9100", "abc");
    let args = ["--client", "second", "--port", "9100", "--ticket", "abc"];
    let output = launch(&script, &args, "");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text, "Launched the client.\n");
}

#[test]
fn launches_the_selected_client_with_its_own_dll() {
    let dll = |client: &str| {
        json!({
            "client_name": client,
            "client_path": format!(r"C:\{client}\acclient.exe"),
            "selected_dll": 0,
        })
    };
    let state = json!({
        "version": 1,
        "is_configured": true,
        "selected_client": 1,
        "selected_dlls": [dll("first"), dll("second")],
    });
    for (args, client) in [(&[][..], "second"), (&["--client", "first"], "first")] {
        let script = expect(client, "9000", &format!(r"abc --dll C:\{client}.dll"));
        let output = launch_with(state.clone(), &script, args, "abc");
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn reads_the_ticket_from_standard_input() {
    let script = expect("first", "9000", "abc");
    let output = launch(&script, &["--client", "first"], "abc\n");
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn shows_warnings() {
    let script = "echo 'Warning: the DLL failed'; echo PID 32";
    let output = launch(script, &["--client", "first"], "abc");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stderr, b"Warning: the DLL failed\n");
    assert_eq!(output.stdout, b"Launched the client.\n");
}

#[test]
fn says_what_went_wrong() {
    let error = |script, args: &[&str], input| {
        let output = launch(script, args, input);
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(error("", &["--client", "third"], "abc").contains("no client named \"third\""));
    assert!(error("", &[], "abc").contains("No client is selected"));
    assert!(error("", &["--client", "first"], "\n").contains("ticket is empty"));
    let text = error(
        "echo \"Error: $*\"; exit 1",
        &["--client", "first"],
        "s3cret",
    );
    assert!(text.contains("--ticket <hidden>"), "{text}");
}
