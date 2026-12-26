//! How stores keep the tables of looks: the SQL that both database adapters
//! use. They're in the world database.
//!
//! As in `store::world_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use std::collections::BTreeMap;

use crate::store::StoreError;

/// In bytes: <https://developers.cloudflare.com/d1/platform/limits/>
const LONGEST_STATEMENT: usize = 100_000;

fn table(prefix: Option<&str>) -> String {
    prefix.map_or("looks".into(), |prefix| format!("{prefix}.looks"))
}

pub(crate) fn schema(prefix: Option<&str>) -> String {
    let looks = table(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {looks} (heritage INTEGER NOT NULL, gender INTEGER NOT NULL, looks TEXT NOT NULL, PRIMARY KEY (heritage, gender));"
    )
}

/// Parameters: the heritage and gender. Selects `looks`, a `LookTable` as JSON.
pub fn get(prefix: Option<&str>) -> String {
    let looks = table(prefix);
    format!("SELECT looks FROM {looks} WHERE heritage = ?1 AND gender = ?2")
}

/// If the JSON isn't a `LookTable`, for example because another version of the
/// server imported it.
pub fn unreadable(err: impl std::fmt::Display) -> StoreError {
    StoreError::new(format!(
        "the table of looks can't be read, so import it again: {err}"
    ))
}

/// Statements that replace all tables, to run in this order and in one
/// transaction. `tables` has them as JSON, by heritage and gender. The
/// statements have no parameters, so that they also work in a file. None is
/// longer than what D1 allows, which this checks.
pub fn replace(
    prefix: Option<&str>,
    tables: &BTreeMap<(u32, u32), String>,
) -> Result<Vec<String>, StoreError> {
    let looks = table(prefix);
    let mut statements = vec![schema(prefix), format!("DELETE FROM {looks};")];
    for ((heritage, gender), json) in tables {
        let json = json.replace('\'', "''");
        let statement = format!(
            "INSERT INTO {looks} (heritage, gender, looks) VALUES ({heritage}, {gender}, '{json}');"
        );
        if statement.len() > LONGEST_STATEMENT {
            return Err(StoreError::new(format!(
                "the looks for heritage {heritage} and gender {gender} are too long"
            )));
        }
        statements.push(statement);
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_are_quoted_and_short_enough() {
        let replace = |json: String| replace(None, &[((1, 2), json)].into());
        let statements = replace("it's".into()).unwrap();
        assert!(statements[2].ends_with("(1, 2, 'it''s');"));
        assert!(replace("a".repeat(LONGEST_STATEMENT)).is_err());
    }
}
