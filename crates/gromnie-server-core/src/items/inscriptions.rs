//! What players inscribe on items. It's in the shard database, by the ID of the
//! item.

use serde::Deserialize;

use super::store::table;
use crate::moderation::store::Value;

/// How many characters fit in an inscription: the longest that retail servers
/// sent in January 2017. Many had exactly this length.
pub const MAX_INSCRIPTION_LENGTH: u32 = 300;

/// A row of `item_inscriptions`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Inscription {
    /// The character who wrote it.
    pub scribe_id: u32,
    pub scribe: String,
    pub text: String,
}

/// Inscriptions go with their item: the trigger does that, wherever items are
/// removed. SQLite wants the names in a trigger without a prefix.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [inscriptions, trigger] =
        ["item_inscriptions", "remove_item_inscriptions"].map(|name| table(prefix, name));
    let number = |name: &str| {
        let max = u32::MAX;
        format!("CHECK (typeof({name}) = 'integer' AND {name} BETWEEN 0 AND {max})")
    };
    let text = |name: &str, max: u32| {
        format!("CHECK (typeof({name}) = 'text' AND length({name}) BETWEEN 1 AND {max})")
    };
    let columns = [
        format!("item_id INTEGER PRIMARY KEY {}", number("item_id")),
        format!("scribe_id INTEGER NOT NULL {}", number("scribe_id")),
        format!("scribe TEXT NOT NULL {}", text("scribe", 64)),
        format!(
            "text TEXT NOT NULL {}",
            text("text", MAX_INSCRIPTION_LENGTH)
        ),
    ];
    let columns = columns.join(", ");
    format!(
        "CREATE TABLE IF NOT EXISTS {inscriptions} ({columns}); CREATE TRIGGER IF NOT EXISTS {trigger} AFTER DELETE ON items BEGIN DELETE FROM item_inscriptions WHERE item_id = OLD.id; END;"
    )
}

/// Parameter: the item's ID. Selects `inscription`: an `Inscription` as JSON.
pub fn get(prefix: Option<&str>) -> String {
    let inscriptions = table(prefix, "item_inscriptions");
    format!(
        "SELECT json_object('scribe_id', scribe_id, 'scribe', scribe, 'text', text) AS inscription FROM {inscriptions} WHERE item_id = ?1"
    )
}

/// Parameter: the IDs of the owners, as a JSON array. Selects the `id` of each item that they have
/// and that a player wrote something on or in: an inscription, or pages of a book. Text that comes
/// with the class of an item is in the world database, so it doesn't count.
pub fn written_items(prefix: Option<&str>) -> String {
    let [items, inscriptions, pages] =
        ["items", "item_inscriptions", "item_pages"].map(|name| table(prefix, name));
    let written = [inscriptions, pages]
        .map(|texts| format!("EXISTS (SELECT 1 FROM {texts} WHERE item_id = i.id)"));
    format!(
        "SELECT i.id AS id FROM {items} i WHERE i.owner IN (SELECT value FROM json_each(?1)) AND ({}) ORDER BY i.id",
        written.join(" OR ")
    )
}

/// Write an inscription, or remove it if the text is empty. Returns the `id` of
/// the item, or nothing if nothing changed: the scribe has to have the item now,
/// and nobody else's inscription can be on it.
pub fn set<'a>(
    prefix: Option<&str>,
    item: u32,
    inscription: &'a Inscription,
) -> (String, Vec<Value<'a>>) {
    let [inscriptions, items] = ["item_inscriptions", "items"].map(|name| table(prefix, name));
    let has = format!("EXISTS (SELECT 1 FROM {items} WHERE id = ?1 AND owner = ?2)");
    let ids = [item, inscription.scribe_id].map(|id| Value::Number(id.into()));
    let mut values: Vec<_> = ids.into();
    if inscription.text.is_empty() {
        let sql = format!(
            "DELETE FROM {inscriptions} WHERE item_id = ?1 AND scribe_id = ?2 AND {has} RETURNING item_id AS id"
        );
        return (sql, values);
    }
    values.extend([&inscription.scribe, &inscription.text].map(|text| Value::Text(text)));
    let sql = format!(
        "INSERT INTO {inscriptions} (item_id, scribe_id, scribe, text) SELECT ?1, ?2, ?3, ?4 WHERE {has} ON CONFLICT (item_id) DO UPDATE SET scribe = excluded.scribe, text = excluded.text WHERE scribe_id = excluded.scribe_id RETURNING item_id AS id"
    );
    (sql, values)
}
