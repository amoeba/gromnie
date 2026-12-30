//! The parts of the client harness that don't touch the system.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

/// A window as the driver sees it, inside Wine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WineWindow {
    pub handle: u32,
    pub pid: u32,
    pub width: u32,
    pub height: u32,
}

/// A window as macOS sees it, title bar included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacWindow {
    pub id: u32,
    pub width: u32,
    pub height: u32,
}

/// Windows virtual key code for a key name such as `w`, `enter` or `f1`.
pub fn key_code(name: &str) -> Result<u8> {
    let name = name.to_ascii_lowercase();
    if let [byte @ (b'a'..=b'z' | b'0'..=b'9')] = name.as_bytes() {
        return Ok(byte.to_ascii_uppercase());
    }
    if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=12).contains(&number)
    {
        return Ok(0x6F + number);
    }
    Ok(match name.as_str() {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" => 0x0D,
        "esc" => 0x1B,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" => 0x2D,
        "delete" => 0x2E,
        _ => bail!(
            "unknown key {name:?}. Use a letter, a digit, f1 to f12, enter, esc, tab, space, \
             backspace, insert, delete, home, end, pageup, pagedown, up, down, left or right"
        ),
    })
}

/// Reads the driver's `handle pid width height` line.
pub fn wine_window(output: &str) -> Option<WineWindow> {
    let [handle, pid, width, height] = numbers(output)?;
    Some(WineWindow {
        handle,
        pid,
        width,
        height,
    })
}

/// Reads an `id width height` line.
pub fn mac_window(output: &str) -> Option<MacWindow> {
    let [id, width, height] = numbers(output)?;
    Some(MacWindow { id, width, height })
}

/// Reads exactly `N` numbers separated by spaces.
fn numbers<const N: usize>(text: &str) -> Option<[u32; N]> {
    let numbers: Option<Vec<u32>> = text.split_whitespace().map(|n| n.parse().ok()).collect();
    numbers?.try_into().ok()
}

/// The display that Xvfb says it opened.
pub fn display(output: &str) -> Option<u32> {
    let [display] = numbers(output)?;
    Some(display)
}

/// Finds the game clients logged in to an account on this server, in
/// `ps -axo pid=,command=` output.
pub fn client_pids(
    ps: &str,
    host: Ipv4Addr,
    port: u16,
    account: &str,
) -> impl Iterator<Item = u32> {
    let login = format!(" -h {host} -p {port} -a {account} ");
    ps.lines()
        .filter(move |line| {
            // Other programs, such as the launchers, only name the game in
            // their arguments.
            windows_command(line)
                .and_then(|command| command.split_once(".exe"))
                .is_some_and(|(program, args)| {
                    program.ends_with("\\acclient") && args.starts_with(&login)
                })
        })
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
}

/// Whether a process uses a Wine prefix, from its variables in `/proc/PID/environ`.
pub fn has_prefix(variables: &[u8], prefix: &Path) -> bool {
    let expected = format!("WINEPREFIX={}", prefix.display());
    variables
        .split(|byte| *byte == 0)
        .any(|variable| variable == expected.as_bytes())
}

/// What a process runs in Wine, from its `pid command` line. macOS shows Wine's
/// preloader before it, and Linux only the Windows program.
fn windows_command(line: &str) -> Option<&str> {
    if let Some((_, command)) = line.split_once("preloader ") {
        return Some(command);
    }
    let (_, command) = line.trim_start().split_once(' ')?;
    let command = command.trim_start();
    (command.get(1..3) == Some(":\\")).then_some(command)
}

/// A player's name is their account and a folder name, so keep it simple.
pub fn check_player(name: &str) -> Result<()> {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    if name.is_empty() || !name.bytes().all(plain) {
        bail!("{name:?} can't be a player. Use lowercase letters and digits");
    }
    Ok(())
}

/// Typed text goes out one character at a time, so only plain ones are safe.
pub fn check_text(text: &str) -> Result<()> {
    if text.is_empty() {
        bail!("there's nothing to type");
    }
    if !text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        bail!("only plain ASCII text on one line can be typed");
    }
    Ok(())
}

/// The program that `cargo build` made, from its JSON messages.
pub fn executable(messages: &str) -> Option<PathBuf> {
    messages.lines().rev().find_map(|line| {
        let message: serde_json::Value = serde_json::from_str(line).ok()?;
        message["executable"].as_str().map(PathBuf::from)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_pid(ps: &str, port: u16, account: &str) -> Option<u32> {
        client_pids(ps, Ipv4Addr::LOCALHOST, port, account).next()
    }

    #[test]
    fn keys_go_by_name_in_any_case() {
        assert_eq!(key_code("w").unwrap(), 0x57);
        assert_eq!(key_code("W").unwrap(), 0x57);
        assert_eq!(key_code("7").unwrap(), 0x37);
        assert_eq!(key_code("Enter").unwrap(), 0x0D);
        assert_eq!(key_code("f1").unwrap(), 0x70);
        assert_eq!(key_code("f12").unwrap(), 0x7B);
        assert_eq!(key_code("up").unwrap(), 0x26);
    }

    #[test]
    fn unknown_keys_are_refused() {
        for name in ["", "f0", "f13", "wasd", "é"] {
            assert!(key_code(name).is_err(), "{name:?} should be refused");
        }
    }

    #[test]
    fn window_lines_are_read() {
        assert_eq!(
            wine_window("196692 176 800 600\r\n"),
            Some(WineWindow {
                handle: 196692,
                pid: 176,
                width: 800,
                height: 600
            })
        );
        assert_eq!(
            mac_window("5560 800 628\n"),
            Some(MacWindow {
                id: 5560,
                width: 800,
                height: 628
            })
        );
        assert_eq!(wine_window(""), None);
        assert_eq!(mac_window("5560 800"), None);
    }

    #[test]
    fn a_client_is_found_by_port_and_account() {
        let ps = "\
  501 /bin/zsh -c ps -ax | grep preloader | grep acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
78680 /opt/bin/wine64-preloader Z:\\cork.exe launch --client C:\\acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
78714 /opt/bin/wine64-preloader C:\\Asheron's Call\\acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
78715 /opt/bin/wine64-preloader C:\\Asheron's Call\\acclient.exe -h 127.0.0.1 -p 9100 -a ann2 -v x
78716 /opt/bin/wine64-preloader C:\\Asheron's Call\\acclient.exe -h 127.0.0.1 -p 9200 -a bob -v x
78717 /opt/bin/wine64-preloader C:\\Asheron's Call\\acclient.exe -h play.example.com -p 9100 -a bob -v x
";
        assert_eq!(client_pid(ps, 9100, "ann"), Some(78714));
        assert_eq!(client_pid(ps, 9100, "ann2"), Some(78715));
        assert_eq!(client_pid(ps, 9200, "bob"), Some(78716));
        // Someone's own client on another server is never ours.
        assert_eq!(client_pid(ps, 9100, "bob"), None);
    }

    #[test]
    fn a_client_is_found_on_linux() {
        let ps = "\
    7 bash -c ps | grep C:\\Asheron's Call\\acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
    8 Z:\\cork.exe launch --client C:\\acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
  123 C:\\Asheron's Call\\acclient.exe -h play.example.com -p 9100 -a ann -v x
  124 C:\\Asheron's Call\\acclient.exe -h 127.0.0.1 -p 9100 -a ann -v x
  125 C:\\Asheron's Call\\acclient.exe -h 192.168.1.5 -p 9100 -a bob -v x
";
        assert_eq!(client_pid(ps, 9100, "ann"), Some(124));
        assert_eq!(client_pid(ps, 9100, "bob"), None);
        let elsewhere = Ipv4Addr::new(192, 168, 1, 5);
        assert_eq!(client_pids(ps, elsewhere, 9100, "bob").next(), Some(125));
        assert_eq!(client_pids(ps, elsewhere, 9100, "ann").next(), None);
    }

    #[test]
    fn only_the_whole_prefix_counts() {
        let variables = b"A=1\0WINEPREFIX=/runs/a/ann\0B=2\0";
        assert!(has_prefix(variables, Path::new("/runs/a/ann")));
        for other in ["/runs/a/an", "/runs/b/ann", "/runs/a"] {
            assert!(!has_prefix(variables, Path::new(other)), "{other}");
        }
    }

    #[test]
    fn the_display_is_the_number_from_xvfb() {
        assert_eq!(display("12\n"), Some(12));
        // It closes the pipe without a word if it can't start.
        assert_eq!(display(""), None);
    }

    #[test]
    fn the_program_is_where_cargo_says() {
        let messages = r#"{"reason":"compiler-artifact","target":{"name":"clap"},"executable":null}
{"reason":"compiler-artifact","executable":"/tmp/other/debug/gromnie-server"}
{"reason":"build-finished","success":true}
"#;
        let expected = PathBuf::from("/tmp/other/debug/gromnie-server");
        assert_eq!(executable(messages), Some(expected));
        assert_eq!(executable("{\"executable\":null}\n"), None);
    }

    #[test]
    fn player_names_are_plain_lowercase() {
        assert!(check_player("ann2").is_ok());
        for name in ["", "Ann", "../ann", "ann b", "-a"] {
            assert!(check_player(name).is_err(), "{name:?} should be refused");
        }
    }

    #[test]
    fn only_printable_ascii_can_be_typed() {
        assert!(check_text("@tell Bob, hi!").is_ok());
        for text in ["", "two\nlines", "café"] {
            assert!(check_text(text).is_err(), "{text:?} should be refused");
        }
    }
}
