//! What's written in books that are the same for everyone, such as guides. It's
//! in the world database, by the class of the book.
//!
//! TODO: Players can't write in books yet.

use serde::Deserialize;

use super::store::table;

/// How many characters fit on a page. Retail servers told clients this about
/// every book.
pub const MAX_PAGE_LENGTH: u32 = 1000;

/// A page of a book: a row of `book_pages`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Page {
    /// Who wrote it, or nothing.
    pub author: String,
    pub text: String,
}

/// TODO: This is temporary, until there's data for all items. The text isn't
/// retail's.
const GUIDE_TO_CHAT: u32 = 29328;
const GUIDE_AUTHOR: &str = "Orla the Greeter";
const GUIDE: [&str; 3] = [
    "Talking to those around you\n\nType something and press Enter, and everyone near you hears it.\n\nPut a word between asterisks to show it instead: *wave* and *dance* are two to start with.",
    "Talking to one person\n\nTo reach someone who isn't near, type /tell, their name, a comma and your message:\n\n/tell Orla, good morning!\n\nTo answer whoever told you something last, start with /reply.",
    "Talking to everyone\n\nThe channels General, Trade, LFG and Roleplay reach all who listen to them, wherever they are.\n\nFellowships and allegiances have channels of their own.",
];

/// The temporary pages of a book, in order.
pub(crate) fn temporary(class: u32) -> Vec<Page> {
    let texts: &[&str] = if class == GUIDE_TO_CHAT { &GUIDE } else { &[] };
    let page = |text: &&str| Page {
        author: GUIDE_AUTHOR.into(),
        text: (*text).into(),
    };
    texts.iter().map(page).collect()
}

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
///
/// This also adds the temporary pages, corrects those that are there already,
/// and removes those that no longer exist. A book that has a page with
/// `temporary` = 0, which is what new rows have, loses its temporary ones, so
/// real data can replace them. Running it again writes nothing.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let pages = table(prefix, "book_pages");
    // D1 needs each statement to be on one line.
    let text = |text: &str| {
        let text = text.replace('\'', "''").replace('\n', "' || char(10) || '");
        format!("'{text}'")
    };
    let class = GUIDE_TO_CHAT;
    let rows = (0..).zip(temporary(class)).map(|(number, page): (u32, _)| {
        let [author, text] = [&page.author, &page.text].map(|t| text(t));
        format!("({class}, {number}, {author}, {text})")
    });
    let rows: Vec<String> = rows.collect();
    let (count, rows) = (rows.len(), rows.join(", "));
    let number = |name: &str, max: u32| {
        format!(
            "{name} INTEGER NOT NULL CHECK (typeof({name}) = 'integer' AND {name} BETWEEN 0 AND {max})"
        )
    };
    let columns = [
        number("class", u32::MAX),
        number("page", u8::MAX.into()),
        "author TEXT NOT NULL DEFAULT '' CHECK (typeof(author) = 'text' AND length(author) <= 64)"
            .into(),
        format!(
            "text TEXT NOT NULL CHECK (typeof(text) = 'text' AND length(text) <= {MAX_PAGE_LENGTH})"
        ),
        "temporary INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0, 1))".into(),
    ];
    let columns = columns.join(", ");
    let replaced = format!("SELECT class FROM {pages} WHERE temporary = 0");
    format!(
        "CREATE TABLE IF NOT EXISTS {pages} ({columns}, PRIMARY KEY (class, page)); DELETE FROM {pages} WHERE temporary = 1 AND (class <> {class} OR page >= {count} OR class IN ({replaced})); WITH new (class, page, author, text) AS (VALUES {rows}) INSERT INTO {pages} (class, page, author, text, temporary) SELECT class, page, author, text, 1 FROM new WHERE class NOT IN ({replaced}) ON CONFLICT (class, page) DO UPDATE SET author = excluded.author, text = excluded.text WHERE temporary = 1 AND (author, text) IS NOT (excluded.author, excluded.text);"
    )
}

/// Parameter: a class. Selects `page`: a `Page` as JSON, for each one in order.
pub fn list(prefix: Option<&str>) -> String {
    let pages = table(prefix, "book_pages");
    format!(
        "SELECT json_object('author', author, 'text', text) AS page FROM {pages} WHERE class = ?1 ORDER BY book_pages.page"
    )
}
