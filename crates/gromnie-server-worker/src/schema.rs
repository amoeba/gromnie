//! Creating the tables in D1.

/// The statements of a schema, one by one, as D1 only takes statements up to a certain
/// length. The schemas have no comments, and no names in quotes.
pub(crate) fn statements(schema: &str) -> Vec<&str> {
    let mut statements = Vec::new();
    let mut start = 0;
    let mut is_text = false;
    for (at, character) in schema.char_indices() {
        // Two in a row are a quote in a text, which goes on after them.
        if character == '\'' {
            is_text = !is_text;
        }
        if character != ';' || is_text {
            continue;
        }
        let statement = schema[start..=at].trim();
        // A trigger has statements in it.
        if statement.starts_with("CREATE TRIGGER") && !statement.ends_with(" END;") {
            continue;
        }
        statements.push(statement);
        start = at + 1;
    }
    let rest = schema[start..].trim();
    statements.extend(Some(rest).filter(|rest| !rest.is_empty()));
    statements
}

#[cfg(test)]
mod tests {
    use gromnie_server_core::store::{auth_schema, shard_schema, world_schema};
    use rusqlite::Connection;

    use super::*;

    /// The most bytes that D1 takes as one statement:
    /// <https://developers.cloudflare.com/d1/platform/limits/>
    const LONGEST: usize = 100_000;

    /// Everything that's in a database: its tables, triggers and indexes, and their rows.
    fn contents(database: &Connection) -> Vec<String> {
        let list = |sql: &str| -> Vec<String> {
            let mut query = database.prepare(sql).unwrap();
            let columns = query.column_count();
            let rows = query.query_map([], |row| {
                let values = (0..columns).map(|at| Ok(format!("{:?}", row.get_ref(at)?)));
                Ok(values.collect::<rusqlite::Result<Vec<_>>>()?.join("|"))
            });
            rows.unwrap().map(Result::unwrap).collect()
        };
        let mut all = list("SELECT type, name, sql FROM sqlite_master ORDER BY type, name");
        let mut tables = database
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let tables = tables.query_map([], |row| row.get::<_, String>(0)).unwrap();
        for table in tables {
            all.extend(list(&format!("SELECT * FROM {}", table.unwrap())));
        }
        all
    }

    #[test]
    fn no_statement_is_too_long_for_d1() {
        for schema in [auth_schema(None), shard_schema(None), world_schema(None)] {
            for statement in statements(&schema) {
                let start: String = statement.chars().take(80).collect();
                let length = statement.len();
                assert!(length <= LONGEST, "{length} bytes: {start}");
            }
        }
    }

    #[test]
    fn the_statements_do_the_same_as_the_schema_and_can_be_repeated() {
        for schema in [auth_schema(None), shard_schema(None), world_schema(None)] {
            let whole = Connection::open_in_memory().unwrap();
            whole.execute_batch(&schema).unwrap();
            let split = Connection::open_in_memory().unwrap();
            for _ in 0..2 {
                for statement in statements(&schema) {
                    // This fails if there's more than one in it, or only a part.
                    split.execute(statement, []).unwrap();
                }
                assert_eq!(contents(&split), contents(&whole));
            }
        }
    }

    #[test]
    fn statements_end_where_sqlite_ends_them() {
        let schema = "CREATE TABLE a (b); INSERT INTO a VALUES ('it''s; so', ';');\nCREATE TRIGGER t AFTER DELETE ON a BEGIN DELETE FROM c; DELETE FROM d; END; DROP TABLE a; ";
        let expected = [
            "CREATE TABLE a (b);",
            "INSERT INTO a VALUES ('it''s; so', ';');",
            "CREATE TRIGGER t AFTER DELETE ON a BEGIN DELETE FROM c; DELETE FROM d; END;",
            "DROP TABLE a;",
        ];
        assert_eq!(statements(schema), expected);
    }
}
