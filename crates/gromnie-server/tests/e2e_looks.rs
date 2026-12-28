//! End-to-end tests for importing what players can look like, with the real
//! binary.

mod common;

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use common::{TestServer, temp_data_dir};
use gromnie_server_core::items::definitions::clothing_ids;

const NOTICE: &str = "characters have plain looks";

/// Run `import-looks` with `args`. Returns whether it worked, and what it said.
fn import(data: &Path, args: &[&OsStr]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
        .arg("import-looks")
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
    let server = TestServer::spawn("plain-looks", None);
    assert_eq!(log(&server).matches(NOTICE).count(), 1);
}

#[test]
fn files_that_arent_a_client_portal_are_refused() {
    let dir = temp_data_dir("bad-looks");
    let missing = dir.join("missing.dat");
    let (worked, said) = import(&dir, &[missing.as_os_str()]);
    assert!(!worked && said.contains("missing.dat"), "{said}");
    let with_blocks_of = |size: u32| {
        let mut contents = vec![0; 10_000];
        let header = [0x5442, size, 10_000, 1].map(u32::to_le_bytes);
        contents[0x140..0x150].copy_from_slice(header.as_flattened());
        contents
    };
    let mut files = vec![
        ("empty.dat".to_string(), Vec::new()),
        ("zeros.dat".to_string(), vec![0; 10_000]),
        ("ones.dat".to_string(), vec![0xFF; 10_000]),
    ];
    // Each block starts with 4 bytes that say where the next one is.
    files.extend((0..=4).map(|size| (format!("blocks-of-{size}.dat"), with_blocks_of(size))));
    for (name, contents) in files {
        let path = dir.join(&name);
        std::fs::write(&path, contents).unwrap();
        let (worked, said) = import(&dir, &[path.as_os_str()]);
        assert!(!worked && said.contains("couldn't read"), "{name}: {said}");
        assert!(!said.contains("panicked"), "{name}: {said}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ```sh
/// CLIENT_PORTAL_DAT=/path/to/client_portal.dat \
///   cargo test -p gromnie-server --test e2e_looks -- --ignored
/// ```
#[test]
#[ignore = "needs a client_portal.dat, set in CLIENT_PORTAL_DAT"]
fn a_real_client_portal_is_imported() {
    let portal = std::env::var_os("CLIENT_PORTAL_DAT").expect("CLIENT_PORTAL_DAT isn't set");
    let dir = temp_data_dir("looks");
    let (worked, said) = import(&dir, &[&portal]);
    assert!(worked, "{said}");
    assert!(
        said.contains("created from now on get the clothes"),
        "{said}"
    );

    let sql = dir.join("looks.sql");
    let args = [&portal, OsStr::new("--sql"), sql.as_os_str()];
    let (worked, said) = import(&dir, &args);
    assert!(worked, "{said}");
    let statements = std::fs::read_to_string(&sql).unwrap();
    assert_eq!(statements.matches("INSERT INTO looks ").count(), 26);
    assert_eq!(
        statements.matches("INSERT INTO clothing ").count(),
        clothing_ids().len()
    );
    // What the Pathwardens give away can't be picked for a new character.
    for id in [
        0x1000_00A5,
        0x1000_0016,
        0x1000_028B,
        0x1000_0011,
        0x1000_002C,
        0x1000_018E,
    ] {
        let row = format!("VALUES ({id}, ");
        assert!(statements.contains(&row), "no looks for {id:#X}");
    }
    let (worked, said) = import(&dir, &args);
    assert!(!worked, "it overwrote a file: {said}");

    let server = TestServer::spawn("looks", Some(dir));
    assert!(!log(&server).contains(NOTICE));
}
