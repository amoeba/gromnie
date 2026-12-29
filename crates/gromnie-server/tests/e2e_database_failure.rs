//! The real `gromnie-server` binary has to stop if it can't use its databases.
//! With empty ones instead, anybody could register the names of existing
//! accounts, and bans wouldn't count.

mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{TestServer, next_port, temp_data_dir};

const DATABASES: [&str; 3] = ["auth.db", "shard.db", "world.db"];

/// Start the server, which has to exit by itself.
fn start(data_dir: &Path) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .args(["run", "--port", &next_port().to_string()])
        .env("DATA_DIR", data_dir)
        .env("GROMNIE_LOG_LEVEL", "info")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    child.wait_with_output().unwrap()
}

/// Check that the server refuses to start, never listened and says that it's
/// because of `culprit`.
fn assert_refuses(data_dir: &Path, culprit: &Path) {
    let output = start(data_dir);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{culprit:?}: {stdout}");
    // It logs this first, as opening them can take a while.
    assert!(stdout.contains("starting v"), "{stdout}");
    assert!(!stdout.contains("listening on"), "{stdout}");
    let culprit = culprit.to_str().unwrap();
    assert!(stderr.contains(culprit), "{culprit:?}: {stderr}");
}

/// A directory with databases that a server made and that are in use.
fn used_data_dir(tag: &str) -> std::path::PathBuf {
    let dir = temp_data_dir(tag);
    TestServer::spawn(tag, Some(dir.clone())).kill();
    dir
}

#[test]
fn stops_if_the_directory_cannot_be_made() {
    let dir = temp_data_dir("no-directory");
    let file = dir.join("file");
    fs::write(&file, "").unwrap();
    let data_dir = file.join("data");
    assert_refuses(&data_dir, &data_dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stops_if_a_database_cannot_be_opened() {
    for name in DATABASES {
        let dir = temp_data_dir("not-a-file");
        fs::create_dir(dir.join(name)).unwrap();
        assert_refuses(&dir, &dir.join(name));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn stops_if_a_database_is_corrupt() {
    for name in DATABASES {
        let dir = used_data_dir("corrupt");
        let garbage = "not a database ".repeat(1000);
        fs::write(dir.join(name), &garbage).unwrap();
        assert_refuses(&dir, &dir.join(name));
        let kept = fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(kept, garbage, "the operator may want to repair it");
        fs::remove_dir_all(dir).unwrap();
    }
}

/// SQLite opens these without an error, but then nothing could be stored.
#[test]
fn stops_if_a_database_is_read_only() {
    for name in DATABASES {
        let dir = used_data_dir("read-only");
        let path = dir.join(name);
        let writable = fs::metadata(&path).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        assert_refuses(&dir, &path);
        // Windows can't delete it otherwise.
        fs::set_permissions(&path, writable).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}

/// SQLite has to make journals next to the databases.
#[cfg(unix)]
#[test]
fn stops_if_the_directory_is_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = used_data_dir("read-only-dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    assert_refuses(&dir, &dir);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

/// Older versions stored passwords as plain text.
#[test]
fn stops_if_the_accounts_are_from_an_older_version() {
    let dir = used_data_dir("plain");
    let path = dir.join("auth.db");
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "DROP TABLE accounts;
        CREATE TABLE accounts (name TEXT PRIMARY KEY, password TEXT NOT NULL, created_at REAL NOT NULL);
        INSERT INTO accounts VALUES ('ann', 'correct horse', 0);",
    )
    .unwrap();
    drop(sql);
    assert_refuses(&dir, &path);
    let stderr = String::from_utf8(start(&dir).stderr).unwrap();
    assert!(stderr.contains("Delete"), "{stderr}");
    assert!(!stderr.contains("correct horse"), "{stderr}");
    let sql = rusqlite::Connection::open(&path).unwrap();
    let kept = sql.query_one("SELECT password FROM accounts", [], |row| row.get(0));
    assert_eq!(kept, Ok("correct horse".to_string()));
    drop(sql);

    for name in ["auth.db", "shard.db"] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    TestServer::spawn("plain", Some(dir.clone())).kill();
    fs::remove_dir_all(dir).unwrap();
}
