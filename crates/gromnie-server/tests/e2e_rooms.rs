//! End-to-end tests for importing which rooms can be seen from which, with the
//! real binary.

mod common;

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use common::{TestServer, temp_data_dir};

const NOTICE: &str = "players won't see everything in dungeons";

/// Run `import-rooms` with `args`. Returns whether it worked, and what it said.
fn import(data: &Path, args: &[&OsStr]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .arg("import-rooms")
        .args(args)
        .env("DATA_DIR", data)
        .output()
        .unwrap();
    let said = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(said).unwrap())
}

fn log(server: &TestServer) -> String {
    std::fs::read_to_string(server.dir.join("server.log")).unwrap()
}

#[test]
fn the_server_says_once_that_nothing_was_imported() {
    let server = TestServer::spawn("no-rooms", None);
    assert_eq!(log(&server).matches(NOTICE).count(), 1);
}

#[test]
fn files_that_arent_a_client_cell_are_refused() {
    let dir = temp_data_dir("bad-rooms");
    let missing = dir.join("missing.dat");
    let (worked, said) = import(&dir, &[missing.as_os_str()]);
    assert!(!worked && said.contains("missing.dat"), "{said}");
    let zeros = dir.join("zeros.dat");
    std::fs::write(&zeros, vec![0; 10_000]).unwrap();
    let (worked, said) = import(&dir, &[zeros.as_os_str()]);
    assert!(
        !worked && said.contains("isn't a client_cell_1.dat"),
        "{said}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ```sh
/// CLIENT_CELL_DAT=/path/to/client_cell_1.dat \
///   cargo test -p gromnie-server --test e2e_rooms -- --ignored
/// ```
#[test]
#[ignore = "needs a client_cell_1.dat, set in CLIENT_CELL_DAT"]
fn a_real_client_cell_is_imported() {
    let cell = std::env::var_os("CLIENT_CELL_DAT").expect("CLIENT_CELL_DAT isn't set");
    let dir = temp_data_dir("rooms");
    let (worked, said) = import(&dir, &[&cell]);
    assert!(worked && said.contains(" 3409 landblocks"), "{said}");

    let sql = dir.join("rooms.sql");
    let args = [&cell, OsStr::new("--sql"), sql.as_os_str()];
    let (worked, said) = import(&dir, &args);
    assert!(worked, "{said}");
    let (worked, said) = import(&dir, &args);
    assert!(!worked, "it overwrote a file: {said}");

    let server = TestServer::spawn("rooms", Some(dir));
    assert!(!log(&server).contains(NOTICE));
}
