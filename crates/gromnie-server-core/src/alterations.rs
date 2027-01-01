//! Changing a character with a gem: some specialize or lower a skill, some move points from one
//! attribute to another, and some take experience for an augmentation.
//!
//! This is only the rules. `connection::alterations` asks the player first. The texts are from
//! retail captures of January 2017.

use asheron_rs::enums::{WeenieError, WeenieErrorWithString};

use crate::augmentations::Augmentation;
use crate::connection::Connection;
use crate::experience::CharacterStats;
use crate::items::definitions::Definition;
use crate::items::grouped;
use crate::skills::{self, Advancement, LowerError, SkillInfo, SpecializeError};

/// What `Definition::alteration` is, from ACE's `SkillAlterationType`
/// (`SkillAlterationDevice.cs`), as asheron-rs has no names for it.
pub(crate) const SPECIALIZE: u32 = 1;
pub(crate) const LOWER: u32 = 2;

/// How many points a gem moves from one attribute to another at most.
const POINTS: u32 = 10;
/// The fewest and the most innate points that an attribute can have. Players in the captures often
/// went as far as that, but none tried to go further. ACE has the same (`AttributeTransferDevice.cs`),
/// and it's what new characters can choose from.
const FEWEST: u32 = 10;
const MOST: u32 = 100;

/// What a gem changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Alteration<'a> {
    Specialize(&'static SkillInfo),
    Lower(&'static SkillInfo),
    /// Move points between these places in `CharacterStats::attributes`.
    Move {
        from: usize,
        to: usize,
    },
    /// Give this for this much of the experience that's left.
    Augment {
        augmentation: Augmentation,
        cost: u32,
        /// What the gem is called.
        name: &'a str,
    },
}

impl Definition {
    /// What using it changes. `None` if it's nothing, or if that makes no sense.
    pub(crate) fn alteration(&self) -> Option<Alteration<'_>> {
        if let Some((number, cost)) = self.augmentation.zip(self.augmentation_cost) {
            return Some(Alteration::Augment {
                augmentation: Augmentation::from_number(number)?,
                cost,
                name: &self.name,
            });
        }
        if let Some((kind, skill)) = self.alteration.zip(self.altered_skill) {
            let skill = skills::info(skill)?;
            return match kind {
                SPECIALIZE => Some(Alteration::Specialize(skill)),
                LOWER => Some(Alteration::Lower(skill)),
                _ => None,
            };
        }
        let from = Connection::attribute_index_of(self.lowers_attribute?)?;
        let to = Connection::attribute_index_of(self.raises_attribute?)?;
        (from != to).then_some(Alteration::Move { from, to })
    }
}

impl Alteration<'_> {
    /// What the player is asked. It always says 10 points, also in ACE where it can be fewer.
    pub(crate) fn question(self, stats: &CharacterStats) -> String {
        let does = match self {
            Self::Specialize(skill) => {
                let (name, cost) = (skill.name, skill.upgrade_cost().unwrap_or_default());
                format!("specialize your {name} skill and cost {cost} credits.")
            }
            Self::Lower(skill) => {
                let steps = match is_specialized(stats, skill) {
                    true => "specialized to trained",
                    false => "trained to untrained",
                };
                let name = skill.name;
                format!(
                    "lower your {name} skill from {steps} and refund the skill credits and experience invested in this skill."
                )
            }
            Self::Move { from, to } => {
                let [from, to] = [from, to].map(Connection::attribute_name);
                format!("transfer {POINTS} points from your {from} to your {to}.")
            }
            Self::Augment { cost, name, .. } => {
                let cost = grouped(cost.into());
                format!(
                    "augment your character with {name} and will cost {cost} available experience."
                )
            }
        };
        format!("This action will {does}")
    }

    /// Change these stats. If that's refused, they stay as they were.
    pub(crate) fn apply(self, stats: &mut CharacterStats, heritage: u32) -> Result<(), Refusal> {
        use WeenieErrorWithString as Error;
        match self {
            Self::Specialize(skill) => {
                let error = match stats.specialize_skill(skill, heritage) {
                    Ok(()) => return Ok(()),
                    Err(SpecializeError::Impossible) => return Err(Refusal::Impossible),
                    Err(SpecializeError::NotTrained) => Error::YourSkillMustBeTrained,
                    Err(SpecializeError::NotEnoughCredits) => {
                        Error::NotEnoughSkillCreditsToSpecialize
                    }
                    Err(SpecializeError::TooManySpecialized) => {
                        Error::TooManyCreditsInSpecializedSkills
                    }
                };
                Err(Refusal::About(error, skill.name.into()))
            }
            Self::Lower(skill) => match stats.lower_skill(skill) {
                Ok(_) => Ok(()),
                Err(LowerError::Free) => Err(Refusal::Impossible),
                Err(LowerError::AlreadyUntrained) => {
                    let error = Error::YourSkillIsAlreadyUntrained;
                    Err(Refusal::About(error, skill.name.into()))
                }
            },
            Self::Move { from, to } => move_points(stats, from, to),
            Self::Augment {
                augmentation, cost, ..
            } => augment(stats, augmentation, cost),
        }
    }
}

pub(crate) fn is_specialized(stats: &CharacterStats, skill: &SkillInfo) -> bool {
    let stat = stats.skills.get(skill.id);
    stat.is_some_and(|it| it.advancement == Advancement::Specialized)
}

/// The ranks stay, and what they cost. If there isn't room for 10 points, fewer move, as in ACE
/// (`ActOnUse` in `AttributeTransferDevice.cs`) and GDLE.
fn move_points(stats: &mut CharacterStats, from: usize, to: usize) -> Result<(), Refusal> {
    let [lowered, raised] = [from, to].map(|index| stats.attributes[index].innate);
    let spare = lowered.saturating_sub(FEWEST);
    let room = MOST.saturating_sub(raised);
    // The client only shows these texts, which are ACE's. There, the second one names the wrong
    // attribute.
    if spare == 0 {
        let name = Connection::attribute_name(from);
        let text = format!(
            "Your innate level of {name} is already as low as it can be. You may not reduce it any further."
        );
        let error = WeenieErrorWithString::AttributeTransferFromTooLow;
        return Err(Refusal::About(error, text));
    }
    if room == 0 {
        let name = Connection::attribute_name(to);
        let text = format!(
            "Your innate level of {name} is already as high as it can be. You may not increase it any further."
        );
        let error = WeenieErrorWithString::AttributeTransferToTooHigh;
        return Err(Refusal::About(error, text));
    }
    let points = POINTS.min(spare).min(room);
    stats.attributes[from].innate -= points;
    stats.attributes[to].innate += points;
    Ok(())
}

/// Nobody in the captures was refused, so both reasons and their order are from ACE
/// (`VerifyRequirements` in `AugmentationDevice.cs`).
fn augment(
    stats: &mut CharacterStats,
    augmentation: Augmentation,
    cost: u32,
) -> Result<(), Refusal> {
    let left = stats.available_experience.checked_sub(cost.into());
    let left = left.ok_or(Refusal::Because(
        WeenieError::AugmentationNotEnoughExperience,
    ))?;
    if !stats.augmentations.add(augmentation) {
        return Err(Refusal::Because(WeenieError::AugmentationUsedTooManyTimes));
    }
    stats.available_experience = left;
    Ok(())
}

/// Why nothing changes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Refusal {
    /// The client has a text for this, and what it's about.
    About(WeenieErrorWithString, String),
    /// The same, but about nothing else.
    Because(WeenieError),
    /// Nobody could do that with this skill.
    Impossible,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::temporary;

    fn gem(change: impl Fn(&mut Definition)) -> Option<Alteration<'static>> {
        let mut definition = temporary().remove(0);
        change(&mut definition);
        // Tests are over soon.
        Box::leak(Box::new(definition)).alteration()
    }

    fn summoning() -> &'static SkillInfo {
        skills::info(54).unwrap()
    }

    #[test]
    fn a_gem_says_what_it_changes() {
        let altering =
            |kind, skill| gem(|it| (it.alteration, it.altered_skill) = (Some(kind), Some(skill)));
        assert_eq!(gem(|_| {}), None);
        let expected = Alteration::Specialize(summoning());
        assert_eq!(altering(1, 54), Some(expected));
        assert_eq!(altering(2, 54), Some(Alteration::Lower(summoning())));
        // Operators can have changed them.
        assert_eq!(
            [(0, 54), (3, 54), (1, 1)].map(|(a, b)| altering(a, b)),
            [None; 3]
        );
        let moving = |from, to| {
            gem(|it| (it.lowers_attribute, it.raises_attribute) = (Some(from), Some(to)))
        };
        assert_eq!(moving(1, 4), Some(Alteration::Move { from: 0, to: 3 }));
        assert_eq!(moving(6, 2), Some(Alteration::Move { from: 5, to: 1 }));
        assert_eq!(
            [(0, 4), (1, 7), (4, 4)].map(|(a, b)| moving(a, b)),
            [None; 3]
        );
        assert_eq!(gem(|it| it.lowers_attribute = Some(1)), None);
        let augmenting = |number, cost| {
            gem(|it| {
                it.name = "Mine".into();
                (it.augmentation, it.augmentation_cost) = (number, cost);
            })
        };
        let expected = |augmentation| {
            Some(Alteration::Augment {
                augmentation,
                cost: 7,
                name: "Mine",
            })
        };
        let carrying = expected(Augmentation::Carrying);
        assert_eq!(augmenting(Some(13), Some(7)), carrying);
        let lasting = expected(Augmentation::LastingSpells);
        assert_eq!(augmenting(Some(15), Some(7)), lasting);
        // ACE has others too. Without a cost, it refuses.
        let others = [(Some(14), Some(7)), (Some(13), None), (None, Some(7))];
        assert_eq!(others.map(|(a, b)| augmenting(a, b)), [None; 3]);
    }

    #[test]
    fn questions_are_as_in_retail() {
        let mut stats = CharacterStats::new();
        let raise = Alteration::Specialize(summoning());
        let lower = Alteration::Lower(summoning());
        let price = summoning().training_cost;
        stats.train_skill(summoning(), price, 1).unwrap();
        let rest = "and refund the skill credits and experience invested in this skill.";
        assert_eq!(
            lower.question(&stats),
            format!("This action will lower your Summoning skill from trained to untrained {rest}")
        );
        assert_eq!(
            raise.question(&stats),
            "This action will specialize your Summoning skill and cost 4 credits."
        );
        stats.specialize_skill(summoning(), 1).unwrap();
        assert_eq!(
            lower.question(&stats),
            format!(
                "This action will lower your Summoning skill from specialized to trained {rest}"
            )
        );
        assert_eq!(
            Alteration::Move { from: 0, to: 3 }.question(&stats),
            "This action will transfer 10 points from your Strength to your Coordination."
        );
        let augment = Alteration::Augment {
            augmentation: Augmentation::Carrying,
            cost: 1_000_000_000,
            name: "Might of the Seventh Mule",
        };
        assert_eq!(
            augment.question(&stats),
            "This action will augment your character with Might of the Seventh Mule and will cost 1,000,000,000 available experience."
        );
    }

    /// Only the first line is in the captures. The others are ACE's.
    #[test]
    fn points_move_as_far_as_they_can() {
        for (before, expected) in [
            ([100, 40], Ok([90, 50])),
            ([20, 90], Ok([10, 100])),
            ([13, 90], Ok([10, 93])),
            ([50, 96], Ok([46, 100])),
            ([12, 99], Ok([11, 100])),
            (
                [10, 50],
                Err(
                    "Your innate level of Strength is already as low as it can be. You may not reduce it any further.",
                ),
            ),
            // Both: the first counts.
            (
                [10, 100],
                Err(
                    "Your innate level of Strength is already as low as it can be. You may not reduce it any further.",
                ),
            ),
            (
                [50, 100],
                Err(
                    "Your innate level of Coordination is already as high as it can be. You may not increase it any further.",
                ),
            ),
            // Characters from before attributes were limited
            (
                [0, 50],
                Err(
                    "Your innate level of Strength is already as low as it can be. You may not reduce it any further.",
                ),
            ),
            (
                [50, 400],
                Err(
                    "Your innate level of Coordination is already as high as it can be. You may not increase it any further.",
                ),
            ),
        ] {
            let mut stats = CharacterStats::new();
            for (index, innate) in [0, 3].into_iter().zip(before) {
                let attribute = &mut stats.attributes[index];
                (attribute.innate, attribute.ranks) = (innate, 7);
                attribute.experience_spent = 1000;
            }
            let mut after = stats.clone();
            let result = Alteration::Move { from: 0, to: 3 }.apply(&mut after, 1);
            match expected {
                Ok(innate) => {
                    assert_eq!(result, Ok(()));
                    (stats.attributes[0].innate, stats.attributes[3].innate) = innate.into();
                }
                Err(text) => {
                    let error = match before[0] {
                        ..=10 => WeenieErrorWithString::AttributeTransferFromTooLow,
                        _ => WeenieErrorWithString::AttributeTransferToTooHigh,
                    };
                    assert_eq!(result, Err(Refusal::About(error, text.into())));
                }
            }
            assert_eq!(after, stats, "nothing else changes");
        }
    }

    #[test]
    fn refusals_name_the_skill() {
        use WeenieErrorWithString as Error;
        let mut stats = CharacterStats::new();
        let about = |error| Err(Refusal::About(error, "Summoning".into()));
        let (raise, lower) = (
            Alteration::Specialize(summoning()),
            Alteration::Lower(summoning()),
        );
        assert_eq!(
            raise.apply(&mut stats, 1),
            about(Error::YourSkillMustBeTrained)
        );
        assert_eq!(
            lower.apply(&mut stats, 1),
            about(Error::YourSkillIsAlreadyUntrained)
        );
        let run = skills::info(skills::RUN).unwrap();
        assert_eq!(
            Alteration::Lower(run).apply(&mut stats, 1),
            Err(Refusal::Impossible)
        );
        let tinkering = skills::info(18).unwrap();
        let result = Alteration::Specialize(tinkering).apply(&mut stats, 1);
        assert_eq!(result, Err(Refusal::Impossible));
    }

    /// In ACE, the experience comes first.
    #[test]
    fn an_augmentation_is_refused_without_experience_or_room() {
        let which = Augmentation::LastingSpells;
        let buy = |stats: &mut CharacterStats| {
            let augment = Alteration::Augment {
                augmentation: which,
                cost: 10,
                name: "",
            };
            augment.apply(stats, 1)
        };
        let mut stats = CharacterStats::new();
        (stats.total_experience, stats.available_experience) = (50, 19);
        assert_eq!(buy(&mut stats), Ok(()));
        assert_eq!(stats.augmentations.count(which), 1);
        assert_eq!(
            (stats.total_experience, stats.available_experience),
            (50, 9)
        );
        let before = stats.clone();
        let too_little = Refusal::Because(WeenieError::AugmentationNotEnoughExperience);
        assert_eq!(buy(&mut stats), Err(too_little));
        assert_eq!(stats, before);
        stats.available_experience = 10;
        let before = stats.clone();
        let too_many = Refusal::Because(WeenieError::AugmentationUsedTooManyTimes);
        assert_eq!(buy(&mut stats), Err(too_many));
        assert_eq!(stats, before);
    }

    #[test]
    fn values_have_the_numbers_of_the_captures() {
        use WeenieErrorWithString as Error;
        assert_eq!(Error::YourSkillMustBeTrained as u32, 0x4D1);
        assert_eq!(Error::NotEnoughSkillCreditsToSpecialize as u32, 0x4D2);
        assert_eq!(Error::YouHaveSucceededSpecializingSkill as u32, 0x4D6);
        assert_eq!(Error::YouHaveSucceededUnspecializingSkill as u32, 0x4D7);
        assert_eq!(Error::YouHaveSucceededUntrainingSkill as u32, 0x4D8);
        assert_eq!(Error::YouSuccededAcquiringAugmentation as u32, 0x55B);
    }

    /// No capture has these.
    #[test]
    fn other_values_have_the_numbers_of_ace() {
        use WeenieErrorWithString as Error;
        assert_eq!(Error::YourSkillIsAlreadyUntrained as u32, 0x4D4);
        assert_eq!(Error::CannotLowerSkillWhileWieldingItem as u32, 0x4D5);
        assert_eq!(Error::TooManyCreditsInSpecializedSkills as u32, 0x4DA);
        assert_eq!(Error::AttributeTransferFromTooLow as u32, 0x4DE);
        assert_eq!(Error::AttributeTransferToTooHigh as u32, 0x4DF);
        assert_eq!(WeenieError::AugmentationUsedTooManyTimes as u32, 0x557);
        assert_eq!(WeenieError::AugmentationNotEnoughExperience as u32, 0x559);
    }
}
