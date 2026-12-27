//! Recipes: using one item on another makes something else.
//!
//! The table `recipes` in the world database has them, by the classes of both
//! items. The server reads them once, when someone first needs one, so changes need
//! a restart.
//!
//! In retail, most recipes needed a skill and could fail, and some asked first.
//! These always work.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;

use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::{Definition, Stack};
use crate::npcs::{Column, is_readable, table, table_name};

/// A recipe as it's stored: a row of `recipes`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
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
}

/// A recipe that players can use.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub(crate) source_used: u16,
    pub(crate) target_used: u16,
    pub(crate) result: Stack,
    pub(crate) text: String,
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
            && self.text.chars().count() <= MAX_MESSAGE_LENGTH
            && is_readable(&self.text);
        is_possible.then_some(Recipe {
            source_used: self.source_used,
            target_used: self.target_used,
            result: Stack {
                definition: definitions.get(&self.result)?.clone(),
                amount: self.amount,
            },
            text: self.text,
        })
    }
}

/// TODO: These are temporary, until there's data for all recipes.
///
/// They're from the ACE-World database, v0.9.296: the tables `cook_book` and
/// `recipe`, where they have the numbers 65, 39 and 56. In retail captures from
/// January 2017, players used all three, with the same texts, amounts and results.
/// They need the Cooking skill there, with difficulties of 1, 5 and 20.
pub fn temporary() -> [RecipeRecord; 3] {
    let dough = RecipeRecord {
        source: 4761, // Flour
        target: 4746, // Water
        source_used: 1,
        target_used: 1,
        result: 4760, // Dough
        amount: 1,
        text: "You make dough.".into(),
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
    };
    let pie = RecipeRecord {
        source: 4760, // Dough
        target: 258,  // Apple
        source_used: 1,
        target_used: 1,
        result: 4709, // Apple Pie
        amount: 1,
        text: "You make an apple pie.".into(),
    };
    [dough, bread, pie]
}

const CLASS: Column = Column::Number(0, u32::MAX);
const AMOUNT: u32 = u16::MAX as u32;

/// The columns, apart from `temporary`.
const COLUMNS: [(&str, Column); 7] = [
    ("source", CLASS),
    ("target", CLASS),
    ("source_used", Column::Number(0, AMOUNT)),
    ("target_used", Column::Number(0, AMOUNT)),
    ("result", CLASS),
    ("amount", Column::Number(1, AMOUNT)),
    ("text", Column::Name),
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
        } = recipe;
        let text = text.replace('\'', "''");
        format!("{source}, {target}, {source_used}, {target_used}, {result}, {amount}, '{text}'")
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
        let definitions = by_class(definitions().into());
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
        let changes: [fn(&mut RecipeRecord); 6] = [
            |it| it.source = 1, // Unknown
            |it| it.target = 1,
            |it| it.result = 1,
            |it| it.amount = 0,
            |it| it.text = "日本".into(), // Clients can't show it
            |it| it.text = "a".repeat(MAX_MESSAGE_LENGTH + 1),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            assert_eq!(recipe(change), None, "change {i}");
        }
    }
}
