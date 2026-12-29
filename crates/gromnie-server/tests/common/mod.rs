//! Runs the real `gromnie-server` binary for the end-to-end tests.

// Not every test binary uses all of this.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

/// A port for a server to use along with the one after it.
///
/// These are below the ports that operating systems hand out, so they can't
/// clash with a client's. On Windows, a client can be given the same port as a
/// server that's only bound to 127.0.0.1, and then it never gets any replies.
pub fn next_port() -> u16 {
    static USED: AtomicU16 = AtomicU16::new(0);
    // Keep test processes that run at the same time apart.
    let first = 20_000 + (std::process::id() % 600) as u16 * 20;
    first + USED.fetch_add(2, Ordering::Relaxed)
}

pub fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gromnie-local-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub struct TestServer {
    child: Child,
    pub port: u16,
    pub dir: PathBuf,
}

impl TestServer {
    pub fn spawn(tag: &str, data_dir: Option<PathBuf>) -> Self {
        Self::spawn_with_args(tag, data_dir, Vec::new())
    }

    pub fn spawn_with_args(tag: &str, data_dir: Option<PathBuf>, extra_args: Vec<String>) -> Self {
        // Something else can be using the ports, which makes the server exit.
        // Try again with others if so.
        let mut last_log = String::new();
        for _attempt in 0..5 {
            let port = next_port();
            let dir = data_dir.clone().unwrap_or_else(|| temp_data_dir(tag));
            let log_path = dir.join("server.log");
            let log = std::fs::File::create(&log_path).unwrap();
            let log2 = log.try_clone().unwrap();
            let mut child = Command::new(env!("CARGO_BIN_EXE_gromnie-server"))
                .args(["run", "--host", "127.0.0.1", "--port", &port.to_string()])
                .args(&extra_args)
                .env("DATA_DIR", &dir)
                .env("GROMNIE_LOG_LEVEL", "info") // Its log says when it's ready
                .stdout(std::process::Stdio::from(log))
                .stderr(std::process::Stdio::from(log2))
                .spawn()
                .expect("spawn gromnie-server");
            // It took 14 seconds on a busy Windows runner.
            let deadline = Instant::now() + Duration::from_secs(120);
            while child.try_wait().expect("try_wait").is_none() {
                let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                // The server logs this once both of its sockets are bound.
                if log.contains("(UDP world)") {
                    return Self { child, port, dir };
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    panic!("gromnie-server didn't start in time, log: {log}");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            last_log = std::fs::read_to_string(&log_path).unwrap_or_default();
        }
        panic!("gromnie-server exited in all 5 attempts, last log: {last_log}");
    }

    /// Kill this server without removing the temp dir. Consumes the guard,
    /// so the temp dir is not cleaned up here (the restart test cleans it at
    /// the end).
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Prevent Drop::drop from removing the temp dir — the restart test
        // re-uses it.
        std::mem::forget(self);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.dir.join("server.log")).unwrap_or_default();
            eprintln!("gromnie-server log:\n{log}");
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
