//! A virtual display for a client on Linux, so that it never shows up on your
//! desktop. Xvfb keeps it in memory and draws without the graphics card.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder, Window};

use super::parse;

/// Big enough for the game at any size that it offers.
const SCREEN: &str = "2560x1600x24";
const TITLE: &[u8] = b"Asheron's Call";

#[derive(Serialize, Deserialize, Clone)]
pub struct Display {
    number: u32,
    pid: u32,
    /// The folder that it runs in, to tell it from others that may get its pid
    #[serde(default)] // So that `stop` works on sessions from older versions
    folder: Option<PathBuf>,
}

impl Display {
    /// Opens a display that nobody else uses. It stays after this program ends.
    pub fn open(folder: &Path, log: &Path) -> Result<Self> {
        let folder = folder.canonicalize()?;
        let mut command = Command::new("Xvfb");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut xvfb = command
            // Xvfb picks a free number, and prints it once it's ready.
            .args(["-displayfd", "1", "-screen", "0", SCREEN])
            .args(["-nolisten", "tcp"])
            .current_dir(&folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(File::create(log)?)
            .spawn()
            .context("couldn't start Xvfb")?;
        let mut line = String::new();
        BufReader::new(xvfb.stdout.take().context("Xvfb has no output")?).read_line(&mut line)?;
        let Some(number) = parse::display(&line) else {
            let _ = xvfb.kill();
            let _ = xvfb.wait();
            bail!("Xvfb didn't open a display. See {}", log.display());
        };
        Ok(Self {
            number,
            pid: xvfb.id(),
            folder: Some(folder),
        })
    }

    pub fn name(&self) -> String {
        format!(":{}", self.number)
    }

    pub fn close(&self) -> Result<()> {
        if self.folder.is_some() && super::process_folder(self.pid) != self.folder {
            return Ok(());
        }
        super::end(self.pid, "Xvfb")
    }

    /// Captures the game. There's no window manager, so it has no title bar.
    pub fn capture(&self) -> Result<RgbaImage> {
        let (x11, screen) = x11rb::connect(Some(&self.name()))?;
        let root = x11.setup().roots[screen].root;
        let window = find_window(&x11, root)?.context("the client has no window")?;
        let size = x11.get_geometry(window)?.reply()?;
        let image = x11
            .get_image(
                ImageFormat::Z_PIXMAP,
                window,
                0,
                0,
                size.width,
                size.height,
                !0,
            )?
            .reply()
            .context("couldn't capture the client")?;
        ensure!(
            x11.setup().image_byte_order == ImageOrder::LSB_FIRST,
            "the display has an unknown pixel format"
        );
        picture(size.width.into(), size.height.into(), &image.data)
    }
}

/// The game's window. It's the only one on the display with its title.
fn find_window(x11: &impl Connection, root: Window) -> Result<Option<Window>> {
    use x11rb::protocol::xproto::AtomEnum;

    for window in x11.query_tree(root)?.reply()?.children {
        // Other windows can close while we look.
        let Ok(title) = x11
            .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 64)?
            .reply()
        else {
            continue;
        };
        if title.value == TITLE {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

/// Turns the display's pixels, which are blue, green, red and unused, into a
/// picture.
fn picture(width: u32, height: u32, data: &[u8]) -> Result<RgbaImage> {
    let pixels = data
        .as_chunks()
        .0
        .iter()
        .flat_map(|&[blue, green, red, _]| [red, green, blue, 255])
        .collect();
    RgbaImage::from_raw(width, height, pixels)
        .filter(|_| data.len() == (width * height * 4) as usize)
        .context("the display has an unknown pixel format")
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn colors_and_rows_are_in_order() {
        let data = [1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 0];
        let picture = picture(2, 2, &data).unwrap();
        assert_eq!(*picture.get_pixel(0, 0), Rgba([3, 2, 1, 255]));
        assert_eq!(*picture.get_pixel(1, 0), Rgba([6, 5, 4, 255]));
        assert_eq!(*picture.get_pixel(0, 1), Rgba([9, 8, 7, 255]));
    }

    #[test]
    fn other_pixel_sizes_are_refused() {
        assert!(picture(2, 1, &[0; 6]).is_err());
        assert!(picture(2, 1, &[0; 16]).is_err());
    }
}
