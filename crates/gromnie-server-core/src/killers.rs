//! Player killers: what players can be, and what clients call that.
//!
//! This is only the rules. `crate::world` knows who is what, and
//! `crate::connection` tells the client.

use asheron_rs::enums::{ObjectDescriptionFlag, WeenieErrorWithString};

use crate::experience::CharacterStats;

/// How long it takes to become a Player Killer Lite, in seconds, as in the retail
/// captures. It's how long the motion for it takes.
pub(crate) const TURNING_TIME: f64 = 15.0;

/// An altar that changes what a player is.
///
/// How long that takes and the texts are from the retail captures, except for
/// `ALTAR_REFUSES` and what Asheron's altar says to those who are protected already. Those
/// are from ACE-World.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Altar {
    BaelZharon,
    Asheron,
}

/// What altars say to a Player Killer Lite.
pub(crate) const ALTAR_REFUSES: &str = "The altar simply remains silent.";

impl Altar {
    /// What it makes of those who use it.
    pub(crate) fn makes(self) -> KillerStatus {
        match self {
            Self::BaelZharon => KillerStatus::Killer,
            Self::Asheron => KillerStatus::Harmless,
        }
    }

    /// How long its motion takes, in seconds. The first one took 9.97 to 10.14 in five
    /// captures, and the other one 5.56 in the only one.
    pub(crate) fn time(self) -> f64 {
        match self {
            Self::BaelZharon => 10.0,
            Self::Asheron => 5.6,
        }
    }

    /// How far it reaches from its center, in meters, which the client takes into account
    /// when it walks someone there. It's the radius of its model in `client_portal.dat`
    /// (0x02000359 and 0x0200034E).
    pub(crate) fn radius(self) -> f32 {
        match self {
            Self::BaelZharon => 2.506,
            Self::Asheron => 1.43,
        }
    }

    /// What players read then.
    pub(crate) fn text(self, is_change: bool) -> &'static str {
        match (self, is_change) {
            (Self::BaelZharon, true) => {
                "You hear distant laughter of delight and welcome, as you join the ranks of those freed from Asheron's protective shackles by Bael'Zharon.  You have become one of his Chosen, a Player Killer."
            }
            (Self::BaelZharon, false) => {
                "You hear Bael'Zharon's distant, familiar laughter, reminding you that you are already one of his Chosen, a Player Killer. "
            }
            (Self::Asheron, true) => {
                "You are enveloped in a feeling of warmth and welcome as you are brought back into Asheron's favor and protection."
            }
            (Self::Asheron, false) => {
                "A calm, patient silence reminds you that you are already one of Asheron's Favored, protected by his magic."
            }
        }
    }
}

/// Whether a player fights other players. Nobody but those of the same kind can
/// attack them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KillerStatus {
    /// Not a player killer.
    #[default]
    Harmless,
    /// A Player Killer, until they use an altar again.
    Killer,
    /// A Player Killer Lite, who loses nothing in a fight. It's over when they log
    /// off, so it isn't stored.
    Lite,
}

/// Why a player may not attack another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mismatch {
    AttackerIsHarmless,
    TargetIsHarmless,
    /// One is a Player Killer, and the other one is a Lite one.
    OtherKind,
}

impl Mismatch {
    /// What the attacker is told, with the name of the target. The first two are in the
    /// captures, and the last one is ACE's.
    pub(crate) fn for_attacker(self) -> WeenieErrorWithString {
        match self {
            Self::AttackerIsHarmless => WeenieErrorWithString::YouFailToAffectYouAreNotPK,
            Self::TargetIsHarmless => WeenieErrorWithString::YouFailToAffectTheyAreNotPK,
            Self::OtherKind => WeenieErrorWithString::YouFailToAffectNotSamePKType,
        }
    }

    /// What the target is told if an attack would have hit them, with the name of the
    /// attacker. So is this.
    pub(crate) fn for_target(self) -> WeenieErrorWithString {
        match self {
            Self::AttackerIsHarmless => WeenieErrorWithString::FailsToAffectYouTheyAreNotPK,
            Self::TargetIsHarmless => WeenieErrorWithString::FailsToAffectYouYouAreNotPK,
            Self::OtherKind => WeenieErrorWithString::FailsToAffectYouNotSamePKType,
        }
    }
}

impl KillerStatus {
    /// What a character is when it enters the world.
    pub(crate) fn of(stats: &CharacterStats) -> Self {
        if stats.is_player_killer {
            Self::Killer
        } else {
            Self::Harmless
        }
    }

    /// The value of `PropertyInt::PlayerKillerStatus`. asheron-rs has no names for
    /// these: they're NPK, PK and PKLite of ACE's PlayerKillerStatus, and what retail
    /// sent.
    pub(crate) fn number(self) -> i32 {
        match self {
            Self::Harmless => 0x2,
            Self::Killer => 0x4,
            Self::Lite => 0x40,
        }
    }

    /// Whether someone like this may attack a player who's `target`, however they do
    /// that. It's the same in retail's client and in ACE (`CheckPKStatusVsTarget` in
    /// `Player_Combat.cs`).
    pub(crate) fn may_attack(self, target: Self) -> Result<(), Mismatch> {
        match (self, target) {
            (Self::Harmless, _) => Err(Mismatch::AttackerIsHarmless),
            (_, Self::Harmless) => Err(Mismatch::TargetIsHarmless),
            (Self::Killer, Self::Killer) | (Self::Lite, Self::Lite) => Ok(()),
            _ => Err(Mismatch::OtherKind),
        }
    }

    /// The same for a client that gets to know the character.
    pub(crate) fn flags(self) -> ObjectDescriptionFlag {
        match self {
            Self::Harmless => ObjectDescriptionFlag::empty(),
            Self::Killer => ObjectDescriptionFlag::PLAYER_KILLER,
            Self::Lite => ObjectDescriptionFlag::PK_LITE_STATUS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_killers_fight_each_other() {
        use KillerStatus::{Harmless, Killer, Lite};
        assert_eq!(Lite.may_attack(Lite), Ok(()));
        assert_eq!(Killer.may_attack(Killer), Ok(()));
        for target in [Harmless, Killer, Lite] {
            let refused = Harmless.may_attack(target).unwrap_err();
            assert_eq!(refused.for_attacker() as u32, 0x51);
            assert_eq!(refused.for_target() as u32, 0x4F6);
        }
        for status in [Killer, Lite] {
            let refused = status.may_attack(Harmless).unwrap_err();
            assert_eq!(refused.for_attacker() as u32, 0x52);
            assert_eq!(refused.for_target() as u32, 0x4F7);
        }
        // As in ACE
        for (status, target) in [(Killer, Lite), (Lite, Killer)] {
            let refused = status.may_attack(target).unwrap_err();
            assert_eq!(refused.for_attacker() as u32, 0x53);
            assert_eq!(refused.for_target() as u32, 0x4F8);
        }
    }

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(KillerStatus::Killer.number(), 4);
        assert_eq!(KillerStatus::Killer.flags().bits(), 0x20);
        assert_eq!(KillerStatus::Lite.flags().bits(), 0x200_0000);
    }
}
