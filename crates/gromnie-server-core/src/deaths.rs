//! What players read when they kill a monster.

use asheron_rs::enums::DamageType;

use crate::combat::pick;

/// For a critical hit, whatever the damage was.
const CRITICAL: &[&str] = &[
    "You obliterate {}!",
    "You smite {} mightily!",
    "You knock {} into next Morningthaw!",
    "{} is utterly destroyed by your attack!",
    "{} catches your attack, with dire consequences!",
    "You slay {} viciously enough to impart death several times over!",
    "The deadly force of your attack is so strong that {}'s ancestors feel it!",
];
const SLASHING: &[&str] = &[
    "You split {} apart!",
    "You cleave {} in twain!",
    "{} is torn to ribbons by your assault!",
    "Your killing blow nearly turns {} inside-out!",
];
const PIERCING: &[&str] = &[
    "You run {} through!",
    "{} is fatally punctured!",
    "{}'s perforated corpse falls before you!",
    "{}'s death is preceded by a sharp, stabbing pain!",
];
const BLUDGEONING: &[&str] = &[
    "You beat {} to a lifeless pulp!",
    "{} is shattered by your assault!",
    "You flatten {}'s body with the force of your assault!",
    "The thunder of crushing {} is followed by the deafening silence of death!",
];
const FIRE: &[&str] = &[
    "You bring {} to a fiery end!",
    "{} is reduced to cinders!",
    "{} is incinerated by your assault!",
    "{}'s seared corpse smolders before you!",
];
const COLD: &[&str] = &[
    "Your attack stops {} cold!",
    "Your assault sends {} to an icy death!",
    "{} suffers a frozen fate!",
];
const ACID: &[&str] = &[
    "{} is liquified by your attack!",
    "{}'s last strength dissolves before you!",
    "You reduce {} to a sizzling, oozing mass!",
];
const ELECTRIC: &[&str] = &[
    "Blistered by lightning, {} falls!",
    "Electricity tears {} apart!",
    "Your lightning coruscates over {}'s mortal remains!",
];
/// For everything else.
const OTHER: &[&str] = &["You killed {}!"];

/// One of the texts of retail for this kind of damage, as they are in ACE
/// (`Entity/Strings.cs`). Those of slashing, piercing, fire, cold and critical hits
/// are in captures from January 2017 too.
pub(crate) fn describe_kill(name: &str, kind: DamageType, is_critical: bool, roll: f64) -> String {
    let texts = match kind {
        _ if is_critical => CRITICAL,
        DamageType::SLASHING => SLASHING,
        DamageType::PIERCING => PIERCING,
        DamageType::BLUDGEONING => BLUDGEONING,
        DamageType::FIRE => FIRE,
        DamageType::COLD => COLD,
        DamageType::ACID => ACID,
        DamageType::ELECTRIC => ELECTRIC,
        _ => OTHER,
    };
    pick(texts, roll).unwrap_or(&OTHER[0]).replace("{}", name)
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
        let unknown = DamageType::from_bits_retain(0x80);
        assert_eq!(text(unknown, false, 0.9), "You killed Tan Rat!");
    }
}
