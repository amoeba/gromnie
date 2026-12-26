//! Opening books, and reading them.
//!
//! All of this is what retail servers sent in January 2017.

use asheron_rs::enums::{GameEvent, WeenieError};
use asheron_rs::gameactions::WritingBookPageData;
use asheron_rs::gameevents::{WritingBookOpen, WritingBookPageDataResponse};
use asheron_rs::types::{ObjectId, PackableList, PageData, PageDataList};

use super::Connection;
use super::items::parse;
use crate::items::books::{MAX_PAGE_LENGTH, Page};
use crate::items::{FIRST_ITEM_ID, Item};
use crate::protocol;

/// What retail sent as the author's ID if it wasn't a player.
const NOBODY: ObjectId = ObjectId(u32::MAX);
/// Retail sent this for every page. It says that `text_included` and
/// `ignore_author` follow.
const PAGE_VERSION: u32 = 0xFFFF_0002;

/// The list of pages has none of their texts. The client asks for each when it
/// shows it.
fn page_data(page: Page, with_text: bool) -> PageData {
    PageData {
        author_id: NOBODY,
        author_name: page.author,
        // Retail didn't tell anyone what the author's account is, and sent some
        // other text instead.
        author_account: String::new(),
        version: PAGE_VERSION,
        text_included: with_text,
        ignore_author: false,
        page_text: with_text.then_some(page.text),
    }
}

impl Connection {
    /// Open a book. Returns `None` if it isn't one that the character has.
    pub(super) async fn open_book(&mut self, id: u32) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        let (character_id, _) = self.actor_identity();
        let Some((max_pages, pages)) = self.find_book(character_id, id).await? else {
            return Ok(None);
        };
        let list: Vec<_> = pages.into_iter().map(|p| page_data(p, false)).collect();
        let inscription = self.load_inscription(id).await;
        let (scribe_id, scribe_name, inscription) = match inscription {
            Some(it) => (it.scribe_id, it.scribe, it.text),
            None => Default::default(),
        };
        let open = protocol::encode_message(&WritingBookOpen {
            book_id: ObjectId(id),
            max_num_pages: max_pages,
            page_data: PageDataList {
                max_num_pages: max_pages,
                max_num_chars_per_page: MAX_PAGE_LENGTH,
                pages: PackableList {
                    count: list.len() as u32,
                    list,
                },
            },
            inscription,
            scribe_id: ObjectId(scribe_id),
            scribe_name,
        });
        let event = GameEvent::WritingBookOpen as u32;
        Ok(Some(self.build_ordered_game_event(
            character_id,
            event,
            &open,
        )))
    }

    /// Send the text of a page. The client doesn't wait for it, and asks again
    /// when the player turns back to that page.
    pub(super) async fn handle_page_request(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(ask) = parse::<WritingBookPageData>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_PAGE_REQUEST size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if !self.has_character() || !self.flow.book_reads.allow((self.now_fn)(), "") {
            return Vec::new();
        }
        let (character_id, _) = self.actor_identity();
        let ObjectId(id) = ask.object_id;
        let Ok(Some((_, pages))) = self.find_book(character_id, id).await else {
            return Vec::new();
        };
        let number = usize::try_from(ask.page_num).ok();
        let page = number.and_then(|number| pages.into_iter().nth(number));
        let Some(page) = page else {
            return Vec::new();
        };
        let response = protocol::encode_message(&WritingBookPageDataResponse {
            object_id: ask.object_id,
            page: ask.page_num.unsigned_abs(),
            page_data: page_data(page, true),
        });
        let event = GameEvent::WritingBookPageDataResponse as u32;
        self.build_ordered_game_event(character_id, event, &response)
    }

    /// How many pages a book can have, and those that it has. `None` if it isn't
    /// a book, or the character doesn't have it.
    ///
    /// A book that comes with text is full, as retail's guide was. Otherwise the
    /// client would turn to a blank page after the last one, and try to add it.
    async fn find_book(
        &self,
        character_id: u32,
        id: u32,
    ) -> Result<Option<(u32, Vec<Page>)>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if id < FIRST_ITEM_ID {
            return Ok(None);
        }
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        let of_book = |item: &Item| {
            let definition = &item.stack.definition;
            Some((definition.class, definition.max_pages?))
        };
        let item = inventory.items().iter().find(|item| item.id == id);
        let Some((class, max_pages)) = item.and_then(of_book) else {
            return Ok(None);
        };
        self.load_pages(class, max_pages).await.map(Some)
    }

    /// The same for a kind of book that can have `max_pages`.
    pub(super) async fn load_pages(
        &self,
        class: u32,
        max_pages: u8,
    ) -> Result<(u32, Vec<Page>), WeenieError> {
        match self.store.book_pages(class).await {
            Ok(mut pages) => {
                pages.truncate(max_pages.into());
                let count = match pages.len() as u32 {
                    0 => max_pages.into(),
                    count => count,
                };
                Ok((count, pages))
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR book_pages({class}): {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }
}
