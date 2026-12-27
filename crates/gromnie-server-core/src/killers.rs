//! Player killers: what players can be, and what clients call that.
//!
//! This is only the rules. `crate::world` knows who is what, and
//! `crate::connection` tells the client.

use asheron_rs::enums::{ObjectDescriptionFlag, WeenieErrorWithString};

/// How long it takes to become a Player Killer Lite, in seconds, as in the retail
/// captures. It's how long the motion for it takes.
pub(crate) const TURNING_TIME: f64 = 15.0;

/// Whether a player fights other players. Nobody but those of the same kind can
/// attack them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KillerStatus {
    /// Not a player killer.
    #[default]
    Harmless,
    /// A Player Killer Lite, who loses nothing in a fight. It's over when they log
    /// off, so it isn't stored.
    Lite,
}

/// Why a player may not attack another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mismatch {
    AttackerIsHarmless,
    TargetIsHarmless,
}

impl Mismatch {
    /// What the attacker is told, with the name of the target. It's in the captures.
    pub(crate) fn for_attacker(self) -> WeenieErrorWithString {
        match self {
            Self::AttackerIsHarmless => WeenieErrorWithString::YouFailToAffectYouAreNotPK,
            Self::TargetIsHarmless => WeenieErrorWithString::YouFailToAffectTheyAreNotPK,
        }
    }

    /// What the target is told if an attack would have hit them, with the name of the
    /// attacker. So is this.
    pub(crate) fn for_target(self) -> WeenieErrorWithString {
        match self {
            Self::AttackerIsHarmless => WeenieErrorWithString::FailsToAffectYouTheyAreNotPK,
            Self::TargetIsHarmless => WeenieErrorWithString::FailsToAffectYouYouAreNotPK,
        }
    }
}

impl KillerStatus {
    /// The value of `PropertyInt::PlayerKillerStatus`. asheron-rs has no names for
    /// these: they're NPK and PKLite of ACE's PlayerKillerStatus, and what retail
    /// sent.
    pub(crate) fn number(self) -> i32 {
        match self {
            Self::Harmless => 0x2,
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
            (Self::Lite, Self::Lite) => Ok(()),
        }
    }

    /// The same for a client that gets to know the character.
    pub(crate) fn flags(self) -> ObjectDescriptionFlag {
        match self {
            Self::Harmless => ObjectDescriptionFlag::empty(),
            Self::Lite => ObjectDescriptionFlag::PK_LITE_STATUS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_killers_fight_each_other() {
        use KillerStatus::{Harmless, Lite};
        assert_eq!(Lite.may_attack(Lite), Ok(()));
        for target in [Harmless, Lite] {
            let refused = Harmless.may_attack(target).unwrap_err();
            assert_eq!(refused.for_attacker() as u32, 0x51);
            assert_eq!(refused.for_target() as u32, 0x4F6);
        }
        let refused = Lite.may_attack(Harmless).unwrap_err();
        assert_eq!(refused.for_attacker() as u32, 0x52);
        assert_eq!(refused.for_target() as u32, 0x4F7);
    }
}
