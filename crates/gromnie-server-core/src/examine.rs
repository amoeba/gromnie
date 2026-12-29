//! Examining other players: what there is to see, and who can see it.
//!
//! This is only the rules. `crate::world` knows who is there, and
//! `crate::connection` tells the client.

use serde::{Deserialize, Serialize};

use crate::enchantments::WeaponAura;
use crate::experience::{ATTRIBUTES_COUNT, CharacterStats, VITALS_COUNT};
use crate::killers::KillerStatus;
use crate::skills::{self, ASSESS_PERSON, DECEPTION};

/// What a player chose about being examined. It's all off for new characters, as
/// in retail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Disclosure {
    /// Uses the Deception skill against other players.
    pub(crate) deceives: bool,
    /// Shows when the character was created.
    pub(crate) shows_birth: bool,
    /// Shows how long it has been played.
    pub(crate) shows_age: bool,
    /// Shows how many titles it has earned.
    pub(crate) shows_titles: bool,
    /// Shows how often it died.
    pub(crate) shows_deaths: bool,
}

/// What matters about a character when it examines someone, or is examined.
/// It changes when the player trains something or picks a title. The vitals change in
/// fights, and what they are in here is right while the character is in the world. In
/// `CharacterStats` is only what they were at the start.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Traits {
    pub(crate) attributes: [u32; ATTRIBUTES_COUNT],
    pub(crate) vitals: [u32; VITALS_COUNT],
    pub(crate) max_vitals: [u32; VITALS_COUNT],
    /// The number of the title that it shows.
    pub(crate) title: u32,
    /// How many titles it has earned.
    pub(crate) titles: u32,
    pub(crate) assess_person: u32,
    pub(crate) deception: u32,
    /// How good the character is at fighting with one hand: Heavy, Light and Finesse
    /// Weapons.
    pub(crate) one_handed: [u32; 3],
    /// The same with weapons for two hands.
    pub(crate) two_handed: u32,
    /// The same for a second weapon in the left hand.
    pub(crate) dual_wield: u32,
    /// How good it is at evading melee attacks.
    pub(crate) melee_defense: u32,
    /// The same for arrows.
    pub(crate) missile_defense: u32,
    /// How good it is with bows.
    pub(crate) missile_weapons: u32,
    /// How good it is at resisting spells.
    pub(crate) magic_defense: u32,
    /// The most that its shield counts for.
    pub(crate) shield_limit: f32,
    /// What spells change about its weapons. Bare hands aren't one.
    pub(crate) aura: WeaponAura,
}

impl Traits {
    /// How good the character is with a weapon that takes this skill, or with bare
    /// hands. Those are as good as the best skill with weapons for one hand (ACE's
    /// `GetCurrentWeaponSkill` in `Player_Combat.cs`).
    pub(crate) fn melee_attack(&self, skill: Option<u32>) -> u32 {
        if skill == Some(skills::TWO_HANDED) {
            return self.two_handed;
        }
        let index = skills::ONE_HANDED.iter().position(|id| Some(*id) == skill);
        let best = self.one_handed.iter().copied().max();
        index.map_or(best.unwrap_or_default(), |index| self.one_handed[index])
    }

    /// The same for the left hand, if there's a weapon in each. Only from ACE too: it's no
    /// better than Dual Wield.
    pub(crate) fn left_attack(&self, skill: Option<u32>) -> u32 {
        self.melee_attack(skill).min(self.dual_wield)
    }

    pub(crate) fn of(stats: &CharacterStats) -> Self {
        // Neither of these skills has attributes that add to it, so it's 0 for
        // someone who hasn't trained it.
        let skill = |id| {
            let level = skills::info(id).and_then(|skill| stats.skill_level(skill));
            level.unwrap_or_default()
        };
        Self {
            attributes: std::array::from_fn(|index| stats.attribute(index)),
            vitals: stats.vitals.each_ref().map(|vital| vital.current),
            max_vitals: std::array::from_fn(|index| stats.max_vital(index)),
            title: stats.titles.shown(),
            titles: u32::try_from(stats.titles.earned().len()).unwrap_or(u32::MAX),
            assess_person: skill(ASSESS_PERSON),
            deception: skill(DECEPTION),
            one_handed: stats.one_handed_skills(),
            two_handed: stats.two_handed_skill(),
            dual_wield: stats.dual_wield(),
            melee_defense: stats.melee_defense(),
            missile_defense: stats.missile_defense(),
            missile_weapons: stats.missile_weapons(),
            magic_defense: stats.magic_defense(),
            shield_limit: stats.shield_limit(),
            aura: stats.enchantments.weapon_aura(),
        }
    }
}

/// How likely someone is to see through a player who deceives, from 0 to 1.
/// This is ACE's formula. GDLE's is steeper, and depends on the distance.
/// Captures can't tell which is right, as they don't have the target's skill.
pub(crate) fn chance(assess_person: u32, deception: u32) -> f64 {
    if deception == 0 {
        return 1.0;
    }
    crate::skills::chance(assess_person, deception)
}

/// What a player sees of another one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sheet {
    /// Whether they saw through the other player. If not, `traits` has things
    /// that they mustn't see.
    pub(crate) success: bool,
    pub(crate) level: u32,
    pub(crate) heritage: u32,
    pub(crate) gender: u32,
    pub(crate) killer_status: KillerStatus,
    pub(crate) traits: Traits,
    pub(crate) fellowship: Option<String>,
    pub(crate) allegiance: Option<Bond>,
    /// How many seconds it has been played, if the player shows that.
    pub(crate) age: Option<u32>,
    /// The date when it was created, if the player shows that.
    pub(crate) birth: Option<String>,
    /// How many titles it has earned, if the player shows that.
    pub(crate) titles: Option<u32>,
    /// How often it died, if the player shows that.
    pub(crate) deaths: Option<u32>,
}

/// A character's place in its allegiance.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bond {
    /// The allegiance's own name. It's empty if it has none.
    pub(crate) name: String,
    pub(crate) rank: u32,
    pub(crate) place: Place,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Place {
    /// It leads this many others.
    Monarch { followers: u32 },
    /// It follows these, who are named with their titles.
    Vassal { monarch: String, patron: String },
}

/// Someone's name, with the title that their rank in the allegiance gives them.
pub(crate) fn titled(name: &str, heritage: u32, gender: u32, rank: u32) -> String {
    match rank_title(heritage, gender, rank) {
        Some(title) => format!("{title} {name}"),
        None => name.to_string(),
    }
}

/// The title for a rank. These are in ACE and in the retail client, and those in
/// retail captures are among them. Olthoi have none.
#[rustfmt::skip]
fn rank_title(heritage: u32, gender: u32, rank: u32) -> Option<&'static str> {
    let titles: [&str; 10] = match (heritage, gender) {
        // Aluvian, male
        (1, 1) => ["Yeoman", "Baronet", "Baron", "Reeve", "Thane", "Ealdor", "Duke", "Aetheling", "King", "High King"],
        // Aluvian, female
        (1, 2) => ["Yeoman", "Baronet", "Baroness", "Reeve", "Thane", "Ealdor", "Duchess", "Aetheling", "Queen", "High Queen"],
        // Gharundim, male
        (2, 1) => ["Sayyid", "Shayk", "Maulan", "Mu'allim", "Naquib", "Qadi", "Mushir", "Amir", "Malik", "Sultan"],
        // Gharundim, female
        (2, 2) => ["Sayyida", "Shayka", "Maulana", "Mu'allima", "Naquiba", "Qadiya", "Mushira", "Amira", "Malika", "Sultana"],
        // Sho, male
        (3, 1) => ["Jinin", "Jo-chueh", "Nan-chueh", "Shi-chueh", "Ta-chueh", "Kun-chueh", "Kou", "Taikou", "Ou", "Koutei"],
        // Sho, female
        (3, 2) => ["Jinin", "Jo-chueh", "Nan-chueh", "Shi-chueh", "Ta-chueh", "Kun-chueh", "Kou", "Taikou", "Jo-ou", "Koutei"],
        // Viamontian, male
        (4, 1) => ["Squire", "Banner", "Baron", "Viscount", "Count", "Marquis", "Duke", "Grand Duke", "King", "High King"],
        // Viamontian, female
        (4, 2) => ["Dame", "Banner", "Baroness", "Viscountess", "Countess", "Marquise", "Duchess", "Grand Duchess", "Queen", "High Queen"],
        // Shadowbound, male
        (5 | 10, 1) => ["Tenebrous", "Shade", "Squire", "Knight", "Void Knight", "Void Lord", "Duke", "Archduke", "Highborn", "King"],
        // Shadowbound, female
        (5 | 10, 2) => ["Tenebrous", "Shade", "Squire", "Knight", "Void Knight", "Void Lady", "Duchess", "Archduchess", "Highborn", "Queen"],
        // Gearknight
        (6, 1 | 2) => ["Tribunus", "Praefectus", "Optio", "Centurion", "Principes", "Legatus", "Consul", "Dux", "Secondus", "Primus"],
        // Tumerok
        (7, 1 | 2) => ["Xutua", "Tuona", "Ona", "Nuona", "Turea", "Rea", "Nurea", "Kauh", "Sutah", "Tah"],
        // Lugian
        (8, 1 | 2) => ["Laigus", "Raigus", "Amploth", "Arintoth", "Obeloth", "Lithos", "Kantos", "Gigas", "Extas", "Tiatus"],
        // Empyrean, male
        (9, 1) => ["Ensign", "Corporal", "Lieutenant", "Commander", "Captain", "Commodore", "Admiral", "Warlord", "Ipharsin", "Aulin"],
        // Empyrean, female
        (9, 2) => ["Ensign", "Corporal", "Lieutenant", "Commander", "Captain", "Commodore", "Admiral", "Warlord", "Ipharsia", "Aulia"],
        // Undead, male
        (11, 1) => ["Neophyte", "Acolyte", "Adept", "Esquire", "Squire", "Knight", "Count", "Viscount", "Highness", "Annointed"],
        // Undead, female
        (11, 2) => ["Neophyte", "Acolyte", "Adept", "Esquire", "Squire", "Knight", "Countess", "Viscountess", "Highness", "Annointed"],
        _ => return None,
    };
    let index = usize::try_from(rank.checked_sub(1)?).ok()?;
    titles.get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_have_titles() {
        for (heritage, gender, rank, expected) in [
            (1, 1, 1, "Yeoman Ari"),
            (1, 2, 10, "High Queen Ari"),
            (3, 2, 9, "Jo-ou Ari"),
            (5, 2, 6, "Void Lady Ari"),
            (10, 1, 6, "Void Lord Ari"),
            (8, 1, 3, "Amploth Ari"),
            (8, 2, 3, "Amploth Ari"),
            // Neither ranks nor heritages that don't exist
            (1, 1, 0, "Ari"),
            (1, 1, 11, "Ari"),
            (1, 3, 1, "Ari"),
            (12, 1, 1, "Ari"),
            (u32::MAX, u32::MAX, u32::MAX, "Ari"),
        ] {
            assert_eq!(titled("Ari", heritage, gender, rank), expected);
        }
    }

    #[test]
    fn it_takes_skill_to_see_through_someone() {
        assert_eq!(chance(0, 0), 1.0, "someone without the skill can't deceive");
        assert_eq!(chance(100, 100), 0.5);
        assert!((chance(150, 100) - 0.8176).abs() < 1e-4);
        assert!((chance(100, 150) - 0.1824).abs() < 1e-4);
        for (assess, deceive) in [(0, u32::MAX), (u32::MAX, 1)] {
            assert!((0.0..=1.0).contains(&chance(assess, deceive)));
        }
    }

    #[test]
    fn untrained_skills_do_not_count() {
        let traits = Traits::of(&CharacterStats::new());
        assert_eq!((traits.assess_person, traits.deception), (0, 0));
    }

    #[test]
    fn trained_skills_count() {
        for (id, expected) in [(ASSESS_PERSON, (5, 0)), (DECEPTION, (0, 5))] {
            let mut stats = CharacterStats::new();
            let skill = skills::info(id).unwrap();
            stats.train_skill(skill, skill.training_cost, 1).unwrap();
            stats.gain_experience(1000);
            let ranks = stats.raise_skill(skill, 526).unwrap();
            assert_eq!(ranks, 5);
            let traits = Traits::of(&stats);
            assert_eq!((traits.assess_person, traits.deception), expected);
        }
    }
}
