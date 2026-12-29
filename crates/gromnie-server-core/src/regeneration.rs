//! How health, stamina and mana come back over time.
//!
//! The rates are those of ACE World 0.9.296 (properties 1 and 3 to 5 of classes 1, 7 and
//! 4131), and the rules are ACE's (`WorldObjects/Creature_Vitals.cs`, at commit
//! 5929bee). Retail captures from January 2017 agree: it happened about every 5
//! seconds, many characters got 1 mana each time, and either 3 stamina, or 1 and 2 by
//! turns, which is half of that.

use asheron_rs::enums::Command;

use crate::emotes::Pose;
use crate::experience::VITALS_COUNT;
use crate::movement::{Forward, Motion};
use crate::skills::{ENDURANCE, STRENGTH};

/// The time between two gains, in seconds.
pub(crate) const BEAT: f64 = 5.0;
/// What players gain each time: health, stamina and mana.
const PLAYERS: [f64; VITALS_COUNT] = [0.3, 3.0, 1.0];
/// What monsters gain each time.
///
/// The one for health is from ACE World, where the first two monsters have the same. The others
/// are from what players saw who examined the same Mud Golem or Small Shadow Child several times
/// in a fight: 1 mana about every 5 seconds, and 2 or 3 stamina. In ACE
/// World, it's 5 stamina and 2 mana for golems, and 2.5 and 1 for the children.
pub(crate) const MONSTERS: [f64; VITALS_COUNT] = [0.067, 2.5, 1.0];

/// When someone gains something next, and what they have of it so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Regeneration {
    next_at: Option<f64>,
    /// Parts of a point, for each vital.
    parts: [f64; VITALS_COUNT],
}

impl Regeneration {
    /// How many times something is due by now. The first time is a `BEAT` after the
    /// first call. It can be more than one if nobody asked for a while.
    pub(crate) fn beats(&mut self, now: f64) -> u32 {
        // The clock may have been set back.
        let next_at = self.next_at.filter(|at| *at <= now + BEAT);
        let next_at = next_at.unwrap_or(now + BEAT);
        let beats = if next_at <= now {
            ((now - next_at) / BEAT).floor() + 1.0
        } else {
            0.0
        };
        self.next_at = Some(next_at + beats * BEAT);
        beats as u32
    }

    /// When it's due the next times, up to now. This doesn't count as asking.
    pub(crate) fn due(&self, now: f64) -> impl Iterator<Item = f64> {
        let next = self.next_at.filter(|at| *at <= now);
        std::iter::successors(next, |at| Some(at + BEAT)).take_while(move |at| *at <= now)
    }

    /// When it was due last, or `None` if it doesn't count yet.
    pub(crate) fn last(&self) -> Option<f64> {
        Some(self.next_at? - BEAT)
    }

    /// Begin to count, if it doesn't yet, as if that had begun up to a `BEAT` ago: `roll` is from
    /// 0 to 1.
    pub(crate) fn start(&mut self, now: f64, roll: f64) {
        self.next_at.get_or_insert(now + BEAT * roll);
    }

    /// The new value of a vital that gets this much each time.
    pub(crate) fn gain(&mut self, index: usize, rate: f64, beats: u32, from: [u32; 2]) -> u32 {
        let [current, max] = from;
        if current >= max {
            return current;
        }
        let part = self.parts[index] + rate * f64::from(beats);
        self.parts[index] = part.fract();
        current.saturating_add(part as u32).min(max)
    }
}

/// How much of each vital a player gains each time. Those who are strong and above all
/// enduring get more health, those who rest get more health and stamina, and those who
/// fight or run get less of both.
///
/// Spells come on top: see `Enchantments::healing`.
///
/// TODO: Augmentations, which gave more.
pub(crate) fn rates(attributes: &[u32], motion: &Motion) -> [f64; VITALS_COUNT] {
    let fitness = f64::from(attributes[STRENGTH]) + 2.0 * f64::from(attributes[ENDURANCE]);
    let fitness = (1.0 + (fitness - 200.0) / 600.0).clamp(1.0, 2.1);
    let is_busy = motion.stance.fights() || motion.forward == Some(Forward::Run);
    let [faster_health, faster_stamina] = match motion.forward {
        _ if is_busy => [0.5; 2],
        Some(Forward::Pose(pose)) => resting(pose),
        _ => [1.0; 2],
    };
    let [health, stamina, mana] = PLAYERS;
    [
        health * fitness * faster_health,
        stamina * faster_stamina,
        mana,
    ]
}

/// How much faster health and stamina come back in this pose.
///
/// Those for stamina, and for health while lying, are from captures of January 2017. There
/// were too few of health while crouching and sitting, so these two are ACE's
/// (`GetStanceMod`). Mana came back as fast as for someone who stands.
fn resting(pose: Pose) -> [f64; 2] {
    match pose.command() {
        Command::Crouch => [2.0, 1.25],
        Command::Sitting => [2.5, 1.5],
        Command::Sleeping => [3.0, 2.0],
        _ => [1.0; 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::Stance;

    #[test]
    fn it_happens_every_five_seconds() {
        let mut regeneration = Regeneration::default();
        let beats =
            [100.0, 104.9, 105.0, 105.2, 110.1, 130.0, 131.0].map(|now| regeneration.beats(now));
        assert_eq!(beats, [0, 0, 1, 0, 1, 4, 0]);
        assert_eq!(regeneration.beats(50.0), 0, "the clock was set back");
        assert_eq!(regeneration.beats(55.0), 1);
    }

    #[test]
    fn parts_of_a_point_add_up() {
        let mut regeneration = Regeneration::default();
        let mut stamina = 50;
        let gained = [(); 4].map(|()| {
            stamina = regeneration.gain(1, 1.5, 1, [stamina, 60]);
            stamina
        });
        assert_eq!(gained, [51, 53, 54, 56]);
        assert_eq!(regeneration.gain(1, 3.0, 1, [59, 60]), 60);
        assert_eq!(
            regeneration.gain(1, 3.0, 1, [70, 60]),
            70,
            "nothing is lost"
        );
        assert_eq!(regeneration.gain(0, 0.067, 15, [1, 42]), 2);
        assert_eq!(regeneration.gain(0, 0.067, u32::MAX, [1, 42]), 42);
    }

    #[test]
    fn fit_and_resting_players_heal_faster_and_busy_ones_slower() {
        let still = Motion::default();
        assert_eq!(rates(&[10; 6], &still), PLAYERS);
        // Strength 100 and endurance 100: 100 more than 200
        let health = rates(&[100; 6], &still)[0];
        assert!((health - 0.35).abs() < 1e-9, "{health}");
        let health = rates(&[u32::MAX; 6], &still)[0];
        assert!((health - 0.63).abs() < 1e-9, "{health}");
        let runs = Motion {
            forward: Some(Forward::Run),
            ..still
        };
        let fights = Motion {
            stance: Stance::BareHands,
            ..still
        };
        let rests = |id| Motion {
            forward: Pose::from_motion_id(id).map(Forward::Pose),
            ..still
        };
        for (pose, [health, stamina]) in [
            (0x4100_0012, [2.0, 1.25]), // Crouching
            (0x4100_0013, [2.5, 1.5]),  // Sitting
            (0x4100_0014, [3.0, 2.0]),  // Lying
            (0x4300_013D, [1.0, 1.0]),  // `*sit*`, which is only an emote
        ] {
            let expected = [0.3 * health, 3.0 * stamina, 1.0];
            assert_eq!(rates(&[10; 6], &rests(pose)), expected, "{pose:#x}");
        }
        let lies_and_fights = Motion {
            stance: Stance::BareHands,
            ..rests(0x4100_0014)
        };
        for busy in [runs, fights, lies_and_fights] {
            assert_eq!(rates(&[10; 6], &busy), [0.15, 1.5, 1.0]);
        }
    }
}
