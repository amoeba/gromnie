//! The looks that a player chose when they created their character, or at the
//! barber since then.
//!
//! `tables` and `clothing` say what they look like, if the operator imported
//! that.

pub(crate) mod barber;
pub mod clothing;
pub mod store;
pub mod tables;
pub(crate) mod wardrobe;

use asheron_rs::dat::PaletteSet;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// What the client sent, along with the heritage and gender that it's for.
///
/// The numbers can be anything. Except for `palette_template`, they're places in
/// lists that the client has for each heritage and gender. **Check them before
/// using them**, as `LookTable::look` does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looks {
    pub eyes: u32,
    pub nose: u32,
    pub mouth: u32,
    pub hair_style: u32,
    pub hair_color: u32,
    pub eye_color: u32,
    pub skin_hue: Option<Hue>,
    pub hair_hue: Option<Hue>,
    /// Whether the player turned off what's special about the heritage, which only
    /// the barber can do: the crown of an Umbraen or Penumbraen, the flames of an
    /// Undead, or that an Empyrean floats. It does nothing for others.
    #[serde(default)]
    pub without_effect: bool,
}

/// The clothes that the client sent along with the looks. A new character gets them as
/// items: see `LookTable::clothes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChosenClothes {
    /// Its style is `u32::MAX` for no hat.
    pub hat: Garment,
    pub shirt: Garment,
    pub trousers: Garment,
    pub shoes: Garment,
}

/// Something to wear. Like the rest, its numbers can be anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Garment {
    pub style: u32,
    /// Its color: the palette template itself, not a place in the client's list
    /// of colors. It can be higher than that list is long.
    pub palette_template: u32,
    pub hue: Option<Hue>,
}

/// A number from 0 to 1, as the bits of an `f64`. That's exact, which decimals
/// in JSON aren't: by default, serde_json can be slightly off when it reads
/// them. It also can't read back the `null` that it writes for a NaN.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hue(u64);

impl Hue {
    pub(crate) fn from_bits(bits: u64) -> Option<Self> {
        let valid = (0.0..=1.0).contains(&f64::from_bits(bits));
        valid.then_some(Self(bits))
    }

    /// The one in the middle of those that pick what's at `place` of `count`.
    fn of_place(place: usize, count: usize) -> Self {
        let hue = (place as f64 + 0.5) / count.max(1) as f64;
        Self(hue.clamp(0.0, 1.0).to_bits())
    }

    pub fn get(self) -> f64 {
        f64::from_bits(self.0)
    }

    /// The one that it picks from the `palettes` of a set.
    fn palette(self, palettes: &[u32]) -> Option<u32> {
        let palettes = palettes.to_vec();
        PaletteSet { palettes }.palette_for_hue(self.get())
    }
}

impl Looks {
    /// `styles` and `hues` are in the order of the client's message, the hues as
    /// the bits of `f64`s. `None` if there's no such heritage or gender, since
    /// the styles mean nothing without them.
    pub(crate) fn chosen(
        heritage: u32,
        gender: u32,
        styles: [u32; 14],
        hues: [u64; 6],
    ) -> Option<(Self, ChosenClothes)> {
        if !matches!((heritage, gender), (1..=13, 1..=2)) {
            return None;
        }
        #[rustfmt::skip]
        let [
            eyes, nose, mouth, hair_color, eye_color, hair_style,
            hat, hat_color, shirt, shirt_color,
            trousers, trousers_color, shoes, shoes_color,
        ] = styles;
        let [
            skin_hue,
            hair_hue,
            hat_hue,
            shirt_hue,
            trousers_hue,
            shoes_hue,
        ] = hues.map(Hue::from_bits);
        let garment = |style, palette_template, hue| Garment {
            style,
            palette_template,
            hue,
        };
        let looks = Self {
            eyes,
            nose,
            mouth,
            hair_style,
            hair_color,
            eye_color,
            skin_hue,
            hair_hue,
            without_effect: false,
        };
        let clothes = ChosenClothes {
            hat: garment(hat, hat_color, hat_hue),
            shirt: garment(shirt, shirt_color, shirt_hue),
            trousers: garment(trousers, trousers_color, trousers_hue),
            shoes: garment(shoes, shoes_color, shoes_hue),
        };
        Some((looks, clothes))
    }
}

/// What to tell the operator when the server starts, if players won't look the
/// way they chose.
pub async fn notice(store: &dyn Store) -> Option<String> {
    // They're imported all at once, so any will do.
    match store.look_table(1, 1).await {
        Ok(Some(_)) => None,
        Ok(None) => Some(
            "characters have plain looks, and new ones get no clothes, as nobody imported what players can choose from. Use import-looks to do that before anyone creates a character"
                .into(),
        ),
        Err(err) => Some(format!("characters have plain looks: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hue_is_from_0_to_1() {
        for hue in [0.0, -0.0, f64::MIN_POSITIVE, 0.261146885586108, 1.0] {
            let read = Hue::from_bits(hue.to_bits()).map(Hue::get);
            assert_eq!(read.map(f64::to_bits), Some(hue.to_bits()), "{hue}");
        }
        for hue in [
            f64::NAN,
            -f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            -1.0, // The client's own value for one that isn't chosen
            -f64::MIN_POSITIVE,
            1.0 + f64::EPSILON,
        ] {
            assert_eq!(Hue::from_bits(hue.to_bits()), None, "{hue}");
        }
    }

    #[test]
    fn only_known_heritages_and_genders_have_looks() {
        let known = |heritage, gender| Looks::chosen(heritage, gender, [0; 14], [0; 6]).is_some();
        for heritage in 1..=13 {
            assert!(known(heritage, 1) && known(heritage, 2), "{heritage}");
            assert!(!known(heritage, 0) && !known(heritage, 3), "{heritage}");
        }
        for heritage in [0, 14, 0x101, u32::MAX] {
            assert!(!known(heritage, 1), "{heritage}");
        }
    }
}
