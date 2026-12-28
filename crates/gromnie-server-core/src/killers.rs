//! Player killers: what players can be, and what clients call that.
//!
//! This is only the rules. `crate::world` knows who is what, and
//! `crate::connection` tells the client.

use asheron_rs::enums::{ObjectDescriptionFlag, WeenieErrorWithString};

use crate::experience::CharacterStats;

/// How long it takes to become a Player Killer Lite, in seconds, as in the retail
/// captures. It's how long the motion for it takes.
pub(crate) const TURNING_TIME: f64 = 15.0;

/// How long nobody can attack a Player Killer whom another one killed, in seconds. In the
/// captures from Darktide, the median was 300.07, from when they were back. It's the same
/// in ACE (`pk_respite_timer`).
pub(crate) const RESPITE: f64 = 300.0;

/// How long Asheron doesn't take someone back who killed another Player Killer, in
/// seconds. It's the altar's `MinimumTimeSincePk` in ACE-World.
const DISSONANCE: f64 = 900.0;

/// How long the motion of Asheron's altar takes for them, in seconds. No capture has it:
/// it's the length of the client's animation, as in ACE. The motion is
/// `UseTargetFailureAnimation` in ACE-World.
pub(crate) const REFUSING_TIME: f64 = 4.33;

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

    /// Whether it refuses a Player Killer who killed another one at this time, as in ACE.
    pub(crate) fn abhors(self, killed_at: Option<u64>, now: f64) -> bool {
        // It's never in the future, unless the clock was set back.
        let is_recent = killed_at.is_some_and(|at| (0.0..DISSONANCE).contains(&(now - at as f64)));
        self == Self::Asheron && is_recent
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

/// Whether a Player Killer has a respite at this age, as another one killed them.
pub(crate) fn is_recovering(stats: &CharacterStats, age: u32) -> bool {
    stats.is_player_killer && stats.respite_until.is_some_and(|until| age < until)
}

/// What everyone reads when a player kills a Player Killer who was at `place`, on the map.
/// It's that of 11,502 lines in the captures from Darktide, where it had no place indoors.
pub(crate) fn describe_defeat(winner: &str, loser: &str, place: Option<&str>) -> String {
    match place {
        Some(place) => {
            format!("{winner} has defeated {loser}! The kill occurred at {place}\n[PKDe]")
        }
        None => format!("{winner} has defeated {loser}![PKDe]"),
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
    /// What a character is when it enters the world, once it has been played for `age`
    /// seconds.
    pub(crate) fn of(stats: &CharacterStats, age: u32) -> Self {
        if stats.is_player_killer && !is_recovering(stats, age) {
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

    /// Whether someone like this may cast a helpful spell on a player who's `target`. In 10
    /// captured casts on a killer, those who weren't killers read that they aren't. The rest is
    /// ACE's (also `CheckPKStatusVsTarget`), which has another text for them.
    pub(crate) fn may_help(self, target: Self) -> Result<(), Mismatch> {
        match (self, target) {
            (_, Self::Harmless) => Ok(()),
            _ => self.may_attack(target),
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
    fn everyone_helps_the_harmless() {
        use KillerStatus::{Harmless, Killer, Lite};
        for status in [Harmless, Killer, Lite] {
            assert_eq!(status.may_help(Harmless), Ok(()));
            assert_eq!(status.may_help(status), Ok(()));
        }
        for target in [Killer, Lite] {
            assert_eq!(Harmless.may_help(target), Err(Mismatch::AttackerIsHarmless));
        }
        assert_eq!(Killer.may_help(Lite), Err(Mismatch::OtherKind));
        assert_eq!(Lite.may_help(Killer), Err(Mismatch::OtherKind));
    }

    #[test]
    fn a_respite_is_over_at_some_age() {
        let mut stats = CharacterStats::new();
        stats.respite_until = Some(400);
        assert_eq!(KillerStatus::of(&stats, 0), KillerStatus::Harmless);
        stats.is_player_killer = true;
        assert_eq!(KillerStatus::of(&stats, 399), KillerStatus::Harmless);
        assert_eq!(KillerStatus::of(&stats, 400), KillerStatus::Killer);
    }

    #[test]
    fn only_asheron_minds_a_recent_kill() {
        assert!(!Altar::Asheron.abhors(None, 1000.0));
        assert!(Altar::Asheron.abhors(Some(1000), 1000.0));
        assert!(Altar::Asheron.abhors(Some(1000), 1899.0));
        assert!(!Altar::Asheron.abhors(Some(1000), 1900.0));
        assert!(!Altar::BaelZharon.abhors(Some(1000), 1000.0));
        // The clock was set back.
        assert!(!Altar::Asheron.abhors(Some(1000), 999.0));
    }

    #[test]
    fn there_is_no_place_on_the_map_indoors() {
        assert_eq!(
            describe_defeat("Ari", "Bo", None),
            "Ari has defeated Bo![PKDe]"
        );
    }

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(KillerStatus::Killer.number(), 4);
        assert_eq!(KillerStatus::Killer.flags().bits(), 0x20);
        assert_eq!(KillerStatus::Lite.flags().bits(), 0x200_0000);
    }
}
