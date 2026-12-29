//! The sync engine against an in-memory library and a scripted store.
// Test code: a failed setup step is the test failing.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::unimplemented)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bookclerk_library::{
    FieldEdit, LibraryStore, ReadingShelf, Review, SourceScope, UserRole, UserStateEdit,
};
use bookclerk_plugin_abi::{
    FinishedState, IdentifierScheme, PersonalFields, PersonalMatch, PersonalStateChange,
    PersonalStateEntry, PersonalWriteOutcome, PersonalWriteStatus, RatingScale, RatingScaleKind,
    ReadPersonalStateResult, ReadingStatus, WantedTitle, WantedTitles,
};

use super::{sync_personal_state, sync_personal_state_before_play};
use crate::traits::{ContentSource, PortalAuthMode};
use crate::{
    PersonalStateQuery, PersonalStateSupport, PersonalWriteReply, Result, SourceAccount,
    SourceBrand, SourceError,
};

/// The scripted store's brand.
const BRAND: SourceBrand = SourceBrand {
    id: "audible",
    name: "Audible",
    bg: "#000000",
    fg: "#ffffff",
    accent: "#111111",
    icon_url: "https://example.invalid/icon",
};

/// Every personal-state field.
const ALL: PersonalFields = PersonalFields {
    position: true,
    finished: true,
    ratings: true,
    review: true,
    reading_status: true,
    reading_dates: true,
};

/// What the scripted store holds and saw.
#[derive(Default)]
struct StoreState {
    /// Entries the store answers, by product id.
    entries: Vec<PersonalStateEntry>,
    /// Entries per page; 0 answers everything on one page.
    page_size: usize,
    /// The status every write gets.
    status: Option<PersonalWriteStatus>,
    /// Stop these write batches part-way: how many changes each answers
    /// and the error it stops with, first batch first.
    stops: std::collections::VecDeque<(usize, SourceError)>,
    /// Refuse every change that carries a review.
    refuse_reviews: bool,
    /// Fail reads with this many rate limits first.
    fail_reads: bool,
    /// Fail every read from the one with this index on (0 is the first).
    fail_reads_from: Option<usize>,
    /// Every read query.
    reads: Vec<PersonalStateQuery>,
    /// Every write batch.
    writes: Vec<Vec<PersonalStateChange>>,
    /// Answer every read page with another cursor and a token, never
    /// ending.
    endless: bool,
    /// Fail the write batch with this index (0 is the first).
    fail_write_batch: Option<usize>,
    /// A patron's change to make here while the store is read, once.
    during_read: Option<(LibraryStore, DuringRead)>,
    /// The titles on the account's want-to-read list.
    wanted: Vec<WantedTitle>,
    /// Want-to-read titles per page; 0 answers everything on one page.
    wanted_page_size: usize,
    /// Fail the want-to-read page that starts at this position.
    fail_wanted_at: Option<usize>,
    /// Every want-to-read cursor asked for.
    wanted_reads: Vec<String>,
}

/// A change a patron makes here while a sync reads the store.
enum DuringRead {
    /// Switch the account's sync off.
    SwitchOff,
    /// Untick "Also post on the store" on this patron's review of this
    /// work.
    WithdrawReview(i64, String),
}

/// A storefront that keeps personal state in memory.
struct Scripted {
    /// The fields the store declares.
    support: PersonalStateSupport,
    /// What the store holds and saw, shared with the test.
    state: Arc<Mutex<StoreState>>,
}

#[async_trait]
impl ContentSource for Scripted {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        "audible"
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
        BRAND
    }

    fn personal_state_support(&self) -> PersonalStateSupport {
        self.support.clone()
    }

    async fn read_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        query: &PersonalStateQuery,
    ) -> Result<Option<ReadPersonalStateResult>> {
        let during = self.state.lock().unwrap().during_read.take();
        match during {
            Some((library, DuringRead::SwitchOff)) => {
                library
                    .set_personal_sync_enabled("audible", "riley-acct", false)
                    .await
                    .unwrap();
            }
            Some((library, DuringRead::WithdrawReview(user, work))) => {
                let review = library.user_review(user, &work).await.unwrap().unwrap();
                library
                    .write_user_review(user, &work, Some(&review.review), Some(false))
                    .await
                    .unwrap();
            }
            None => {}
        }
        let mut state = self.state.lock().unwrap();
        state.reads.push(query.clone());
        if state.endless {
            let next = state.reads.len().to_string();
            return Ok(Some(ReadPersonalStateResult {
                entries: Vec::new(),
                next_cursor: next,
                sync_token: "tok-partial".into(),
                refreshed_credentials: None,
            }));
        }
        let failing = state
            .fail_reads_from
            .is_some_and(|at| state.reads.len() > at);
        if state.fail_reads || failing {
            return Err(SourceError::Other(anyhow::anyhow!("store unavailable")));
        }
        let asked: Vec<PersonalStateEntry> = state
            .entries
            .iter()
            .filter(|e| query.product_ids.contains(&e.product_id))
            .cloned()
            .collect();
        let start: usize = query.cursor.parse().unwrap_or(0);
        let size = if state.page_size == 0 {
            asked.len().max(1)
        } else {
            state.page_size
        };
        let end = (start + size).min(asked.len());
        let next_cursor = if end < asked.len() {
            end.to_string()
        } else {
            String::new()
        };
        Ok(Some(ReadPersonalStateResult {
            entries: asked.get(start..end).unwrap_or_default().to_vec(),
            sync_token: if next_cursor.is_empty() {
                "tok-1".into()
            } else {
                String::new()
            },
            next_cursor,
            refreshed_credentials: None,
        }))
    }

    async fn write_personal_state(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        changes: &[PersonalStateChange],
    ) -> Result<PersonalWriteReply> {
        let mut state = self.state.lock().unwrap();
        state.writes.push(changes.to_vec());
        if state.fail_write_batch == Some(state.writes.len() - 1) {
            return Err(SourceError::Other(anyhow::anyhow!("store write failed")));
        }
        let status = state.status.unwrap_or(PersonalWriteStatus::Applied);
        let (answered, stop) = match state.stops.pop_front() {
            Some((answered, stop)) => (answered, Some(stop)),
            None => (changes.len(), None),
        };
        Ok(PersonalWriteReply {
            outcomes: changes
                .iter()
                .take(answered)
                .map(|change| PersonalWriteOutcome {
                    product_id: change.entry.product_id.clone(),
                    status: if state.refuse_reviews && change.fields.review {
                        PersonalWriteStatus::Refused
                    } else {
                        status
                    },
                    code: None,
                    message: None,
                })
                .collect(),
            stop,
        })
    }

    async fn list_wanted_titles(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        cursor: &str,
    ) -> Result<Option<WantedTitles>> {
        let mut state = self.state.lock().unwrap();
        state.wanted_reads.push(cursor.to_owned());
        let start: usize = cursor.parse().unwrap_or(0);
        if state.fail_wanted_at == Some(start) {
            return Err(SourceError::Other(anyhow::anyhow!("list unavailable")));
        }
        let end = match state.wanted_page_size {
            0 => state.wanted.len(),
            size => (start + size).min(state.wanted.len()),
        };
        Ok(Some(WantedTitles {
            titles: state.wanted[start..end].to_vec(),
            next_cursor: if end < state.wanted.len() {
                end.to_string()
            } else {
                String::new()
            },
            refreshed_credentials: None,
        }))
    }

    async fn login(
        &self,
        _scope: &SourceScope,
        _opts: crate::LoginOptions,
    ) -> Result<SourceAccount> {
        unimplemented!("personal-state stub")
    }

    async fn list_accounts(&self, _scope: &SourceScope) -> Result<Vec<SourceAccount>> {
        Ok(vec![SourceAccount {
            account_id: "riley-acct".into(),
            source: "audible".into(),
            marketplace: "us".into(),
            label: None,
            scan_enabled: true,
        }])
    }

    async fn scan(
        &self,
        _scope: &SourceScope,
        _opts: crate::ScanOptions,
    ) -> Result<crate::ScanSummary> {
        Ok(crate::ScanSummary {
            accounts: 1,
            ..crate::ScanSummary::default()
        })
    }

    async fn fetch_title(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &crate::FetchOptions,
    ) -> Result<crate::SourceFetch> {
        unimplemented!("personal-state stub")
    }
}

/// A library where Riley's account holds `asins` (ten hours each);
/// answers the store, Riley and each title's work.
async fn library(asins: &[&str]) -> (LibraryStore, i64, Vec<String>) {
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
        .upsert_account("audible", "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user, Some("Riley"))
        .await
        .unwrap()
        .id;
    store
        .link_account(identity, "audible", "riley-acct", "audible")
        .await
        .unwrap();
    let mut works = Vec::new();
    for asin in asins {
        let mut book =
            bookclerk_library::NewBook::minimal(*asin, "riley-acct", "us", format!("Title {asin}"));
        book.length_minutes = Some(600);
        let record = store.upsert_book(&book).await.unwrap();
        works.push(
            store
                .work_of_holding(&record.holding_id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    (store, user, works)
}

/// A scripted store declaring `support`, and its shared state.
fn scripted(support: PersonalStateSupport) -> (Scripted, Arc<Mutex<StoreState>>) {
    let state = Arc::new(Mutex::new(StoreState::default()));
    (
        Scripted {
            support,
            state: Arc::clone(&state),
        },
        state,
    )
}

/// Reads and writes of every field, on Audible's whole stars with the
/// performance and the story rated apart.
fn full_support() -> PersonalStateSupport {
    PersonalStateSupport {
        reads: ALL,
        writes: ALL,
        rating_scale: RatingScale {
            kind: RatingScaleKind::WholeStars,
            steps: 0,
            dimensions: true,
        },
        ..PersonalStateSupport::default()
    }
}

/// The store's entry for `asin`: 20 minutes in, finished, four stars and
/// a review, each changed at 1,000 ms.
fn store_entry(asin: &str) -> PersonalStateEntry {
    PersonalStateEntry {
        product_id: asin.into(),
        position_ms: Some(1_200_000),
        position_changed_at_unix_ms: Some(1_000),
        runtime_ms: Some(36_000_000),
        finished: FinishedState::Finished,
        finished_changed_at_unix_ms: Some(1_000),
        rating_overall: Some(4),
        ratings_changed_at_unix_ms: Some(1_000),
        review_title: Some("Fine".into()),
        review_text: Some("A fine listen.".into()),
        review_changed_at_unix_ms: Some(1_000),
        ..PersonalStateEntry::default()
    }
}

/// The scripted store's scope over `library`.
fn scope(library: &LibraryStore, source: &Scripted) -> SourceScope {
    crate::traits::source_scope(library, source)
}

/// A first sync pulls the stores state then pushes a later edit.
#[tokio::test]
async fn a_first_sync_pulls_the_stores_state_then_pushes_a_later_edit() {
    let (library, user, works) = library(&["B0PS000001"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000001")];
    let scope = scope(&library, &source);

    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.titles, 1);
    assert_eq!(summary.pulled, 1);
    assert_eq!(summary.pushed, 0);
    let review = library.user_review(user, &works[0]).await.unwrap().unwrap();
    assert_eq!(review.review.text, "A fine listen.");
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.pulled_at.is_some() && status.last_error.is_none());

    // Riley rates it five stars here; the next sync sends only that.
    library
        .edit_user_title_state(
            user,
            &works[0],
            &UserStateEdit {
                rating_overall: FieldEdit::Set(5.0),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", Some(&works[0]))
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.applied), (1, 1));
    {
        let state = state.lock().unwrap();
        let change = &state.writes[0][0];
        assert!(change.fields.ratings && !change.fields.review);
        assert_eq!(change.entry.rating_overall, Some(5));
        assert_eq!(state.reads.last().unwrap().sync_token, "tok-1");
    }
    // Applied: nothing left to send.
    state.lock().unwrap().entries[0].rating_overall = Some(5);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pulled, summary.pushed), (0, 0));
}

/// Refused and failed writes are counted and only refusals settle.
#[tokio::test]
async fn refused_and_failed_writes_are_counted_and_only_refusals_settle() {
    let (library, user, works) = library(&["B0PS000002"]).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    library
        .write_user_review(
            user,
            &works[0],
            Some(&Review {
                title: None,
                text: "Mine.".into(),
            }),
            Some(true),
        )
        .await
        .unwrap();

    state.lock().unwrap().status = Some(PersonalWriteStatus::Failed);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.failed), (1, 1));
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("1 of 1")),
        "{status:?}"
    );
    assert!(status.pushed_at.is_none(), "a failed write is not a push");

    state.lock().unwrap().status = Some(PersonalWriteStatus::Refused);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(
        (summary.pushed, summary.refused),
        (1, 1),
        "a failure is retried"
    );
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.last_error.is_none() && status.pushed_at.is_some());

    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pushed, 0, "a refusal is not resent");
    assert_eq!(state.lock().unwrap().writes.len(), 2);
}

/// A refused change leaves the patron's value and the agreed one alone: the
/// store's old value never comes back over it, and the change goes out
/// again only once the patron changes it.
#[tokio::test]
async fn a_refused_change_keeps_the_patrons_value() {
    let (library, user, works) = library(&["B0PS000020"]).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    state.lock().unwrap().entries = vec![store_entry("B0PS000020")];
    let sync = || async {
        sync_personal_state(&library, &source, &scope, "riley-acct", None)
            .await
            .expect("sync")
    };
    assert_eq!(sync().await.pulled, 1);

    rate_all(&library, user, &works, 2.0).await;
    state.lock().unwrap().status = Some(PersonalWriteStatus::Refused);
    let summary = sync().await;
    assert_eq!((summary.pushed, summary.refused), (1, 1));
    let summary = sync().await;
    assert_eq!(
        (summary.pulled, summary.pushed),
        (0, 0),
        "neither overwritten nor sent again"
    );
    let title = &library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap()[0];
    assert_eq!(
        title.local.ratings.value.as_ref().and_then(|r| r.overall),
        Some(4),
        "the patron's two stars stay"
    );

    rate_all(&library, user, &works, 3.0).await;
    state.lock().unwrap().status = None;
    let summary = sync().await;
    assert_eq!((summary.pushed, summary.applied), (1, 1));
}

/// Saves and posts a review of `work`.
async fn review(library: &LibraryStore, user: i64, work: &str, text: &str) {
    let review = Review {
        title: None,
        text: text.into(),
    };
    library
        .write_user_review(user, work, Some(&review), Some(true))
        .await
        .unwrap();
}

/// A change refused as a whole goes out again a field at a time: what the
/// store takes is agreed, and only the refused field is held back.
#[tokio::test]
async fn a_refused_field_keeps_no_other_from_the_store() {
    let (library, user, works) = library(&["B0PS000027"]).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    rate_all(&library, user, &works, 2.0).await;
    review(&library, user, &works[0], "Mine.").await;
    state.lock().unwrap().refuse_reviews = true;
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(
        (summary.pushed, summary.applied, summary.refused),
        (1, 0, 1)
    );
    let sent: Vec<(bool, bool)> = state
        .lock()
        .unwrap()
        .writes
        .iter()
        .map(|batch| (batch[0].fields.ratings, batch[0].fields.review))
        .collect();
    assert_eq!(sent, vec![(true, true), (true, false), (false, true)]);
    let title = &library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap()[0];
    let baseline = title.baseline.as_ref().unwrap();
    assert!(baseline.ratings.is_some(), "the rating is agreed");
    assert!(baseline.review.is_none() && baseline.refused.review.is_some());
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pushed, 0);
}

/// Saves a listening position of `ms` in the first title's ten-hour
/// edition, as a player that knows its runtime reports it.
async fn listen_to(library: &LibraryStore, user: i64, ms: u64) {
    let title = &library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap()[0];
    let edit = bookclerk_library::EditionProgressEdit {
        position: Some(bookclerk_library::PlaybackMs::new(ms).unwrap()),
        duration: Some(bookclerk_library::PlaybackMs::new(36_020_000).unwrap()),
        finished: Some(false),
    };
    library
        .set_edition_progress(user, &title.edition_id, None, &edit)
        .await
        .unwrap();
}

/// Records a stored copy of the first title's edition that cut nothing from
/// the store's timeline, as an acquire does.
async fn hold_untrimmed_copy(library: &LibraryStore, user: i64) {
    let title = &library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap()[0];
    let owner = bookclerk_library::FileOwner::Edition(title.edition_id.clone());
    let writer = bookclerk_library::AcquireWriter::for_run();
    let role = bookclerk_library::FileRole::Audio;
    library
        .record_run_edition_file("local", "A/a.m4b", &owner, role, None, None, None, &writer)
        .await
        .unwrap();
    let cut = Some(bookclerk_library::CopyTimelineCut::default());
    assert!(library
        .set_written_file_origin("local", "A/a.m4b", &owner, &writer, &cut.into())
        .await
        .unwrap());
    library
        .set_copy_stored(
            &title.edition_id,
            "local",
            &bookclerk_library::CopyLabel::default(),
            "A/a.m4b",
        )
        .await
        .unwrap();
}

/// A title the store answers for without a position gets the patron's, but
/// one it leaves out does not.
#[tokio::test]
async fn a_first_position_goes_out_only_to_a_title_the_store_answered_for() {
    let (library, user, _works) = library(&["B0PS000021"]).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    hold_untrimmed_copy(&library, user).await;
    listen_to(&library, user, 900_000).await;

    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pushed, 0, "it may have a position there");

    state.lock().unwrap().entries = vec![PersonalStateEntry {
        product_id: "B0PS000021".into(),
        ..PersonalStateEntry::default()
    }];
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.applied), (1, 1));
    let sent = state.lock().unwrap().writes[0][0].clone();
    assert!(sent.fields.position);
    assert_eq!(sent.entry.position_ms, Some(900_000));
    assert_eq!(sent.entry.runtime_ms, Some(36_020_000));
}

/// A store that asks to slow down part-way gets only the unanswered
/// changes again; one that refuses the sign-in ends the run with the
/// answered ones settled.
#[tokio::test(start_paused = true)]
async fn a_batch_the_store_stopped_is_finished_after_the_wait() {
    let asins = ["B0PS000022", "B0PS000023", "B0PS000024"];
    let (library, user, works) = library(&asins).await;
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    rate_all(&library, user, &works, 4.0).await;
    state.lock().unwrap().stops = [(
        1,
        SourceError::RateLimited(Some(std::time::Duration::from_secs(7))),
    )]
    .into();
    let started = tokio::time::Instant::now();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pushed, summary.applied, summary.failed), (3, 3, 0));
    assert!(started.elapsed() >= std::time::Duration::from_secs(7));
    let sent: Vec<usize> = state.lock().unwrap().writes.iter().map(Vec::len).collect();
    assert_eq!(sent, vec![3, 2]);

    rate_all(&library, user, &works, 2.0).await;
    state.lock().unwrap().stops = [(1, SourceError::Auth("signed out".into()))].into();
    let err = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect_err("the run ends");
    assert!(matches!(err, SourceError::Auth(_)), "{err}");
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pushed, 2, "the saved change is not sent again");
}

/// Two products of one work settle on the store's newest value: it is
/// written here once and sent to the product that held the older one.
#[tokio::test]
async fn two_products_of_one_work_settle_on_the_newest_value() {
    let (library, user, _) = library(&[]).await;
    let mut works = Vec::new();
    for asin in ["B0PS000025", "B0PS000026"] {
        let mut book =
            bookclerk_library::NewBook::minimal(asin, "riley-acct", "us", "The Long Tide");
        book.authors = Some("Ada Quill".into());
        book.length_minutes = Some(600);
        let record = library.upsert_book(&book).await.unwrap();
        works.push(library.work_of_holding(&record.holding_id).await.unwrap());
    }
    assert_eq!(works[0], works[1], "one work, two products");
    let (source, state) = scripted(full_support());
    let scope = scope(&library, &source);
    let rated = |asin: &str, stars: u32, at: u64| PersonalStateEntry {
        product_id: asin.into(),
        rating_overall: Some(stars),
        ratings_changed_at_unix_ms: Some(at),
        ..PersonalStateEntry::default()
    };
    state.lock().unwrap().entries =
        vec![rated("B0PS000025", 2, 1_000), rated("B0PS000026", 5, 2_000)];
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pulled, summary.applied), (1, 1));
    let titles = library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap();
    assert_eq!(titles.len(), 2);
    assert_eq!(
        titles[0]
            .local
            .ratings
            .value
            .as_ref()
            .and_then(|r| r.overall),
        Some(10),
        "the newer five stars"
    );
    {
        let mut state = state.lock().unwrap();
        assert_eq!(state.writes.len(), 1);
        assert_eq!(state.writes[0].len(), 1);
        assert_eq!(state.writes[0][0].entry.product_id, "B0PS000025");
        assert_eq!(state.writes[0][0].entry.rating_overall, Some(5));
        state.entries[0] = rated("B0PS000025", 5, 3_000);
    }
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!((summary.pulled, summary.pushed), (0, 0), "settled");
}

/// Reads follow the stores pages.
#[tokio::test]
async fn reads_follow_the_stores_pages() {
    let asins = ["B0PS000003", "B0PS000004", "B0PS000005"];
    let (library, _user, _works) = library(&asins).await;
    let (source, state) = scripted(PersonalStateSupport {
        reads: ALL,
        writes: PersonalFields::default(),
        ..PersonalStateSupport::default()
    });
    {
        let mut state = state.lock().unwrap();
        state.entries = asins.iter().map(|a| store_entry(a)).collect();
        state.page_size = 1;
    }
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pulled, 3);
    let state = state.lock().unwrap();
    assert_eq!(state.reads.len(), 3);
    assert_eq!(state.reads[1].cursor, "1");
    assert!(state.writes.is_empty());
}

/// A failed read is recorded on the account.
#[tokio::test]
async fn a_failed_read_is_recorded_on_the_account() {
    let (library, _user, _works) = library(&["B0PS000006"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().fail_reads = true;
    let scope = scope(&library, &source);
    let err = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect_err("the read fails");
    assert!(err.to_string().contains("store unavailable"), "{err}");
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status
        .last_error
        .as_deref()
        .is_some_and(|e| e.contains("store unavailable")));
}

/// Nothing runs without support a switch or a patron.
#[tokio::test]
async fn nothing_runs_without_support_a_switch_or_a_patron() {
    let (library, _user, _works) = library(&["B0PS000007"]).await;
    let (bare, _) = scripted(PersonalStateSupport::default());
    let scope = scope(&library, &bare);
    let summary = sync_personal_state(&library, &bare, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("store syncs no personal state"));

    let (source, state) = scripted(full_support());
    library
        .set_personal_sync_enabled("audible", "riley-acct", false)
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("sync is off for the account"));

    library
        .upsert_account("audible", "nobody", "us", None, true, "audible")
        .await
        .unwrap();
    let summary = sync_personal_state(&library, &source, &scope, "nobody", None)
        .await
        .unwrap();
    assert_eq!(summary.skipped, Some("no patron is linked to the account"));
    assert!(state.lock().unwrap().reads.is_empty());
}

/// A scan syncs the accounts it read.
#[tokio::test]
async fn a_scan_syncs_the_accounts_it_read() {
    let (library, user, works) = library(&["B0PS000008"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000008")];
    let mut registry = crate::SourceRegistry::new();
    registry.register(Arc::new(source));
    registry
        .scan_all(&library, crate::ScanOptions::default())
        .await
        .expect("scan");
    assert!(library
        .user_review(user, &works[0])
        .await
        .unwrap()
        .is_some());
    let named = crate::ScanOptions {
        accounts: vec!["riley-acct".into()],
        ..crate::ScanOptions::default()
    };
    registry.scan_all(&library, named).await.expect("scan");
    assert_eq!(state.lock().unwrap().reads.len(), 2);
}

/// Rates every title in `works` `stars` here.
async fn rate_all(library: &LibraryStore, user: i64, works: &[String], stars: f64) {
    for work in works {
        library
            .edit_user_title_state(
                user,
                work,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(stars),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
    }
}

/// A store whose cursors never end fails the read instead of merging part
/// of its state.
#[tokio::test]
async fn a_read_that_never_ends_fails_instead_of_merging_part_of_it() {
    let (library, user, works) = library(&["B0PS000009"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().endless = true;
    rate_all(&library, user, &works, 2.0).await;
    let scope = scope(&library, &source);
    let err = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect_err("the read never ends");
    assert!(err.to_string().contains("20 pages"), "{err}");
    {
        let mut state = state.lock().unwrap();
        assert_eq!(state.reads.len(), 20);
        assert!(
            state.writes.is_empty(),
            "nothing is sent from a partial read"
        );
        state.endless = false;
    }
    sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("the next read ends");
    let state = state.lock().unwrap();
    assert_eq!(
        state.reads.get(20).map(|q| q.sync_token.as_str()),
        Some(""),
        "a failed read keeps the old token"
    );
}

/// A failed later write batch keeps what the earlier batches settled.
#[tokio::test]
async fn a_failed_later_batch_keeps_the_earlier_batches_outcomes() {
    let asins: Vec<String> = (0..51).map(|n| format!("B0PB{n:06}")).collect();
    let refs: Vec<&str> = asins.iter().map(String::as_str).collect();
    let (library, user, works) = library(&refs).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().fail_write_batch = Some(1);
    rate_all(&library, user, &works, 3.0).await;
    let scope = scope(&library, &source);
    sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect_err("the second batch fails");
    {
        let mut state = state.lock().unwrap();
        assert_eq!(
            state.writes.iter().map(Vec::len).collect::<Vec<_>>(),
            [50, 1]
        );
        state.fail_write_batch = None;
    }
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(
        summary.pushed, 1,
        "only the failed batch's title is sent again"
    );
}

/// Switching the sync off while the store is read stops the run before it
/// writes anything on either side.
#[tokio::test]
async fn a_run_stops_when_the_sync_is_switched_off_during_the_read() {
    let (library, user, works) = library(&["B0PS000010"]).await;
    let (source, state) = scripted(full_support());
    {
        let mut state = state.lock().unwrap();
        state.entries = vec![store_entry("B0PS000010")];
        state.during_read = Some((library.clone(), DuringRead::SwitchOff));
    }
    rate_all(&library, user, &works, 1.0).await;
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.skipped, Some(super::SWITCHED_OFF));
    assert!(library
        .user_review(user, &works[0])
        .await
        .unwrap()
        .is_none());
    assert!(state.lock().unwrap().writes.is_empty());
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.pulled_at.is_none(), "the run records nothing");
}

/// A review whose posting is withdrawn during the read is not sent; the
/// rest of the change still is.
#[tokio::test]
async fn a_review_withdrawn_during_the_read_is_not_posted() {
    let (library, user, works) = library(&["B0PS000011"]).await;
    let (source, state) = scripted(full_support());
    library
        .write_user_review(
            user,
            &works[0],
            Some(&Review {
                title: None,
                text: "Private after all.".into(),
            }),
            Some(true),
        )
        .await
        .unwrap();
    rate_all(&library, user, &works, 4.0).await;
    state.lock().unwrap().during_read = Some((
        library.clone(),
        DuringRead::WithdrawReview(user, works[0].clone()),
    ));
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.applied, 1);
    let state = state.lock().unwrap();
    let change = &state.writes[0][0];
    assert!(change.fields.ratings);
    assert!(!change.fields.review, "the review stays here");
    assert_eq!(change.entry.review_text, None);
}

/// The local listening position the next sync of `work` would merge.
async fn local_position(library: &LibraryStore, user: i64, work: &str) -> Option<u64> {
    library
        .personal_sync_titles("audible", "riley-acct", user, Some(work))
        .await
        .unwrap()
        .first()
        .and_then(|t| t.local.position.value)
}

/// A sync before play that is still running when the session opened (the
/// player stopped waiting, or another run held the account) does not pull
/// the store's position under the session; the next run does.
#[tokio::test]
async fn a_late_sync_before_play_leaves_the_opened_sessions_position() {
    let (library, user, works) = library(&["B0PS000012"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000012")];
    let scope = scope(&library, &source);

    let opened = std::sync::atomic::AtomicBool::new(true);
    let summary = sync_personal_state_before_play(
        &library,
        &source,
        &scope,
        "riley-acct",
        &works[0],
        &opened,
    )
    .await
    .expect("sync");
    assert_eq!(summary.pulled, 1, "the rest of the title still syncs");
    assert!(library
        .user_review(user, &works[0])
        .await
        .unwrap()
        .is_some());
    assert_eq!(local_position(&library, user, &works[0]).await, None);
    assert!(
        state.lock().unwrap().writes.is_empty(),
        "nothing is pushed over the store's newer position"
    );

    // The position kept its old baseline, so the next run pulls it.
    sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(
        local_position(&library, user, &works[0]).await,
        Some(1_200_000)
    );
}

/// A sync before play that finishes before the session opens pulls the
/// store's position.
#[tokio::test]
async fn a_prompt_sync_before_play_pulls_the_position() {
    let (library, user, works) = library(&["B0PS000013"]).await;
    let (source, state) = scripted(full_support());
    state.lock().unwrap().entries = vec![store_entry("B0PS000013")];
    let scope = scope(&library, &source);
    let opened = std::sync::atomic::AtomicBool::new(false);
    sync_personal_state_before_play(&library, &source, &scope, "riley-acct", &works[0], &opened)
        .await
        .expect("sync");
    assert_eq!(
        local_position(&library, user, &works[0]).await,
        Some(1_200_000)
    );
}

/// A pulled field left unwritten keeps its old baseline.
#[test]
fn a_pulled_field_left_unwritten_keeps_its_old_baseline() {
    use bookclerk_library::{
        Agreed, PersonalBaseline, PersonalPull, PulledFields, Ratings, TitlePlan,
    };
    let old = PersonalBaseline {
        position: Some(Agreed { value: Some(100) }),
        ..PersonalBaseline::default()
    };
    let pulled = PersonalBaseline {
        position: Some(Agreed { value: Some(200) }),
        ratings: Some(Agreed {
            value: Some(Ratings {
                overall: Some(4),
                performance: None,
                story: None,
            }),
        }),
        ..PersonalBaseline::default()
    };
    let mut plan = TitlePlan {
        off_shelf: true,
        pull: PersonalPull {
            position: Some(200),
            ratings: Some(pulled.ratings.clone().and_then(|a| a.value)),
            ..PersonalPull::default()
        },
        push: None,
        baseline: pulled.clone(),
        pushed: pulled.clone(),
    };
    let written = PulledFields {
        ratings: true,
        ..PulledFields::default()
    };
    let pull = plan.pull.clone();
    super::keep_unwritten(&mut plan, Some(&old), &pull, written);
    assert_eq!(
        plan.baseline.position, old.position,
        "the position merges again"
    );
    assert_eq!(plan.pushed.position, old.position);
    assert_eq!(
        plan.baseline.ratings, pulled.ratings,
        "the written field stays"
    );
}

/// A store matched by identifiers gets the patron's works with their
/// identifiers, pulls on its own scale, and is written only once it gave
/// a reference.
#[tokio::test]
async fn a_store_matched_by_identifiers_syncs_the_patrons_works() {
    let (library, user, works) = library(&["B0PS000009"]).await;
    let work = works[0].clone();
    let (source, state) = scripted(PersonalStateSupport {
        reads: PersonalFields {
            ratings: true,
            reading_status: true,
            reading_dates: true,
            ..PersonalFields::default()
        },
        writes: PersonalFields {
            ratings: true,
            reading_status: true,
            reading_dates: true,
            ..PersonalFields::default()
        },
        matching: PersonalMatch::Identifiers,
        wanted_titles: false,
        rating_scale: RatingScale {
            kind: RatingScaleKind::HalfStars,
            steps: 0,
            dimensions: false,
        },
    });
    library
        .edit_user_title_state(
            user,
            &work,
            &UserStateEdit {
                reading_status: FieldEdit::Set(ReadingShelf::Reading),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let scope = scope(&library, &source);

    // The store has not matched the work yet: nothing is written.
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.titles, 1);
    assert_eq!(summary.pushed, 0, "no reference, no write");
    {
        let state = state.lock().unwrap();
        let read = &state.reads[0];
        assert_eq!(read.product_ids, vec![work.clone()]);
        let title = &read.titles[0];
        assert_eq!(title.product_id, work);
        assert!(title.store_ref.is_empty());
        assert!(
            title
                .identifiers
                .iter()
                .any(|i| i.scheme == IdentifierScheme::Asin && i.value == "B0PS000009"),
            "{title:?}"
        );
    }

    // It matches the work, with three and a half stars and no shelf.
    state.lock().unwrap().entries = vec![PersonalStateEntry {
        product_id: work.clone(),
        store_ref: Some("hc-42".into()),
        reading_status: ReadingStatus::None,
        rating_steps: Some(7),
        ratings_changed_at_unix_ms: Some(1_000),
        ..PersonalStateEntry::default()
    }];
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pulled, 1);
    assert_eq!(summary.pushed, 1);
    {
        let state = state.lock().unwrap();
        let change = &state.writes[0][0];
        assert!(change.fields.reading_status);
        assert!(!change.fields.ratings, "the pulled rating is not sent back");
        assert_eq!(change.entry.reading_status, ReadingStatus::Reading);
        assert_eq!(change.entry.store_ref.as_deref(), Some("hc-42"));
    }
    let titles = library
        .personal_sync_patron_titles("audible", "riley-acct", user, None)
        .await
        .unwrap();
    assert_eq!(
        titles[0]
            .local
            .ratings
            .value
            .as_ref()
            .and_then(|r| r.overall),
        Some(7)
    );
    assert_eq!(
        titles[0]
            .baseline
            .as_ref()
            .and_then(|b| b.store_ref.as_deref()),
        Some("hc-42")
    );

    // The next read names the reference.
    sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    let state = state.lock().unwrap();
    assert_eq!(state.reads.last().unwrap().titles[0].store_ref, "hc-42");
    assert_eq!(state.writes.len(), 1, "nothing new to send");
}

/// One store entry answers one work across the whole sync, even when the
/// store matched it to two works (as it can across read batches).
#[tokio::test]
async fn one_store_entry_answers_one_work() {
    let (library, user, works) = library(&["B0PS000010", "B0PS000011"]).await;
    let (source, state) = scripted(PersonalStateSupport {
        reads: PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        },
        writes: PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        },
        matching: PersonalMatch::Identifiers,
        wanted_titles: false,
        rating_scale: RatingScale {
            kind: RatingScaleKind::HalfStars,
            steps: 0,
            dimensions: false,
        },
    });
    state.lock().unwrap().entries = works
        .iter()
        .map(|work| PersonalStateEntry {
            product_id: work.clone(),
            store_ref: Some("hc-7".into()),
            rating_steps: Some(6),
            ratings_changed_at_unix_ms: Some(1_000),
            ..PersonalStateEntry::default()
        })
        .collect();
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("sync");
    assert_eq!(summary.pulled, 1, "only one work takes the entry");
    let titles = library
        .personal_sync_patron_titles("audible", "riley-acct", user, None)
        .await
        .unwrap();
    let holders: Vec<&str> = titles
        .iter()
        .filter(|t| {
            t.baseline
                .as_ref()
                .and_then(|b| b.store_ref.as_deref())
                .is_some()
        })
        .map(|t| t.product_id.as_str())
        .collect();
    assert_eq!(holders.len(), 1, "{holders:?}");
    let rated = titles
        .iter()
        .filter(|t| t.local.ratings.value.is_some())
        .count();
    assert_eq!(rated, 1);
}

/// A sync of one work leaves a store reference another work of the account
/// already holds with that work.
#[tokio::test]
async fn a_one_work_sync_keeps_a_reference_another_work_holds() {
    let (library, user, works) = library(&["B0PS000012", "B0PS000013"]).await;
    let (source, state) = scripted(PersonalStateSupport {
        reads: PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        },
        writes: PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        },
        matching: PersonalMatch::Identifiers,
        wanted_titles: false,
        rating_scale: RatingScale {
            kind: RatingScaleKind::HalfStars,
            steps: 0,
            dimensions: false,
        },
    });
    let entry = |work: &String| PersonalStateEntry {
        product_id: work.clone(),
        store_ref: Some("hc-7".into()),
        rating_steps: Some(6),
        ratings_changed_at_unix_ms: Some(1_000),
        ..PersonalStateEntry::default()
    };
    state.lock().unwrap().entries = vec![entry(&works[0])];
    let scope = scope(&library, &source);
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .expect("full sync");
    assert_eq!(summary.pulled, 1, "the first work takes the reference");

    state.lock().unwrap().entries = works.iter().map(entry).collect();
    let summary = sync_personal_state(&library, &source, &scope, "riley-acct", Some(&works[1]))
        .await
        .expect("one-work sync");
    assert_eq!(summary.pulled, 0, "the reference stays with the first work");
    let titles = library
        .personal_sync_patron_titles("audible", "riley-acct", user, None)
        .await
        .unwrap();
    let holders: Vec<&str> = titles
        .iter()
        .filter(|t| {
            t.baseline
                .as_ref()
                .and_then(|b| b.store_ref.as_deref())
                .is_some()
        })
        .map(|t| t.product_id.as_str())
        .collect();
    assert_eq!(holders, vec![works[0].as_str()]);
}

/// A "slow down" is waited out and the call tried again, up to a limit.
#[tokio::test]
async fn a_rate_limited_call_is_paced_and_retried() {
    let calls = std::sync::atomic::AtomicU32::new(0);
    let answer = super::paced(|| {
        let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async move {
            if n < 2 {
                Err(SourceError::RateLimited(Some(
                    std::time::Duration::from_millis(1),
                )))
            } else {
                Ok(n)
            }
        }
    })
    .await
    .expect("paced through");
    assert_eq!(answer, 2);

    let calls = std::sync::atomic::AtomicU32::new(0);
    let gave_up: Result<()> = super::paced(|| {
        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async {
            Err(SourceError::RateLimited(Some(
                std::time::Duration::from_millis(1),
            )))
        }
    })
    .await;
    assert!(matches!(gave_up, Err(SourceError::RateLimited(_))));
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        super::MAX_PACED_RETRIES + 1
    );
}

/// A want-to-read title named only by its title.
fn wanted(store_ref: &str, title: &str) -> WantedTitle {
    WantedTitle {
        store_ref: store_ref.into(),
        title: title.into(),
        authors: vec!["Jess Marlow".into()],
        ..WantedTitle::default()
    }
}

/// The titles on `user`'s wishlist, in title order.
async fn wishlist(store: &LibraryStore, user: i64) -> Vec<String> {
    let identity = store
        .first_portal_identity_for_user(user)
        .await
        .unwrap()
        .unwrap();
    let mut titles: Vec<String> = store
        .list_wishlist(Some(identity.id))
        .await
        .unwrap()
        .into_iter()
        .map(|wish| wish.title)
        .collect();
    titles.sort();
    titles
}

/// Only the want-to-read list, with no personal-state field.
fn wanted_support() -> PersonalStateSupport {
    PersonalStateSupport {
        wanted_titles: true,
        ..PersonalStateSupport::default()
    }
}

/// A store that only lists what its patron wants to read: a sync of the
/// whole account wishes for each title once, a wish the patron removed stays
/// away until the title leaves the list and comes back, and a title that
/// leaves the list takes its wish with it.
#[tokio::test]
async fn want_to_read_titles_are_wished_for_once() {
    let (store, user, works) = library(&["B0WANT0001"]).await;
    let (source, state) = scripted(wanted_support());
    let scope = scope(&store, &source);
    {
        let mut state = state.lock().unwrap();
        state.wanted = vec![
            wanted("1", "First"),
            wanted("2", "Second"),
            wanted("3", "Third"),
        ];
        state.wanted_page_size = 2;
    }
    let sync = |work: Option<&'static str>| {
        sync_personal_state(&store, &source, &scope, "riley-acct", work)
    };

    // A sync of one work leaves the list alone.
    assert!(!works.is_empty());
    let one = sync(Some("no-such-work")).await.unwrap();
    assert_eq!(one.wished, 0);
    assert!(state.lock().unwrap().wanted_reads.is_empty());

    assert_eq!(sync(None).await.unwrap().wished, 3);
    assert_eq!(state.lock().unwrap().wanted_reads, ["", "2"]);
    assert_eq!(wishlist(&store, user).await, ["First", "Second", "Third"]);

    let identity = store
        .first_portal_identity_for_user(user)
        .await
        .unwrap()
        .unwrap();
    let second = store
        .list_wishlist(Some(identity.id))
        .await
        .unwrap()
        .into_iter()
        .find(|wish| wish.title == "Second")
        .unwrap();
    store
        .update_title_request_status(
            &second.uuid,
            bookclerk_library::RequestStatus::Cancelled,
            None,
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .unwrap();
    assert_eq!(sync(None).await.unwrap().wished, 0);
    assert_eq!(wishlist(&store, user).await, ["First", "Third"]);

    // Off the list and back on is asking for it again.
    state.lock().unwrap().wanted = vec![wanted("3", "Third")];
    let off = sync(None).await.unwrap();
    assert_eq!((off.wished, off.unwished), (0, 1));
    assert_eq!(wishlist(&store, user).await, ["Third"]);
    state.lock().unwrap().wanted = vec![wanted("2", "Second"), wanted("3", "Third")];
    assert_eq!(sync(None).await.unwrap().wished, 1);
    assert_eq!(wishlist(&store, user).await, ["Second", "Third"]);
    // The store takes no shelf, so nothing was sent to it.
    assert!(state.lock().unwrap().writes.is_empty());
}

/// A list that fails part-way keeps the wishes made, removes none, and
/// leaves its error on the account; a sync that is off reads no list.
#[tokio::test]
async fn a_failed_want_to_read_page_removes_nothing() {
    let (store, user, _) = library(&[]).await;
    let (source, state) = scripted(wanted_support());
    let scope = scope(&store, &source);
    {
        let mut state = state.lock().unwrap();
        state.wanted = vec![wanted("1", "First"), wanted("2", "Second")];
        state.wanted_page_size = 1;
        state.fail_wanted_at = Some(1);
    }
    let failed = sync_personal_state(&store, &source, &scope, "riley-acct", None).await;
    assert!(failed.is_err());
    assert_eq!(wishlist(&store, user).await, ["First"]);
    let status = store
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.last_error.is_some());
    let seen = store
        .wanted_links("audible", "riley-acct", user)
        .await
        .unwrap();
    assert_eq!(seen.into_keys().collect::<Vec<_>>(), ["1"]);

    // The first page changed and the second still fails: "1" is not known
    // to be gone.
    state.lock().unwrap().wanted[0] = wanted("9", "Ninth");
    assert!(
        sync_personal_state(&store, &source, &scope, "riley-acct", None)
            .await
            .is_err()
    );
    let seen = store
        .wanted_links("audible", "riley-acct", user)
        .await
        .unwrap();
    assert_eq!(seen.into_keys().collect::<Vec<_>>(), ["1", "9"]);
    assert_eq!(wishlist(&store, user).await, ["First", "Ninth"]);

    store
        .set_personal_sync_enabled("audible", "riley-acct", false)
        .await
        .unwrap();
    let before = state.lock().unwrap().wanted_reads.len();
    let off = sync_personal_state(&store, &source, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert!(off.skipped.is_some());
    assert_eq!(state.lock().unwrap().wanted_reads.len(), before);
}

/// A large account's titles are read and written a part at a time: what the
/// store answered before a failed read is here and is not read as new again,
/// and the failure is on the account.
#[tokio::test]
async fn a_failed_read_keeps_the_parts_before_it() {
    let asins: Vec<String> = (0..70).map(|n| format!("B0PART{n:04}")).collect();
    let (library, user, _) = library(&asins.iter().map(String::as_str).collect::<Vec<_>>()).await;
    let (source, state) = scripted(full_support());
    {
        let mut state = state.lock().unwrap();
        state.entries = asins.iter().map(|asin| store_entry(asin)).collect();
        state.fail_reads_from = Some(1);
    }
    let scope = scope(&library, &source);
    let finished = |titles: Vec<bookclerk_library::PersonalTitle>| {
        titles
            .iter()
            .filter(|title| title.local.finished.value == Some(true) && title.baseline.is_some())
            .count()
    };
    assert!(
        sync_personal_state(&library, &source, &scope, "riley-acct", None)
            .await
            .is_err()
    );
    let titles = library
        .personal_sync_titles("audible", "riley-acct", user, None)
        .await
        .unwrap();
    assert_eq!(finished(titles), 50);
    let status = library
        .personal_sync_status("audible", "riley-acct")
        .await
        .unwrap();
    assert!(status.last_error.is_some() && status.pulled_at.is_none());

    state.lock().unwrap().fail_reads_from = None;
    let rest = sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .unwrap();
    assert_eq!((rest.titles, rest.pulled), (70, 20));
}

/// A store that keeps no shelf but its want-to-read list, and knows its
/// titles by product id, has no title's reading status read or written: a
/// book off its list would lose the shelf its patron gave it here.
#[tokio::test]
async fn a_want_to_read_list_is_no_titles_shelf() {
    let (library, user, works) = library(&["B0PS000020"]).await;
    let (source, state) = scripted(PersonalStateSupport {
        wanted_titles: true,
        ..full_support()
    });
    state.lock().unwrap().entries = vec![store_entry("B0PS000020")];
    library
        .edit_user_title_state(
            user,
            &works[0],
            &UserStateEdit {
                reading_status: FieldEdit::Set(ReadingShelf::Reading),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let scope = scope(&library, &source);
    sync_personal_state(&library, &source, &scope, "riley-acct", None)
        .await
        .unwrap();
    let state = state.lock().unwrap();
    assert!(state.reads.iter().all(|read| !read.fields.reading_status));
    assert!(state
        .writes
        .iter()
        .flatten()
        .all(|change| !change.fields.reading_status));
}
