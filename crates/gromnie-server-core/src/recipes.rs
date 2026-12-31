//! Recipes: using one item on another makes something else.
//!
//! The table `recipes` in the world database has them, by the classes of both
//! items. The server reads them once, when someone first needs one, so changes need
//! a restart.
//!
//! Most need a skill, and can fail. Then they can also use something up.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::SkillId;
use serde::Deserialize;

use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::definitions::{
    LOWERING_STRENGTH, RAISING_COORDINATION, STRENGTH_TO_COORDINATION,
};
use crate::items::{Definition, Stack};
use crate::npcs::{Column, is_readable, table, table_name};
use crate::skills::{self, SkillInfo};

/// A recipe as it's stored: a row of `recipes`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct RecipeRecord {
    /// The class of the item that's used on the other. Retail refused it the other
    /// way around, unless there was a recipe for that too.
    pub source: u32,
    /// The class of the other.
    pub target: u32,
    /// How many of each are used up, which can be none.
    pub source_used: u16,
    pub target_used: u16,
    /// The class of what it makes, and how many.
    pub result: u32,
    pub amount: u16,
    /// What the player is told.
    pub text: String,
    /// The number of the skill that it needs, and how hard it is. If either is 0, it
    /// always works.
    pub skill: u32,
    pub difficulty: u32,
    /// How many of each are used up if it fails, and what the player is told.
    pub failed_source_used: u16,
    pub failed_target_used: u16,
    pub failed_text: String,
}

/// A recipe that players can use.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recipe {
    pub(crate) made: Outcome,
    /// `None` if it always works.
    pub(crate) risk: Option<Risk>,
}

impl Recipe {
    /// How many of the source and the target it takes to try, whether it works or not.
    pub(crate) fn needs(&self) -> [u16; 2] {
        let failed = self.risk.as_ref().map(|risk| &risk.failed);
        let outcomes = [Some(&self.made), failed].into_iter().flatten();
        outcomes.fold([0, 0], |[source, target], outcome| {
            [
                source.max(outcome.source_used),
                target.max(outcome.target_used),
            ]
        })
    }
}

/// What a craft uses up and makes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    pub(crate) source_used: u16,
    pub(crate) target_used: u16,
    pub(crate) result: Option<Stack>,
    pub(crate) text: String,
}

/// How a recipe can fail.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Risk {
    pub(crate) skill: &'static SkillInfo,
    pub(crate) difficulty: u32,
    pub(crate) failed: Outcome,
}

impl Risk {
    /// How likely it is to work for someone who's this good at the skill, from 0 to 1.
    ///
    /// It's ACE's formula (`GetRecipeChance` in `RecipeManager.cs`).
    pub(crate) fn chance(&self, level: u32) -> f64 {
        skills::chance(level, self.difficulty)
    }
}

/// What the dialog says about a chance. The text is retail's. As in ACE, the number is
/// rounded to the nearest.
pub(crate) fn describe(chance: f64) -> String {
    let percent = (chance * 100.0).round();
    format!("You determine that you have a {percent} percent chance to succeed.")
}

/// By the classes of the source and the target.
pub(crate) type Recipes = HashMap<(u32, u32), Arc<Recipe>>;

impl RecipeRecord {
    /// `None` if it couldn't work, or clients couldn't be told about it.
    pub(crate) fn recipe(self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Recipe> {
        let is_possible = [self.source, self.target]
            .iter()
            .all(|class| definitions.contains_key(class))
            && self.amount > 0
            && [&self.text, &self.failed_text]
                .into_iter()
                .all(|text| text.chars().count() <= MAX_MESSAGE_LENGTH && is_readable(text));
        if !is_possible {
            return None;
        }
        // As in ACE (`HasDifficulty` in `RecipeManager.cs`)
        let risk = match (self.skill, self.difficulty) {
            (0, _) | (_, 0) => None,
            (skill, difficulty) => Some(Risk {
                skill: skills::info(skill)?,
                difficulty,
                failed: Outcome {
                    source_used: self.failed_source_used,
                    target_used: self.failed_target_used,
                    result: None,
                    text: self.failed_text,
                },
            }),
        };
        Some(Recipe {
            made: Outcome {
                source_used: self.source_used,
                target_used: self.target_used,
                result: Some(Stack {
                    definition: definitions.get(&self.result)?.clone(),
                    amount: self.amount,
                    uses: None,
                    own: None,
                }),
                text: self.text,
            },
            risk,
        })
    }
}

/// TODO: These are temporary, until there's data for all recipes.
///
/// They're from the ACE-World database, v0.9.296: the tables `cook_book` and
/// `recipe`, where they have the numbers 65, 39 and 56. In retail captures from
/// January 2017, players used all three, with the same texts, amounts and results.
/// Nobody failed at one there, so what happens then is only from that database.
///
/// The last two are 4051 and 4060 there, and need no skill. Players in the captures combined such
/// gems 16 times, with the same text.
pub fn temporary() -> [RecipeRecord; 5] {
    let dough = RecipeRecord {
        source: 4761, // Flour
        target: 4746, // Water
        source_used: 1,
        target_used: 1,
        result: 4760, // Dough
        amount: 1,
        text: "You make dough.".into(),
        skill: SkillId::Cooking as u32,
        difficulty: 1,
        failed_source_used: 1,
        failed_target_used: 1,
        failed_text: "You fail to make dough, inconceivable.".into(),
    };
    let bread = RecipeRecord {
        source: 4754, // Baking Pan
        target: 4760, // Dough
        source_used: 0,
        target_used: 1,
        result: 259, // Bread
        // It's 0 in that database, and both ACE and GDLE make one then.
        amount: 1,
        text: "You make Bread.".into(),
        skill: SkillId::Cooking as u32,
        difficulty: 5,
        failed_source_used: 0,
        failed_target_used: 1,
        failed_text: "You fail to make Bread.".into(),
    };
    let pie = RecipeRecord {
        source: 4760, // Dough
        target: 258,  // Apple
        source_used: 1,
        target_used: 1,
        result: 4709, // Apple Pie
        amount: 1,
        text: "You make an apple pie.".into(),
        skill: SkillId::Cooking as u32,
        difficulty: 20,
        failed_source_used: 1,
        failed_target_used: 1,
        failed_text: "You fail to make an apple pie.".into(),
    };
    let transfer = |source, target| RecipeRecord {
        source,
        target,
        source_used: 1,
        target_used: 1,
        result: STRENGTH_TO_COORDINATION,
        amount: 1,
        text: "You combine the gems into an Attribute Transfer gem.".into(),
        ..RecipeRecord::default()
    };
    let gems = transfer(RAISING_COORDINATION, LOWERING_STRENGTH);
    let other_way = transfer(LOWERING_STRENGTH, RAISING_COORDINATION);
    [dough, bread, pie, gems, other_way]
}

const CLASS: Column = Column::Number(0, u32::MAX);
const AMOUNT: u32 = u16::MAX as u32;

/// The columns, apart from `temporary`.
const COLUMNS: [(&str, Column); 12] = [
    ("source", CLASS),
    ("target", CLASS),
    ("source_used", Column::Number(0, AMOUNT)),
    ("target_used", Column::Number(0, AMOUNT)),
    ("result", CLASS),
    ("amount", Column::Number(1, AMOUNT)),
    ("text", Column::Name),
    ("skill", Column::Number(0, u32::MAX)),
    ("difficulty", Column::Number(0, u32::MAX)),
    ("failed_source_used", Column::Number(0, AMOUNT)),
    ("failed_target_used", Column::Number(0, AMOUNT)),
    ("failed_text", Column::Text),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let rows = temporary().map(|recipe| {
        let RecipeRecord {
            source,
            target,
            source_used,
            target_used,
            result,
            amount,
            text,
            skill,
            difficulty,
            failed_source_used,
            failed_target_used,
            failed_text,
        } = recipe;
        let [text, failed_text] = [text, failed_text].map(|text| text.replace('\'', "''"));
        format!(
            "{source}, {target}, {source_used}, {target_used}, {result}, {amount}, '{text}', {skill}, {difficulty}, {failed_source_used}, {failed_target_used}, '{failed_text}'"
        )
    });
    table(&table_name(prefix, "recipes"), &COLUMNS, 2, &rows)
}

/// Selects `recipe`: a `RecipeRecord` as JSON.
pub fn list(prefix: Option<&str>) -> String {
    let recipes = table_name(prefix, "recipes");
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.join(", ");
    format!("SELECT json_object({fields}) AS recipe FROM {recipes} ORDER BY source, target")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{by_class, temporary as definitions};

    #[test]
    fn recipes_that_would_not_work_are_left_out() {
        let definitions = by_class(definitions());
        let recipe = |change: fn(&mut RecipeRecord)| {
            let [mut record, ..] = temporary();
            change(&mut record);
            record.recipe(&definitions)
        };
        assert!(
            temporary()
                .map(|it| it.recipe(&definitions))
                .iter()
                .all(Option::is_some)
        );
        assert!(recipe(|it| (it.source_used, it.target_used) = (0, 0)).is_some());
        let changes: [fn(&mut RecipeRecord); 10] = [
            |it| it.source = 1, // Unknown
            |it| it.target = 1,
            |it| it.result = 1,
            |it| it.amount = 0,
            |it| it.text = "日本".into(), // Clients can't show it
            |it| it.text = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |it| it.failed_text = "日本".into(),
            |it| it.failed_text = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |it| it.skill = 1, // Axe, which is retired
            |it| it.skill = 12_345,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            assert_eq!(recipe(change), None, "change {i}");
        }
    }

    #[test]
    fn recipes_without_a_skill_or_a_difficulty_always_work() {
        let definitions = by_class(definitions());
        let [record, ..] = temporary();
        for (skill, difficulty, can_fail) in [(39, 1, true), (39, 0, false), (0, 1, false)] {
            let record = RecipeRecord {
                skill,
                difficulty,
                ..record.clone()
            };
            let recipe = record.recipe(&definitions).unwrap();
            assert_eq!(recipe.risk.is_some(), can_fail, "{skill}, {difficulty}");
        }
    }

    #[test]
    fn better_cooks_have_better_chances() {
        let definitions = by_class(definitions());
        let [dough, bread, pie, ..] = temporary();
        let texts = [dough, bread, pie].map(|record| {
            let risk = record.recipe(&definitions).unwrap().risk.unwrap();
            [0, 20, 200, u32::MAX].map(|level| describe(risk.chance(level)))
        });
        // 1 - 1 / (1 + e^(0.03 * (skill - difficulty)))
        let expected = [[49, 64, 100, 100], [46, 61, 100, 100], [35, 50, 100, 100]];
        let expected = expected.map(|percents| {
            percents.map(|percent| {
                format!("You determine that you have a {percent} percent chance to succeed.")
            })
        });
        assert_eq!(texts, expected);
    }
}
