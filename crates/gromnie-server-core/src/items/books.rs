//! What's written in books. If it's the same for everyone, as in guides, it's in
//! the world database, by the class of the book. What players write is in the
//! shard database, by the ID of the book.

use serde::Deserialize;

use super::starting::{
    LETTER_FROM_ALUVIA, LETTER_FROM_GHARUN, LETTER_FROM_THE_SHO, LETTER_FROM_VIAMONT,
    LETTER_TO_A_GEARKNIGHT, LETTER_TO_A_SHADOW,
};
use super::store::{quote, table};
use super::{CRYPTIC_NOTE, LETTER_TO_TENSHIN};
use crate::moderation::store::Value;

/// How many characters fit on a page. Retail servers told clients this about
/// every book.
pub const MAX_PAGE_LENGTH: u32 = 1000;

/// A page of a book: a row of `book_pages` or `item_pages`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Page {
    /// The character who wrote it, or `None` if it came with the book.
    pub author_id: Option<u32>,
    /// Who wrote it, or nothing.
    pub author: String,
    pub text: String,
}

/// What someone who carries a book does to one of its pages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageChange<'a> {
    /// Add an empty page after the last one.
    Add {
        author: &'a str,
    },
    Write {
        text: &'a str,
    },
    /// The pages after it move up.
    Remove,
}

/// TODO: These are temporary, until there's data for all items. The text of this
/// one isn't retail's.
const GUIDE_TO_CHAT: u32 = 29328;
const GUIDE_AUTHOR: &str = "Orla the Greeter";
const GUIDE: [&str; 3] = [
    "Talking to those around you\n\nType something and press Enter, and everyone near you hears it.\n\nPut a word between asterisks to show it instead: *wave* and *dance* are two to start with.",
    "Talking to one person\n\nTo reach someone who isn't near, type /tell, their name, a comma and your message:\n\n/tell Orla, good morning!\n\nTo answer whoever told you something last, start with /reply.",
    "Talking to everyone\n\nThe channels General, Trade, LFG and Roleplay reach all who listen to them, wherever they are.\n\nFellowships and allegiances have channels of their own.",
];

/// This is what retail's said, from a capture.
const LETTER_TO_RYNDYA: u32 = 30492;
const LETTER_AUTHOR: &str = "Brogord the Forester";
const LETTER: [&str; 1] = [
    "\nMy beloved Ryndya,\n\nI will write quickly, for I can hear the door above resounding with the efforts of the Tumeroks to find entrance. My time is short. I hope that you have heeded my command and followed little Flinrala through the mage's portal. Our daughter will need you in the coming years. Remember, both of you, that I will always love you. \n\n- B\n",
];

/// The books with temporary pages: their class, the author and the pages.
const TEMPORARY: [(u32, &str, &[&str]); 10] = [
    (GUIDE_TO_CHAT, GUIDE_AUTHOR, &GUIDE),
    (LETTER_TO_RYNDYA, LETTER_AUTHOR, &LETTER),
    // What new characters have, also from captures. Only the one to Umbraen and Penumbraen is
    // from ACE World, as nobody read that one there.
    (
        LETTER_FROM_ALUVIA,
        "",
        &[
            "The situation in Aluvia grows worse by the day. Our armies do what they can to hold our western border, but the armies of Viamont persist. We have both taken heavy losses, but their ranks seem to grow ever larger while ours grow noticeably weaker. I fear the days of our realm grow short.\n\nI know not what lies beyond the portal you have chosen to take. Perhaps a life of joy and peace; perhaps not. Whatever lies out there, I wish you luck. This old world is too full of death and pain. You deserve better than that.\n",
        ],
    ),
    (
        LETTER_FROM_GHARUN,
        "",
        &[
            "This war takes its toll. Roulea is no more. Aluvia's fall is but a matter of time. Our own desert realm exists entirely at the whim of the Viamontian King. He knows full well that our defense is but a show. Should he choose to press his attack, I fear that the Malika's glorious army will fall like wheat to the scythe.\n\nI know not what lies beyond the portal you have chosen to take. Perhaps a life of joy and peace; perhaps not. Whatever lies out there, I wish you luck. This old world is too full of death and pain. You deserve better than that.\n",
        ],
    ),
    (
        LETTER_FROM_THE_SHO,
        "",
        &[
            "The realm of Gharu'n grows ever smaller. As the Viamontians eradicate those hardened desert peoples, our own islands become endangered. What will happen to us when the Viamontians have killed all there is to kill? Will they be content to let us live? Or will they turn on us next?\n\nI know not what lies beyond the portal you have chosen to take. Perhaps a life of joy and peace; perhaps not. Whatever lies out there, I wish you luck. This old world is too full of death and pain. You deserve better than that.\n",
        ],
    ),
    (
        LETTER_FROM_VIAMONT,
        "",
        &[
            "The last vestiges of the rebellion are all but eradicated. The Duke's influence lasted much longer than he could have imagined. His followers did their part to distract the King from his various campaigns. But now that he has defeated them, our King once again turns his gaze to the Bloodless lands of Ispar.\n\nI know not what lies beyond the portal you have chosen to take, but I am certain you will attain the glory which you seek. You have done all you can here on Ispar. The world before you stands not a chance.\n",
        ],
    ),
    (
        LETTER_TO_A_SHADOW,
        "Isin Dule",
        &[
            "By embracing Shadow now that we have mingled our energies with the Lightbringer's Magics and Life Stones, you have become something more than just Shadows.\n\nThe Umbrean and Penumbraen are the greatest evolution of ourselves as a people. Take the gifts you have been given, this new life, evolved from your last one, and use it to its fullest. Welcome to the Shadow Kingdom.\n\nBeware your older, more mindless cousins. They have fallen too far into the chaos, and will see you as they see all things outside of themselves. They are lost to us.\n",
        ],
    ),
    (
        LETTER_TO_A_GEARKNIGHT,
        "Primus Atamarr",
        &[
            "You have been selected for a very important task.  Of those of our people who were willing to see the truth in this world, you had the rare gifts necessary to excel outside the structure of the Houses.  Use those gifts, and the skills I have added to your core, to interact and join with the diverse peoples of this world.  Only through integration and alliance can we thrive here, where we are cut off from our world by the insane Iron Blade Primus.  Remember the honor of our people, and make them proud to call you both friend and ally.\n",
        ],
    ),
    // Both of the quest Regicide, with the same words in the captures and ACE World.
    (
        CRYPTIC_NOTE,
        "",
        &[
            "(The creases in the parchment have obscured much of the writing, but some of it is still discernible.)\n\n...the perfect place to conduct our part of the plan. Asuger Temple ... A delicious irony that it would be here, under their very noses. We are close to refining the required amount of the substance--bide your time among the town's unwitting inhabitants until you are called to transport the cargo.\n",
        ],
    ),
    (
        LETTER_TO_TENSHIN,
        "Sir Rylanan",
        &[
            "Sir Tenshin,\n\nThe bearer of this message has done me a great service in Holtburg. I have recently been keeping surveillance on one of the newer citizens of this town - a \"reformed\" bandit from Marae Lassel claiming to have turned over a new leaf. It appears that this stranger is not as he claimed. A note found in his possession implied that he was employed to transport a cargo of some sort of substance being collected in the depths of Asuger Temple.\n",
            "The adventurer you see before you penetrated the depths of the temple and found a band of Hollow Minions laboring over a strange device, collecting what looks to be concentrated portal space energy inside emulsified spherules of glass. I cannot fathom the purpose of these spherules--thinking better of performing my own analysis, I have sent the object to the Arcanum for examination. It would be best to get to the heart of this matter without delay.\n\nWith regards and congratulations for your latest promotion,\n\nRylanan\n",
        ],
    ),
];

/// The temporary pages of a book, in order.
pub(crate) fn temporary(class: u32) -> Vec<Page> {
    let books = TEMPORARY.iter().filter(|(book, ..)| *book == class);
    let pages = books.flat_map(|(_, author, texts)| {
        texts.iter().map(|text| Page {
            author_id: None,
            author: (*author).into(),
            text: (*text).into(),
        })
    });
    pages.collect()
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
    let numbered = TEMPORARY
        .iter()
        .flat_map(|(class, ..)| (0..).zip(temporary(*class)).map(move |page| (class, page)));
    let (keys, rows): (Vec<String>, Vec<String>) = numbered
        .map(|(class, (number, page)): (_, (u32, _))| {
            let [author, text] = [&page.author, &page.text].map(|t| quote(t));
            let key = format!("{class}, {number}");
            (format!("({key})"), format!("({key}, {author}, {text})"))
        })
        .unzip();
    let [keys, rows] = [keys, rows].map(|rows| rows.join(", "));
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
        "CREATE TABLE IF NOT EXISTS {pages} ({columns}, PRIMARY KEY (class, page)); DELETE FROM {pages} WHERE temporary = 1 AND ((class, page) NOT IN (VALUES {keys}) OR class IN ({replaced})); WITH new (class, page, author, text) AS (VALUES {rows}) INSERT INTO {pages} (class, page, author, text, temporary) SELECT class, page, author, text, 1 FROM new WHERE class NOT IN ({replaced}) ON CONFLICT (class, page) DO UPDATE SET author = excluded.author, text = excluded.text WHERE temporary = 1 AND (author, text) IS NOT (excluded.author, excluded.text);"
    )
}

/// Parameter: a class. Selects `page`: a `Page` as JSON, for each one in order.
pub fn list(prefix: Option<&str>) -> String {
    let pages = table(prefix, "book_pages");
    format!(
        "SELECT json_object('author', author, 'text', text) AS page FROM {pages} WHERE class = ?1 ORDER BY book_pages.page"
    )
}

/// What players wrote. Pages are in the order of their IDs, so that the others
/// stay as they are when one is removed. They go with their book: the trigger
/// does that, wherever items are removed. SQLite wants the names in a trigger
/// without a prefix.
pub(crate) fn item_schema(prefix: Option<&str>) -> String {
    let [pages, index, trigger] =
        ["item_pages", "item_pages_by_item", "remove_item_pages"].map(|name| table(prefix, name));
    let max = u32::MAX;
    let number = |name: &str| {
        format!(
            "{name} INTEGER NOT NULL CHECK (typeof({name}) = 'integer' AND {name} BETWEEN 0 AND {max})"
        )
    };
    let text = |name: &str, length: u32| {
        format!(
            "{name} TEXT NOT NULL CHECK (typeof({name}) = 'text' AND length({name}) <= {length})"
        )
    };
    let columns = [
        "id INTEGER PRIMARY KEY".into(),
        number("item_id"),
        number("author_id"),
        text("author", 64),
        text("text", MAX_PAGE_LENGTH),
    ];
    let columns = columns.join(", ");
    format!(
        "CREATE TABLE IF NOT EXISTS {pages} ({columns}); CREATE INDEX IF NOT EXISTS {index} ON item_pages (item_id); CREATE TRIGGER IF NOT EXISTS {trigger} AFTER DELETE ON items BEGIN DELETE FROM item_pages WHERE item_id = OLD.id; END;"
    )
}

/// Parameter: the book's ID. Selects `page` in the same way as `list`.
pub fn item_pages(prefix: Option<&str>) -> String {
    let pages = table(prefix, "item_pages");
    format!(
        "SELECT json_object('author_id', author_id, 'author', author, 'text', text) AS page FROM {pages} WHERE item_id = ?1 ORDER BY id"
    )
}

/// Change a page of a book. Returns the `id` of the row, or nothing if that
/// isn't possible: `owner` has to have the book now, and to have written the page.
/// A new page has to come right after the last one.
pub fn change_page<'a>(
    prefix: Option<&str>,
    owner: u32,
    item: u32,
    page: u32,
    change: PageChange<'a>,
) -> (String, Vec<Value<'a>>) {
    let [pages, items] = ["item_pages", "items"].map(|name| table(prefix, name));
    let has = format!("EXISTS (SELECT 1 FROM {items} WHERE id = ?2 AND owner = ?1)");
    let row = format!(
        "id = (SELECT id FROM {pages} WHERE item_id = ?2 ORDER BY id LIMIT 1 OFFSET ?3) AND author_id = ?1 AND {has}"
    );
    let mut values: Vec<_> = [owner, item, page].map(|n| Value::Number(n.into())).into();
    let sql = match change {
        PageChange::Add { author } => {
            values.push(Value::Text(author));
            format!(
                "INSERT INTO {pages} (item_id, author_id, author, text) SELECT ?2, ?1, ?4, '' WHERE {has} AND (SELECT COUNT(*) FROM {pages} WHERE item_id = ?2) = ?3 RETURNING id"
            )
        }
        PageChange::Write { text } => {
            values.push(Value::Text(text));
            format!("UPDATE {pages} SET text = ?4 WHERE {row} RETURNING id")
        }
        PageChange::Remove => format!("DELETE FROM {pages} WHERE {row} RETURNING id"),
    };
    (sql, values)
}
