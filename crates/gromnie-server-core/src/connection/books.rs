//! Opening books, reading them and writing in them.
//!
//! All of this is what retail servers sent in January 2017.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};

use asheron_rs::enums::{GameEvent, WeenieError};
use asheron_rs::gameactions::{
    WritingBookAddPage, WritingBookData, WritingBookDeletePage, WritingBookModifyPage,
    WritingBookPageData,
};
use asheron_rs::gameevents::{
    WritingBookAddPageResponse, WritingBookDeletePageResponse, WritingBookModifyPageResponse,
    WritingBookOpen, WritingBookPageDataResponse,
};
use asheron_rs::types::{ObjectId, PackableList, PageData, PageDataList};

use super::Connection;
use super::items::parse;
use crate::items::books::{MAX_PAGE_LENGTH, Page, PageChange};
use crate::items::inscriptions::Inscription;
use crate::items::{Definition, is_item_id};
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
        author_id: page.author_id.map_or(NOBODY, ObjectId),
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

/// What the client gets instead of a page that it can't have. It asks again when
/// the player turns back to it.
///
/// Nobody is the author, as the client takes an empty page of the player's own
/// for one to remove. Mag-nus/acclient-AI-RE at 6d74cf58, 2013 build:
/// `gmBookUI::CloseCurPage` and `gmBookUI::SetCurPage`.
///
/// TODO: Retail servers answered every request in the captures with the text, so
/// it isn't known what they did here.
fn no_text() -> PageData {
    let page = Page {
        author_id: None,
        author: String::new(),
        text: String::new(),
    };
    page_data(page, false)
}

/// Something that the client can't turn pages without. It only waits for one of
/// these at a time.
#[derive(Clone)]
enum Ask {
    Page(WritingBookPageData),
    /// To add a page to the book with this ID.
    AddPage(u32),
    /// The whole book with this ID.
    Book(u32),
}

/// What came of adding a page.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Added {
    Yes,
    /// The player can't add one to this book.
    Refused,
    /// The store didn't add it.
    Failed,
}

/// What came of an `Ask`.
pub(super) enum Answer {
    /// `None` if there's no such page, or it can't be loaded.
    Page(Option<Page>),
    /// How many pages there were, and whether there's one more now. `None` if the
    /// book can't be loaded.
    AddPage(Option<(u32, Added)>),
    /// `None` if it can't be loaded.
    Book(Option<WritingBookOpen>),
}

type Work = Pin<Box<dyn Future<Output = Answer> + Send>>;

/// What the client asked for too soon after other things, and so gets later.
pub(super) struct Waiting {
    ask: Ask,
    /// Gets the answer, once it's time. The mutex is only there because
    /// connections have to be `Sync`.
    work: Option<Mutex<Work>>,
}

impl Waiting {
    /// Finish once there's an answer, but only once. It's safe to cancel this and
    /// call it again, which goes on where it was.
    pub(super) async fn answer(&mut self) -> Answer {
        let Some(work) = &mut self.work else {
            return std::future::pending().await;
        };
        let work = work.get_mut().unwrap_or_else(PoisonError::into_inner);
        let answer = work.await;
        self.work = None;
        answer
    }
}

/// What the client gets for a book that it can't have, or can't add the first page
/// to. It waits for a book after it hears that a page couldn't be added. This one
/// has no room for pages, or the client would try to add one at once, and so on.
/// Mag-nus/acclient-AI-RE at 6d74cf58, 2013 build:
/// `gmBookUI::BookAddPageResponseEvent`, `OpenBook` and `SetCurPage`.
///
/// TODO: It isn't known what retail servers did. In the captures, they never
/// refused to add a page.
fn no_book(id: u32) -> WritingBookOpen {
    open_message(id, 0, Vec::new(), None)
}

fn open_message(
    id: u32,
    max_pages: u32,
    list: Vec<PageData>,
    inscription: Option<Inscription>,
) -> WritingBookOpen {
    let (scribe_id, scribe_name, inscription) = match inscription {
        Some(it) => (it.scribe_id, it.scribe, it.text),
        None => Default::default(),
    };
    WritingBookOpen {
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
    }
}

/// A book that a character has.
pub(super) struct Book {
    pub(super) max_pages: u32,
    pub(super) pages: Vec<Page>,
    /// Whether players can write in it.
    is_writable: bool,
}

/// Whether players can write this. Line breaks are the only control characters
/// that players sent to retail servers.
fn is_page_text(text: &str) -> bool {
    text.chars().count() <= MAX_PAGE_LENGTH as usize
        && !text.contains(|c: char| c.is_control() && c != '\n')
        && protocol::is_encodable(text)
}

impl Connection {
    /// Open a book. Returns `None` if it isn't one that the character has.
    pub(super) async fn open_book(&mut self, id: u32) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        let (character_id, _) = self.actor_identity();
        let open = self.load_open(character_id, id).await?;
        Ok(open.map(|open| self.build_open(&open)))
    }

    async fn load_open(
        &self,
        character_id: u32,
        id: u32,
    ) -> Result<Option<WritingBookOpen>, WeenieError> {
        let Some(book) = self.find_book(character_id, id).await? else {
            return Ok(None);
        };
        let pages = book.pages.into_iter();
        let list = pages.map(|page| page_data(page, false)).collect();
        let inscription = self.load_inscription(id).await;
        Ok(Some(open_message(id, book.max_pages, list, inscription)))
    }

    fn build_open(&mut self, open: &WritingBookOpen) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::WritingBookOpen as u32;
        self.build_ordered_game_event(character_id, event, &protocol::encode_message(open))
    }

    /// Send the text of a page.
    pub(super) async fn handle_page_request(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(ask) = parse::<WritingBookPageData>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_PAGE_REQUEST size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        self.handle_ask(Ask::Page(ask)).await
    }

    /// Send a whole book again. The client asks for this if a page that it added
    /// isn't where it expected, or couldn't be added.
    pub(super) async fn handle_book_request(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(ask) = parse::<WritingBookData>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_BOOK_REQUEST size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        self.handle_ask(Ask::Book(ask.object_id.0)).await
    }

    /// Add an empty page after the last one. The client sends this when the player
    /// turns to it, or opens an empty book.
    pub(super) async fn handle_add_page(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(add) = parse::<WritingBookAddPage>(action_data) else {
            return self.log_unparseable_change(action_data);
        };
        self.handle_ask(Ask::AddPage(add.object_id.0)).await
    }

    /// The client can't turn pages until there's an answer, unless the player opens
    /// the book again. So there always is one, even if it's late or a refusal.
    async fn handle_ask(&mut self, ask: Ask) -> Vec<Vec<u8>> {
        let mut outputs = self.finish_started_work().await;
        // The client only waits for one answer, so it gave up on any before this.
        self.waiting = None;
        if !self.has_character() {
            return outputs;
        }
        if !self.allow(&ask) {
            self.wait_with(ask);
            return outputs;
        }
        let answer = self.work_on(&ask).await;
        outputs.extend(self.build_answer(&ask, answer));
        outputs
    }

    /// If the server has started on what the client waits for, finish that and send
    /// it. Otherwise a page could still be added to a book after the player did
    /// something else with it.
    async fn finish_started_work(&mut self) -> Vec<Vec<u8>> {
        match &mut self.waiting {
            Some(waiting) if waiting.work.is_some() => {
                let answer = waiting.answer().await;
                self.finish_waiting_work(answer)
            }
            _ => Vec::new(),
        }
    }

    /// Finish adding a page, if the server has started on that. It locks what the
    /// character has, but only goes on while the host waits for it in `next_push`. So
    /// anything else that needs the lock would wait forever.
    pub(super) async fn finish_started_page(&mut self) -> Vec<Vec<u8>> {
        match &self.waiting {
            Some(Waiting {
                ask: Ask::AddPage(_),
                ..
            }) => self.finish_started_work().await,
            _ => Vec::new(),
        }
    }

    /// Whether the client may have this now. If so, that counts.
    fn allow(&mut self, ask: &Ask) -> bool {
        let now = (self.now_fn)();
        let flow = &mut self.flow;
        let mut limits = vec![&mut flow.book_reads];
        if let Ask::AddPage(_) = ask {
            limits.push(&mut flow.page_changes);
        }
        // Otherwise, waiting for one of them would use up the other.
        limits.iter_mut().all(|limit| limit.is_ready(now, ""))
            && limits.iter_mut().all(|limit| limit.allow(now, ""))
    }

    /// Try again after `News::PageDue`, which comes in a moment.
    fn wait_with(&mut self, ask: Ask) {
        self.waiting = Some(Waiting { ask, work: None });
        if let Some(presence) = &self.presence {
            presence.wait_for_page();
        }
    }

    /// Start on what the client waits for, unless it's still too soon.
    pub(super) fn start_waiting_work(&mut self) {
        let Some(waiting) = self.waiting.take_if(|it| it.work.is_none()) else {
            return;
        };
        let ask = waiting.ask;
        if !self.allow(&ask) {
            return self.wait_with(ask);
        }
        let work = Some(Mutex::new(Box::pin(self.work_on(&ask)) as Work));
        self.waiting = Some(Waiting { ask, work });
    }

    /// Send what the client waited for.
    pub(super) fn finish_waiting_work(&mut self, answer: Answer) -> Vec<Vec<u8>> {
        match self.waiting.take() {
            Some(waiting) if self.has_character() => self.build_answer(&waiting.ask, answer),
            _ => Vec::new(),
        }
    }

    /// Get the answer. This doesn't borrow the connection, which can go on in the
    /// meantime.
    fn work_on(&self, ask: &Ask) -> impl Future<Output = Answer> + Send + 'static {
        let (character_id, name) = self.actor_identity();
        let is_traded = matches!(ask, Ask::AddPage(id) if self.is_traded(*id));
        let (helper, ask) = (self.helper(), ask.clone());
        async move {
            match ask {
                Ask::Page(ask) => Answer::Page(helper.find_page(character_id, &ask).await),
                Ask::AddPage(id) => {
                    Answer::AddPage(helper.add_page(character_id, &name, id, is_traded).await)
                }
                Ask::Book(id) => {
                    let open = helper.load_open(character_id, id).await;
                    Answer::Book(open.ok().flatten())
                }
            }
        }
    }

    /// The refusals are the same for everything that the player can't read, so they
    /// don't tell them anything about what others have.
    fn build_answer(&mut self, ask: &Ask, answer: Answer) -> Vec<Vec<u8>> {
        match (ask, answer) {
            (Ask::Page(ask), Answer::Page(page)) => self.build_page(ask, page),
            (Ask::AddPage(id), Answer::AddPage(added)) => self.build_added(*id, added),
            (Ask::Book(id), Answer::Book(open)) => {
                self.build_open(&open.unwrap_or_else(|| no_book(*id)))
            }
            _ => Vec::new(),
        }
    }

    /// A page of a book that the character has. `None` if there's no such page, or
    /// it can't be loaded.
    async fn find_page(&self, character_id: u32, ask: &WritingBookPageData) -> Option<Page> {
        let ObjectId(id) = ask.object_id;
        let number = usize::try_from(ask.page_num).ok()?;
        let book = self.find_book(character_id, id).await.ok().flatten()?;
        book.pages.into_iter().nth(number)
    }

    fn build_page(&mut self, ask: &WritingBookPageData, page: Option<Page>) -> Vec<Vec<u8>> {
        let response = protocol::encode_message(&WritingBookPageDataResponse {
            object_id: ask.object_id,
            page: ask.page_num.cast_unsigned(),
            page_data: page.map_or_else(no_text, |page| page_data(page, true)),
        });
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::WritingBookPageDataResponse as u32;
        self.build_ordered_game_event(character_id, event, &response)
    }

    /// Returns the same as `Answer::AddPage`.
    async fn add_page(
        &self,
        character_id: u32,
        author: &str,
        id: u32,
        is_traded: bool,
    ) -> Option<(u32, Added)> {
        // Another connection may play the character now, and offer the book.
        let clock = &*self.now_fn;
        let _locks = self.world.lock_characters(&[character_id], clock).await;
        let book = self.find_book(character_id, id).await.ok().flatten()?;
        let number = book.pages.len() as u32;
        let is_traded = is_traded || self.world.is_offered(character_id, id);
        if !book.is_writable || number >= book.max_pages || is_traded {
            return Some((number, Added::Refused));
        }
        let add = PageChange::Add { author };
        match self.store_page(character_id, id, number, add).await {
            true => Some((number, Added::Yes)),
            false => Some((number, Added::Failed)),
        }
    }

    fn build_added(&mut self, id: u32, added: Option<(u32, Added)>) -> Vec<Vec<u8>> {
        let (page_number, outcome) = added.unwrap_or((0, Added::Refused));
        let success = outcome == Added::Yes;
        match outcome {
            // It only counts as a change.
            Added::Yes => self.flow.book_reads.give_back(""),
            // Nothing was written.
            Added::Refused => self.flow.page_changes.give_back(""),
            Added::Failed => {}
        }
        // If this fails, the client asks for the book again. If that's empty, it
        // adds a page again, which would never end.
        if added.is_some() && page_number == 0 && !success {
            let mut outputs = self.build_open(&no_book(id));
            outputs.extend(self.explain_refusal(id));
            return outputs;
        }
        let response = protocol::encode_message(&WritingBookAddPageResponse {
            book_id: ObjectId(id),
            page_number,
            success,
        });
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::WritingBookAddPageResponse as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &response);
        if !success {
            outputs.extend(self.explain_refusal(id));
        }
        outputs
    }

    /// Write on a page. The client sends this when the player turns away from a
    /// page of their own, mostly without any change.
    ///
    /// Players who are gagged can still write, as in ACE (`Player_Book.cs` doesn't ask).
    pub(super) async fn handle_write_page(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(write) = parse::<WritingBookModifyPage>(action_data) else {
            return self.log_unparseable_change(action_data);
        };
        if !self.has_character() {
            return Vec::new();
        }
        let (ObjectId(id), number) = (write.object_id, write.page_num);
        let text = &write.page_text;
        let success = is_page_text(text)
            && self
                .change_page(id, number, PageChange::Write { text })
                .await;
        let response = protocol::encode_message(&WritingBookModifyPageResponse {
            book_id: write.object_id,
            page_number: number.cast_unsigned(),
            success,
        });
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::WritingBookModifyPageResponse as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &response);
        if !success {
            outputs.extend(self.explain_refusal(id));
        }
        outputs
    }

    /// Remove a page. The client sends this when the player turns away from a
    /// page of their own that's empty.
    pub(super) async fn handle_remove_page(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(remove) = parse::<WritingBookDeletePage>(action_data) else {
            return self.log_unparseable_change(action_data);
        };
        if !self.has_character() {
            return Vec::new();
        }
        let (ObjectId(id), number) = (remove.object_id, remove.page_num);
        let success = self.change_page(id, number, PageChange::Remove).await;
        let response = protocol::encode_message(&WritingBookDeletePageResponse {
            book_id: remove.object_id,
            page_number: number.cast_unsigned(),
            success,
        });
        let (character_id, _) = self.actor_identity();
        let event = GameEvent::WritingBookDeletePageResponse as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &response);
        if !success {
            outputs.extend(self.explain_refusal(id));
        }
        outputs
    }

    /// The client doesn't tell the player that a change to a book failed. If that's
    /// because of a trade, they can do something about it.
    fn explain_refusal(&mut self, id: u32) -> Vec<Vec<u8>> {
        if !self.is_traded(id) {
            return Vec::new();
        }
        self.build_status("You can't change a book that you offer in a trade.")
    }

    fn log_unparseable_change(&self, action_data: &[u8]) -> Vec<Vec<u8>> {
        self.log(&format!(
            "UNPARSEABLE_PAGE_CHANGE size={}",
            action_data.len()
        ));
        Vec::new()
    }

    /// Change a page that the player wrote, in a book that they carry. Returns
    /// whether it's as they want it now.
    ///
    /// TODO: Retail had books in which anyone could change every page.
    async fn change_page(&mut self, id: u32, number: i32, change: PageChange<'_>) -> bool {
        // Otherwise the page could be another one by the time that this is stored.
        let Some(_locks) = self.lock_items(None).await else {
            return false;
        };
        let Some(book) = self.book_to_change(id).await else {
            return false;
        };
        let Ok(number) = u32::try_from(number) else {
            return false;
        };
        let (character_id, _) = self.actor_identity();
        let page = book.pages.get(number as usize);
        let page = page.filter(|page| page.author_id == Some(character_id));
        let Some(page) = page.filter(|_| book.is_writable) else {
            return false;
        };
        if matches!(change, PageChange::Write { text } if text == page.text) {
            return true;
        }
        // The other player agrees to a book as it is. Empty pages can still go, as the
        // client doesn't notice if they stay, and would write on the wrong one.
        let is_blank = matches!(change, PageChange::Remove) && page.text.is_empty();
        if self.is_traded(id) && !is_blank {
            return false;
        }
        if let PageChange::Write { .. } = change {
            // Removing pages isn't limited for the same reason, but there can't be
            // more of that than of adding them.
            if !self.flow.page_changes.allow((self.now_fn)(), "") {
                return false;
            }
        }
        let is_stored = self.store_page(character_id, id, number, change).await;
        if is_stored {
            // It only counts as a change. Otherwise, writing quickly would use up what
            // can be read, and then text would be lost.
            self.flow.book_reads.give_back("");
        }
        is_stored
    }

    /// The book that a player wants to change, if they carry it.
    async fn book_to_change(&mut self, id: u32) -> Option<Book> {
        if !self.has_character() || !self.flow.book_reads.allow((self.now_fn)(), "") {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        self.find_book(character_id, id).await.ok().flatten()
    }

    /// Returns whether it's stored.
    async fn store_page(&self, owner: u32, id: u32, number: u32, change: PageChange<'_>) -> bool {
        match self.store.change_page(owner, id, number, change).await {
            Ok(changed) => changed,
            Err(err) => {
                self.log(&format!("STORE_ERROR change_page({id}, {number}): {err}"));
                false
            }
        }
    }

    /// `None` if it isn't a book, or the character doesn't have it.
    async fn find_book(&self, character_id: u32, id: u32) -> Result<Option<Book>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return Ok(None);
        }
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        match inventory.items().iter().find(|item| item.id == id) {
            Some(item) => self.load_book(id, &item.stack.definition).await,
            None => Ok(None),
        }
    }

    /// What's in the item with this ID. `None` if that kind of item isn't a book.
    ///
    /// A book that comes with text is full, as retail's guide was. Otherwise the
    /// client would turn to a blank page after the last one, and try to add it.
    pub(super) async fn load_book(
        &self,
        id: u32,
        definition: &Definition,
    ) -> Result<Option<Book>, WeenieError> {
        let Some(max_pages) = definition.max_pages else {
            return Ok(None);
        };
        let failed = |what, err| {
            self.log(&format!("STORE_ERROR {what}: {err}"));
            WeenieError::ActionCancelled
        };
        let class = definition.class;
        let fixed = self.store.book_pages(class).await;
        let mut fixed = fixed.map_err(|err| failed(format!("book_pages({class})"), err))?;
        fixed.truncate(max_pages.into());
        if !fixed.is_empty() {
            return Ok(Some(Book {
                max_pages: fixed.len() as u32,
                pages: fixed,
                is_writable: false,
            }));
        }
        // What vendors sell isn't an item yet, so nobody wrote in it.
        let pages = match is_item_id(id) {
            true => self.store.item_pages(id).await,
            false => Ok(Vec::new()),
        };
        Ok(Some(Book {
            max_pages: max_pages.into(),
            pages: pages.map_err(|err| failed(format!("item_pages({id})"), err))?,
            // What's on a stack would be lost when it's merged with another.
            is_writable: definition.max_stack == 1,
        }))
    }
}
