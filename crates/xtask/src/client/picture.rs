//! Turns window captures into pictures of just the game, and reads them.

use anyhow::{Context, Result};
use image::RgbaImage;
use image::imageops::{FilterType, crop_imm, resize};

use super::parse::MacWindow;

/// Points inside the red Credits and Exit buttons, clear of their labels.
const CHARACTER_SCREEN_BUTTONS: [(u32, u32); 2] = [(502, 570), (652, 570)];

/// Makes a pixel in the picture the same as a point to click: undoes Retina
/// scaling, then cuts the title bar off.
pub fn client_area(capture: &RgbaImage, window: &MacWindow, height: u32) -> Result<RgbaImage> {
    let title_bar = window
        .height
        .checked_sub(height)
        .context("the client's window is smaller than its contents")?;
    let points = resize(capture, window.width, window.height, FilterType::Triangle);
    Ok(crop_imm(&points, 0, title_bar, window.width, height).to_image())
}

/// Whether the character screen is showing, rather than the splash screen.
pub fn is_character_screen(picture: &RgbaImage) -> bool {
    picture.dimensions() == (800, 600)
        && CHARACTER_SCREEN_BUTTONS.iter().all(|&(x, y)| {
            let [red, green, blue, _] = picture.get_pixel(x, y).0;
            red > 30 && green < 10 && blue < 10
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// The buttons' color in the real client.
    const RED: Rgba<u8> = Rgba([47, 1, 0, 255]);
    const GREY: Rgba<u8> = Rgba([60, 60, 60, 255]);

    fn window(width: u32, height: u32) -> MacWindow {
        MacWindow {
            id: 1,
            width,
            height,
        }
    }

    /// A red game under a grey title bar 28 points high.
    fn capture(scale: u32) -> RgbaImage {
        RgbaImage::from_fn(800 * scale, 628 * scale, |_, y| {
            if y < 28 * scale { GREY } else { RED }
        })
    }

    #[test]
    fn the_title_bar_is_cut_off_at_any_scale() {
        for scale in [1, 2] {
            let picture = client_area(&capture(scale), &window(800, 628), 600).unwrap();
            assert_eq!(picture.dimensions(), (800, 600));
            assert_eq!(*picture.get_pixel(400, 1), RED);
            assert_eq!(*picture.get_pixel(400, 599), RED);
        }
    }

    #[test]
    fn a_window_smaller_than_the_game_is_refused() {
        assert!(client_area(&capture(1), &window(800, 500), 600).is_err());
    }

    #[test]
    fn the_character_screen_has_two_red_buttons() {
        let mut picture = RgbaImage::from_pixel(800, 600, Rgba([0, 0, 0, 255]));
        assert!(!is_character_screen(&picture));
        for (x, y) in CHARACTER_SCREEN_BUTTONS {
            picture.put_pixel(x, y, RED);
        }
        assert!(is_character_screen(&picture));
    }

    #[test]
    fn the_world_is_not_the_character_screen() {
        assert!(!is_character_screen(&RgbaImage::from_pixel(1024, 768, RED)));
        assert!(!is_character_screen(&RgbaImage::new(1, 1)));
    }
}
