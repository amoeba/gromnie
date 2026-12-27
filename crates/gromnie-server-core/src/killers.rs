//! Player killers: what players can be, and what clients call that.
//!
//! This is only the rules. `crate::world` knows who is what, and
//! `crate::connection` tells the client.

use asheron_rs::enums::ObjectDescriptionFlag;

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

    /// The same for a client that gets to know the character.
    pub(crate) fn flags(self) -> ObjectDescriptionFlag {
        match self {
            Self::Harmless => ObjectDescriptionFlag::empty(),
            Self::Lite => ObjectDescriptionFlag::PK_LITE_STATUS,
        }
    }
}
