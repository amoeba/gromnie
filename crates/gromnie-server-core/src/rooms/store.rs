//! How stores keep the lists of rooms: the SQL that both database adapters use.
//! They're in the world database.
//!
//! As in `store::world_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use super::{AllRooms, Rooms};
use crate::store::StoreError;

/// How much of a landblock's rooms goes into a row, in bytes. In SQL, that's 2
/// digits for each. D1 allows 100,000 for a statement:
/// <https://developers.cloudflare.com/d1/platform/limits/>
const LONGEST_PART: usize = 45_000;

fn table(prefix: Option<&str>) -> String {
    prefix.map_or("rooms".into(), |prefix| format!("{prefix}.rooms"))
}

pub(crate) fn schema(prefix: Option<&str>) -> String {
    let rooms = table(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {rooms} (landblock INTEGER NOT NULL, part INTEGER NOT NULL, rooms BLOB NOT NULL, PRIMARY KEY (landblock, part));"
    )
}

/// Parameter: the landblock. Selects `rooms`, which are for `from_parts`.
pub fn get(prefix: Option<&str>) -> String {
    let rooms = table(prefix);
    // D1 would return a blob as a list of numbers.
    format!("SELECT hex(rooms) AS rooms FROM {rooms} WHERE landblock = ?1 ORDER BY part")
}

/// Selects `has_rooms`: 1 if any were imported, and 0 if not.
pub fn exist(prefix: Option<&str>) -> String {
    let rooms = table(prefix);
    format!("SELECT EXISTS(SELECT 1 FROM {rooms}) AS has_rooms")
}

fn to_hex(bytes: &[u8]) -> String {
    let digit = |value: u8| char::from(b"0123456789ABCDEF"[usize::from(value & 0xF)]);
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, *byte].map(digit));
    digits.collect()
}

fn add_hex(bytes: &mut Vec<u8>, hex: &str) -> Option<()> {
    let digit = |digit: u8| char::from(digit).to_digit(16);
    for pair in hex.as_bytes().chunks(2) {
        let &[high, low] = pair else {
            return None;
        };
        bytes.push((digit(high)? * 16 + digit(low)?) as u8);
    }
    Some(())
}

/// The rooms of a landblock from what `get` selects. `None` without any rows.
pub fn from_parts(parts: &[String]) -> Result<Option<Rooms>, StoreError> {
    if parts.is_empty() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let read = parts.iter().try_for_each(|part| add_hex(&mut bytes, part));
    let rooms = read.and_then(|()| Rooms::from_bytes(&bytes));
    // Another version of the server may have imported them.
    let error = || StoreError::new("the lists of rooms can't be read, so import them again");
    rooms.map(Some).ok_or_else(error)
}

/// Statements that replace all rooms, to run in this order and in one
/// transaction. They have no parameters, so that they also work in a file. None
/// is longer than what D1 allows.
pub fn replace(prefix: Option<&str>, all: &AllRooms) -> impl Iterator<Item = String> {
    let table = table(prefix);
    let first = [schema(prefix), format!("DELETE FROM {table};")];
    let rows = all.iter().flat_map(move |(landblock, rooms)| {
        let bytes = rooms.to_bytes();
        let parts = bytes.chunks(LONGEST_PART).map(to_hex).enumerate();
        let insert = |(part, hex)| {
            format!(
                "INSERT INTO {table} (landblock, part, rooms) VALUES ({landblock}, {part}, X'{hex}');"
            )
        };
        parts.map(insert).collect::<Vec<_>>()
    });
    first.into_iter().chain(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rooms that need more than one part.
    #[test]
    fn statements_are_short_enough() {
        let every_other = |number: u16| (number % 400..60_000).step_by(2).collect();
        let rooms = Rooms::new((0x100..0x110).map(|number| (number, false, every_other(number))));
        let statements: Vec<String> = replace(None, &[(7, rooms.clone())].into()).collect();
        assert!(statements.len() > 4);
        assert!(statements.iter().all(|it| it.len() <= 100_000));
        let parts = statements[2..].iter().map(|insert| {
            let hex = insert.split_once("X'").unwrap().1;
            hex.strip_suffix("');").unwrap().to_string()
        });
        let parts: Vec<String> = parts.collect();
        assert_eq!(from_parts(&parts).unwrap(), Some(rooms));
        assert!(from_parts(&parts[1..]).is_err());
        assert!(from_parts(&["010".into()]).is_err());
        assert!(from_parts(&["0x".into()]).is_err());
        assert_eq!(from_parts(&[]).unwrap(), None);
    }
}
