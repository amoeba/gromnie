//! What players read when something dies.

use asheron_rs::enums::DamageType;

use crate::combat::{NETHER, pick};

/// What the killer reads, what the victim reads, and what everyone else near does. `{0}`
/// is the victim, and `{1}` the killer.
type Texts = [&'static str; 3];

/// For a critical hit, whatever the damage was.
const CRITICAL: &[Texts] = &[
    [
        "You obliterate {0}!",
        "{1} obliterates you!",
        "{1} obliterates {0}!",
    ],
    [
        "You smite {0} mightily!",
        "{1} smites you mightily!",
        "{1} smites {0} mightily!",
    ],
    [
        "You knock {0} into next Morningthaw!",
        "{1} knocks you into next Morningthaw!",
        "{1} knocks {0} into next Morningthaw!",
    ],
    [
        "{0} is utterly destroyed by your attack!",
        "You are utterly destroyed by {1}'s attack!",
        "{0} is utterly destroyed by {1}'s attack!",
    ],
    [
        "{0} catches your attack, with dire consequences!",
        "You catch {1}'s attack, with dire consequences!",
        "{0} catches {1}'s attack, with dire consequences!",
    ],
    [
        "You slay {0} viciously enough to impart death several times over!",
        "{1} slays you viciously enough to impart death several times over!",
        "{1} slays {0} viciously enough to impart death several times over!",
    ],
    [
        "The deadly force of your attack is so strong that {0}'s ancestors feel it!",
        "The deadly force of {1}'s attack is so strong that your ancestors feel it!",
        "The deadly force of {1}'s attack is so strong that {0}'s ancestors feel it!",
    ],
];
const SLASHING: &[Texts] = &[
    [
        "You split {0} apart!",
        "{1} splits you apart!",
        "{1} splits {0} apart!",
    ],
    [
        "You cleave {0} in twain!",
        "{1} cleaves you in twain!",
        "{1} cleaves {0} in twain!",
    ],
    [
        "{0} is torn to ribbons by your assault!",
        "You are torn to ribbons by {1}'s assault!",
        "{0} is torn to ribbons by {1}'s assault!",
    ],
    [
        "Your killing blow nearly turns {0} inside-out!",
        "{1}'s killing blow nearly turns you inside-out!",
        "{1}'s killing blow nearly turns {0} inside-out!",
    ],
];
const PIERCING: &[Texts] = &[
    [
        "You run {0} through!",
        "{1} runs you through!",
        "{1} runs {0} through!",
    ],
    [
        "{0} is fatally punctured!",
        "You are fatally punctured by {1}!",
        "{0} is fatally punctured by {1}!",
    ],
    [
        "{0}'s perforated corpse falls before you!",
        "Your perforated corpse falls before {1}!",
        "{0}'s perforated corpse falls before {1}!",
    ],
    [
        "{0}'s death is preceded by a sharp, stabbing pain!",
        "Your death is preceded by a sharp, stabbing pain, courtesy of {1}!",
        "{0}'s death is preceded by a sharp, stabbing pain, courtesy of {1}!",
    ],
];
const BLUDGEONING: &[Texts] = &[
    [
        "You beat {0} to a lifeless pulp!",
        "{1} beats you to a lifeless pulp!",
        "{1} beats {0} to a lifeless pulp!",
    ],
    [
        "{0} is shattered by your assault!",
        "Your body is shattered by {1}'s attack!",
        "{0}'s body is shattered by {1}'s attack!",
    ],
    [
        "You flatten {0}'s body with the force of your assault!",
        "The force of {1}'s assault flattens you!",
        "The force of {1}'s assault flattens {0}!",
    ],
    [
        "The thunder of crushing {0} is followed by the deafening silence of death!",
        "The thunder of {1} crushing {0} is followed by the deafening silence of your death!",
        "The thunder of {1} crushing {0} is followed by the deafening silence of death!",
    ],
];
const FIRE: &[Texts] = &[
    [
        "You bring {0} to a fiery end!",
        "{1} brings you to a fiery end!",
        "{1} brings {0} to a fiery end!",
    ],
    [
        "{0} is reduced to cinders!",
        "You are reduced to cinders by {1}!",
        "{1} reduced {0} to cinders!",
    ],
    [
        "{0} is incinerated by your assault!",
        "You are incinerated by {1}'s assault!",
        "{0} is incinerated by {1}'s assault!",
    ],
    [
        "{0}'s seared corpse smolders before you!",
        "Your seared corpse smolders before {1}!",
        "{0}'s seared corpse smolders before {1}!",
    ],
];
const COLD: &[Texts] = &[
    [
        "Your attack stops {0} cold!",
        "{1}'s attack stops you cold!",
        "{1}'s attack stops {0} cold!",
    ],
    [
        "Your assault sends {0} to an icy death!",
        "{1}'s assault sends you to an icy death!",
        "{1}'s assault sends {0} to an icy death!",
    ],
    [
        "{0} suffers a frozen fate!",
        "You suffer a frozen fate at the hands of {1}!",
        "{0} suffers a frozen fate at the hands of {1}!",
    ],
];
const ACID: &[Texts] = &[
    [
        "{0} is liquified by your attack!",
        "You are liquified by {1}'s attack!",
        "{0} is liquified by {1}'s attack!",
    ],
    [
        "{0}'s last strength dissolves before you!",
        "Your last strength dissolves before {1}!",
        "{0}'s last strength dissolves before {1}!",
    ],
    [
        "You reduce {0} to a sizzling, oozing mass!",
        "{1} reduces you to a sizzling, oozing mass!",
        "{1} reduces {0} to a sizzling, oozing mass!",
    ],
];
const ELECTRIC: &[Texts] = &[
    [
        "Blistered by lightning, {0} falls!",
        "Blistered by {1}'s lightning, you die!",
        "Blistered by {1}'s lightning, {0} dies!",
    ],
    [
        "Electricity tears {0} apart!",
        "Electricity from {1}'s attack tears you apart!",
        "Electricity from {1}'s attack tears {0} apart!",
    ],
    [
        "Your lightning coruscates over {0}'s mortal remains!",
        "{1}'s lightning coruscates over your mortal remains!",
        "{1}'s lightning coruscates over {0}'s mortal remains!",
    ],
];
/// For `NETHER`. What killers read is in the captures, and the others are ACE's.
const VOID: &[Texts] = &[
    [
        "{0} is dessicated by your attack!",
        "You are dessicated by {1}'s attack!",
        "{0} is dessicated by {1}'s attack!",
    ],
    [
        "{0}'s last strength withers before you!",
        "Your last strength withers before {1}!",
        "{0}'s last strength withers before {1}!",
    ],
    [
        "You reduce {0} to a drained, twisted corpse!",
        "{1} reduces you to a drained, twisted corpse!",
        "{1} reduces {0} to a drained, twisted corpse!",
    ],
];
/// For everything else.
const OTHER: Texts = [
    "You killed {0}!",
    "You were killed by {1}!",
    "{0} was killed by {1}!",
];

/// How something died, from each point of view.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Death {
    pub(crate) for_killer: String,
    pub(crate) for_victim: String,
    pub(crate) for_others: String,
}

/// One of the texts of retail for this kind of damage, as they are in ACE
/// (`Entity/Strings.cs`). Those of slashing, piercing, fire, cold and critical hits
/// are in captures from January 2017 too.
pub(crate) fn describe_death(
    victim: &str,
    killer: &str,
    kind: DamageType,
    is_critical: bool,
    roll: f64,
) -> Death {
    let texts = match kind {
        _ if is_critical => CRITICAL,
        DamageType::SLASHING => SLASHING,
        DamageType::PIERCING => PIERCING,
        DamageType::BLUDGEONING => BLUDGEONING,
        DamageType::FIRE => FIRE,
        DamageType::COLD => COLD,
        DamageType::ACID => ACID,
        DamageType::ELECTRIC => ELECTRIC,
        NETHER => VOID,
        _ => &[OTHER],
    };
    let texts = pick(texts, roll).unwrap_or(&OTHER);
    let [for_killer, for_victim, for_others] =
        texts.map(|text| text.replace("{0}", victim).replace("{1}", killer));
    Death {
        for_killer,
        for_victim,
        for_others,
    }
}

/// What a player reads who killed a monster.
pub(crate) fn describe_kill(name: &str, kind: DamageType, is_critical: bool, roll: f64) -> String {
    describe_death(name, "", kind, is_critical, roll).for_killer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kill_is_described_by_what_did_it() {
        let text = |kind, is_critical, roll| describe_kill("Tan Rat", kind, is_critical, roll);
        assert_eq!(
            text(DamageType::SLASHING, false, 0.3),
            "You cleave Tan Rat in twain!"
        );
        assert_eq!(
            text(DamageType::BLUDGEONING, false, 0.0),
            "You beat Tan Rat to a lifeless pulp!"
        );
        assert_eq!(
            text(DamageType::SLASHING, true, 0.2),
            "You smite Tan Rat mightily!"
        );
        assert_eq!(
            text(NETHER, false, 0.99),
            "You reduce Tan Rat to a drained, twisted corpse!"
        );
        let unknown = DamageType::from_bits_retain(0x80);
        assert_eq!(text(unknown, false, 0.9), "You killed Tan Rat!");
    }

    #[test]
    fn everyone_reads_about_the_same_death() {
        let death = |kind| describe_death("Ari", "Tan Rat", kind, false, 0.99);
        let slashed = death(DamageType::SLASHING);
        assert_eq!(
            slashed.for_victim,
            "Tan Rat's killing blow nearly turns you inside-out!"
        );
        assert_eq!(
            slashed.for_others,
            "Tan Rat's killing blow nearly turns Ari inside-out!"
        );
        let other = death(DamageType::from_bits_retain(0x80));
        assert_eq!(other.for_victim, "You were killed by Tan Rat!");
        assert_eq!(other.for_others, "Ari was killed by Tan Rat!");
    }
}
