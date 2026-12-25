use std::ptr::null;
use std::str::FromStr;
use std::thread::sleep;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowA, GetClientRect, GetWindowThreadProcessId, PostMessageA, WM_CHAR, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

const TITLE: &[u8] = b"Asheron's Call\0";

/// The client samples input once per frame, so give it time to see each step.
const STEP: Duration = Duration::from_millis(100);
const BETWEEN_CHARACTERS: Duration = Duration::from_millis(30);
const DRAG_STEPS: i32 = 10;

const LEFT_HELD: WPARAM = 0x0001;
const RIGHT_HELD: WPARAM = 0x0002;

struct Window(HWND);

pub fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    if args == ["find"] {
        // SAFETY: the title is NUL-terminated and a null class matches any.
        let window = Window(unsafe { FindWindowA(null(), TITLE.as_ptr()) });
        if window.0.is_null() {
            return Err("there's no client window".into());
        }
        return window.print();
    }

    let [handle, pid, action @ ..] = args.as_slice() else {
        return Err("expected a window handle, a process id and an action".into());
    };
    let window = Window(number::<u32>(handle)? as usize as HWND);
    // Never send input to another window that took over the handle.
    if window.pid() != number::<u32>(pid)? {
        return Err("the client's window is gone".into());
    }

    match action {
        ["size"] => window.print(),
        ["click", x, y, button, count] => {
            window.click(point(x, y)?, *button == "right", number(count)?)
        }
        ["drag", x1, y1, x2, y2] => window.drag(point(x1, y1)?, point(x2, y2)?),
        ["type", text] => window.type_text(text),
        ["key", code, hold_ms] => {
            window.press(number(code)?, Duration::from_millis(number(hold_ms)?))
        }
        _ => Err(format!("unknown action: {action:?}")),
    }
}

fn number<T: FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{text:?} isn't valid"))
}

fn point(x: &str, y: &str) -> Result<(i32, i32), String> {
    Ok((number(x)?, number(y)?))
}

fn position((x, y): (i32, i32)) -> LPARAM {
    ((y << 16) | (x & 0xFFFF)) as LPARAM
}

impl Window {
    fn pid(&self) -> u32 {
        let mut pid = 0;
        // SAFETY: a stale handle is allowed and leaves the pid at zero.
        unsafe { GetWindowThreadProcessId(self.0, &mut pid) };
        pid
    }

    fn print(&self) -> Result<(), String> {
        let mut area = RECT::default();
        // SAFETY: the rectangle outlives the call.
        if unsafe { GetClientRect(self.0, &mut area) } == 0 {
            return Err("couldn't read the window's size".into());
        }
        println!(
            "{} {} {} {}",
            self.0 as usize,
            self.pid(),
            area.right,
            area.bottom
        );
        Ok(())
    }

    fn post(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Result<(), String> {
        // SAFETY: these messages carry plain numbers, never pointers.
        if unsafe { PostMessageA(self.0, message, wparam, lparam) } == 0 {
            return Err("the client didn't accept the input".into());
        }
        Ok(())
    }

    fn click(&self, at: (i32, i32), right: bool, count: u32) -> Result<(), String> {
        let (down, up, held) = if right {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, RIGHT_HELD)
        } else {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, LEFT_HELD)
        };
        self.post(WM_MOUSEMOVE, 0, position(at))?;
        sleep(STEP);
        for _ in 0..count {
            self.post(down, held, position(at))?;
            sleep(STEP);
            self.post(up, 0, position(at))?;
            sleep(STEP);
        }
        Ok(())
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32)) -> Result<(), String> {
        self.post(WM_MOUSEMOVE, 0, position(from))?;
        sleep(STEP);
        self.post(WM_LBUTTONDOWN, LEFT_HELD, position(from))?;
        for step in 1..=DRAG_STEPS {
            sleep(STEP);
            let between = |a: i32, b: i32| a + (b - a) * step / DRAG_STEPS;
            let at = (between(from.0, to.0), between(from.1, to.1));
            self.post(WM_MOUSEMOVE, LEFT_HELD, position(at))?;
        }
        sleep(STEP);
        self.post(WM_LBUTTONUP, 0, position(to))
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        for byte in text.bytes() {
            self.post(WM_CHAR, WPARAM::from(byte), 1)?;
            sleep(BETWEEN_CHARACTERS);
        }
        Ok(())
    }

    fn press(&self, code: u8, hold: Duration) -> Result<(), String> {
        // SAFETY: a plain table lookup.
        let scan = unsafe { MapVirtualKeyA(u32::from(code), MAPVK_VK_TO_VSC) };
        // Arrows and the keys above them share scan codes with the number pad.
        let extended = u32::from(matches!(code, 0x21..=0x28 | 0x2D | 0x2E)) << 24;
        let key = 1 | (scan << 16) | extended;
        let released = 0xC000_0000;
        self.post(WM_KEYDOWN, WPARAM::from(code), key as i32 as LPARAM)?;
        sleep(hold);
        self.post(
            WM_KEYUP,
            WPARAM::from(code),
            (key | released) as i32 as LPARAM,
        )
    }
}
