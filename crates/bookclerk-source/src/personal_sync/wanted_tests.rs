//! The wishlist sync against an in-memory library and a reading tracker
//! that keeps its shelves in memory.
// Test code: a failed setup step is the test failing.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::unimplemented)]

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use bookclerk_library::{
    LibraryStore, NewBook, NewTitleRequest, RequestStatus, SourceScope, TitleRequestRecord,
    UserRole,
};
use bookclerk_plugin_abi::{
    Identifier, IdentifierScheme, PersonalMatch, PersonalStateChange, PersonalStateEntry,
    PersonalWriteOutcome, PersonalWriteStatus, ReadPersonalStateResult, ReadingStatus, WantedTitle,
    WantedTitles,
};

use super::SHELF;
use crate::traits::{ContentSource, PortalAuthMode};
use crate::{
    sync_first_wanted_titles, sync_personal_state, PersonalStateQuery, PersonalStateSupport,
    PersonalSyncSummary, PersonalWriteReply, Result, SourceAccount, SourceBrand, SourceError,
};

/// A time after every change a test makes in the library, unix
/// milliseconds.
const LATER: u64 = 32_503_680_000_000;

/// A reading tracker: books by id, and the shelf each is on.
#[derive(Default)]
struct Tracker {
    /// The tracker is a store that knows its titles by product id and
    /// keeps no shelf but the want-to-read list, as Audible does.
    by_product: bool,
    /// How often its list was read.
    lists: Mutex<usize>,
    /// The ASIN of each book the tracker knows, by its id.
    books: BTreeMap<String, String>,
    /// The shelf and change time of each shelved book, by its id.
    shelves: Mutex<BTreeMap<String, (ReadingStatus, u64)>>,
    /// Books its want-to-read list leaves out though they are on it.
    left_out: Mutex<Vec<String>>,
    /// The status every write gets; `None` applies it.
    answer: Mutex<Option<PersonalWriteStatus>>,
    /// Stop the next write after this many changes.
    stop_after: Mutex<Option<usize>>,
    /// That stop asks the sync to slow down.
    slow_down: Mutex<bool>,
    /// Every shelf written, as `(book, shelf)`.
    writes: Mutex<Vec<(String, ReadingStatus)>>,
    /// A wish its patron cancels in this library while the store is asked
    /// for a shelf, once.
    cancel_in_read: Mutex<Option<(LibraryStore, String)>>,
    /// The same, after a write reached the store and before it answers.
    cancel_in_write: Mutex<Option<(LibraryStore, String)>>,
}

/// Cancels the wish `slot` holds, if any, and empties it.
async fn cancel_from(slot: &Mutex<Option<(LibraryStore, String)>>) {
    let taken = slot.lock().unwrap().take();
    if let Some((store, uuid)) = taken {
        store
            .update_title_request_status(
                &uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
    }
}

impl Tracker {
    /// A tracker that knows book `n` by ASIN `B0TRACK00n`, for one to four.
    fn new() -> Self {
        Self {
            books: (1..=4)
                .map(|n| (n.to_string(), format!("B0TRACK00{n}")))
                .collect(),
            ..Self::default()
        }
    }

    /// Puts `book` on `shelf` at `at` (unix milliseconds), as its patron
    /// does; `None` takes it off.
    fn shelve(&self, book: &str, shelf: Option<ReadingStatus>, at: u64) {
        let mut shelves = self.shelves.lock().unwrap();
        match shelf {
            Some(shelf) => shelves.insert(book.into(), (shelf, at)),
            None => shelves.remove(book),
        };
    }

    /// The books on the want-to-read shelf.
    fn wanted(&self) -> Vec<String> {
        let shelves = self.shelves.lock().unwrap();
        shelves
            .iter()
            .filter(|(_, (shelf, _))| *shelf == ReadingStatus::WantToRead)
            .map(|(book, _)| book.clone())
            .collect()
    }
}

#[async_trait]
impl ContentSource for Tracker {
    fn id(&self) -> &str {
        "tracker"
    }

    fn plugin_key(&self) -> &str {
        "tracker"
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        None
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: "tracker",
            name: "Tracker",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    fn personal_state_support(&self) -> PersonalStateSupport {
        PersonalStateSupport {
            reads: SHELF,
            writes: SHELF,
            matching: if self.by_product {
                PersonalMatch::Products
            } else {
                PersonalMatch::Identifiers
            },
            wanted_titles: true,
            ..PersonalStateSupport::default()
        }
    }

    async fn read_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        query: &PersonalStateQuery,
    ) -> Result<Option<ReadPersonalStateResult>> {
        cancel_from(&self.cancel_in_read).await;
        let shelves = self.shelves.lock().unwrap();
        let entries = query
            .titles
            .iter()
            .filter_map(|title| {
                let book = if title.store_ref.is_empty() {
                    let named = |asin: &String| title.identifiers.iter().any(|i| i.value == *asin);
                    self.books.iter().find(|(_, asin)| named(asin))?.0.clone()
                } else {
                    title.store_ref.clone()
                };
                let (shelf, at) = shelves
                    .get(&book)
                    .copied()
                    .map_or((ReadingStatus::None, None), |(shelf, at)| (shelf, Some(at)));
                Some(PersonalStateEntry {
                    product_id: title.product_id.clone(),
                    store_ref: Some(book),
                    reading_status: shelf,
                    reading_status_changed_at_unix_ms: at,
                    ..PersonalStateEntry::default()
                })
            })
            .collect();
        Ok(Some(ReadPersonalStateResult {
            entries,
            ..ReadPersonalStateResult::default()
        }))
    }

    async fn write_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        changes: &[PersonalStateChange],
    ) -> Result<PersonalWriteReply> {
        let answer = *self.answer.lock().unwrap();
        let stop_after = self.stop_after.lock().unwrap().take();
        let mut outcomes = Vec::new();
        for change in changes.iter().take(stop_after.unwrap_or(usize::MAX)) {
            let book = change.entry.store_ref.clone().unwrap();
            let shelf = change.entry.reading_status;
            self.writes.lock().unwrap().push((book.clone(), shelf));
            if answer.is_none() {
                self.shelve(&book, (shelf != ReadingStatus::None).then_some(shelf), 1);
            }
            outcomes.push(PersonalWriteOutcome {
                product_id: change.entry.product_id.clone(),
                status: answer.unwrap_or(PersonalWriteStatus::Applied),
                code: None,
                message: None,
            });
        }
        cancel_from(&self.cancel_in_write).await;
        Ok(PersonalWriteReply {
            outcomes,
            stop: stop_after.map(|_| {
                if *self.slow_down.lock().unwrap() {
                    SourceError::RateLimited(Some(std::time::Duration::from_millis(1)))
                } else {
                    SourceError::Api("the tracker stopped".into())
                }
            }),
        })
    }

    async fn list_wanted_titles(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _cursor: &str,
    ) -> Result<Option<WantedTitles>> {
        *self.lists.lock().unwrap() += 1;
        let left_out = self.left_out.lock().unwrap().clone();
        Ok(Some(WantedTitles {
            titles: self
                .wanted()
                .into_iter()
                .filter(|book| !left_out.contains(book))
                .map(|book| WantedTitle {
                    title: format!("Book {book}"),
                    authors: vec!["Jess Marlow".into()],
                    identifiers: vec![Identifier {
                        scheme: IdentifierScheme::Asin,
                        value: self.books[&book].clone(),
                        marketplace: None,
                    }],
                    store_ref: book,
                    ..WantedTitle::default()
                })
                .collect(),
            ..WantedTitles::default()
        }))
    }

    async fn login(
        &self,
        _scope: &SourceScope,
        _opts: crate::LoginOptions,
    ) -> Result<SourceAccount> {
        unimplemented!("tracker stub")
    }

    async fn list_accounts(&self, _scope: &SourceScope) -> Result<Vec<SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &SourceScope,
        _opts: crate::ScanOptions,
    ) -> Result<crate::ScanSummary> {
        Ok(crate::ScanSummary::default())
    }

    async fn fetch_title(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &crate::FetchOptions,
    ) -> Result<crate::SourceFetch> {
        unimplemented!("tracker stub")
    }
}

/// A library, Riley's portal identity in it, and the tracker their account
/// is linked to.
struct Setup {
    /// The library.
    store: LibraryStore,
    /// The identity Riley's wishes belong to.
    identity: i64,
    /// The tracker.
    tracker: Tracker,
}

impl Setup {
    /// An empty library with Riley's tracker account linked.
    async fn new() -> Self {
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite");
        bookclerk_library::apply_host_schema(&db)
            .await
            .expect("schema");
        let store = LibraryStore::from_connection(db);
        let user = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        store
            .upsert_account("tracker", "riley", "us", None, true, "tracker")
            .await
            .unwrap();
        let identity = store
            .ensure_local_portal_identity(user, Some("Riley"))
            .await
            .unwrap()
            .id;
        store
            .link_account(identity, "tracker", "riley", "tracker")
            .await
            .unwrap();
        Self {
            store,
            identity,
            tracker: Tracker::new(),
        }
    }

    /// Syncs the account: everything, or one work.
    async fn try_sync(&self, work: Option<&str>) -> Result<PersonalSyncSummary> {
        let scope = crate::source_scope(&self.store, &self.tracker);
        sync_personal_state(&self.store, &self.tracker, &scope, "riley", work).await
    }

    /// Syncs the whole account.
    async fn sync(&self) -> PersonalSyncSummary {
        self.try_sync(None).await.unwrap()
    }

    /// Wishes for book `n` of the tracker here.
    async fn wish(&self, n: usize) -> TitleRequestRecord {
        self.wish_asin(n, Some(format!("B0TRACK00{n}"))).await
    }

    /// Wishes for "Book `n`" here, with this ASIN.
    async fn wish_asin(&self, n: usize, asin: Option<String>) -> TitleRequestRecord {
        self.store
            .create_title_request(&NewTitleRequest {
                uuid: None,
                identity_id: Some(self.identity),
                title: format!("Book {n}"),
                authors: Some("Jess Marlow".into()),
                asin,
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap()
    }

    /// Riley's open wishes.
    async fn wishes(&self) -> Vec<TitleRequestRecord> {
        let mut wishes = self.store.list_wishlist(Some(self.identity)).await.unwrap();
        wishes.sort_by(|a, b| a.title.cmp(&b.title));
        wishes
    }

    /// The titles of Riley's open wishes.
    async fn titles(&self) -> Vec<String> {
        self.wishes().await.into_iter().map(|w| w.title).collect()
    }

    /// Puts book 1, which Riley wishes for, in the library.
    async fn acquire_book_one(&self) {
        self.store
            .upsert_account("audible", "riley-acct", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = NewBook::minimal("B0TRACK001", "riley-acct", "us", "Book 1");
        book.length_minutes = Some(600);
        self.store.upsert_book(&book).await.unwrap();
        let work = self.wishes().await[0].work_id.clone();
        let held = self.store.held_works(&[work]).await.unwrap();
        assert_eq!(held.len(), 1);
    }

    /// Takes back the wish for "Book `n`" here.
    async fn unwish(&self, n: usize) -> TitleRequestRecord {
        let title = format!("Book {n}");
        let wish = self
            .wishes()
            .await
            .into_iter()
            .find(|w| w.title == title)
            .unwrap();
        self.store
            .update_title_request_status(
                &wish.uuid,
                RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        wish
    }
}

/// The first sync joins both lists, and a second one changes nothing.
#[tokio::test]
async fn the_first_sync_joins_both_lists() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.wish(2).await;
    s.tracker.shelve("2", Some(ReadingStatus::WantToRead), 5);
    s.tracker.shelve("3", Some(ReadingStatus::WantToRead), 5);
    let first = s.sync().await;
    assert_eq!((first.wished, first.applied, first.unwished), (1, 1, 0));
    assert_eq!(s.titles().await, ["Book 1", "Book 2", "Book 3"]);
    assert_eq!(s.tracker.wanted(), ["1", "2", "3"]);
    let again = s.sync().await;
    assert_eq!((again.wished, again.pushed, again.unwished), (0, 0, 0));
    assert_eq!(s.tracker.writes.lock().unwrap().len(), 1);
}

/// A removal on either side is carried to the other, and adding the title
/// again brings it back on both.
#[tokio::test]
async fn a_removal_on_either_side_reaches_the_other() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.wish(2).await;
    s.sync().await;
    assert_eq!(s.tracker.wanted(), ["1", "2"]);

    s.unwish(1).await;
    s.tracker.shelve("2", None, 0);
    let synced = s.sync().await;
    assert_eq!((synced.applied, synced.unwished), (1, 1));
    assert!(s.titles().await.is_empty());
    assert!(s.tracker.wanted().is_empty());

    s.wish(1).await;
    s.tracker.shelve("2", Some(ReadingStatus::WantToRead), 5);
    s.sync().await;
    assert_eq!(s.titles().await, ["Book 1", "Book 2"]);
    assert_eq!(s.tracker.wanted(), ["1", "2"]);
}

/// When a wish was taken back here and the store's side changed too, the
/// later change wins.
#[tokio::test]
async fn the_later_change_wins() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.wish(2).await;
    s.sync().await;
    s.unwish(1).await;
    s.unwish(2).await;
    s.tracker.shelve("1", Some(ReadingStatus::WantToRead), 5);
    s.tracker
        .shelve("2", Some(ReadingStatus::WantToRead), LATER);
    let synced = s.sync().await;
    assert_eq!((synced.applied, synced.wished), (1, 1));
    assert_eq!(s.titles().await, ["Book 2"]);
    assert_eq!(s.tracker.wanted(), ["2"]);
    // Settled: nothing goes back and forth.
    let again = s.sync().await;
    assert_eq!((again.pushed, again.wished, again.unwished), (0, 0, 0));
}

/// A book moved to another shelf at the store is no longer wanted; one
/// already on another shelf stays there when it is wished for here.
#[tokio::test]
async fn other_shelves_are_the_patrons() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.tracker.shelve("2", Some(ReadingStatus::Read), 5);
    s.wish(2).await;
    s.sync().await;
    assert_eq!(s.tracker.wanted(), ["1"]);
    s.tracker.shelve("1", Some(ReadingStatus::Reading), 6);
    assert_eq!(s.sync().await.unwished, 1);
    assert_eq!(s.titles().await, ["Book 2"]);

    // Taken back here, it is not taken off the shelf it is on.
    s.unwish(2).await;
    assert_eq!(s.sync().await.pushed, 0);
    let shelves = s.tracker.shelves.lock().unwrap().clone();
    assert_eq!(shelves["1"].0, ReadingStatus::Reading);
    assert_eq!(shelves["2"].0, ReadingStatus::Read);
}

/// A book the library acquires stays on the store's list and its wish as it
/// was, whichever side changes afterwards.
#[tokio::test]
async fn an_acquired_book_stays_on_the_list() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.sync().await;
    s.acquire_book_one().await;
    let synced = s.sync().await;
    assert_eq!((synced.pushed, synced.unwished), (0, 0));
    assert_eq!(s.tracker.wanted(), ["1"]);
    s.tracker.shelve("1", Some(ReadingStatus::Read), 6);
    assert_eq!(s.sync().await.unwished, 0);
    assert_eq!(s.titles().await, ["Book 1"]);
}

/// Taking back the wish for a book the library acquired clears the wishlist
/// and leaves the book on the store's list.
#[tokio::test]
async fn an_acquired_books_wish_is_taken_back_here_alone() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.sync().await;
    s.acquire_book_one().await;
    s.unwish(1).await;
    assert_eq!(s.sync().await.pushed, 0);
    let again = s.sync().await;
    assert_eq!((again.pushed, again.wished), (0, 0));
    assert!(s.titles().await.is_empty());
    assert_eq!(s.tracker.wanted(), ["1"]);
}

/// A title the store's list leaves out, though it is still on the shelf,
/// keeps its wish.
#[tokio::test]
async fn a_title_the_list_left_out_keeps_its_wish() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.sync().await;
    s.tracker.left_out.lock().unwrap().push("1".into());
    assert_eq!(s.sync().await.unwished, 0);
    assert_eq!(s.titles().await, ["Book 1"]);
}

/// A sync of one work carries that work's wish alone.
#[tokio::test]
async fn a_sync_of_one_work_carries_its_wish() {
    let s = Setup::new().await;
    let one = s.wish(1).await;
    s.wish(2).await;
    s.try_sync(Some(&one.work_id)).await.unwrap();
    assert_eq!(s.tracker.wanted(), ["1"]);
    s.unwish(1).await;
    s.unwish(2).await;
    s.try_sync(Some(&one.work_id)).await.unwrap();
    assert!(s.tracker.wanted().is_empty());

    // It has no list to take a later change from: that waits.
    s.wish(3).await;
    s.sync().await;
    let three = s.unwish(3).await;
    s.tracker
        .shelve("3", Some(ReadingStatus::WantToRead), LATER);
    s.try_sync(Some(&three.work_id)).await.unwrap();
    assert_eq!(s.tracker.wanted(), ["3"]);
    assert_eq!(s.sync().await.wished, 1);
}

/// A refused change is not sent again and undoes nothing; a failed one is.
#[tokio::test]
async fn refused_changes_rest_and_failed_ones_are_sent_again() {
    let s = Setup::new().await;
    s.wish(1).await;
    // No identifier, or none the store knows: it stays here.
    s.wish_asin(8, None).await;
    s.wish_asin(9, Some("B0UNKNOWN9".into())).await;
    *s.tracker.answer.lock().unwrap() = Some(PersonalWriteStatus::Failed);
    assert_eq!(s.sync().await.failed, 1);
    let status = s
        .store
        .personal_sync_status("tracker", "riley")
        .await
        .unwrap();
    assert!(status.last_error.is_some());
    *s.tracker.answer.lock().unwrap() = Some(PersonalWriteStatus::Refused);
    assert_eq!(s.sync().await.refused, 1);
    *s.tracker.answer.lock().unwrap() = None;
    let rested = s.sync().await;
    assert_eq!((rested.pushed, rested.unwished), (0, 0));
    assert_eq!(s.titles().await, ["Book 1", "Book 8", "Book 9"]);

    // Taking the wish back and making it again is a new change.
    s.unwish(1).await;
    s.sync().await;
    s.wish(1).await;
    assert_eq!(s.sync().await.applied, 1);
    // A refused removal leaves the store's list and the wishlist apart.
    s.unwish(1).await;
    *s.tracker.answer.lock().unwrap() = Some(PersonalWriteStatus::Refused);
    assert_eq!(s.sync().await.refused, 1);
    let rested = s.sync().await;
    assert_eq!((rested.pushed, rested.wished), (0, 0));
    assert_eq!(s.tracker.wanted(), ["1"]);
}

/// A store that stops part-way keeps what it answered; the rest goes with
/// the next run.
#[tokio::test]
async fn a_stop_part_way_keeps_the_answers() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.wish(2).await;
    *s.tracker.stop_after.lock().unwrap() = Some(1);
    assert!(s.try_sync(None).await.is_err());
    assert_eq!(s.tracker.wanted().len(), 1);
    assert_eq!(s.sync().await.applied, 1);
    assert_eq!(s.tracker.wanted(), ["1", "2"]);
    assert_eq!(s.tracker.writes.lock().unwrap().len(), 2);
}

/// A store that asks the sync to slow down part-way gets the rest in the
/// same run, and nothing twice.
#[tokio::test]
async fn a_slow_down_part_way_sends_the_rest_after_the_wait() {
    let s = Setup::new().await;
    s.wish(1).await;
    s.wish(2).await;
    *s.tracker.stop_after.lock().unwrap() = Some(1);
    *s.tracker.slow_down.lock().unwrap() = true;
    let synced = s.sync().await;
    assert_eq!((synced.pushed, synced.applied, synced.failed), (2, 2, 0));
    assert_eq!(s.tracker.wanted(), ["1", "2"]);
    assert_eq!(s.tracker.writes.lock().unwrap().len(), 2);
}

/// A wish cancelled while the store is asked for its shelf is never sent.
#[tokio::test]
async fn a_wish_cancelled_before_its_write_is_not_sent() {
    let s = Setup::new().await;
    let wish = s.wish(1).await;
    s.wish(2).await;
    *s.tracker.cancel_in_read.lock().unwrap() = Some((s.store.clone(), wish.uuid));
    let synced = s.sync().await;
    assert_eq!((synced.pushed, synced.applied), (1, 1));
    assert_eq!(s.tracker.wanted(), ["2"]);
    s.sync().await;
    assert_eq!(s.titles().await, ["Book 2"]);
    assert_eq!(s.tracker.wanted(), ["2"]);
}

/// A wish cancelled while its write is under way comes off the store's list
/// in the same run, also when the store stops part-way, and stays cancelled.
#[tokio::test]
async fn a_wish_cancelled_during_its_write_comes_off_again() {
    for stops in [false, true] {
        let s = Setup::new().await;
        let wish = s.wish(1).await;
        *s.tracker.cancel_in_write.lock().unwrap() = Some((s.store.clone(), wish.uuid));
        *s.tracker.stop_after.lock().unwrap() = stops.then_some(1);
        assert_eq!(s.try_sync(None).await.is_err(), stops);
        assert!(s.tracker.wanted().is_empty());
        assert_eq!(
            *s.tracker.writes.lock().unwrap(),
            [
                ("1".into(), ReadingStatus::WantToRead),
                ("1".into(), ReadingStatus::None)
            ]
        );
        s.sync().await;
        assert!(s.titles().await.is_empty());
        assert!(s.tracker.wanted().is_empty());
    }
}

/// A store that knows its titles by product id and keeps no other shelf
/// has its list and the wishlist joined both ways too: a wish is for a
/// title its account does not hold, so it is found by its identifiers.
#[tokio::test]
async fn a_store_matched_by_product_id_syncs_its_list_both_ways() {
    let mut s = Setup::new().await;
    s.tracker.by_product = true;
    s.wish(1).await;
    s.tracker.shelve("2", Some(ReadingStatus::WantToRead), 5);
    s.tracker.shelve("3", Some(ReadingStatus::WantToRead), 5);
    s.sync().await;
    assert_eq!(s.titles().await, ["Book 1", "Book 2", "Book 3"]);
    assert_eq!(s.tracker.wanted(), ["1", "2", "3"]);

    // Taken off on either side, it goes on the other; one the list merely
    // leaves out stays.
    s.tracker.shelve("2", None, 0);
    s.unwish(3).await;
    s.tracker.left_out.lock().unwrap().push("1".into());
    s.sync().await;
    assert_eq!(s.titles().await, ["Book 1"]);
    assert_eq!(s.tracker.wanted(), ["1"]);
}

/// Before its first scan an account's list reaches the wishlist at once;
/// after a full sync the run after the scan does it, so the list is not
/// read twice each time.
#[tokio::test]
async fn the_list_is_synced_before_the_first_scan_only() {
    let s = Setup::new().await;
    s.tracker.shelve("2", Some(ReadingStatus::WantToRead), 5);
    let scope = crate::source_scope(&s.store, &s.tracker);
    let first = sync_first_wanted_titles(&s.store, &s.tracker, &scope, "riley")
        .await
        .unwrap();
    assert_eq!((first.wished, first.skipped), (1, None));
    assert_eq!(s.titles().await, ["Book 2"]);
    let status = s
        .store
        .personal_sync_status("tracker", "riley")
        .await
        .unwrap();
    assert!(status.pulled_at.is_none(), "the full sync is still to come");

    s.sync().await;
    let reads = *s.tracker.lists.lock().unwrap();
    let later = sync_first_wanted_titles(&s.store, &s.tracker, &scope, "riley")
        .await
        .unwrap();
    assert!(later.skipped.is_some());
    assert_eq!(*s.tracker.lists.lock().unwrap(), reads);
}

/// An account whose sync is off keeps its list to itself.
#[tokio::test]
async fn a_list_is_not_read_before_a_scan_while_sync_is_off() {
    let s = Setup::new().await;
    s.tracker.shelve("2", Some(ReadingStatus::WantToRead), 5);
    s.store
        .set_personal_sync_enabled("tracker", "riley", false)
        .await
        .unwrap();
    let scope = crate::source_scope(&s.store, &s.tracker);
    let run = sync_first_wanted_titles(&s.store, &s.tracker, &scope, "riley")
        .await
        .unwrap();
    assert!(run.skipped.is_some());
    assert_eq!(*s.tracker.lists.lock().unwrap(), 0);
    assert!(s.titles().await.is_empty());
}
