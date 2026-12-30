//! What plugins change for patrons through the `ACTIVITY` binding: wishes,
//! follows, progress, reading status, ratings and reviews
//! (`docs/adr/plugin-activity-bindings.md`).
//!
//! A plugin has the powers of the patron it acts for at most. It names a
//! book the patron may see, and a disabled patron is refused. Every change
//! goes through the write the patron's own edit goes through, so it reaches
//! their stores and linked libraries, and its event names the plugin as its
//! origin. The newest change wins, as in store sync: one older than what the
//! library holds is answered `outdated`, and one that changes nothing
//! `unchanged`.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_plugin_abi::activity::{check_activity_edit, check_book, BookName};
use bookclerk_plugin_abi::{
    BookRef, ActivityChange, ActivityChanged, ActivityEdit, ActivityFollowKind,
    ActivityFollowRef, ActivityOutcome, PluginError, RatingSet, ReviewSet, WishAdd,
};
use chrono::Utc;
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::catalog_intake::IntakeKind;
use super::follows::{FollowChoice, FollowKind};
use super::library_index::{UnheldItem, WorkFacet, WorkScope};
use super::listening::ListeningIdentifiers;
use super::personal_events::ChangeOrigin;
use super::personal_merge::{
    clamp_store_time, shelf_of, LocalPersonal, PersonalPull, PulledTimes, Ratings, ReadingDates, Review,
};
use super::personal_request::{ReadingRequest, ReviewRequest};
use super::store_personal::{HeldTitle, PersonalTitle};
use super::user_title_state::{FieldEdit};
use super::{
    parse_dt, DiscoverSubject, LibraryStore, NewTitleRequest, WishBook, WishWork,
};
use crate::entities::{
    editions, plugin_patron_changes, removed_reviews, store_listings, works,
};
use crate::error::{LibraryError, Result};
use crate::models::{
    EnqueueJobSpec, JobKind, JobPayload, JobTrigger, PortalIdentity, RequestStatus,
    TitleRequestRecord, UserRecord, UserStatus, WishName,
};
use crate::store_support::batch;
use crate::CatalogListingRecord;

/// How often a change is tried again when the patron changes the same thing
/// at the same time.
const WRITE_ATTEMPTS: usize = 4;

/// How long the patron sees what a plugin changed for them, in days.
pub const PLUGIN_CHANGE_DAYS: i64 = 90;

/// Longest a wish's store lookups wait for more wishes, in seconds.
const WISH_LOOKUP_DELAY_SECS: i64 = 2;

/// Most names plugins gave one wish that are kept with it.
const MAX_WISH_NAMES: usize = 16;

/// A kind of change a plugin made for a patron, as the patron sees it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginChangeKind {
    /// It wished for the book.
    AddWish,
    /// It removed the wish for the book.
    RemoveWish,
    /// It followed the series, author or narrator.
    AddFollow,
    /// It stopped following the series, author or narrator.
    RemoveFollow,
    /// It set how far the patron is in the book.
    SetPosition,
    /// It marked the book finished or not finished.
    SetFinished,
    /// It put the book on a shelf, or took it off.
    SetReadingStatus,
    /// It rated the book.
    SetRating,
    /// It removed the ratings of the book.
    RemoveRating,
    /// It wrote a review of the book.
    SetReview,
    /// It removed the review of the book.
    RemoveReview,
}

impl PluginChangeKind {
    /// Every kind.
    pub const ALL: [Self; 11] = [
        Self::AddWish,
        Self::RemoveWish,
        Self::AddFollow,
        Self::RemoveFollow,
        Self::SetPosition,
        Self::SetFinished,
        Self::SetReadingStatus,
        Self::SetRating,
        Self::RemoveRating,
        Self::SetReview,
        Self::RemoveReview,
    ];

    /// The stored spelling, which is also the one the API uses.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AddWish => "add_wish",
            Self::RemoveWish => "remove_wish",
            Self::AddFollow => "add_follow",
            Self::RemoveFollow => "remove_follow",
            Self::SetPosition => "set_position",
            Self::SetFinished => "set_finished",
            Self::SetReadingStatus => "set_reading_status",
            Self::SetRating => "set_rating",
            Self::RemoveRating => "remove_rating",
            Self::SetReview => "set_review",
            Self::RemoveReview => "remove_review",
        }
    }

    /// Parses the stored spelling; `None` for one this build does not know.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == stored)
    }

    /// The kind of `change`.
    fn of(change: &ActivityChange) -> Self {
        match change {
            ActivityChange::AddWish(_) => Self::AddWish,
            ActivityChange::RemoveWish(_) => Self::RemoveWish,
            ActivityChange::AddFollow(_) => Self::AddFollow,
            ActivityChange::RemoveFollow(_) => Self::RemoveFollow,
            ActivityChange::SetPosition(_) => Self::SetPosition,
            ActivityChange::SetFinished(_) => Self::SetFinished,
            ActivityChange::SetReadingStatus(_) => Self::SetReadingStatus,
            ActivityChange::SetRating(_) => Self::SetRating,
            ActivityChange::RemoveRating(_) => Self::RemoveRating,
            ActivityChange::SetReview(_) => Self::SetReview,
            ActivityChange::RemoveReview(_) => Self::RemoveReview,
        }
    }
}

/// What one plugin changed for a patron, for the patron to see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginChange {
    /// Provenance-qualified PluginKey of the plugin.
    pub plugin_key: String,
    /// What it did.
    pub kind: PluginChangeKind,
    /// The work, series or person it did it to.
    pub subject_id: String,
    /// The name of that when it was done.
    pub title: String,
    /// How often it did so.
    pub changes: i64,
    /// When it last did (RFC 3339).
    pub changed_at: String,
}

/// A store's product a wish names, for the job that looks wishes up in the
/// stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WishProduct {
    /// Provenance-qualified PluginKey of the store.
    pub plugin_key: String,
    /// The store's own product id.
    pub product_id: String,
}

/// The book fields of [`PluginWishIntake`], as the wish route's body spells
/// them.
#[derive(Debug, Clone, Serialize)]
struct PluginWishBody<'a> {
    /// The book's title.
    title: &'a str,
    /// Its authors, comma-separated.
    authors: Option<&'a str>,
    /// Its ASIN.
    asin: Option<&'a str>,
    /// Its ISBN.
    isbn: Option<&'a str>,
}

/// The intake item of a plugin's wish, read by the same job as one made on
/// the web.
#[derive(Debug, Clone, Serialize)]
struct PluginWishIntake<'a> {
    /// The book.
    body: PluginWishBody<'a>,
    /// The store products the wish names.
    products: Vec<WishProduct>,
}

/// A book a plugin names, once the library found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundBook {
    /// `works.id`.
    pub work_id: String,
    /// `editions.id`, when the name means one edition.
    pub edition_id: Option<String>,
}

/// What a change to one title comes to against what is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TitleChange {
    /// The library already holds it.
    Unchanged,
    /// The library holds a newer change.
    Outdated,
    /// These fields are to be written.
    Write(PersonalPull),
}

/// The answer to a plugin for a library failure: what it can act on is said,
/// the rest is logged and answered `unavailable`.
pub(super) fn refusal(err: LibraryError) -> PluginError {
    match err {
        LibraryError::Invalid(message) => PluginError::invalid_params(message),
        LibraryError::NotFound(missing) => PluginError::not_found(missing.to_string()),
        err => {
            tracing::warn!(error = %err, "a plugin's call failed in the library");
            PluginError::unavailable("the library could not be read or written; try again")
        }
    }
}

/// The answer for a book the library does not know, or the patron may not
/// see: the two are not told apart.
pub(super) fn unknown_book() -> PluginError {
    PluginError::not_found("the library has no such book")
}

/// `changed_at_ms` as given, or now when absent, zero or in the future.
fn change_time(changed_at_ms: Option<u64>, now_ms: u64) -> u64 {
    match changed_at_ms {
        None | Some(0) => now_ms,
        Some(ms) => clamp_store_time(ms, now_ms),
    }
}

/// Now, in Unix milliseconds.
fn now_ms() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

/// Decides one title's change: written when any field differs, unless one of
/// those that do changed later here than `at`.
///
/// # Arguments
///
/// * `local` - What the library holds.
/// * `wanted` - The fields the change sets.
/// * `at` - When the patron made the change, Unix milliseconds.
fn decide(local: &LocalPersonal, mut wanted: PersonalPull, at: u64) -> TitleChange {
    let mut newest = 0;
    let mut differs = |same: bool, changed_at_ms: u64| {
        if !same {
            newest = newest.max(changed_at_ms);
        }
        same
    };
    if wanted.position.is_some_and(|position| {
        let same = local.position.value.unwrap_or(0) == position;
        differs(same, local.position.changed_at_ms)
    }) {
        wanted.position = None;
    }
    if wanted.finished.is_some_and(|finished| {
        let same = local.finished.value.unwrap_or(false) == finished;
        differs(same, local.finished.changed_at_ms)
    }) {
        wanted.finished = None;
    }
    if wanted.ratings.as_ref().is_some_and(|ratings| {
        differs(*ratings == local.ratings.value, local.ratings.changed_at_ms)
    }) {
        wanted.ratings = None;
    }
    if wanted.review.as_ref().is_some_and(|review| {
        differs(*review == local.review.value, local.review.changed_at_ms)
    }) {
        wanted.review = None;
    }
    if wanted.status.is_some_and(|status| {
        differs(status == local.status.value, local.status.changed_at_ms)
    }) {
        wanted.status = None;
    }
    if wanted.dates.as_ref().is_some_and(|dates| {
        differs(*dates == local.dates.value, local.dates.changed_at_ms)
    }) {
        wanted.dates = None;
    }
    if wanted.is_empty() {
        return TitleChange::Unchanged;
    }
    if at < newest {
        return TitleChange::Outdated;
    }
    wanted.changed_at = PulledTimes {
        position: at,
        finished: at,
        ratings: at,
        review: at,
        status: at,
        dates: at,
    };
    TitleChange::Write(wanted)
}

/// The fields a finished mark or a shelf move sets, which follow each other
/// as they do in the editor ([`super::personal_request::CheckedReading::settle`]).
fn reading_fields(request: ReadingRequest, local: &LocalPersonal) -> Result<PersonalPull> {
    let settled = request.validate()?.settle(local.status.value);
    let mut dates = local.dates.value.clone().unwrap_or_default();
    let day = |stored: &mut Option<String>, edit: FieldEdit<String>| match edit {
        FieldEdit::Keep => false,
        FieldEdit::Clear => {
            *stored = None;
            true
        }
        FieldEdit::Set(day) => {
            *stored = Some(day);
            true
        }
    };
    let started = day(&mut dates.started_on, settled.started_on);
    let finished = day(&mut dates.finished_on, settled.finished_on);
    Ok(PersonalPull {
        finished: settled.is_finished,
        status: match settled.reading_status {
            FieldEdit::Keep => None,
            FieldEdit::Clear => Some(None),
            FieldEdit::Set(shelf) => Some(Some(shelf)),
        },
        dates: (started || finished).then(|| ReadingDates::into_value(dates)),
        ..PersonalPull::default()
    })
}

/// The ratings after `set` is laid over the stored ones.
fn ratings_with(local: &LocalPersonal, set: &RatingSet) -> PersonalPull {
    let mut ratings = local.ratings.value.clone().unwrap_or_default();
    // Zero is a rating left out, as `check_activity_edit` reads it.
    for (stored, given) in [
        (&mut ratings.overall, set.overall),
        (&mut ratings.performance, set.performance),
        (&mut ratings.story, set.story),
    ] {
        if let Some(halves) = Ratings::halves(given) {
            *stored = Some(halves);
        }
    }
    PersonalPull {
        ratings: Some(ratings.into_value()),
        ..PersonalPull::default()
    }
}

/// The review `set` writes, trimmed and checked as the editor's is.
fn review_of(set: &ReviewSet) -> Result<Review> {
    Ok(ReviewRequest {
        title: set.title.clone(),
        text: set.text.clone(),
        post_to_store: false,
    }
    .validate()?
    .review)
}

/// The title a wish shows for a book known only by `name`, given without one.
///
/// A product id alone could be another book's title, and the library places
/// a wish by its title until the stores answer, so its store is named with
/// it.
fn name_as_title(name: BookName<'_>, caller_key: &str) -> String {
    match name {
        BookName::Isbn(isbn) => format!("ISBN {isbn}"),
        BookName::Asin(asin) => format!("ASIN {asin}"),
        BookName::Product {
            plugin_key,
            product_id,
        } => format!(
            "{} {product_id}",
            store_name(plugin_key.unwrap_or(caller_key))
        ),
        BookName::Work(id) | BookName::Edition(id) => id.to_owned(),
    }
}

/// The plugin's own name in a PluginKey: `source-chirp` of
/// `platform:bookclerk/source-chirp`.
fn store_name(plugin_key: &str) -> &str {
    plugin_key.rsplit(['/', ':']).next().unwrap_or(plugin_key)
}

/// The title a wish for a book the library does not know shows until the
/// stores answer.
fn wish_title(wish: &WishAdd, name: BookName<'_>, caller_key: &str) -> String {
    match wish.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => title.to_owned(),
        Some(_) | None => name_as_title(name, caller_key),
    }
}

/// How a follow of `kind` is stored, and the facet that can hide it.
fn follow_kind(kind: ActivityFollowKind) -> (FollowKind, WorkFacet) {
    match kind {
        ActivityFollowKind::Series => (FollowKind::Series, WorkFacet::Series),
        ActivityFollowKind::Author => (FollowKind::Author, WorkFacet::Author),
        ActivityFollowKind::Narrator => (FollowKind::Narrator, WorkFacet::Narrator),
    }
}

/// Everything a call needs to know about the patron it acts for.
struct Actor<'a> {
    /// The plugin that makes the change.
    plugin_key: &'a str,
    /// The patron.
    user: UserRecord,
    /// What they may see; `None` when nothing is hidden from them.
    scope: Option<WorkScope>,
}

impl Actor<'_> {
    /// Who the events name as the origin.
    fn origin(&self) -> ChangeOrigin<'_> {
        ChangeOrigin::Plugin(self.plugin_key)
    }
}

/// What a change came to, and what the patron is told it was made to.
struct Applied {
    /// The answer to the plugin.
    outcome: ActivityOutcome,
    /// The work, series or person changed.
    subject_id: String,
    /// Its name; `None` to read the work's title.
    title: Option<String>,
}

impl LibraryStore {
    /// Makes one change for one patron, as the plugin `plugin_key` asks.
    ///
    /// The caller has checked that the operator approved the change's scope.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The plugin, recorded with the change and named as
    ///   the origin of its event.
    /// * `edit` - The patron and the change.
    ///
    /// # Returns
    ///
    /// Whether it was saved, was there already, or came too late.
    ///
    /// # Errors
    ///
    /// `invalid_params` for a malformed change, `not_found` for an unknown
    /// patron and for a book, series or person the library does not know or
    /// the patron may not see, `forbidden` for a disabled patron, and
    /// `unavailable` when the library cannot be read or written.
    pub async fn change_patron_activity(
        &self,
        plugin_key: &str,
        edit: &ActivityEdit,
    ) -> std::result::Result<ActivityChanged, PluginError> {
        let user_id = check_activity_edit(edit)?;
        let user = self.plugin_patron(user_id).await?;
        let scope = crate::config_documents::work_scope_for_user(self, &user)
            .await
            .map_err(refusal)?;
        let actor = Actor {
            plugin_key,
            user,
            scope,
        };
        let applied = match &edit.change {
            ActivityChange::AddWish(wish) => self.plugin_adds_wish(&actor, wish).await?,
            ActivityChange::RemoveWish(book) => self.plugin_removes_wish(&actor, book).await?,
            ActivityChange::AddFollow(follow) => self.plugin_follows(&actor, follow).await?,
            ActivityChange::RemoveFollow(follow) => self.plugin_unfollows(&actor, follow).await?,
            ActivityChange::SetPosition(set) => {
                self.plugin_changes_title(&actor, &set.book, set.changed_at_unix_ms, true, |_| {
                    Ok(PersonalPull {
                        position: Some(set.position_ms),
                        ..PersonalPull::default()
                    })
                })
                .await?
            }
            ActivityChange::SetFinished(set) => {
                self.plugin_changes_title(&actor, &set.book, set.changed_at_unix_ms, false, |l| {
                    reading_fields(
                        ReadingRequest {
                            is_finished: Some(set.finished),
                            ..ReadingRequest::default()
                        },
                        l,
                    )
                })
                .await?
            }
            ActivityChange::SetReadingStatus(set) => {
                let day = |day: &Option<String>| day.clone().filter(|d| !d.is_empty()).map(Some);
                self.plugin_changes_title(&actor, &set.book, set.changed_at_unix_ms, false, |l| {
                    reading_fields(
                        ReadingRequest {
                            is_finished: None,
                            reading_status: shelf_of(set.status),
                            started_on: day(&set.started_on),
                            finished_on: day(&set.finished_on),
                        },
                        l,
                    )
                })
                .await?
            }
            ActivityChange::SetRating(set) => {
                self.plugin_changes_title(&actor, &set.book, set.changed_at_unix_ms, false, |l| {
                    Ok(ratings_with(l, set))
                })
                .await?
            }
            ActivityChange::RemoveRating(remove) => {
                let at = remove.changed_at_unix_ms;
                self.plugin_changes_title(&actor, &remove.book, at, false, |_| {
                    Ok(PersonalPull {
                        ratings: Some(None),
                        ..PersonalPull::default()
                    })
                })
                .await?
            }
            ActivityChange::SetReview(set) => {
                self.plugin_changes_title(&actor, &set.book, set.changed_at_unix_ms, false, |_| {
                    Ok(PersonalPull {
                        review: Some(Some(review_of(set)?)),
                        ..PersonalPull::default()
                    })
                })
                .await?
            }
            ActivityChange::RemoveReview(remove) => {
                let at = remove.changed_at_unix_ms;
                self.plugin_changes_title(&actor, &remove.book, at, false, |_| {
                    Ok(PersonalPull {
                        review: Some(None),
                        ..PersonalPull::default()
                    })
                })
                .await?
            }
        };
        if applied.outcome == ActivityOutcome::Saved {
            self.note_plugin_change(&actor, PluginChangeKind::of(&edit.change), &applied)
                .await;
        }
        Ok(ActivityChanged {
            outcome: applied.outcome,
        })
    }

    /// The patron a plugin acts or asks for.
    ///
    /// # Errors
    ///
    /// `not_found` for one the library does not have, `forbidden` for a
    /// disabled one, and `unavailable` when the library cannot be read.
    pub(super) async fn plugin_patron(
        &self,
        user_id: i64,
    ) -> std::result::Result<UserRecord, PluginError> {
        let user = self
            .get_user(user_id)
            .await
            .map_err(refusal)?
            .ok_or_else(|| PluginError::not_found("the library has no such patron"))?;
        match user.status {
            UserStatus::Active => Ok(user),
            UserStatus::Disabled => Err(PluginError::forbidden("the patron is disabled")),
        }
    }

    /// The book `book` names, or `None` when the library has none or the
    /// name fits several.
    pub(super) async fn find_book(
        &self,
        name: BookName<'_>,
        caller_key: &str,
    ) -> Result<Option<FoundBook>> {
        match name {
            BookName::Work(id) => Ok(works::Entity::find_by_id(id.to_owned())
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map(|work| FoundBook {
                    work_id: work.id,
                    edition_id: None,
                })),
            BookName::Edition(id) => Ok(self.work_of_edition(id).await?.map(|work_id| FoundBook {
                work_id,
                edition_id: Some(id.to_owned()),
            })),
            BookName::Product {
                plugin_key,
                product_id,
            } => {
                // One row per marketplace that sells it.
                let editions: BTreeSet<String> = store_listings::Entity::find()
                    .filter(store_listings::Column::PluginKey.eq(plugin_key.unwrap_or(caller_key)))
                    .filter(store_listings::Column::ProductId.eq(product_id))
                    .all(self.db())
                    .await
                    .map_err(LibraryError::Orm)?
                    .into_iter()
                    .map(|listing| listing.edition_id)
                    .collect();
                let only = match (editions.first(), editions.len()) {
                    (Some(edition), 1) => Some(edition.clone()),
                    _ => None,
                };
                let works: BTreeSet<String> = self
                    .works_of_editions(editions)
                    .await?
                    .into_values()
                    .collect();
                Ok(match (works.first(), works.len()) {
                    (Some(work), 1) => Some(FoundBook {
                        work_id: work.clone(),
                        edition_id: only,
                    }),
                    _ => None,
                })
            }
            BookName::Asin(asin) => {
                self.find_by_identifier(ListeningIdentifiers {
                    asin: Some(asin.to_owned()),
                    isbn: None,
                })
                .await
            }
            BookName::Isbn(isbn) => {
                self.find_by_identifier(ListeningIdentifiers {
                    asin: None,
                    isbn: Some(isbn.to_owned()),
                })
                .await
            }
        }
    }

    /// The book one identifier names, when it names exactly one work.
    async fn find_by_identifier(&self, item: ListeningIdentifiers) -> Result<Option<FoundBook>> {
        let found = self.match_listening_items(&[item]).await?.pop();
        Ok(found.and_then(|found| {
            let edition_id = found.edition_id;
            found.work_id.map(|work_id| FoundBook {
                work_id,
                edition_id,
            })
        }))
    }

    /// The podcast `work_id` is an episode of, if it is one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn podcast_of(&self, work_id: &str) -> Result<Option<String>> {
        Ok(works::Entity::find_by_id(work_id.to_owned())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .and_then(|work| work.parent_work_id))
    }

    /// Whether a patron limited to `scope` may see a work: a book the
    /// library holds when the scope admits it, and any other when the scope
    /// admits every store's listing of it, as Discover judges books the
    /// library does not hold. One nobody lists is hidden, since nothing says
    /// the scope admits it.
    ///
    /// # Errors
    ///
    /// Returns the database error; callers fail closed on it.
    pub async fn work_visible_in(&self, work_id: &str, scope: Option<&WorkScope>) -> Result<bool> {
        let Some(scope) = scope else {
            return Ok(true);
        };
        Ok(self
            .works_visible_in(&[work_id.to_owned()], scope)
            .await?
            .contains(work_id))
    }

    /// The works among `work_ids` a patron limited to `scope` may see, each
    /// judged as [`Self::work_visible_in`] judges one, in a fixed number of
    /// reads.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works asked about, held or not.
    /// * `scope` - What the patron may see.
    ///
    /// # Errors
    ///
    /// Returns the database error; callers fail closed on it.
    pub async fn works_visible_in(
        &self,
        work_ids: &[String],
        scope: &WorkScope,
    ) -> Result<BTreeSet<String>> {
        if work_ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let works: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // The Library lists a podcast, never its episodes, so what hides the
        // podcast hides them.
        let podcast_of: BTreeMap<String, String> =
            super::library_model::find_chunked::<works::Entity, _>(self, &works, |part| {
                works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|work| work.parent_work_id.map(|podcast| (work.id, podcast)))
            .collect();
        let judged: Vec<String> = works
            .iter()
            .chain(podcast_of.values())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let ids_of = |rows: Vec<crate::LibraryWorkRow>| -> BTreeSet<String> {
            rows.into_iter().map(|row| row.work_id).collect()
        };
        let held = ids_of(self.held_works_among(&judged, None).await?);
        let admitted = ids_of(self.held_works_among(&judged, Some(scope)).await?);
        let mut visible: BTreeSet<String> = BTreeSet::new();
        let mut unheld: Vec<String> = Vec::new();
        for work in works {
            let podcast = podcast_of.get(&work);
            if podcast.is_some_and(|show| held.contains(show) && !admitted.contains(show)) {
                continue;
            }
            if !held.contains(&work) {
                unheld.push(work);
            } else if admitted.contains(podcast.unwrap_or(&work)) {
                visible.insert(work);
            }
        }
        let listed = self.pool_listings_of_works(&unheld).await?;
        let ids: Vec<String> = listed.values().flatten().cloned().collect();
        let listings: BTreeMap<String, CatalogListingRecord> = self
            .catalog_listings(&ids)
            .await?
            .into_iter()
            .map(|listing| (listing.id.clone(), listing))
            .collect();
        for (work, of_work) in listed {
            let mut known = of_work.iter().filter_map(|id| listings.get(id)).peekable();
            if known.peek().is_some() && known.all(|listing| listing_admitted(listing, scope)) {
                visible.insert(work);
            }
        }
        Ok(visible)
    }

    /// Whether `scope` hides every one of `work_ids` that says what it is,
    /// as the page of their series or person is then refused: a held work by
    /// its Library row, any other by its store listings. False when none of
    /// them is hidden.
    async fn hides_all_works(&self, work_ids: &[String], scope: &WorkScope) -> Result<bool> {
        let held: BTreeSet<String> = self
            .held_works_among(work_ids, None)
            .await?
            .into_iter()
            .map(|row| row.work_id)
            .collect();
        let held_ids: Vec<String> = held.iter().cloned().collect();
        if !self
            .held_works_among(&held_ids, Some(scope))
            .await?
            .is_empty()
        {
            return Ok(false);
        }
        let unheld: Vec<String> = work_ids
            .iter()
            .filter(|work| !held.contains(*work))
            .cloned()
            .collect();
        let listed = self.pool_listings_of_works(&unheld).await?;
        let ids: Vec<String> = listed.values().flatten().cloned().collect();
        let listings: BTreeMap<String, CatalogListingRecord> = self
            .catalog_listings(&ids)
            .await?
            .into_iter()
            .map(|listing| (listing.id.clone(), listing))
            .collect();
        let mut hidden = !held.is_empty();
        for of_work in listed.values() {
            let mut known = of_work.iter().filter_map(|id| listings.get(id)).peekable();
            if known.peek().is_none() {
                continue;
            }
            if known.all(|listing| listing_admitted(listing, scope)) {
                return Ok(false);
            }
            hidden = true;
        }
        Ok(hidden)
    }

    /// The book a change other than a wish names, when the patron may see
    /// it.
    async fn book_for(
        &self,
        actor: &Actor<'_>,
        book: &BookRef,
    ) -> std::result::Result<FoundBook, PluginError> {
        let found = self
            .find_book(check_book(book)?, actor.plugin_key)
            .await
            .map_err(refusal)?
            .ok_or_else(unknown_book)?;
        if self
            .work_visible_in(&found.work_id, actor.scope.as_ref())
            .await
            .map_err(refusal)?
        {
            Ok(found)
        } else {
            Err(unknown_book())
        }
    }

    /// Changes what the patron recorded about one book. `wanted` says which
    /// fields to set, given what is stored; a write that loses a race with
    /// the patron's own reads and decides again.
    async fn plugin_changes_title(
        &self,
        actor: &Actor<'_>,
        book: &BookRef,
        changed_at: Option<u64>,
        needs_edition: bool,
        wanted: impl Fn(&LocalPersonal) -> Result<PersonalPull>,
    ) -> std::result::Result<Applied, PluginError> {
        let found = self.book_for(actor, book).await?;
        let at = change_time(changed_at, now_ms());
        let applied = |outcome| Applied {
            outcome,
            subject_id: found.work_id.clone(),
            title: None,
        };
        for _ in 0..WRITE_ATTEMPTS {
            let mut title = self
                .patron_title(actor.user.id, &found, needs_edition)
                .await
                .map_err(refusal)?
                .ok_or_else(unknown_book)?;
            let pull = wanted(&title.local).map_err(refusal)?;
            if pull.review.is_some() && title.local.review.value.is_none() {
                title.local.review.changed_at_ms = self
                    .review_removed_at(actor.user.id, &found.work_id)
                    .await
                    .map_err(refusal)?;
            }
            let pull = match decide(&title.local, pull, at) {
                TitleChange::Unchanged => return Ok(applied(ActivityOutcome::Unchanged)),
                TitleChange::Outdated => return Ok(applied(ActivityOutcome::Outdated)),
                TitleChange::Write(pull) => pull,
            };
            let written = self
                .apply_personal_pull(actor.user.id, actor.origin(), &title, &pull)
                .await
                .map_err(refusal)?;
            if written.any() {
                return Ok(applied(ActivityOutcome::Saved));
            }
        }
        Err(PluginError::conflict(
            "the patron is changing the same book; try again",
        ))
    }

    /// When the patron took their review of a work back, in Unix
    /// milliseconds; 0 when they never did, or wrote another since.
    async fn review_removed_at(&self, user_id: i64, work_id: &str) -> Result<u64> {
        Ok(
            removed_reviews::Entity::find_by_id((user_id, work_id.to_owned()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .and_then(|row| {
                    u64::try_from(parse_dt(&row.removed_at).timestamp_millis()).ok()
                })
                .unwrap_or(0),
        )
    }

    /// What the patron recorded about `found`: about its edition, or without
    /// one the edition they last played, or else the work's first. A work
    /// without an edition is only good for what belongs to the whole work.
    async fn patron_title(
        &self,
        user_id: i64,
        found: &FoundBook,
        needs_edition: bool,
    ) -> Result<Option<PersonalTitle>> {
        let held = match &found.edition_id {
            Some(edition_id) => Some(HeldTitle {
                product_id: found.work_id.clone(),
                edition_id: edition_id.clone(),
                work_id: found.work_id.clone(),
                // Whether a position is the end of the book depends on it.
                runtime_ms: editions::Entity::find_by_id(edition_id.clone())
                    .one(self.db())
                    .await
                    .map_err(LibraryError::Orm)?
                    .and_then(|edition| edition.duration_minutes)
                    .and_then(|minutes| u64::try_from(minutes).ok())
                    .and_then(|minutes| minutes.checked_mul(60_000)),
            }),
            None => self
                .patron_editions(user_id, std::slice::from_ref(&found.work_id))
                .await?
                .pop(),
        };
        let held = match held {
            Some(held) => held,
            None if needs_edition => return Ok(None),
            None => HeldTitle {
                product_id: found.work_id.clone(),
                edition_id: String::new(),
                work_id: found.work_id.clone(),
                runtime_ms: None,
            },
        };
        // No store account: nothing is a baseline.
        Ok(self
            .personal_titles_for("", "", user_id, vec![held])
            .await?
            .pop())
    }

    /// The identity a patron's wishes are kept under: their first, or a
    /// local one made for a patron who has none.
    async fn wishing_identity(&self, user: &UserRecord) -> Result<PortalIdentity> {
        match self.first_portal_identity_for_user(user.id).await? {
            Some(identity) => Ok(identity),
            None => {
                self.ensure_local_portal_identity(user.id, user.display_name.as_deref())
                    .await
            }
        }
    }

    /// Wishes for a book, known here or not.
    async fn plugin_adds_wish(
        &self,
        actor: &Actor<'_>,
        wish: &WishAdd,
    ) -> std::result::Result<Applied, PluginError> {
        let name = check_book(&wish.book)?;
        let found = self.find_book(name, actor.plugin_key).await.map_err(refusal)?;
        let (known, asin, isbn, product) = match (&found, name) {
            (Some(found), _) => {
                if !self
                    .work_visible_in(&found.work_id, actor.scope.as_ref())
                    .await
                    .map_err(refusal)?
                {
                    return Err(unknown_book());
                }
                (
                    Some(WishWork {
                        work_id: found.work_id.clone(),
                        edition_id: found.edition_id.clone(),
                    }),
                    None,
                    None,
                    None,
                )
            }
            (None, BookName::Work(_) | BookName::Edition(_)) => return Err(unknown_book()),
            (None, BookName::Asin(asin)) => (None, Some(asin.to_owned()), None, None),
            (None, BookName::Isbn(isbn)) => (None, None, Some(isbn.to_owned()), None),
            (
                None,
                BookName::Product {
                    plugin_key,
                    product_id,
                },
            ) => (
                None,
                None,
                None,
                Some(WishProduct {
                    plugin_key: plugin_key.unwrap_or(actor.plugin_key).to_owned(),
                    product_id: product_id.to_owned(),
                }),
            ),
        };
        let first = self.wishing_identity(&actor.user).await.map_err(refusal)?;
        let title = wish_title(wish, name, actor.plugin_key);
        if known.is_none() {
            // Asked again before a store placed it, or when none could.
            let same = self
                .open_wishes_of(actor.user.id)
                .await
                .map_err(refusal)?
                .into_iter()
                .find(|held| names_wish(name, actor.plugin_key, held));
            if let Some(held) = same {
                return Ok(Applied {
                    outcome: ActivityOutcome::Unchanged,
                    subject_id: held.work_id,
                    title: Some(held.title),
                });
            }
        }
        // The patron may have wished for it under another of their sign-ins.
        let before = match &known {
            Some(work) => self
                .open_wish_for(actor.user.id, work)
                .await
                .map_err(refusal)?,
            None => None,
        };
        let identity_id = before
            .as_ref()
            .and_then(|before| before.identity_id)
            .unwrap_or(first.id);
        let uuid = Uuid::new_v4().to_string();
        let book = match (&known, wish_name(name, actor.plugin_key)) {
            (Some(work), _) => WishBook::Known(work),
            (None, Some(name)) => WishBook::Unplaced(name),
            (None, None) => WishBook::Described,
        };
        let row = self
            .create_wish(
                &NewTitleRequest {
                    uuid: Some(uuid.clone()),
                    identity_id: Some(identity_id),
                    title,
                    authors: wish.authors.clone().filter(|a| !a.trim().is_empty()),
                    asin,
                    isbn,
                    notes: None,
                    status: RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                },
                book,
                actor.origin(),
            )
            .await
            .map_err(refusal)?;
        // A known book is found by every name it has.
        if known.is_none() {
            self.name_wish(&row, name, actor.plugin_key).await;
        }
        if known.is_none() || row.uuid == uuid {
            self.look_up_wish(&row, product).await;
        }
        let outcome = if row.uuid == uuid {
            ActivityOutcome::Saved
        } else if before.is_some_and(|before| before.edition_id != row.edition_id) {
            // The patron's wish for any recording now names this one.
            ActivityOutcome::Saved
        } else {
            ActivityOutcome::Unchanged
        };
        Ok(Applied {
            outcome,
            title: Some(row.title),
            subject_id: row.work_id,
        })
    }

    /// The patron's open wishes, under every one of their sign-ins.
    async fn open_wishes_of(&self, user_id: i64) -> Result<Vec<TitleRequestRecord>> {
        let mut wishes = Vec::new();
        for identity in self.list_portal_identities_for_user(user_id).await? {
            wishes.extend(self.list_wishlist(Some(identity.id)).await?);
        }
        Ok(wishes)
    }

    /// The open wish that a wish for `work` would join, under any of the
    /// patron's sign-ins.
    async fn open_wish_for(
        &self,
        user_id: i64,
        work: &WishWork,
    ) -> Result<Option<TitleRequestRecord>> {
        for identity in self.list_portal_identities_for_user(user_id).await? {
            let open = self
                .find_open_wishlist(
                    Some(identity.id),
                    &work.work_id,
                    work.edition_id.as_deref(),
                )
                .await?;
            if open.is_some() {
                return Ok(open);
            }
        }
        Ok(None)
    }

    /// Keeps the name a plugin wished for a book by, so that the same name
    /// finds the wish again. Best effort: the wish is saved, and a store that
    /// places the book makes it known by its identifiers too.
    async fn name_wish(&self, row: &TitleRequestRecord, name: BookName<'_>, caller_key: &str) {
        let Some(name) = wish_name(name, caller_key) else {
            return;
        };
        if row.named_as.contains(&name) || row.named_as.len() >= MAX_WISH_NAMES {
            return;
        }
        let mut names = row.named_as.clone();
        names.push(name);
        let named = async {
            let names =
                serde_json::to_string(&names).map_err(|err| LibraryError::Other(err.into()))?;
            let operation_id = format!("plugin-wish-name-{}", Uuid::new_v4());
            self.execute_host_batch(batch::request(
                &operation_id,
                vec![batch::exec(
                    "UPDATE title_requests SET named_as = ? WHERE id = ?",
                    vec![batch::text(&names), batch::int(row.id)],
                )],
            ))
            .await
        };
        if let Err(err) = named.await {
            tracing::warn!(request = %row.uuid, error = %err, "a plugin's name for a wish was not kept");
        }
    }

    /// Queues the store lookups of a new wish, as for one made on the web.
    /// Best effort: the wish is saved, and the regular sweep of waiting
    /// wishes picks up one whose job could not be queued.
    async fn look_up_wish(&self, row: &TitleRequestRecord, product: Option<WishProduct>) {
        let queued = async {
            let payload = serde_json::to_string(&PluginWishIntake {
                body: PluginWishBody {
                    title: &row.title,
                    authors: row.authors.as_deref(),
                    asin: row.asin.as_deref(),
                    isbn: row.isbn.as_deref(),
                },
                products: product.into_iter().collect(),
            })
            .map_err(|err| LibraryError::Invalid(err.to_string()))?;
            self.append_catalog_intake(IntakeKind::Wish, &row.uuid, &payload)
                .await?;
            let jobs = bookclerk_config::JobsConfig::default();
            self.enqueue_job(EnqueueJobSpec {
                kind: JobKind::IntakeDrain,
                payload: JobPayload {
                    trigger: JobTrigger::Api,
                    ..JobPayload::default()
                },
                priority: 0,
                max_attempts: i64::from(jobs.max_attempts),
                max_pending: i64::from(jobs.max_pending),
                run_after: Some(Utc::now() + chrono::Duration::seconds(WISH_LOOKUP_DELAY_SECS)),
            })
            .await
        };
        if let Err(err) = queued.await {
            tracing::warn!(request = %row.uuid, error = %err, "a plugin's wish waits for its store lookups");
        }
    }

    /// Cancels the patron's open wishes for a book, whatever recording they
    /// name.
    async fn plugin_removes_wish(
        &self,
        actor: &Actor<'_>,
        book: &BookRef,
    ) -> std::result::Result<Applied, PluginError> {
        let name = check_book(book)?;
        let found = self.find_book(name, actor.plugin_key).await.map_err(refusal)?;
        let mut wishes = self
            .open_wishes_of(actor.user.id)
            .await
            .map_err(refusal)?;
        wishes.retain(|wish| match &found {
            Some(found) => wish.work_id == found.work_id,
            // A wish the stores have not placed yet is known by the name it
            // was made with.
            None => names_wish(name, actor.plugin_key, wish),
        });
        for wish in &wishes {
            self.update_title_request_status(
                &wish.uuid,
                RequestStatus::Cancelled,
                None,
                actor.origin(),
            )
            .await
            .map_err(refusal)?;
        }
        if let Some(wish) = wishes.into_iter().next() {
            return Ok(Applied {
                outcome: ActivityOutcome::Saved,
                subject_id: wish.work_id,
                title: Some(wish.title),
            });
        }
        let found = self.book_for(actor, book).await?;
        Ok(Applied {
            outcome: ActivityOutcome::Unchanged,
            subject_id: found.work_id,
            title: None,
        })
    }

    /// The series or person a follow names, when the patron may see it.
    async fn followed_for(
        &self,
        actor: &Actor<'_>,
        follow: &ActivityFollowRef,
    ) -> std::result::Result<super::entity_pages::EntityRef, PluginError> {
        let (kind, facet) = follow_kind(follow.kind);
        let unknown = || PluginError::not_found("the library has no such series or person");
        let Some(scope) = actor.scope.as_ref() else {
            return self
                .resolve_followed(kind, &follow.id)
                .await
                .map_err(refusal)?
                .ok_or_else(unknown);
        };
        let followed = self
            .followed_works(kind, &follow.id)
            .await
            .map_err(refusal)?
            .filter(|followed| !scope.hides_name(facet, &followed.entity.name))
            .ok_or_else(unknown)?;
        if self
            .hides_all_works(&followed.work_ids, scope)
            .await
            .map_err(refusal)?
        {
            return Err(unknown());
        }
        Ok(followed.entity)
    }

    /// Follows a series or person.
    async fn plugin_follows(
        &self,
        actor: &Actor<'_>,
        follow: &ActivityFollowRef,
    ) -> std::result::Result<Applied, PluginError> {
        let entity = self.followed_for(actor, follow).await?;
        let (kind, _) = follow_kind(follow.kind);
        let subject = DiscoverSubject::User(actor.user.id);
        let outcome = if self
            .follow_of(&subject, kind, &entity.id)
            .await
            .map_err(refusal)?
            .is_some()
        {
            ActivityOutcome::Unchanged
        } else {
            let identity = self.wishing_identity(&actor.user).await.map_err(refusal)?;
            self.set_follow(
                &subject,
                Some(identity.id),
                &FollowChoice {
                    kind,
                    id: &entity.id,
                    notify: None,
                    wish_track: None,
                },
                actor.origin(),
            )
            .await
            .map_err(refusal)?
            .ok_or_else(|| PluginError::not_found("the library has no such series or person"))?;
            ActivityOutcome::Saved
        };
        Ok(Applied {
            outcome,
            subject_id: entity.id,
            title: Some(entity.name),
        })
    }

    /// Stops following a series or person.
    async fn plugin_unfollows(
        &self,
        actor: &Actor<'_>,
        follow: &ActivityFollowRef,
    ) -> std::result::Result<Applied, PluginError> {
        let (kind, _) = follow_kind(follow.kind);
        let entity = self
            .resolve_followed(kind, &follow.id)
            .await
            .map_err(refusal)?;
        let subject = DiscoverSubject::User(actor.user.id);
        let removed = self
            .remove_follow(&subject, kind, &follow.id, actor.origin())
            .await
            .map_err(refusal)?;
        if !removed {
            // Following nothing hidden is all the patron may learn.
            self.followed_for(actor, follow).await?;
        }
        Ok(Applied {
            outcome: if removed {
                ActivityOutcome::Saved
            } else {
                ActivityOutcome::Unchanged
            },
            title: Some(
                entity
                    .as_ref()
                    .map_or_else(|| follow.id.clone(), |entity| entity.name.clone()),
            ),
            subject_id: entity.map_or_else(|| follow.id.clone(), |entity| entity.id),
        })
    }

    /// Records a saved change for the patron to see. Best effort: the change
    /// is made, and its event names the plugin too.
    async fn note_plugin_change(
        &self,
        actor: &Actor<'_>,
        kind: PluginChangeKind,
        applied: &Applied,
    ) {
        let title = match &applied.title {
            Some(title) => title.clone(),
            None => works::Entity::find_by_id(applied.subject_id.clone())
                .one(self.db())
                .await
                .ok()
                .flatten()
                .map_or_else(|| applied.subject_id.clone(), |work| work.title),
        };
        let now = Utc::now();
        let key = || {
            vec![
                batch::int(actor.user.id),
                batch::text(actor.plugin_key),
                batch::text(kind.as_str()),
                batch::text(&applied.subject_id),
            ]
        };
        let mut update = vec![batch::text(&title), batch::text(&now.to_rfc3339())];
        update.extend(key());
        let mut insert = key();
        insert.extend([batch::text(&title), batch::text(&now.to_rfc3339())]);
        let kept_since = now - chrono::Duration::days(PLUGIN_CHANGE_DAYS);
        let statements = vec![
            batch::exec(
                "DELETE FROM plugin_patron_changes WHERE user_id = ? AND changed_at < ?",
                vec![
                    batch::int(actor.user.id),
                    batch::text(&kept_since.to_rfc3339()),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO plugin_patron_changes \
                 (user_id, plugin_key, action, subject_id, title, changes, changed_at) \
                 VALUES (?, ?, ?, ?, ?, 0, ?)",
                insert,
            ),
            batch::exec(
                "UPDATE plugin_patron_changes SET changes = changes + 1, title = ?, \
                 changed_at = ? \
                 WHERE user_id = ? AND plugin_key = ? AND action = ? AND subject_id = ?",
                update,
            ),
        ];
        let operation_id = format!("plugin-change-{}", Uuid::new_v4());
        if let Err(err) = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await
        {
            tracing::warn!(plugin = %actor.plugin_key, error = %err, "a plugin's change was not recorded for its patron");
        }
    }

    /// What plugins changed for `user_id` in the last
    /// [`PLUGIN_CHANGE_DAYS`] days, newest first, at most `limit` of them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn plugin_changes_for(&self, user_id: i64, limit: u64) -> Result<Vec<PluginChange>> {
        use sea_orm::{QueryOrder as _, QuerySelect as _};
        let since = Utc::now() - chrono::Duration::days(PLUGIN_CHANGE_DAYS);
        Ok(plugin_patron_changes::Entity::find()
            .filter(plugin_patron_changes::Column::UserId.eq(user_id))
            .filter(plugin_patron_changes::Column::ChangedAt.gte(since.to_rfc3339()))
            .order_by_desc(plugin_patron_changes::Column::ChangedAt)
            .order_by_asc(plugin_patron_changes::Column::SubjectId)
            .limit(limit.min(self.result_row_cap()))
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(|row| {
                Some(PluginChange {
                    // A kind a newer release wrote is left out.
                    kind: PluginChangeKind::parse(&row.action)?,
                    plugin_key: row.plugin_key,
                    subject_id: row.subject_id,
                    title: row.title,
                    changes: row.changes,
                    changed_at: row.changed_at,
                })
            })
            .collect())
    }
}

/// Whether `scope` admits a store's listing of a book the library does not
/// hold.
fn listing_admitted(listing: &CatalogListingRecord, scope: &WorkScope) -> bool {
    scope.admits_unheld(&UnheldItem {
        authors: listing.detail.authors.as_deref(),
        narrators: listing.detail.narrators.as_deref(),
        series: listing.detail.series.as_deref(),
        genres: listing.categories.as_deref(),
        is_explicit: listing.detail.is_explicit,
    })
}

/// `name` as it is kept with a wish; `None` for a name of the library's own,
/// which always finds its work, and for an identifier that is none.
fn wish_name(name: BookName<'_>, caller_key: &str) -> Option<WishName> {
    use bookclerk_resolve::{normalize_identifier, IdentifierScheme};
    match name {
        BookName::Asin(asin) => {
            normalize_identifier(IdentifierScheme::Asin, asin).map(WishName::Asin)
        }
        BookName::Isbn(isbn) => {
            normalize_identifier(IdentifierScheme::Isbn, isbn).map(WishName::Isbn)
        }
        BookName::Product {
            plugin_key,
            product_id,
        } => Some(WishName::Product {
            plugin_key: plugin_key.unwrap_or(caller_key).to_owned(),
            product_id: product_id.to_owned(),
        }),
        BookName::Work(_) | BookName::Edition(_) => None,
    }
}

/// Whether `name` names the book of `wish`, for a wish whose book no store
/// has placed yet: a plugin wished for it by that name, or it carries the
/// identifier or store row. Its title says nothing: other books share it.
fn names_wish(name: BookName<'_>, caller_key: &str, wish: &TitleRequestRecord) -> bool {
    use bookclerk_resolve::{normalize_identifier, IdentifierScheme};
    let same = |scheme, given: &str, held: Option<&String>| {
        let given = normalize_identifier(scheme, given);
        given.is_some() && given == held.and_then(|held| normalize_identifier(scheme, held))
    };
    let named = match name {
        BookName::Asin(asin) => same(IdentifierScheme::Asin, asin, wish.asin.as_ref()),
        BookName::Isbn(isbn) => same(IdentifierScheme::Isbn, isbn, wish.isbn.as_ref()),
        BookName::Product {
            plugin_key,
            product_id,
        } => {
            // A wish's store rows name the store by its short id: `chirp`
            // for `source-chirp`.
            let store = store_name(plugin_key.unwrap_or(caller_key));
            wish.sources.iter().any(|row| {
                row.product_id == product_id
                    && (store == row.source
                        || store
                            .strip_suffix(row.source.as_str())
                            .is_some_and(|rest| rest.ends_with('-')))
            })
        }
        BookName::Work(_) | BookName::Edition(_) => false,
    };
    named || wish_name(name, caller_key).is_some_and(|name| wish.named_as.contains(&name))
}
