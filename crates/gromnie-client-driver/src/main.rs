//! Sends clicks and keys to an Asheron's Call client from inside Wine.
//!
//! It posts window messages straight to the client's window, so the client
//! doesn't need focus and the real mouse doesn't move. `cargo xtask client`
//! builds this for Windows and runs it in the client's Wine prefix.
//!
//! - `find` prints `handle pid width height` for the client's window.
//! - `HANDLE PID size` prints the same for that window.
//! - `HANDLE PID click X Y left|right COUNT`
//! - `HANDLE PID drag X1 Y1 X2 Y2`
//! - `HANDLE PID type TEXT`
//! - `HANDLE PID key CODE HOLD_MS`

#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() {
    if let Err(message) = windows::run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("this only runs on Windows or in Wine. Use `cargo xtask client` instead");
    std::process::exit(1);
}
