//! How stores keep the tables of looks: the SQL that both database adapters
//! use. They're in the world database.
//!
//! As in `store::world_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use std::collections::BTreeMap;

use crate::store::StoreError;

/// In bytes: <https://developers.cloudflare.com/d1/platform/limits/>
const LONGEST_STATEMENT: usize = 100_000;

fn table(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

pub(crate) fn schema(prefix: Option<&str>) -> String {
    let looks = table(prefix, "looks");
    let clothing = table(prefix, "clothing");
    format!(
        "CREATE TABLE IF NOT EXISTS {looks} (heritage INTEGER NOT NULL, gender INTEGER NOT NULL, looks TEXT NOT NULL, PRIMARY KEY (heritage, gender)); CREATE TABLE IF NOT EXISTS {clothing} (id INTEGER PRIMARY KEY, clothing TEXT NOT NULL);"
    )
}

/// Parameters: the heritage and gender. Selects `looks`, a `LookTable` as JSON.
pub fn get(prefix: Option<&str>) -> String {
    let looks = table(prefix, "looks");
    format!("SELECT looks FROM {looks} WHERE heritage = ?1 AND gender = ?2")
}

/// Parameter: a JSON array of IDs. Selects `id` and `clothing`, a `Clothing` as
/// JSON.
pub fn get_clothing(prefix: Option<&str>) -> String {
    let clothing = table(prefix, "clothing");
    format!("SELECT id, clothing FROM {clothing} WHERE id IN (SELECT value FROM json_each(?1))")
}

/// If the JSON isn't what it should be, for example because another version of
/// the server imported it.
pub fn unreadable(err: impl std::fmt::Display) -> StoreError {
    StoreError::new(format!(
        "the tables of looks can't be read, so import them again: {err}"
    ))
}

/// The rows of all tables, as JSON.
#[derive(Default)]
pub struct Rows {
    /// By heritage and gender.
    pub looks: BTreeMap<(u32, u32), String>,
    /// By ID.
    pub clothing: BTreeMap<u32, String>,
}

/// Statements that replace all tables, to run in this order and in one
/// transaction. They have no parameters, so that they also work in a file. None
/// is longer than what D1 allows, which this checks.
pub fn replace(prefix: Option<&str>, rows: &Rows) -> Result<Vec<String>, StoreError> {
    let looks = table(prefix, "looks");
    let clothing = table(prefix, "clothing");
    let mut statements = vec![
        schema(prefix),
        format!("DELETE FROM {looks};"),
        format!("DELETE FROM {clothing};"),
    ];
    let quoted = |json: &str| json.replace('\'', "''");
    statements.extend(rows.looks.iter().map(|((heritage, gender), json)| {
        format!(
            "INSERT INTO {looks} (heritage, gender, looks) VALUES ({heritage}, {gender}, '{}');",
            quoted(json)
        )
    }));
    statements.extend(rows.clothing.iter().map(|(id, json)| {
        format!(
            "INSERT INTO {clothing} (id, clothing) VALUES ({id}, '{}');",
            quoted(json)
        )
    }));
    for statement in &statements {
        if statement.len() > LONGEST_STATEMENT {
            let start: String = statement.chars().take(80).collect();
            return Err(StoreError::new(format!("this is too long: {start}...")));
        }
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_are_quoted_and_short_enough() {
        let replace = |json: &str| {
            let rows = Rows {
                looks: [((1, 2), json.into())].into(),
                clothing: [(3, json.into())].into(),
            };
            replace(None, &rows)
        };
        let statements = replace("it's").unwrap();
        assert!(statements[3].ends_with("(1, 2, 'it''s');"));
        assert!(statements[4].ends_with("(3, 'it''s');"));
        assert!(replace(&"a".repeat(LONGEST_STATEMENT)).is_err());
    }
}
