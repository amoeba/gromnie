//! Basic player appearance: heritage/gender to AC body setup.
//!
//! In Asheron's Call the client renders a world object from the `SetupId`
//! carried in its `PhysicsDesc` (`Item_CreateObject`). Character creation
//! selects the body setup through the character's heritage and gender; the
//! remaining CharGen fields only customize palettes/textures/models on top of
//! that setup (see `looks`). Heritage and gender also select how the body moves, how it
//! sounds, its effects, and its size. This module maps them to the retail values
//! (extracted from `client_portal.dat`'s CharacterGenerator table) and keeps
//! the mapping in one place for storage and world entry.

use std::sync::Arc;

use asheron_rs::enums::{Gender, HeritageGroup};
use asheron_rs::types::ObjDesc;

use crate::looks::tables::{Look, plain_description};

/// Default character setup: human (Aluvian/Gharu'ndim/Sho/Viamontian) male.
pub const DEFAULT_SETUP_ID: u32 = 0x0200_0001;
pub const DEFAULT_HERITAGE_GROUP: u32 = HeritageGroup::Aluvian as u32;
pub const DEFAULT_GENDER: u32 = Gender::Male as u32;

/// The appearance setup a character established during character creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharacterSetup {
    /// `PhysicsDesc.SetupId` sent to the client when the player enters the world.
    pub setup_id: u32,
    /// Raw `HeritageGroup` value (also mirrored as a character property).
    pub heritage_group: u32,
    /// Raw `Gender` value (also mirrored as a character property).
    pub gender: u32,
}

impl Default for CharacterSetup {
    fn default() -> Self {
        Self::from_raw(DEFAULT_HERITAGE_GROUP, DEFAULT_GENDER)
    }
}

impl CharacterSetup {
    pub fn from_heritage_gender(heritage: HeritageGroup, gender: Gender) -> Self {
        let heritage_group = heritage as u32;
        let gender = gender as u32;
        Self {
            setup_id: setup_id_for(heritage_group, gender),
            heritage_group,
            gender,
        }
    }

    pub fn from_raw(heritage_group: u32, gender: u32) -> Self {
        Self {
            setup_id: setup_id_for(heritage_group, gender),
            heritage_group,
            gender,
        }
    }
}

/// All that clients are told about how a character looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Appearance {
    pub(crate) setup: CharacterSetup,
    /// `None` if it's only the setup.
    pub(crate) look: Option<Arc<Look>>,
}

impl Appearance {
    /// How far the character reaches from its center, in meters.
    pub(crate) fn width(&self) -> f64 {
        body_for(self.setup.heritage_group, self.setup.gender).width()
    }

    /// What's different from the setup.
    pub(crate) fn description(&self) -> ObjDesc {
        let look = self.look.as_ref();
        look.map_or_else(plain_description, |look| look.description.clone())
    }
}

impl From<CharacterSetup> for Appearance {
    fn from(setup: CharacterSetup) -> Self {
        Self { setup, look: None }
    }
}

/// What a character's heritage and gender say about its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeritageBody {
    pub(crate) setup_id: u32,
    pub(crate) motion_table_id: u32,
    pub(crate) sound_table_id: u32,
    pub(crate) physics_table_id: u32,
    /// How it can fight. The client doesn't attack without it.
    pub(crate) combat_table_id: u32,
    scale_percent: u8,
}

impl HeritageBody {
    /// How big the character is, as a factor. `None` if it's as big as its
    /// setup: retail servers leave the scale out then, and so does ACE.
    pub(crate) fn scale(&self) -> Option<f32> {
        (self.scale_percent != 100).then(|| f32::from(self.scale_percent) / 100.0)
    }

    /// The two spheres that touch other things, in meters: the heights of their
    /// centers, and their radius. They're from the setups in
    /// `client_portal.dat`, and get as much bigger as the character is.
    pub(crate) fn spheres(&self) -> ([f64; 2], f64) {
        let (centers, radius) = match self.setup_id {
            0x0200_1907 | 0x0200_1a12 | 0x0200_1a16 => ([0.395, 1.12], 0.4),
            0x0200_19ed | 0x0200_1a10 => ([0.412, 1.173], 0.417),
            0x0200_1a18 => ([0.375, 1.03], 0.38),
            0x0200_1a21 => ([0.65, 1.68], 0.65),
            0x0200_1a20 => ([0.847_498, 2.545], 0.840_999),
            // Humans, and the others that are shaped like them
            _ => ([0.475, 1.35], 0.48),
        };
        let scale = f64::from(self.scale_percent) / 100.0;
        (centers.map(|center| center * scale), radius * scale)
    }

    /// How far the character reaches from its center, in meters, for how near the client
    /// says that it is to something. In all of those setups, it's this much more than the
    /// radius of the spheres.
    pub(crate) fn width(&self) -> f64 {
        self.spheres().1 * std::f64::consts::SQRT_2
    }
}

/// Retail body setup id for a heritage/gender pair.
pub fn setup_id_for(heritage_group: u32, gender: u32) -> u32 {
    body_for(heritage_group, gender).setup_id
}

/// The retail body for a heritage/gender pair, from the CharacterGenerator
/// table (0x0E000002) in `client_portal.dat`.
///
/// Human heritages (Aluvian, Gharu'ndim, Sho, Viamontian) share the same
/// male/female bodies; the other heritages have their own pair (Olthoi have
/// one body for both genders). Unknown/invalid pairs fall back to the
/// default human male body so a character still has a renderable one.
///
/// The client multiplies the steps in the motion table by the scale, and the
/// tables make up for that: tall characters have shorter steps. So always use
/// both from the same row.
pub(crate) fn body_for(heritage_group: u32, gender: u32) -> HeritageBody {
    let (setup_id, motion_table_id, sound_table_id, physics_table_id, scale_percent) =
        match (heritage_group, gender) {
            // Aluvian, Gharu'ndim, Sho, Viamontian
            (1..=4, 1) => (0x0200_0001, 0x0900_0001, 0x2000_0001, 0x3400_0004, 100),
            (1..=4, 2) => (0x0200_004e, 0x0900_0001, 0x2000_0002, 0x3400_0004, 100),
            // Shadowbound / Umbraen
            (5, 1) => (0x0200_196f, 0x0900_01ff, 0x2000_0001, 0x3400_00c9, 100),
            (5, 2) => (0x0200_1970, 0x0900_01ff, 0x2000_0002, 0x3400_00c9, 100),
            // Gearknight
            (6, 1) => (0x0200_1907, 0x0900_020e, 0x2000_00d3, 0x3400_00ca, 120),
            (6, 2) => (0x0200_19ed, 0x0900_020c, 0x2000_00d3, 0x3400_00ca, 110),
            // Tumerok
            (7, 1) => (0x0200_1a1a, 0x0900_0214, 0x2000_00d7, 0x3400_00d1, 110),
            (7, 2) => (0x0200_1a14, 0x0900_0213, 0x2000_00d7, 0x3400_00d1, 100),
            // Lugian
            (8, 1) => (0x0200_1a18, 0x0900_0216, 0x2000_00d8, 0x3400_0004, 130),
            (8, 2) => (0x0200_1a12, 0x0900_020e, 0x2000_00d8, 0x3400_0004, 120),
            // Empyrean
            (9, 1) => (0x0200_1a16, 0x0900_020b, 0x2000_0001, 0x3400_0004, 120),
            (9, 2) => (0x0200_1a10, 0x0900_020a, 0x2000_0002, 0x3400_0004, 115),
            // Penumbraen
            (10, 1) => (0x0200_196e, 0x0900_0001, 0x2000_0001, 0x3400_00c9, 100),
            (10, 2) => (0x0200_196d, 0x0900_0001, 0x2000_0002, 0x3400_00c9, 100),
            // Undead
            (11, 1) => (0x0200_1a0e, 0x0900_0001, 0x2000_00d4, 0x3400_00cb, 100),
            (11, 2) => (0x0200_1a0c, 0x0900_0001, 0x2000_00d4, 0x3400_00cb, 100),
            // Olthoi / OlthoiAcid
            (12, _) => (0x0200_1a21, 0x0900_0206, 0x2000_000d, 0x3400_0021, 90),
            (13, _) => (0x0200_1a20, 0x0900_0205, 0x2000_009e, 0x3400_00a6, 60),
            _ => return body_for(DEFAULT_HERITAGE_GROUP, DEFAULT_GENDER),
        };
    // From retail captures of January 2017.
    // TODO: Olthoi swing like everyone else, but their table may have other motions.
    let combat_table_id = match heritage_group {
        12 => 0x3000_0001,
        13 => 0x3000_0038,
        _ => 0x3000_0000,
    };
    HeritageBody {
        setup_id,
        motion_table_id,
        sound_table_id,
        physics_table_id,
        scale_percent,
        combat_table_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_heritages_share_male_and_female_setups() {
        for heritage in 1..=4 {
            assert_eq!(setup_id_for(heritage, 1), 0x0200_0001);
            assert_eq!(setup_id_for(heritage, 2), 0x0200_004e);
        }
    }

    #[test]
    fn bodies_are_as_wide_as_their_setups_and_scales_say() {
        for (heritage, gender, top, wide) in [
            (1, 1, 1.35, 0.48),
            (1, 2, 1.35, 0.48),
            (6, 1, 1.344, 0.48),
            (6, 2, 1.2903, 0.4587),
            (7, 1, 1.485, 0.528),
            (8, 1, 1.339, 0.494),
            (9, 2, 1.34895, 0.47955),
            (12, 1, 1.512, 0.585),
            (13, 1, 1.527, 0.504_599_4),
        ] {
            let ([_, center], radius) = body_for(heritage, gender).spheres();
            let is = |value: f64, expected: f64| (value - expected).abs() < 1e-9;
            assert!(is(center, top), "{heritage}, {gender}: {center}");
            assert!(is(radius, wide), "{heritage}, {gender}: {radius}");
        }
        // The radius of the setups of a human and of an Olthoi, with its scale
        for (heritage, width) in [(1, 0.679), (12, 0.919 * 0.9)] {
            assert!((body_for(heritage, 1).width() - width).abs() < 0.001);
        }
    }

    #[test]
    fn non_human_heritages_map_to_their_own_setups() {
        assert_eq!(setup_id_for(5, 1), 0x0200_196f);
        assert_eq!(setup_id_for(5, 2), 0x0200_1970);
        assert_eq!(setup_id_for(6, 1), 0x0200_1907);
        assert_eq!(setup_id_for(6, 2), 0x0200_19ed);
        assert_eq!(setup_id_for(7, 1), 0x0200_1a1a);
        assert_eq!(setup_id_for(7, 2), 0x0200_1a14);
        assert_eq!(setup_id_for(8, 1), 0x0200_1a18);
        assert_eq!(setup_id_for(8, 2), 0x0200_1a12);
        assert_eq!(setup_id_for(9, 1), 0x0200_1a16);
        assert_eq!(setup_id_for(9, 2), 0x0200_1a10);
        assert_eq!(setup_id_for(10, 1), 0x0200_196e);
        assert_eq!(setup_id_for(10, 2), 0x0200_196d);
        assert_eq!(setup_id_for(11, 1), 0x0200_1a0e);
        assert_eq!(setup_id_for(11, 2), 0x0200_1a0c);
    }

    #[test]
    fn olthoi_setups_are_gender_neutral_and_unknown_defaults() {
        assert_eq!(setup_id_for(12, 1), 0x0200_1a21);
        assert_eq!(setup_id_for(12, 2), 0x0200_1a21);
        assert_eq!(setup_id_for(13, 1), 0x0200_1a20);
        assert_eq!(setup_id_for(13, 2), 0x0200_1a20);
        assert_eq!(setup_id_for(0, 0), DEFAULT_SETUP_ID);
        assert_eq!(setup_id_for(99, 2), DEFAULT_SETUP_ID);
    }

    #[test]
    fn character_setup_defaults_to_aluvian_male() {
        let setup = CharacterSetup::default();
        assert_eq!(setup.setup_id, DEFAULT_SETUP_ID);
        assert_eq!(setup.heritage_group, 1);
        assert_eq!(setup.gender, 1);
        assert_eq!(
            CharacterSetup::from_heritage_gender(HeritageGroup::Sho, Gender::Female).setup_id,
            0x0200_004e
        );
    }

    #[test]
    fn bodies_are_those_of_the_data_file() {
        let row = |heritage, gender| {
            let body = body_for(heritage, gender);
            let tables = [
                body.motion_table_id,
                body.sound_table_id,
                body.physics_table_id,
            ];
            (tables, body.scale())
        };
        for (heritages, gender, motion, sound, physics, scale) in [
            (1..=4, 1, 0x001, 0x01, 0x04, None),
            (1..=4, 2, 0x001, 0x02, 0x04, None),
            (5..=5, 1, 0x1ff, 0x01, 0xc9, None),
            (5..=5, 2, 0x1ff, 0x02, 0xc9, None),
            (6..=6, 1, 0x20e, 0xd3, 0xca, Some(1.20)),
            (6..=6, 2, 0x20c, 0xd3, 0xca, Some(1.10)),
            (7..=7, 1, 0x214, 0xd7, 0xd1, Some(1.10)),
            (7..=7, 2, 0x213, 0xd7, 0xd1, None),
            (8..=8, 1, 0x216, 0xd8, 0x04, Some(1.30)),
            (8..=8, 2, 0x20e, 0xd8, 0x04, Some(1.20)),
            (9..=9, 1, 0x20b, 0x01, 0x04, Some(1.20)),
            (9..=9, 2, 0x20a, 0x02, 0x04, Some(1.15)),
            (10..=10, 1, 0x001, 0x01, 0xc9, None),
            (10..=10, 2, 0x001, 0x02, 0xc9, None),
            (11..=11, 1, 0x001, 0xd4, 0xcb, None),
            (11..=11, 2, 0x001, 0xd4, 0xcb, None),
            (12..=12, 1, 0x206, 0x0d, 0x21, Some(0.90)),
            (12..=12, 2, 0x206, 0x0d, 0x21, Some(0.90)),
            (13..=13, 1, 0x205, 0x9e, 0xa6, Some(0.60)),
            (13..=13, 2, 0x205, 0x9e, 0xa6, Some(0.60)),
        ] {
            // The first byte says which kind of table it is.
            let tables = [
                0x0900_0000 | motion,
                0x2000_0000 | sound,
                0x3400_0000 | physics,
            ];
            for heritage in heritages {
                assert_eq!(
                    row(heritage, gender),
                    (tables, scale),
                    "{heritage} {gender}"
                );
            }
        }
        for (heritage, gender) in [(0, 0), (1, 0), (8, 3), (14, 1), (99, 2)] {
            assert_eq!(body_for(heritage, gender), body_for(1, 1));
        }
    }
}
