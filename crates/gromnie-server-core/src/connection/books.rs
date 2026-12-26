//! Using items, which so far only does something for books, and reading those.
//!
//! All of this is what retail servers sent in January 2017.

use asheron_rs::enums::{GameEvent, WeenieError};
use asheron_rs::gameactions::WritingBookPageData;
use asheron_rs::gameevents::{ItemUseDone, WritingBookOpen, WritingBookPageDataResponse};
use asheron_rs::types::{ObjectId, PackableList, PageData, PageDataList};

use super::Connection;
use super::items::parse;
use crate::items::Item;
use crate::items::books::{MAX_PAGE_LENGTH, Page};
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
    /// Use something. So far, only books do anything. The client waits until
    /// it's told that this is done, so there's always an answer.
    pub(super) async fn handle_use(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        if !self.has_character() {
            return Vec::new();
        }
        let target = protocol::parse_use(action_data);
        if target.is_none() {
            self.log(&format!("UNPARSEABLE_USE size={}", action_data.len()));
        }
        let (character_id, _) = self.actor_identity();
        let opened = match target {
            Some(target) => self.open_book(character_id, target).await,
            None => Ok(Vec::new()),
        };
        let (mut outputs, failure_type) = match opened {
            Ok(outputs) => (outputs, WeenieError::None),
            Err(reason) => (Vec::new(), reason),
        };
        outputs.extend(self.build_use_done(failure_type));
        outputs
    }

    /// Tell the client that it can use something else now.
    fn build_use_done(&mut self, failure_type: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&ItemUseDone { failure_type });
        self.build_ordered_game_event(id, GameEvent::ItemUseDone as u32, &payload)
    }

    /// Returns nothing if it isn't a book that the character has.
    async fn open_book(&mut self, character_id: u32, id: u32) -> Result<Vec<Vec<u8>>, WeenieError> {
        if !self.flow.book_reads.allow((self.now_fn)(), "") {
            return Err(WeenieError::YoureTooBusy);
        }
        let book = self.find_book(character_id, id).await?;
        let Some((max_pages, pages)) = book else {
            return Ok(Vec::new());
        };
        let list: Vec<_> = pages.into_iter().map(|p| page_data(p, false)).collect();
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
            inscription: String::new(),
            scribe_id: ObjectId(0),
            scribe_name: String::new(),
        });
        let event = GameEvent::WritingBookOpen as u32;
        Ok(self.build_ordered_game_event(character_id, event, &open))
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
        match self.store.book_pages(class).await {
            Ok(mut pages) => {
                pages.truncate(max_pages.into());
                let count = match pages.len() as u32 {
                    0 => max_pages.into(),
                    count => count,
                };
                Ok(Some((count, pages)))
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR book_pages({class}): {err}"));
                Err(WeenieError::ActionCancelled)
            }
        }
    }
}
