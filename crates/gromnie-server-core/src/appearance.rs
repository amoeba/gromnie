//! Basic player appearance: heritage/gender to AC body setup.
//!
//! In Asheron's Call the client renders a world object from the `SetupId`
//! carried in its `PhysicsDesc` (`Item_CreateObject`). Character creation
//! selects the body setup through the character's heritage and gender; the
//! remaining CharGen fields only customize palettes/textures/models on top of
//! that setup. This module maps heritage/gender to the retail setup ids
//! (extracted from `client_portal.dat`'s CharacterGenerator table) and keeps
//! the mapping in one place for storage and world entry.

use asheron_rs::enums::{Gender, HeritageGroup};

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

/// Retail body setup id for a heritage/gender pair.
///
/// Human heritages (Aluvian, Gharu'ndim, Sho, Viamontian) share the same
/// male/female setups; the other heritages have their own pair (Olthoi have
/// one setup for both genders). Unknown/invalid pairs fall back to the
/// default human male setup so a character still has a renderable body.
pub fn setup_id_for(heritage_group: u32, gender: u32) -> u32 {
    match (heritage_group, gender) {
        // Aluvian, Gharu'ndim, Sho, Viamontian
        (1..=4, 1) => 0x0200_0001,
        (1..=4, 2) => 0x0200_004e,
        // Shadowbound / Umbraen
        (5, 1) => 0x0200_196f,
        (5, 2) => 0x0200_1970,
        // Gearknight
        (6, 1) => 0x0200_1907,
        (6, 2) => 0x0200_19ed,
        // Tumerok
        (7, 1) => 0x0200_1a1a,
        (7, 2) => 0x0200_1a14,
        // Lugian
        (8, 1) => 0x0200_1a18,
        (8, 2) => 0x0200_1a12,
        // Empyrean
        (9, 1) => 0x0200_1a16,
        (9, 2) => 0x0200_1a10,
        // Penumbraen
        (10, 1) => 0x0200_196e,
        (10, 2) => 0x0200_196d,
        // Undead
        (11, 1) => 0x0200_1a0e,
        (11, 2) => 0x0200_1a0c,
        // Olthoi / OlthoiAcid
        (12, _) => 0x0200_1a21,
        (13, _) => 0x0200_1a20,
        _ => DEFAULT_SETUP_ID,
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
}
