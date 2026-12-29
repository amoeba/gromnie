//! Mana Conversion, which makes spells cheaper for those who trained it.
//!
//! Someone who casts a spell gets two chances, and each one that works multiplies the cost
//! by a random number. That's fitted on 15,450 casts of 133 characters in retail captures
//! from January 2017. The difficulties are GDLE's (`GenerateManaCost` in
//! `SpellcastingManager.cpp`), and retail stored the easier one with the skill. ACE and
//! GDLE both give one more random number that both chances share, which doesn't fit.

use crate::skills;

/// Mana for a spell that fizzles, as in ACE and GDLE. In the captures, Mana Conversion
/// lowered that too.
const FIZZLE_COST: u32 = 5;

/// What a spell costs this time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cost {
    pub(crate) mana: u32,
    /// What it costs instead if it turns out later that the spell fizzles.
    pub(crate) mana_if_fizzled: u32,
    /// How hard it was to make it cheaper, if the easier chance worked. That gives
    /// experience.
    pub(crate) practiced: Option<u32>,
}

/// What a spell with this cost and power costs someone with this Mana Conversion. `None`
/// is for those who didn't train it. `roll` gives random numbers from 0 to 1.
pub(crate) fn cost(
    (mana, power): (u32, u32),
    fizzles: bool,
    skill: Option<u32>,
    mut roll: impl FnMut() -> f64,
) -> Cost {
    let mana = if fizzles { FIZZLE_COST } else { mana };
    let mut cost = Cost {
        mana,
        mana_if_fizzled: FIZZLE_COST,
        practiced: None,
    };
    let Some(skill) = skill else {
        return cost;
    };
    let hard = power.saturating_add(50);
    let easy = hard / 2;
    let mut share = 1.0;
    for difficulty in [easy, hard] {
        if roll() < skills::chance(skill, difficulty) {
            share *= roll();
            if difficulty == easy {
                cost.practiced = Some(easy);
            }
        }
    }
    // Nothing gets cheaper than 1, but what was free stays free.
    let lowered = |mana: u32| ((f64::from(mana) * share) as u32).max(1).min(mana);
    cost.mana = lowered(mana);
    cost.mana_if_fizzled = lowered(FIZZLE_COST);
    cost
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::examine::roll;

    /// The cost with these random numbers, and what was practiced.
    fn with(skill: u32, rolls: &[f64]) -> (u32, Option<u32>) {
        let mut rolls = rolls.iter();
        let cost = cost((70, 300), false, Some(skill), || *rolls.next().unwrap());
        assert_eq!(rolls.next(), None);
        (cost.mana, cost.practiced)
    }

    #[test]
    fn each_chance_that_works_lowers_the_cost() {
        // With 350, the hard one works half of the time, and the easy one nearly always.
        assert_eq!(with(350, &[0.9, 0.5, 0.4, 0.5]), (17, Some(175)));
        assert_eq!(with(350, &[0.9, 0.5, 0.6]), (35, Some(175)));
        assert_eq!(with(350, &[0.999, 0.4, 0.5]), (35, None));
        assert_eq!(with(350, &[0.999, 0.6]), (70, None));
        // Rounded down, and never free.
        assert_eq!(with(350, &[0.9, 0.999, 0.6]), (69, Some(175)));
        assert_eq!(with(350, &[0.9, 0.0, 0.6]), (1, Some(175)));
    }

    #[test]
    fn only_the_trained_get_anything_out_of_it() {
        let full = |fizzles| cost((70, 300), fizzles, None, || unreachable!());
        let [cast, fizzled] = [false, true].map(full);
        assert_eq!((cast.mana, cast.practiced), (70, None));
        assert_eq!((fizzled.mana, fizzled.practiced), (5, None));
    }

    #[test]
    fn spells_that_fizzle_get_cheaper_too() {
        let fizzled = cost((70, 300), true, Some(10_000), || 0.7);
        assert_eq!((fizzled.mana, fizzled.practiced), (2, Some(175)));
        // The same if that turns out later.
        let cast = cost((70, 300), false, Some(10_000), || 0.7);
        assert_eq!((cast.mana, cast.mana_if_fizzled), (34, 2));
        let untrained = cost((70, 300), false, None, || unreachable!());
        assert_eq!((untrained.mana, untrained.mana_if_fizzled), (70, 5));
    }

    #[test]
    fn free_spells_stay_free() {
        assert_eq!(cost((0, 1), false, Some(300), || 0.5).mana, 0);
    }

    /// The difficulties that retail stored with the skill after spells of these powers.
    #[test]
    fn retail_stored_the_easier_difficulty() {
        for (power, stored) in [
            (1, 25),
            (50, 50),
            (100, 75),
            (300, 175),
            (325, 187),
            (400, 225),
        ] {
            let cost = cost((70, power), false, Some(10_000), || 0.5);
            assert_eq!(cost.practiced, Some(stored));
        }
    }

    /// What share of the full cost the captured spells cost on average, by how far the skill
    /// was above their power. Most of these had a power of 300.
    #[test]
    fn spells_cost_as_much_as_in_the_captures() {
        for (ahead, share) in [(-30, 0.48), (10, 0.47), (50, 0.39), (90, 0.35), (190, 0.24)] {
            let skill = 300_u32.saturating_add_signed(ahead);
            let casts = 20_000;
            let costs = (0..casts).map(|_| cost((1000, 300), false, Some(skill), roll).mana);
            let average = f64::from(costs.sum::<u32>()) / f64::from(casts) / 1000.0;
            assert!((average - share).abs() < 0.06, "{ahead}: {average}");
        }
    }
}
