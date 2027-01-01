//! The options that only matter to a player's client, and those to show the helmet and the cloak, to
//! charge at what the player attacks, and to accept all invitations to fellowships and share loot in them.
//! The server keeps them and sends them back when the character enters the world. The others that
//! change what the server does are stored with what they're about.

use asheron_rs::enums::{CharacterOptions1, CharacterOptions2};
use serde::{Deserialize, Serialize};

type First = CharacterOptions1;
type Second = CharacterOptions2;

/// The number of the option to join every fellowship that someone invites the player to.
pub(crate) const ACCEPT_ALL_INVITATIONS: u32 = 0x12;
/// The number of the option to share loot in fellowships.
pub(crate) const SHARE_LOOT: u32 = 0x11;
/// The number of the option to charge at what the player attacks.
pub(crate) const CHARGE: u32 = 0x19;
/// The number of the option to show the helmet.
pub(crate) const SHOW_HELM: u32 = 0x2F;
/// The number of the option to show the cloak.
pub(crate) const SHOW_CLOAK: u32 = 0x32;

/// The options kept here, with the numbers that clients use to change a single one. Those
/// are from ACE's `CharacterOption`.
///
/// TODO: Showing the ranks to others does something in ACE.
const KEPT: [(u32, First, Second); 33] = [
    first(0x04, First::DISABLE_MOST_WEATHER_EFFECTS),
    second(0x05, Second::PERSISTENT_AT_DAY),
    first(0x07, First::VIEW_COMBAT_TARGET),
    first(0x08, First::SHOW_TOOLTIPS),
    first(0x0A, First::TOGGLE_RUN),
    first(0x0B, First::STAY_IN_CHAT_MODE),
    first(0x0C, First::ADVANCED_COMBAT_UI),
    first(0x0D, First::AUTO_TARGET),
    first(0x0E, First::VIVID_TARGETING_INDICATOR),
    first(0x0F, First::FELLOWSHIP_SHARE_XP),
    first(SHARE_LOOT, First::FELLOWSHIP_SHARE_LOOT),
    first(ACCEPT_ALL_INVITATIONS, First::AUTO_ACCEPT_FELLOW_REQUEST),
    first(0x13, First::SIDE_BY_SIDE_VITALS),
    first(0x14, First::COORDINATES_ON_RADAR),
    first(0x15, First::SPELL_DURATION),
    first(0x16, First::DISABLE_HOUSE_RESTRICTION_EFFECTS),
    first(0x17, First::DRAG_ITEM_ON_PLAYER_OPENS_SECURE_TRADE),
    first(CHARGE, First::USE_CHARGE_ATTACK),
    second(0x1E, Second::DISPLAY_CHESS_RANK),
    second(0x1F, Second::DISPLAY_FISHING_SKILL),
    second(0x21, Second::TIME_STAMP),
    second(0x22, Second::SALVAGE_MULTIPLE),
    second(0x29, Second::MAIN_PACK_PREFERRED),
    second(0x2A, Second::LEAD_MISSILE_TARGETS),
    second(0x2B, Second::USE_FAST_MISSILES),
    second(0x2C, Second::FILTER_LANGUAGE),
    second(0x2D, Second::CONFIRM_VOLATILE_RARE_USE),
    second(0x2E, Second::HEAR_SOCIETY_CHAT),
    second(SHOW_HELM, Second::SHOW_HELM),
    second(0x30, Second::DISABLE_DISTANCE_FOG),
    second(0x31, Second::USE_MOUSE_TURNING),
    second(SHOW_CLOAK, Second::SHOW_CLOAK),
    second(0x33, Second::LOCK_UI),
];

const fn first(number: u32, option: First) -> (u32, First, Second) {
    (number, option, Second::empty())
}

const fn second(number: u32, option: Second) -> (u32, First, Second) {
    (number, First::empty(), option)
}

/// What a player chose, as the bits of both sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientOptions {
    first: u32,
    second: u32,
}

impl Default for ClientOptions {
    /// What retail told all 93 new characters in the captures from January 2017.
    fn default() -> Self {
        Self::new(
            First::from_bits_retain(0x50C4_A54A),
            Second::from_bits_retain(0x0294_8700),
        )
    }
}

impl ClientOptions {
    /// Those of all options that are kept here.
    pub(crate) fn new(first: First, second: Second) -> Self {
        let kept = KEPT
            .iter()
            .fold((First::empty(), Second::empty()), |all, it| {
                (all.0 | it.1, all.1 | it.2)
            });
        Self {
            first: (first & kept.0).bits(),
            second: (second & kept.1).bits(),
        }
    }

    pub(crate) fn sets(self) -> (First, Second) {
        (
            First::from_bits_retain(self.first),
            Second::from_bits_retain(self.second),
        )
    }

    /// Whether the player's helmet is part of their look.
    pub(crate) fn shows_helm(self) -> bool {
        self.sets().1.contains(Second::SHOW_HELM)
    }

    /// The same for the cloak.
    pub(crate) fn shows_cloak(self) -> bool {
        self.sets().1.contains(Second::SHOW_CLOAK)
    }

    /// Whether the player joins a fellowship without being asked when someone invites them.
    pub(crate) fn accepts_all_invitations(self) -> bool {
        self.sets().0.contains(First::AUTO_ACCEPT_FELLOW_REQUEST)
    }

    /// Whether the player shares loot in fellowships.
    pub(crate) fn shares_loot(self) -> bool {
        self.sets().0.contains(First::FELLOWSHIP_SHARE_LOOT)
    }

    /// Whether the player charges at what they attack.
    pub(crate) fn charges(self) -> bool {
        self.sets().0.contains(First::USE_CHARGE_ATTACK)
    }

    /// With one option changed. `None` if it isn't kept here.
    pub(crate) fn with(self, number: u32, on: bool) -> Option<Self> {
        let (_, first, second) = KEPT.iter().find(|(it, ..)| *it == number)?;
        let mut sets = self.sets();
        sets.0.set(*first, on);
        sets.1.set(*second, on);
        Some(Self::new(sets.0, sets.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_option_changes_only_itself() {
        let none = ClientOptions::new(First::empty(), Second::empty());
        let all = ClientOptions::new(First::all(), Second::all());
        let mut together = none;
        for (number, ..) in KEPT {
            let one = none.with(number, true).unwrap();
            assert_eq!(one.first.count_ones() + one.second.count_ones(), 1);
            assert_eq!(one.with(number, false), Some(none));
            together = together.with(number, true).unwrap();
        }
        assert_eq!(together, all, "none is there twice");
        // AutoRepeatAttacks, IgnoreFellowshipRequests, ListenToPKDeathMessages, and one that doesn't exist
        for number in [0x00, 0x02, 0x34, 0x35] {
            assert_eq!(none.with(number, true), None);
        }
    }
}
