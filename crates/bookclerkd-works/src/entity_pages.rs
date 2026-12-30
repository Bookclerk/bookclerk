//! Series, author and narrator pages, and the Library's browse lists of
//! them.
//!
//! A page reads stored data only: the works the library holds come from
//! the Library's own rows, the series' or person's other books from the
//! shared listing pool, and the store's description from `store_entities`.
//! When that text is missing or older than a week, opening the page
//! queues a catalog fill and says so; the page reads again when the job
//! ends (see `docs/internals/discovery.md`). A person's biography and
//! picture may also come from the metadata providers, looked up the same
//! way by a person lookup, and an Administrator may write the biography.
//!
//! Patron scopes apply as everywhere: a scope that hides the series' or
//! person's name makes the page not found, held works outside the scope
//! are left out entirely, and store cards are kept only when the scope
//! admits them by their own metadata.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::AdminControl;
use bookclerk_discover::{MissingPrice, Recommendation, ShelfLanguages};
use bookclerk_library::{
    main_role, BiographyBody, BrowseKind, EntityBrowseCursor, EntityRef, EntityStoreText, Follow,
    FollowKind, LibraryStore, MatchPercent, PersonPageRows, PersonRole, RecordingTrack,
    SeriesBooks, SeriesCount, TrackGroup, WorkFormat, WorkKind, WorkRecording, WorkScope,
};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{
    caller_scope, caller_view, read_failed, summaries, summaries_with_covers, WorkFormatJson,
    WorkSummaryJson, WorksError,
};
use crate::taste_match::{average, match_cards, shown};
use crate::taste_radar::{taste_in_scope, KeptProfile};

/// Most collaborators a person page lists, and most narrators a series page.
const MAX_COLLABORATORS: usize = 24;

/// Most genre rows a narrator page lists.
const MAX_GENRE_ROWS: usize = 3;

/// Most works a tile of a Library browse list shows the cover of.
const TILE_COVERS: usize = 3;

/// Tiles one browse page returns when the caller does not say.
const DEFAULT_BROWSE_LIMIT: u64 = 60;

/// Most tiles one browse page returns.
const MAX_BROWSE_LIMIT: u64 = 200;

/// A series or person, as a page links to it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EntityLinkJson {
    /// The library's id for the series or person.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    id: String,
    /// Display name.
    #[schema(example = "The Expanse")]
    name: String,
}

impl From<EntityRef> for EntityLinkJson {
    fn from(e: EntityRef) -> Self {
        Self {
            id: e.id,
            name: e.name,
        }
    }
}

/// What a store says about a series or person.
#[derive(Debug, Default, Serialize, utoipa::ToSchema)]
pub(crate) struct StoreTextJson {
    /// The store's description or biography, whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Humanity has colonized the solar system.")]
    description: Option<String>,
    /// Same-origin path of the store's image (a series cover or a photo).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    image_path: Option<String>,
    /// The store's own page; absent for a caller who may not see store
    /// links.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://www.audible.com/series/B0123")]
    page_url: Option<String>,
    /// Storefront id of the store the text and the page are from, as a store
    /// card's `source` names it, or its PluginKey when that store is no
    /// longer registered here; absent when no store has said anything yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "audible")]
    source: Option<String>,
    /// How many books the store lists in the series (or by the person).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 9)]
    book_count: Option<u32>,
    /// True while a catalog fill queued for this page has not finished:
    /// read the page again when the caller's jobs change.
    #[schema(example = false)]
    filling: bool,
}

/// Where a biography or picture came from, for its credit line.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonCreditJson {
    /// PluginKey of the store or metadata provider that gave it.
    #[schema(example = "wikipedia")]
    provider: String,
    /// Who wrote or publishes it, as the provider names them; for a store's
    /// own text, the store's name. Absent when that store is no longer
    /// registered here.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Wikipedia")]
    name: Option<String>,
    /// The page it was read from. A store's page is absent for a caller
    /// who may not see store links.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://en.wikipedia.org/w/index.php?title=James_S._A._Corey&oldid=1")]
    url: Option<String>,
    /// Who made the picture, when the source says; show it with the
    /// picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Gage Skidmore")]
    credit: Option<String>,
    /// The licence it is shared under: an SPDX identifier for a biography,
    /// a plain name for a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "CC-BY-SA-4.0")]
    licence: Option<String>,
}

/// The biography a person page shows.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonBiographyJson {
    /// The biography as plain text; a blank line separates paragraphs.
    #[schema(example = "James S. A. Corey is the pen name of Daniel Abraham and Ty Franck.")]
    text: String,
    /// Where it came from; absent for one this library wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<PersonCreditJson>,
}

/// The picture a person page shows.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonPictureJson {
    /// Same-origin path of the picture.
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    image_path: String,
    /// Where it came from.
    source: PersonCreditJson,
}

/// Who a person is: the biography and picture to show, each from the first
/// source that has one. This library's own biography comes first, then a
/// store's, then the metadata providers' by plugin key.
#[derive(Debug, Default, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonAboutJson {
    /// The biography; absent when no source has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    biography: Option<PersonBiographyJson>,
    /// The picture; absent when no source has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    picture: Option<PersonPictureJson>,
    /// True while a lookup queued for this page has not finished: read the
    /// page again when the caller's jobs change.
    #[schema(example = false)]
    filling: bool,
    /// True when the caller may write this library's own biography
    /// (`PUT /api/contributors/{id}/biography`).
    #[schema(example = true)]
    editable: bool,
}

/// One entry of a series page, in reading order.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SeriesEntryJson {
    /// The entry's work.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// Position in the series, as the store gave it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2")]
    position: Option<String>,
    /// The work as the Library lists it, when the library holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<WorkSummaryJson>,
    /// The store card, when the library does not hold it.
    #[serde(skip_serializing_if = "Option::is_none")]
    card: Option<Recommendation>,
    /// True when the caller has an open wish for the work that this
    /// track's recording answers (one for this kind of recording, or one
    /// naming no edition); another patron's wish does not count.
    #[schema(example = false)]
    wished: bool,
}

/// One kind of recording a series exists in, as a series page's tab.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SeriesTrackJson {
    /// Pass as `track` to open the page on this recording.
    #[schema(example = "dramatisation:full:en")]
    key: String,
    /// The kind of recording.
    recording: RecordingTrack,
    /// How many books the series has in this kind, before the caller's
    /// scope, counted as the page's `books`.
    #[schema(example = 9)]
    entries: usize,
    /// How many of those the library holds in this kind.
    #[schema(example = 4)]
    held: usize,
}

/// Query of `GET /api/series/{id}`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct SeriesQuery {
    /// The `key` of one of the page's `tracks`; absent, unknown or blank
    /// opens the track the library holds most of.
    track: Option<String>,
}

/// `GET /api/series/{id}`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SeriesPageJson {
    /// The series' id: the one asked for, or the one it merged into.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    id: String,
    /// Display name.
    #[schema(example = "The Expanse")]
    name: String,
    /// The series' authors, most books first.
    authors: Vec<EntityLinkJson>,
    /// Who reads its books, most books first, at most 24.
    narrators: Vec<EntityLinkJson>,
    /// What a store says about the series.
    store: StoreTextJson,
    /// The kinds of recording the series exists in (narrated, dramatised,
    /// abridged, another language), by key; one per tab.
    tracks: Vec<SeriesTrackJson>,
    /// The `key` of the track `entries` show; absent when the series has
    /// no recordings to split.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "narration:full:en")]
    track: Option<String>,
    /// The entries the caller may see in the shown track, in reading order.
    /// An entry with no recording of that kind is left out.
    entries: Vec<SeriesEntryJson>,
    /// How many of `books` the library holds (in the shown track).
    #[schema(example = 4)]
    held: usize,
    /// How many books the series has in the shown track, of those the
    /// caller may see. Two entries can be one book, so it can be less than
    /// `entries` lists. A box set is none, unless the series is sold only
    /// in box sets; the books only a held one contains count. A book that
    /// is not out yet is none until the library holds it. The library's
    /// statistics count the same way.
    #[schema(example = 9)]
    books: usize,
    /// What the `books` the library lacks cost together, from each one's
    /// cheapest store; absent when none has a price, or for a caller who
    /// may not see prices. An entry for a book that a held box set contains
    /// is not in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    missing: Option<MissingPrice>,
    /// The caller's follow of the series (and the track it keeps wishing
    /// in); absent when they do not follow it.
    #[serde(skip_serializing_if = "Option::is_none")]
    follow: Option<Follow>,
    /// How well the series' books go with the caller's taste together, 0 to 100:
    /// the average of the matches known among `entries`; absent
    /// when fewer than two are.
    #[serde(skip_serializing_if = "Option::is_none")]
    taste_match: Option<MatchPercent>,
}

/// A series on a person page.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonSeriesJson {
    /// The series' id.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    id: String,
    /// Display name.
    #[schema(example = "The Expanse")]
    name: String,
    /// The person's books in it that the page shows, each one of `held` or
    /// `others`.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    work_ids: Vec<String>,
}

/// The books of a person page in one language the caller does not read.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct LanguageGroupJson {
    /// Normalized language code.
    #[schema(example = "es")]
    language: String,
    /// The works in it, each one of `held` or `others`, by id.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    work_ids: Vec<String>,
}

/// What one work of a person page is recorded as, so its one card can name
/// every form of it.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct WorkRecordingsJson {
    /// The work, one of `held` or `others`.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// Its kinds of recording, the ones the library holds first.
    recordings: Vec<RecordingCountJson>,
}

/// One kind of recording of a work, with how many there are of it.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct RecordingCountJson {
    /// The kind, whether it is abridged, and its language.
    recording: RecordingTrack,
    /// Recordings of the kind the library holds or a store sells: two
    /// narrators' readings are two.
    #[schema(example = 2)]
    count: usize,
    /// Whether the library holds one of them.
    #[schema(example = true)]
    held: bool,
    /// Whether it is in a language the caller does not read.
    #[schema(example = false)]
    other_language: bool,
}

/// A person a page names with a count of shared books.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct CollaboratorJson {
    /// The person's id.
    #[schema(example = "ctb_5d1f0e4a")]
    id: String,
    /// Display name.
    #[schema(example = "Jefferson Mays")]
    name: String,
    /// Books on the page they are credited on.
    #[schema(example = 9)]
    works: usize,
}

impl CollaboratorJson {
    /// The person's name and id alone.
    fn into_link(self) -> EntityLinkJson {
        EntityLinkJson {
            id: self.id,
            name: self.name,
        }
    }
}

/// One genre row of a narrator's page.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct GenreRowJson {
    /// The genre label.
    #[schema(example = "Science Fiction")]
    name: String,
    /// The works of `others` in it, in their order there.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    work_ids: Vec<String>,
}

/// `GET /api/contributors/{id}`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PersonPageJson {
    /// The person's id: the one asked for, or the one it merged into.
    #[schema(example = "ctb_5d1f0e4a")]
    id: String,
    /// Display name.
    #[schema(example = "James S. A. Corey")]
    name: String,
    /// What a store says about the person.
    store: StoreTextJson,
    /// Their biography and picture, with where each came from.
    about: PersonAboutJson,
    /// Their books the library holds, by title.
    held: Vec<WorkSummaryJson>,
    /// The series of their books, by name.
    series: Vec<PersonSeriesJson>,
    /// Their other books the pool knows, newest first. A book sold in one
    /// of the caller's languages is shown as sold in it.
    others: Vec<Recommendation>,
    /// The books of `held` and `others` in languages the caller does not
    /// read, one group a language, most books first. The caller's languages
    /// are those of their Discover shelves: the one chosen in Preferences,
    /// else the ones they listen in. A book in none of the groups is in one
    /// of them, or in a language no store gave.
    other_languages: Vec<LanguageGroupJson>,
    /// What the works of `held` and `others` are recorded as, by work id:
    /// each work is listed once above, whatever forms it comes in. A work
    /// whose recordings are of no known kind is left out.
    recordings: Vec<WorkRecordingsJson>,
    /// What they did in each work of `held` and `others`, and the formats it
    /// comes in, by work id. A page sorts its books by these: what someone
    /// wrote, what they only read, and their comics and podcasts.
    works: Vec<PersonWorkJson>,
    /// The narrators of the works they wrote, most works first, without
    /// themselves.
    read_by: Vec<CollaboratorJson>,
    /// The authors of the works they read, most works first, without
    /// themselves.
    reads: Vec<CollaboratorJson>,
    /// The top genres of `others`, for someone who reads more than they
    /// write; empty for anyone else.
    genres: Vec<GenreRowJson>,
    /// The caller's follow of the person; absent when they do not follow
    /// them.
    #[serde(skip_serializing_if = "Option::is_none")]
    follow: Option<Follow>,
    /// How well the person's books go with the caller's taste together, 0 to 100:
    /// the average of the matches known among `held` and `others`; absent
    /// when fewer than two are.
    #[serde(skip_serializing_if = "Option::is_none")]
    taste_match: Option<MatchPercent>,
}

/// What a person did in a work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PersonRoleJson {
    /// Wrote it (hosted it, for a podcast).
    Author,
    /// Narrated it.
    Narrator,
}

/// A person's part in one work of their page.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct PersonWorkJson {
    /// The work, one of `held` or `others`.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// What they did in it; both for an author who reads their own book.
    roles: Vec<PersonRoleJson>,
    /// The formats the library or a store has it in, in the order of the
    /// format tabs; empty when none is known.
    formats: Vec<WorkFormatJson>,
}

impl From<PersonRole> for PersonRoleJson {
    fn from(role: PersonRole) -> Self {
        match role {
            PersonRole::Author => Self::Author,
            PersonRole::Narrator => Self::Narrator,
        }
    }
}

/// Query of the Library browse lists.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct BrowseQuery {
    /// `next_cursor` of the previous page.
    cursor: Option<String>,
    /// Tiles per page, 1 to 200 (default 60).
    limit: Option<u64>,
    /// Count only the works the library has in this format, and leave out
    /// a series or person with none.
    #[param(inline)]
    format: Option<WorkFormatJson>,
}

/// One tile of a Library browse list.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EntityTileJson {
    /// The series' or person's id.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    id: String,
    /// Display name.
    #[schema(example = "The Expanse")]
    name: String,
    /// Held works it names that the caller may see.
    #[schema(example = 4)]
    works: u64,
    /// Same-origin paths of the covers of up to three of those works; empty
    /// when none has one.
    #[schema(example = json!(["/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ"]))]
    cover_paths: Vec<String>,
    /// Same-origin path of the person's picture; absent for a series, and
    /// for a person no source has a picture of.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYS5qcGcifQ")]
    picture_path: Option<String>,
    /// How well the held works it names go with the caller's taste together, 0 to 100:
    /// the average of the matches known among those the caller may see; absent
    /// when fewer than two are.
    #[serde(skip_serializing_if = "Option::is_none")]
    taste_match: Option<MatchPercent>,
}

/// One page of a Library browse list.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct EntityBrowseJson {
    /// The tiles, by name.
    items: Vec<EntityTileJson>,
    /// Pass as `cursor` for the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "eyJuYW1lX2tleSI6ImR1bmUiLCJpZCI6InNlcl8xIn0")]
    next_cursor: Option<String>,
}

/// `GET /api/works/{work_id}/entities`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorkEntitiesJson {
    /// The work's series.
    series: Vec<EntityLinkJson>,
    /// Its authors (on the work, a recording or an edition).
    authors: Vec<EntityLinkJson>,
    /// Its narrators.
    narrators: Vec<EntityLinkJson>,
}

/// The caller's follow of a series or person; `None` when they do not
/// follow it or cannot be resolved to a follower (a page still answers).
///
/// # Errors
///
/// A 500 when the follows cannot be read, as for the page's other reads:
/// a page that showed "not following" then would offer a Follow button
/// that resets the follow's settings.
async fn caller_follow(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    kind: FollowKind,
    id: &str,
    route: &str,
) -> Result<Option<Follow>, WorksError> {
    let Ok((key, _)) = crate::auth::prefs_subject_for_caller(state, headers).await else {
        return Ok(None);
    };
    let Some(subject) = bookclerk_library::DiscoverSubject::parse(&key) else {
        return Ok(None);
    };
    library
        .follow_of(&subject, kind, id)
        .await
        .map_err(|e| read_failed(route, &e))
}

/// The languages the caller reads in, by the rule their Discover shelves
/// follow ([`bookclerk_discover::subject_languages`]).
///
/// # Returns
///
/// [`ShelfLanguages::Every`], which sets no book apart, for a caller with
/// no preferences of their own to read, or when the read fails (logged):
/// the page still answers.
pub(crate) async fn caller_languages(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    route: &str,
) -> ShelfLanguages {
    let Ok((key, _)) = crate::auth::prefs_subject_for_caller(state, headers).await else {
        return ShelfLanguages::Every;
    };
    let Ok(subject) = crate::auth::discover_subject(&key) else {
        return ShelfLanguages::Every;
    };
    let opts = crate::discover_jobs::discover_options(&state.config.read().await.clone(), None);
    bookclerk_discover::subject_languages(library, &subject, &opts)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, route, "the caller's languages could not be read");
            ShelfLanguages::Every
        })
}

/// The works of `visible` in languages outside `languages`, one group a
/// language, most works first.
///
/// A held work is in the languages of the recordings the library holds of
/// it: one of them the caller reads, or of no known language, keeps it out
/// of every group. A store card is in the language it is sold in.
///
/// # Arguments
///
/// * `visible` - The page's works.
/// * `recordings` - Their recordings ([`LibraryStore::work_recordings`]).
/// * `languages` - The caller's languages.
fn other_languages(
    visible: &VisibleWorks,
    recordings: &BTreeMap<String, Vec<WorkRecording>>,
    languages: &ShelfLanguages,
) -> Vec<LanguageGroupJson> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for work in visible.held.keys() {
        let others: Option<BTreeSet<String>> = recordings
            .get(work)
            .into_iter()
            .flatten()
            .filter(|r| r.held)
            .map(|r| {
                let language = r.track.as_ref().and_then(|t| t.language.as_deref());
                languages.other_language(language)
            })
            .collect();
        if let Some(language) = others.and_then(|codes| codes.into_iter().next()) {
            groups.entry(language).or_default().push(work.clone());
        }
    }
    for (work, card) in &visible.cards {
        if let Some(language) = languages.other_language(card.language.as_deref()) {
            groups.entry(language).or_default().push(work.clone());
        }
    }
    let mut groups: Vec<LanguageGroupJson> = groups
        .into_iter()
        .map(|(language, work_ids)| LanguageGroupJson { language, work_ids })
        .collect();
    // Already by code; a stable sort keeps that order among equal counts.
    groups.sort_by_key(|g| std::cmp::Reverse(g.work_ids.len()));
    groups
}

/// The kinds of recording of each work, the held ones first, then the ones
/// there are most of.
///
/// A recording the library neither holds nor knows a store listing of is
/// left out: nobody can get it here.
///
/// # Arguments
///
/// * `recordings` - The recordings of the page's works
///   ([`LibraryStore::work_recordings`]).
/// * `languages` - The caller's languages.
fn recording_counts(
    recordings: BTreeMap<String, Vec<WorkRecording>>,
    languages: &ShelfLanguages,
) -> Vec<WorkRecordingsJson> {
    let mut out = Vec::new();
    for (work_id, recordings) in recordings {
        let mut counts: Vec<RecordingCountJson> = Vec::new();
        for recording in recordings {
            if !recording.held && recording.listing_ids.is_empty() {
                continue;
            }
            let Some(track) = recording.track else {
                continue;
            };
            if let Some(known) = counts.iter_mut().find(|c| c.recording == track) {
                known.count += 1;
                known.held |= recording.held;
            } else {
                counts.push(RecordingCountJson {
                    other_language: languages
                        .other_language(track.language.as_deref())
                        .is_some(),
                    recording: track,
                    count: 1,
                    held: recording.held,
                });
            }
        }
        if counts.is_empty() {
            continue;
        }
        counts.sort_by_key(|c| std::cmp::Reverse((c.held, c.count)));
        out.push(WorkRecordingsJson {
            work_id,
            recordings: counts,
        });
    }
    out
}

/// A 404 that reads the same for a missing and a hidden page.
pub(crate) fn not_found(what: &str) -> WorksError {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorMessage::new(format!("{what} not found"))),
    )
}

/// What a page shows of a list of works: the held ones the caller may see,
/// the store cards of the rest the scope admits, and how many it hid.
struct VisibleWorks {
    /// Held works inside the scope, by work id.
    held: BTreeMap<String, WorkSummaryJson>,
    /// Cards of works the library does not hold, by work id.
    cards: BTreeMap<String, Recommendation>,
    /// Works left out because the scope hides them.
    hidden: usize,
}

impl VisibleWorks {
    /// Works shown.
    fn len(&self) -> usize {
        self.held.len() + self.cards.len()
    }

    /// The average match with the viewer's taste of the works shown.
    fn taste_match(&self) -> Option<MatchPercent> {
        average(
            self.held
                .values()
                .map(|work| work.taste_match)
                .chain(self.cards.values().map(|card| card.taste_match)),
        )
    }
}

/// What the caller's scope admits of a list of works, before it is
/// shown: the held rows and the store cards, and how many it hid.
pub(crate) struct ScopedWorks {
    /// Held works inside the scope.
    pub(crate) held: Vec<bookclerk_library::LibraryWorkRow>,
    /// Cards of works the library does not hold, by work id, that the
    /// scope admits.
    pub(crate) cards: BTreeMap<String, Recommendation>,
    /// Works left out because the scope hides them.
    pub(crate) hidden: usize,
}

impl ScopedWorks {
    /// The admitted work ids, in `order`'s order.
    pub(crate) fn ids_in(&self, order: &[String]) -> Vec<String> {
        let held: BTreeSet<&str> = self.held.iter().map(|r| r.work_id.as_str()).collect();
        let mut seen = BTreeSet::new();
        order
            .iter()
            .filter(|w| held.contains(w.as_str()) || self.cards.contains_key(*w))
            .filter(|w| seen.insert(w.as_str()))
            .cloned()
            .collect()
    }

    /// True when the scope hid every work there was.
    pub(crate) fn all_hidden(&self) -> bool {
        self.held.is_empty() && self.cards.is_empty() && self.hidden > 0
    }
}

/// Splits `work_ids` into what the caller's scope admits, as a page shows
/// it; the follow routes and the follow check wish and notify only for
/// these.
///
/// With a `track`, only that kind of recording counts: a work is held when
/// the library holds it in the track, and a card shows only the track's
/// listings, so a work held narrated still shows the dramatised card on
/// the dramatised track. A work with no recording in the track is left
/// out.
///
/// With `languages`, and no `track`, a card shows the work as it is sold
/// in them when it is ([`bookclerk_discover::work_cards`]).
///
/// # Errors
///
/// A 500 when the library or the store cards cannot be read.
pub(crate) async fn scoped_works(
    state: &AppState,
    library: &LibraryStore,
    work_ids: &[String],
    track: Option<&TrackGroup>,
    scope: Option<&WorkScope>,
    languages: Option<&ShelfLanguages>,
    route: &str,
) -> Result<ScopedWorks, WorksError> {
    let work_ids: Vec<String> = match track {
        Some(group) => work_ids
            .iter()
            .filter(|w| group.works.contains_key(*w))
            .cloned()
            .collect(),
        None => work_ids.to_vec(),
    };
    let work_ids = work_ids.as_slice();
    let all_held: BTreeSet<String> = match track {
        Some(group) => group
            .works
            .iter()
            .filter(|(_, w)| w.held)
            .map(|(id, _)| id.clone())
            .collect(),
        None => library
            .held_works_among(work_ids, None)
            .await
            .map_err(|e| read_failed(route, &e))?
            .into_iter()
            .map(|r| r.work_id)
            .collect(),
    };
    let held_ids: Vec<String> = work_ids
        .iter()
        .filter(|w| all_held.contains(*w))
        .cloned()
        .collect();
    let held = library
        .held_works_among(&held_ids, scope)
        .await
        .map_err(|e| read_failed(route, &e))?;
    let mut hidden = all_held.len() - held.len().min(all_held.len());
    let mut unheld: Vec<String> = work_ids
        .iter()
        .filter(|w| !all_held.contains(*w))
        .cloned()
        .collect();
    // A work unheld on this track may be held in another recording. The
    // caller's scope judges a held work by its Library row (library tags
    // included), which a store card cannot show, so such a work is kept
    // only when the scoped Library admits it.
    if let (Some(_), Some(scope)) = (track, scope) {
        let elsewhere: BTreeSet<String> = library
            .held_works_among(&unheld, None)
            .await
            .map_err(|e| read_failed(route, &e))?
            .into_iter()
            .map(|r| r.work_id)
            .collect();
        if !elsewhere.is_empty() {
            let ids: Vec<String> = elsewhere.iter().cloned().collect();
            let admitted: BTreeSet<String> = library
                .held_works_among(&ids, Some(scope))
                .await
                .map_err(|e| read_failed(route, &e))?
                .into_iter()
                .map(|r| r.work_id)
                .collect();
            let before = unheld.len();
            unheld.retain(|w| !elsewhere.contains(w) || admitted.contains(w));
            hidden += before - unheld.len();
        }
    }
    let storefronts = storefront_ids(state).await;
    let now = chrono::Utc::now();
    let cards = match track {
        Some(group) => {
            let by_work: BTreeMap<String, Vec<String>> = unheld
                .iter()
                .filter_map(|w| Some((w.clone(), group.works.get(w)?.listing_ids.clone())))
                .filter(|(_, ids)| !ids.is_empty())
                .collect();
            bookclerk_discover::listing_cards(library, by_work, &storefronts, now).await
        }
        None => {
            bookclerk_discover::work_cards(library, &unheld, &storefronts, now, languages).await
        }
    };
    let mut cards = cards.map_err(|e| {
        tracing::error!(error = %e, route, "store cards could not be read");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the library could not be read")),
        )
    })?;
    if let Some(scope) = scope {
        let before = cards.len();
        cards.retain(|_, card| scope.admits_unheld(&card.unheld_item()));
        hidden += before - cards.len();
    }
    Ok(ScopedWorks {
        held,
        cards,
        hidden,
    })
}

/// Who an entity page is shown to.
#[derive(Clone, Copy)]
struct Viewer<'a> {
    /// The patron whose progress its books carry; none for the operator.
    user_id: Option<i64>,
    /// The part of the library they may see; none for all of it.
    scope: Option<&'a WorkScope>,
    /// Whether they see prices and store links.
    sees_prices: bool,
    /// Their taste, when books can be measured against it.
    taste: Option<&'a KeptProfile>,
    /// The languages store cards are shown in where they can be; none to
    /// show every listing of a work.
    languages: Option<&'a ShelfLanguages>,
}

/// Splits `work_ids` into what the caller may see, ready to show
/// ([`scoped_works`]).
async fn visible_works(
    state: &AppState,
    library: &LibraryStore,
    work_ids: &[String],
    track: Option<&TrackGroup>,
    viewer: Viewer<'_>,
    route: &str,
) -> Result<VisibleWorks, WorksError> {
    let Viewer {
        user_id,
        scope,
        sees_prices,
        taste,
        languages,
    } = viewer;
    let ScopedWorks {
        held,
        mut cards,
        hidden,
    } = scoped_works(state, library, work_ids, track, scope, languages, route).await?;
    let (held, held_covers) =
        summaries_with_covers(state, library, user_id, taste, held, route).await?;
    let held: BTreeMap<String, WorkSummaryJson> =
        held.into_iter().map(|s| (s.id.clone(), s)).collect();
    for card in cards.values_mut() {
        state
            .covers
            .decorate(card.cover_url.as_deref(), &mut card.cover_path);
        if !sees_prices {
            card.hide_prices_and_links();
        }
    }
    match_cards(state, library, taste, cards.values_mut().collect()).await;
    crate::covers::prefetch(
        state,
        held_covers
            .into_iter()
            .chain(cards.values().filter_map(|c| c.cover_url.clone())),
    );
    Ok(VisibleWorks {
        held,
        cards,
        hidden,
    })
}

/// The wire form of a page's store text; queues a fill when it is due.
async fn store_text(
    state: &AppState,
    library: &LibraryStore,
    text: EntityStoreText,
    sees_links: bool,
) -> StoreTextJson {
    let filling = crate::catalog_fill::want_page_entities(state, library, &text.keys).await;
    let Some(profile) = text.profile else {
        return StoreTextJson {
            filling,
            ..StoreTextJson::default()
        };
    };
    StoreTextJson {
        description: profile.description,
        image_path: profile
            .image_url
            .as_deref()
            .and_then(|url| state.covers.path_for(url)),
        page_url: profile.page_url.filter(|_| sees_links),
        source: match text.profile_key {
            Some(key) => Some(
                storefront_ids(state)
                    .await
                    .remove(&key.scheme)
                    .unwrap_or(key.scheme),
            ),
            None => None,
        },
        book_count: profile.book_count,
        filling,
    }
}

/// The biography and picture of `person` to show, and a lookup asked for
/// when they are due.
///
/// # Errors
///
/// A 500 when the stored biographies cannot be read.
async fn person_about(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    person: &str,
    store: &EntityStoreText,
    sees_links: bool,
    route: &str,
) -> Result<PersonAboutJson, WorksError> {
    let written = library
        .written_biography(person)
        .await
        .map_err(|e| read_failed(route, &e))?;
    let profiles = library
        .person_profiles(person)
        .await
        .map_err(|e| read_failed(route, &e))?;
    let filling = crate::person_lookup::want_page_person(state, library, person).await;
    let editable =
        crate::auth::library_administrator(state, headers, Some(AdminControl::FixCatalog))
            .await
            .is_ok();
    let store_url = store
        .profile
        .as_ref()
        .and_then(|p| p.page_url.clone())
        .filter(|_| sees_links);
    let store_names = store_names(state).await;
    let of_store = |provider: &str, url: Option<String>| PersonCreditJson {
        provider: provider.to_string(),
        name: store_names.get(provider).cloned(),
        url,
        credit: None,
        licence: None,
    };
    let store_biography = store
        .profile
        .as_ref()
        .and_then(|p| p.description.clone())
        .filter(|text| !text.trim().is_empty())
        .zip(store.profile_key.as_ref())
        .map(|(text, key)| PersonBiographyJson {
            text,
            source: Some(of_store(&key.scheme, store_url.clone())),
        });
    let biography = written
        .map(|w| PersonBiographyJson {
            text: w.text,
            source: None,
        })
        .or(store_biography)
        .or_else(|| {
            profiles.iter().find_map(|p| {
                let b = p.biography.clone()?;
                Some(PersonBiographyJson {
                    text: b.text,
                    source: Some(PersonCreditJson {
                        provider: p.provider.clone(),
                        name: Some(b.source_name),
                        url: b.source_url,
                        credit: None,
                        licence: b.licence,
                    }),
                })
            })
        });
    let store_picture = store.image.as_ref().and_then(|(key, url)| {
        // The store's page belongs to the profile, not to another id's image.
        let page = store_url
            .clone()
            .filter(|_| store.profile_key.as_ref() == Some(key));
        Some(PersonPictureJson {
            image_path: state.covers.path_for(url)?,
            source: of_store(&key.scheme, page),
        })
    });
    let picture = store_picture.or_else(|| {
        profiles.into_iter().find_map(|p| {
            let picture = p.picture?;
            Some(PersonPictureJson {
                image_path: state.covers.path_for(&picture.image_url)?,
                source: PersonCreditJson {
                    provider: p.provider,
                    name: Some(picture.source_name),
                    url: picture.source_url,
                    credit: picture.credit,
                    licence: picture.licence,
                },
            })
        })
    });
    Ok(PersonAboutJson {
        biography,
        picture,
        filling,
        editable,
    })
}

/// The people credited in `role` on `works`, most works first, without
/// those the scope hides by name.
async fn people_by_count(
    library: &LibraryStore,
    works: &[String],
    role: PersonRole,
    scope: Option<&WorkScope>,
    skip: Option<&str>,
    route: &str,
) -> Result<Vec<CollaboratorJson>, WorksError> {
    let mut people: Vec<CollaboratorJson> = library
        .people_of_works(works, role)
        .await
        .map_err(|e| read_failed(route, &e))?
        .into_iter()
        .filter(|p| Some(p.entity.id.as_str()) != skip)
        .filter(|p| scope.is_none_or(|s| !s.hides_person(&p.entity.name)))
        .map(|p| CollaboratorJson {
            works: p.work_ids.len(),
            id: p.entity.id,
            name: p.entity.name,
        })
        .collect();
    // Already by name; a stable sort keeps that order among equal counts.
    people.sort_by_key(|p| std::cmp::Reverse(p.works));
    Ok(people)
}

/// Who else worked on the works of `page` the person has `role` in: the
/// narrators of what they wrote, or the authors of what they read. At most
/// [`MAX_COLLABORATORS`], and someone who reads their own books is not named
/// beside themselves.
async fn worked_with(
    library: &LibraryStore,
    page: &PersonPageRows,
    shown: &[String],
    role: PersonRole,
    scope: Option<&WorkScope>,
    route: &str,
) -> Result<Vec<CollaboratorJson>, WorksError> {
    let theirs: Vec<String> = shown
        .iter()
        .filter(|w| page.works.get(*w).is_some_and(|r| r.contains(&role)))
        .cloned()
        .collect();
    if theirs.is_empty() {
        return Ok(Vec::new());
    }
    let other = match role {
        PersonRole::Author => PersonRole::Narrator,
        PersonRole::Narrator => PersonRole::Author,
    };
    let mut people =
        people_by_count(library, &theirs, other, scope, Some(&page.person.id), route).await?;
    people.truncate(MAX_COLLABORATORS);
    Ok(people)
}

/// The person's part in each of the `shown` works of `page`, and the formats
/// it comes in.
///
/// # Arguments
///
/// * `recordings` - The works' recordings ([`LibraryStore::work_recordings`]).
///
/// # Errors
///
/// A 500 when the works cannot be read.
async fn person_works(
    library: &LibraryStore,
    page: &PersonPageRows,
    shown: &[String],
    recordings: &BTreeMap<String, Vec<WorkRecording>>,
    route: &str,
) -> Result<Vec<PersonWorkJson>, WorksError> {
    let kinds = library
        .works_by_ids(shown)
        .await
        .map_err(|e| read_failed(route, &e))?;
    let mut works: Vec<PersonWorkJson> = shown
        .iter()
        .filter_map(|id| {
            let formats: BTreeSet<WorkFormat> =
                match kinds.get(id).and_then(|w| WorkKind::parse(&w.kind)) {
                    Some(kind) => recordings
                        .get(id)
                        .into_iter()
                        .flatten()
                        .filter(|r| r.held || !r.listing_ids.is_empty())
                        .flat_map(|r| r.formats(kind))
                        .collect(),
                    None => BTreeSet::new(),
                };
            Some(PersonWorkJson {
                work_id: id.clone(),
                roles: page.works.get(id)?.iter().map(|r| (*r).into()).collect(),
                formats: formats.into_iter().map(Into::into).collect(),
            })
        })
        .collect();
    works.sort_by(|a, b| a.work_id.cmp(&b.work_id));
    Ok(works)
}

/// Today's date, as stored dates start.
fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// A series the library holds part of.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct OpenSeries {
    /// The series.
    pub series: EntityRef,
    /// A held book of it.
    pub work_id: String,
    /// How many of its books there are and are held, in the track its page
    /// opens on.
    pub count: SeriesCount,
}

/// How many begun series are counted at a time.
const COUNTED_SERIES: usize = 40;

/// The series the library holds some books of but not all, those that lack
/// fewest first, as their pages count them.
///
/// Counting reads the books of a series, so they are counted a batch at a
/// time, those that lack the fewest entries first, and of two that lack as
/// many books that order stands. It stops early only once enough lack a
/// single book, which none after them can better.
///
/// # Arguments
///
/// * `scope` - What the reader may see; `None` for all of it.
/// * `most` - How many to return.
/// * `route` - The route errors are logged under.
///
/// # Errors
///
/// A 500 when the library or the store cards cannot be read.
#[doc(hidden)]
pub async fn series_to_finish(
    state: &AppState,
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    most: usize,
    route: &str,
) -> Result<Vec<OpenSeries>, WorksError> {
    let begun = library
        .series_begun(scope)
        .await
        .map_err(|e| read_failed(route, &e))?;
    let today = today();
    let lacks = |series: &OpenSeries| series.count.books - series.count.held;
    let mut open: Vec<OpenSeries> = Vec::new();
    for ids in begun.chunks(COUNTED_SERIES) {
        let mut batch = library
            .series_books(ids)
            .await
            .map_err(|e| read_failed(route, &e))?;
        let order: BTreeMap<&String, usize> =
            ids.iter().enumerate().map(|(at, id)| (id, at)).collect();
        batch.sort_by_key(|series| order.get(&series.series.id).copied());
        let seen = match scope {
            Some(scope) => Some(seen_in_scope(state, library, &batch, scope, route).await?),
            None => None,
        };
        for series in batch {
            let Some(mut group) =
                bookclerk_library::default_track(&series.tracks).and_then(|i| series.tracks.get(i))
            else {
                continue;
            };
            // Its page opens on the next track the reader sees any of when
            // the scope hides all of this one.
            let mut of_next = None;
            let seen = seen.as_ref().and_then(|seen| seen.get(&group.track.key()));
            if let (Some(scope), Some(seen)) = (scope, seen) {
                if !group.works.keys().any(|id| seen.contains(id)) {
                    let next = next_seen_track(state, library, &series, group, scope, route);
                    let Some((other, shown)) = next.await? else {
                        continue;
                    };
                    group = other;
                    of_next = Some(shown);
                }
            }
            let seen = of_next.as_ref().or(seen);
            let count = series.count(group, seen, &today);
            if count.held == count.books {
                continue;
            }
            let cover = series
                .entries
                .iter()
                .map(|entry| &entry.work_id)
                .find(|id| {
                    group.works.get(*id).is_some_and(|work| work.held)
                        && seen.is_none_or(|seen| seen.contains(*id))
                });
            if let Some(work_id) = cover.filter(|_| count.held > 0).cloned() {
                open.push(OpenSeries {
                    series: series.series,
                    work_id,
                    count,
                });
            }
        }
        if open.iter().filter(|series| lacks(series) == 1).count() >= most {
            break;
        }
    }
    open.sort_by_key(lacks);
    open.truncate(most);
    Ok(open)
}

/// The first track of `series` but `hidden` that a reader in `scope` sees
/// any work of, as `GET /api/series/{id}` picks it, with the works they see.
///
/// # Returns
///
/// `None` when they see nothing of the series.
///
/// # Errors
///
/// A 500 when the library or the store cards cannot be read.
async fn next_seen_track<'a>(
    state: &AppState,
    library: &LibraryStore,
    series: &'a SeriesBooks,
    hidden: &TrackGroup,
    scope: &WorkScope,
    route: &str,
) -> Result<Option<(&'a TrackGroup, BTreeSet<String>)>, WorksError> {
    for other in series.tracks.iter().filter(|g| g.track != hidden.track) {
        let seen = seen_of_track(state, library, other, scope, route).await?;
        if !seen.is_empty() {
            return Ok(Some((other, seen)));
        }
    }
    Ok(None)
}

/// The works of `group` a reader in `scope` is shown.
///
/// # Errors
///
/// A 500 when the library or the store cards cannot be read.
async fn seen_of_track(
    state: &AppState,
    library: &LibraryStore,
    group: &TrackGroup,
    scope: &WorkScope,
    route: &str,
) -> Result<BTreeSet<String>, WorksError> {
    let works: Vec<String> = group.works.keys().cloned().collect();
    let shown = scoped_works(
        state,
        library,
        &works,
        Some(group),
        Some(scope),
        None,
        route,
    )
    .await?;
    let mut seen: BTreeSet<String> = shown.held.into_iter().map(|work| work.work_id).collect();
    seen.extend(shown.cards.into_keys());
    Ok(seen)
}

/// The works of `batch` a reader in `scope` is shown on the series' pages,
/// each series in the track its page opens on, by [`RecordingTrack::key`].
///
/// One track's series are read together. Two tracks are not: a work's card
/// in one can pass the scope where its card in another does not.
///
/// # Errors
///
/// A 500 when the library or the store cards cannot be read.
async fn seen_in_scope(
    state: &AppState,
    library: &LibraryStore,
    batch: &[SeriesBooks],
    scope: &WorkScope,
    route: &str,
) -> Result<BTreeMap<String, BTreeSet<String>>, WorksError> {
    let mut shown: BTreeMap<String, TrackGroup> = BTreeMap::new();
    for series in batch {
        let Some(group) =
            bookclerk_library::default_track(&series.tracks).and_then(|i| series.tracks.get(i))
        else {
            continue;
        };
        let shown = shown
            .entry(group.track.key())
            .or_insert_with(|| TrackGroup {
                track: group.track.clone(),
                works: BTreeMap::new(),
            });
        for (id, work) in &group.works {
            let known = shown
                .works
                .entry(id.clone())
                .or_insert_with(|| work.clone());
            known.held |= work.held;
            known.listing_ids.extend(work.listing_ids.iter().cloned());
        }
    }
    let mut seen = BTreeMap::new();
    for (key, group) in shown {
        let works = seen_of_track(state, library, &group, scope, route).await?;
        seen.insert(key, works);
    }
    Ok(seen)
}

/// Reads a series page: every entry the caller may see in reading order,
/// held ones from the Library and the rest as store cards, in one kind of
/// recording at a time.
///
/// A series that exists narrated and dramatised (or abridged, or in
/// another language) lists each as a track; the page shows the one
/// `track` names, or the one the library holds most of. Held, cards,
/// prices and wishes all count that kind of recording only.
///
/// Reads stored data only. When the series' store text is missing or more
/// than a week old, a catalog fill is queued and `store.filling` is true;
/// read the page again when the caller's jobs change.
#[utoipa::path(
    get,
    path = "/api/series/{id}",
    params(
        ("id" = String, Path, description = "The series' id, as a card, a title or a browse list gives it; an id a merge retired reads the series it merged into."),
        SeriesQuery,
    ),
    responses(
        (status = 200, description = "The series page.", body = SeriesPageJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "series not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_series_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SeriesQuery>,
) -> Result<Json<SeriesPageJson>, WorksError> {
    const ROUTE: &str = "GET /api/series/{id}";
    let library = state.library_snapshot().await;
    let (user_id, scope) = caller_view(&state, &library, &headers, ROUTE).await?;
    let Some(page) = library
        .series_page_rows(&id)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?
    else {
        return Err(not_found("series"));
    };
    if scope
        .as_ref()
        .is_some_and(|s| s.hides_series(&page.series.name))
    {
        return Err(not_found("series"));
    }
    let sees_prices = crate::api::caller_sees_prices(&state, &headers).await;
    let works: Vec<String> = page.entries.iter().map(|e| e.work_id.clone()).collect();
    let recordings = library
        .work_recordings(&works)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?;
    let mut counted = [SeriesBooks {
        series: page.series.clone(),
        entries: page.entries.clone(),
        tracks: bookclerk_library::series_tracks(&page.entries, &recordings),
        authors: BTreeMap::new(),
    }];
    library
        .name_authors_of_shared_places(&mut counted)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?;
    let [counted] = counted;
    let groups = &counted.tracks;
    let chosen = query
        .track
        .as_deref()
        .and_then(|key| groups.iter().position(|g| g.track.key() == key))
        .or_else(|| bookclerk_library::default_track(groups));
    let mut group = chosen.and_then(|i| groups.get(i));
    let taste = taste_in_scope(&state, &library, &headers, scope.as_ref(), ROUTE).await;
    let viewer = Viewer {
        user_id,
        scope: scope.as_ref(),
        sees_prices,
        taste: taste.as_deref(),
        languages: None,
    };
    let mut visible = visible_works(&state, &library, &works, group, viewer, ROUTE).await?;
    // A track whose every work the caller's scope hides gives way to the
    // next track they can see anything of; the page is missing only when
    // they can see nothing of the series on any track.
    if visible.len() == 0 && visible.hidden > 0 {
        let mut found = false;
        for (i, other) in groups.iter().enumerate() {
            if Some(i) == chosen {
                continue;
            }
            let next = visible_works(&state, &library, &works, Some(other), viewer, ROUTE).await?;
            if next.len() > 0 {
                group = Some(other);
                visible = next;
                found = true;
                break;
            }
        }
        if !found {
            return Err(not_found("series"));
        }
    }
    // The caller's own wishes, keyed as the wishlist routes key them; a
    // caller who cannot be resolved to a wisher is shown none.
    let wished = match crate::auth::caller_portal_identity(&state, &headers).await {
        Ok(identity) => library
            .wished_among(
                &visible.cards.keys().cloned().collect::<Vec<_>>(),
                identity.map(|i| i.id),
                group.map(|g| &g.track),
            )
            .await
            .map_err(|e| read_failed(ROUTE, &e))?,
        Err(_) => BTreeSet::new(),
    };
    let shown: Vec<String> = works
        .iter()
        .filter(|w| visible.held.contains_key(*w) || visible.cards.contains_key(*w))
        .cloned()
        .collect();
    let authors = people_by_count(
        &library,
        &shown,
        PersonRole::Author,
        scope.as_ref(),
        None,
        ROUTE,
    )
    .await?
    .into_iter()
    .map(CollaboratorJson::into_link)
    .collect();
    let narrators = people_by_count(
        &library,
        &shown,
        PersonRole::Narrator,
        scope.as_ref(),
        None,
        ROUTE,
    )
    .await?
    .into_iter()
    .take(MAX_COLLABORATORS)
    .map(CollaboratorJson::into_link)
    .collect();
    let today = today();
    // The books counted, and the works that would fill what is missing.
    let (books, lacking) = match group {
        Some(group) => {
            let seen: BTreeSet<String> = shown.iter().cloned().collect();
            let seen = scope.is_some().then_some(&seen);
            (
                counted.count(group, seen, &today),
                counted.lacking(group, seen, &today),
            )
        }
        None => (
            SeriesCount {
                held: visible.held.len(),
                books: shown.len(),
            },
            visible.cards.keys().map(|id| vec![id.clone()]).collect(),
        ),
    };
    let missing = if sees_prices {
        let cards = |works: &Vec<String>| -> Vec<&Recommendation> {
            works
                .iter()
                .filter_map(|id| visible.cards.get(id))
                .collect()
        };
        let books = lacking.iter().map(cards);
        bookclerk_discover::missing_price(books.filter(|cards| !cards.is_empty()))
    } else {
        None
    };
    let taste_match = visible.taste_match();
    let mut entries = Vec::with_capacity(shown.len());
    // Each language can number the series its own way.
    let language = group.and_then(|g| g.track.language.as_deref());
    let mut rows = page.entries;
    bookclerk_library::sort_entries(&mut rows, language);
    for entry in rows {
        let held = visible.held.remove(&entry.work_id);
        let card = visible.cards.remove(&entry.work_id);
        if held.is_none() && card.is_none() {
            continue;
        }
        entries.push(SeriesEntryJson {
            wished: wished.contains(&entry.work_id),
            position: entry.place_in(language).position,
            work_id: entry.work_id,
            held,
            card,
        });
    }
    let store = store_text(&state, &library, page.store, sees_prices).await;
    let track = group.map(|g| g.track.key());
    let tracks = groups
        .iter()
        .map(|g| {
            let count = counted.count(g, None, &today);
            SeriesTrackJson {
                key: g.track.key(),
                entries: count.books,
                held: count.held,
                recording: g.track.clone(),
            }
        })
        .collect();
    let follow = caller_follow(
        &state,
        &library,
        &headers,
        FollowKind::Series,
        &page.series.id,
        ROUTE,
    )
    .await?;
    Ok(Json(SeriesPageJson {
        follow,
        taste_match,
        id: page.series.id,
        name: page.series.name,
        authors,
        narrators,
        store,
        tracks,
        track,
        entries,
        held: books.held,
        books: books.books,
        missing,
    }))
}

/// Reads an author or narrator page: their held books, their series,
/// their other books the pool knows, which of all these are in languages
/// the caller does not read and, on an author page, the narrators
/// they work with (on a narrator page, the authors they read and the top
/// genres of their books).
///
/// Reads stored data only. When the person's store text is missing or more
/// than a week old, a catalog fill is queued and `store.filling` is true;
/// when the metadata providers were never asked about them, or more than a
/// month ago, a person lookup is queued and `about.filling` is true.
#[utoipa::path(
    get,
    path = "/api/contributors/{id}",
    params(
        ("id" = String, Path, description = "The person's id, as a card, a title or a browse list gives it; an id a merge retired reads the person it merged into."),
    ),
    responses(
        (status = 200, description = "The person page.", body = PersonPageJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such person, or the caller's scope hides them.", body = ErrorMessage, example = json!({"error": "person not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_person_page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<PersonPageJson>, WorksError> {
    const ROUTE: &str = "GET /api/contributors/{id}";
    let library = state.library_snapshot().await;
    let (user_id, scope) = caller_view(&state, &library, &headers, ROUTE).await?;
    let Some(page) = library
        .person_page_rows(&id)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?
    else {
        return Err(not_found("person"));
    };
    if scope
        .as_ref()
        .is_some_and(|s| s.hides_person(&page.person.name))
    {
        return Err(not_found("person"));
    }
    let sees_prices = crate::api::caller_sees_prices(&state, &headers).await;
    let taste = taste_in_scope(&state, &library, &headers, scope.as_ref(), ROUTE).await;
    let languages = caller_languages(&state, &library, &headers, ROUTE).await;
    let viewer = Viewer {
        user_id,
        scope: scope.as_ref(),
        sees_prices,
        taste: taste.as_deref(),
        languages: Some(&languages),
    };
    let visible = visible_works(&state, &library, &page.work_ids(), None, viewer, ROUTE).await?;
    if visible.len() == 0 && visible.hidden > 0 {
        return Err(not_found("person"));
    }
    let shown: Vec<String> = visible
        .held
        .keys()
        .chain(visible.cards.keys())
        .cloned()
        .collect();
    let series = library
        .series_of_works(&shown, languages.named())
        .await
        .map_err(|e| read_failed(ROUTE, &e))?
        .into_iter()
        .filter(|s| {
            scope
                .as_ref()
                .is_none_or(|sc| !sc.hides_series(&s.entity.name))
        })
        .map(|s| PersonSeriesJson {
            work_ids: s.work_ids,
            id: s.entity.id,
            name: s.entity.name,
        })
        .collect();
    let read_by = worked_with(
        &library,
        &page,
        &shown,
        PersonRole::Author,
        scope.as_ref(),
        ROUTE,
    );
    let reads = worked_with(
        &library,
        &page,
        &shown,
        PersonRole::Narrator,
        scope.as_ref(),
        ROUTE,
    );
    let (read_by, reads) = (read_by.await?, reads.await?);
    let recordings = library
        .work_recordings(&shown)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?;
    let other_languages = other_languages(&visible, &recordings, &languages);
    let works = person_works(&library, &page, &shown, &recordings, ROUTE).await?;
    let recordings = recording_counts(recordings, &languages);
    let taste_match = visible.taste_match();
    let mut held: Vec<WorkSummaryJson> = visible.held.into_values().collect();
    held.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut others: Vec<Recommendation> = visible.cards.into_values().collect();
    others.sort_by(|a, b| {
        b.published_at
            .cmp(&a.published_at)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    let genres = match main_role(page.works.values()) {
        PersonRole::Narrator => genre_rows(&others),
        PersonRole::Author => Vec::new(),
    };
    let about = person_about(
        &state,
        &library,
        &headers,
        &page.person.id,
        &page.store,
        sees_prices,
        ROUTE,
    )
    .await?;
    let store = store_text(&state, &library, page.store, sees_prices).await;
    let follow = caller_follow(
        &state,
        &library,
        &headers,
        FollowKind::Person,
        &page.person.id,
        ROUTE,
    )
    .await?;
    Ok(Json(PersonPageJson {
        follow,
        taste_match,
        id: page.person.id,
        name: page.person.name,
        store,
        about,
        held,
        series,
        others,
        other_languages,
        recordings,
        works,
        read_by,
        reads,
        genres,
    }))
}

/// The person `id` names, for a caller who may write their biography: the
/// operator, an Owner, or an Administrator whom an Owner lets fix the
/// catalog.
///
/// # Errors
///
/// 401 or 403 for another caller, 404 for no such person, 500 when either
/// cannot be read.
async fn editable_person(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    id: &str,
    route: &str,
) -> Result<EntityRef, axum::response::ErrorResponse> {
    crate::auth::library_administrator(state, headers, Some(AdminControl::FixCatalog))
        .await
        .map_err(|refusal| {
            refusal.answer(|status| {
                let message = if status == StatusCode::UNAUTHORIZED {
                    "sign in first"
                } else if status == StatusCode::INTERNAL_SERVER_ERROR {
                    "your permissions could not be read"
                } else {
                    "only an Administrator whom an Owner lets fix the catalog can write biographies"
                };
                (status, Json(ErrorMessage::new(message)))
            })
        })?;
    let person = library
        .resolve_contributor(id)
        .await
        .map_err(|e| read_failed(route, &e))?
        .ok_or_else(|| not_found("person"))?;
    Ok(person)
}

/// Stores `body` as this library's biography of the person `id` names, or
/// removes it when there is none.
///
/// # Errors
///
/// As [`editable_person`], a 400 for a body outside the bounds, or a 500
/// when it cannot be saved.
async fn write_biography(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    body: Option<&BiographyBody>,
    route: &str,
) -> Result<StatusCode, axum::response::ErrorResponse> {
    let library = state.library_snapshot().await;
    let person = editable_person(state, &library, headers, id, route).await?;
    // The same parse the fuzz target drives (`parse_biography_request`).
    let text = body
        .map(BiographyBody::validate)
        .transpose()
        .map_err(|error| {
            let message = match error {
                bookclerk_library::LibraryError::Invalid(message) => message,
                other => other.to_string(),
            };
            (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message)))
        })?;
    library
        .set_written_biography(&person.id, text.as_ref(), chrono::Utc::now())
        .await
        .map_err(|error| {
            tracing::error!(%error, route, "a biography could not be saved");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the biography could not be saved")),
            )
        })?;
    tracing::info!(contributor_id = %person.id, written = text.is_some(), "biography changed");
    Ok(StatusCode::NO_CONTENT)
}

/// Writes this library's own biography of an author or narrator.
///
/// The person's page shows it instead of what the stores and metadata
/// providers say. Only the operator, an Owner, or an Administrator whom an
/// Owner lets fix the catalog may call it.
#[utoipa::path(
    put,
    path = "/api/contributors/{id}/biography",
    extensions(("x-bookclerk-access" = json!(crate::openapi::SWITCHED_ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "The person's id, as their page gives it.")),
    request_body = BiographyBody,
    responses(
        (status = 204, description = "The biography is saved."),
        (status = 400, description = "The text is blank, too long or has control characters.", body = ErrorMessage, example = json!({"error": "a biography needs some text"})),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator, or an Owner turned off fixing the catalog for them.", body = ErrorMessage, example = json!({"error": "only an Administrator whom an Owner lets fix the catalog can write biographies"})),
        (status = 404, description = "No such person.", body = ErrorMessage, example = json!({"error": "person not found"})),
        (status = 500, description = "The biography could not be saved.", body = ErrorMessage, example = json!({"error": "the biography could not be saved"})),
    ),
)]
pub(crate) async fn put_person_biography(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<BiographyBody>,
) -> Result<StatusCode, axum::response::ErrorResponse> {
    write_biography(
        &state,
        &headers,
        &id,
        Some(&body),
        "PUT /api/contributors/{id}/biography",
    )
    .await
}

/// Removes this library's own biography of an author or narrator, so their
/// page shows what the stores and metadata providers say again.
///
/// Also answers 204 when there was none. Only the operator, an Owner, or an
/// Administrator whom an Owner lets fix the catalog may call it.
#[utoipa::path(
    delete,
    path = "/api/contributors/{id}/biography",
    extensions(("x-bookclerk-access" = json!(crate::openapi::SWITCHED_ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "The person's id, as their page gives it.")),
    responses(
        (status = 204, description = "This library has no biography of its own for the person."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator, or an Owner turned off fixing the catalog for them.", body = ErrorMessage, example = json!({"error": "only an Administrator whom an Owner lets fix the catalog can write biographies"})),
        (status = 404, description = "No such person.", body = ErrorMessage, example = json!({"error": "person not found"})),
        (status = 500, description = "The biography could not be removed.", body = ErrorMessage, example = json!({"error": "the biography could not be saved"})),
    ),
)]
pub(crate) async fn delete_person_biography(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, axum::response::ErrorResponse> {
    write_biography(
        &state,
        &headers,
        &id,
        None,
        "DELETE /api/contributors/{id}/biography",
    )
    .await
}

/// The top genres of `cards`, each with its cards' works in order.
fn genre_rows(cards: &[Recommendation]) -> Vec<GenreRowJson> {
    let mut rows: Vec<(String, String, Vec<String>)> = Vec::new();
    for card in cards {
        let Some(work) = card.work_id.clone() else {
            continue;
        };
        let mut seen = BTreeSet::new();
        for label in card
            .genres
            .as_deref()
            .map(bookclerk_library::genre_labels)
            .into_iter()
            .flatten()
        {
            let key = bookclerk_library::facet_key(label);
            if !seen.insert(key.clone()) {
                continue;
            }
            match rows.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, works)) => works.push(work.clone()),
                None => rows.push((key, label.to_string(), vec![work.clone()])),
            }
        }
    }
    // Most works first; a stable sort keeps first-seen order among ties.
    rows.sort_by_key(|r| std::cmp::Reverse(r.2.len()));
    rows.into_iter()
        .filter(|(_, _, works)| works.len() > 1)
        .take(MAX_GENRE_ROWS)
        .map(|(_, name, work_ids)| GenreRowJson { name, work_ids })
        .collect()
}

/// One page of a Library browse list for `kind`.
async fn browse(
    state: &AppState,
    headers: &HeaderMap,
    kind: BrowseKind,
    query: BrowseQuery,
    route: &str,
) -> Result<Json<EntityBrowseJson>, WorksError> {
    let after = match query.cursor.as_deref().filter(|c| !c.is_empty()) {
        Some(token) => Some(EntityBrowseCursor::decode(token).map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorMessage::new("invalid page cursor")),
            )
        })?),
        None => None,
    };
    let limit = query
        .limit
        .unwrap_or(DEFAULT_BROWSE_LIMIT)
        .clamp(1, MAX_BROWSE_LIMIT);
    let library = state.library_snapshot().await;
    let scope = caller_scope(state, &library, headers, route).await?;
    let (page, taste) = tokio::join!(
        library.library_entities_page(
            kind,
            after.as_ref(),
            limit,
            scope.as_ref(),
            query.format.map(Into::into),
        ),
        taste_in_scope(state, &library, headers, scope.as_ref(), route),
    );
    let page = page.map_err(|e| match e {
        // A cursor naming a row that is gone (merged since the last page).
        bookclerk_library::LibraryError::Invalid(_) => (
            StatusCode::BAD_REQUEST,
            Json(ErrorMessage::new("invalid page cursor")),
        ),
        e => read_failed(route, &e),
    })?;
    let cover_works: Vec<String> = page
        .rows
        .iter()
        .flat_map(|r| r.work_ids.iter().take(TILE_COVERS).cloned())
        .collect();
    let rows = library
        .held_works_among(&cover_works, scope.as_ref())
        .await
        .map_err(|e| read_failed(route, &e))?;
    let covers: BTreeMap<String, Option<String>> =
        summaries(state, &library, None, None, rows, route)
            .await?
            .into_iter()
            .map(|s| (s.id.clone(), s.cover_path().map(str::to_string)))
            .collect();
    let pictures: HashMap<String, String> = match kind {
        BrowseKind::Series => HashMap::new(),
        BrowseKind::Person(_) => {
            let ids: Vec<String> = page.rows.iter().map(|r| r.entity.id.clone()).collect();
            library
                .person_pictures(&ids)
                .await
                .map_err(|e| read_failed(route, &e))?
        }
    };
    let hidden = |name: &str| {
        scope.as_ref().is_some_and(|s| match kind {
            BrowseKind::Series => s.hides_series(name),
            BrowseKind::Person(_) => s.hides_person(name),
        })
    };
    let items = page
        .rows
        .into_iter()
        .filter(|r| r.works > 0)
        .filter(|r| !hidden(&r.entity.name))
        .map(|r| EntityTileJson {
            cover_paths: r
                .work_ids
                .iter()
                .take(TILE_COVERS)
                .filter_map(|w| covers.get(w).cloned().flatten())
                .collect(),
            picture_path: pictures
                .get(&r.entity.id)
                .and_then(|url| state.covers.path_for(url)),
            id: r.entity.id,
            name: r.entity.name,
            works: r.works,
            taste_match: taste
                .as_ref()
                .and_then(|taste| average(r.work_ids.iter().map(|id| shown(taste.work_fit(id))))),
        })
        .collect();
    Ok(Json(EntityBrowseJson {
        items,
        next_cursor: page.next.map(|c| c.encode()),
    }))
}

/// Lists the series of the works the library holds, by name, with how many
/// of them the caller may see.
#[utoipa::path(
    get,
    path = "/api/library/series",
    params(BrowseQuery),
    responses(
        (status = 200, description = "One page of series.", body = EntityBrowseJson),
        (status = 400, description = "The cursor is not one this list handed out.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn browse_library_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<EntityBrowseJson>, WorksError> {
    browse(
        &state,
        &headers,
        BrowseKind::Series,
        query,
        "GET /api/library/series",
    )
    .await
}

/// Lists the authors of the works the library holds, by name.
#[utoipa::path(
    get,
    path = "/api/library/authors",
    params(BrowseQuery),
    responses(
        (status = 200, description = "One page of authors.", body = EntityBrowseJson),
        (status = 400, description = "The cursor is not one this list handed out.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn browse_library_authors(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<EntityBrowseJson>, WorksError> {
    browse(
        &state,
        &headers,
        BrowseKind::Person(PersonRole::Author),
        query,
        "GET /api/library/authors",
    )
    .await
}

/// Lists the narrators of the works the library holds, by name.
#[utoipa::path(
    get,
    path = "/api/library/narrators",
    params(BrowseQuery),
    responses(
        (status = 200, description = "One page of narrators.", body = EntityBrowseJson),
        (status = 400, description = "The cursor is not one this list handed out.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn browse_library_narrators(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<EntityBrowseJson>, WorksError> {
    browse(
        &state,
        &headers,
        BrowseKind::Person(PersonRole::Narrator),
        query,
        "GET /api/library/narrators",
    )
    .await
}

/// Reads the series, authors and narrators of one work, so a card or a
/// title can link its names to their pages.
///
/// Names the caller's scope hides are left out, and a work the scope hides
/// (a held work outside it, or an unheld one whose store card it refuses)
/// reads as three empty lists, as does a work with no names.
#[utoipa::path(
    get,
    path = "/api/works/{work_id}/entities",
    params(("work_id" = String, Path, description = "The work's id, as a card or a Library row gives it.")),
    responses(
        (status = 200, description = "The work's series and people.", body = WorkEntitiesJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_work_entities(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(work_id): AxumPath<String>,
) -> Result<Json<WorkEntitiesJson>, WorksError> {
    const ROUTE: &str = "GET /api/works/{work_id}/entities";
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let one = [work_id];
    if let Some(scope) = scope.as_ref() {
        if !work_visible(&state, &library, &one, scope, ROUTE).await? {
            return Ok(Json(WorkEntitiesJson {
                series: Vec::new(),
                authors: Vec::new(),
                narrators: Vec::new(),
            }));
        }
    }
    // A held work shows the series of the recordings held, whoever asks, so
    // the caller's languages are only read for another.
    let held = library
        .held_works(&one)
        .await
        .map_err(|e| read_failed(ROUTE, &e))?;
    let languages = if held.is_empty() {
        caller_languages(&state, &library, &headers, ROUTE).await
    } else {
        ShelfLanguages::Every
    };
    let series = library
        .series_of_works(&one, languages.named())
        .await
        .map_err(|e| read_failed(ROUTE, &e))?
        .into_iter()
        .map(|g| g.entity)
        .filter(|e| scope.as_ref().is_none_or(|s| !s.hides_series(&e.name)))
        .map(EntityLinkJson::from)
        .collect();
    let mut people = Vec::with_capacity(2);
    for role in PersonRole::ALL {
        people.push(
            library
                .people_of_works(&one, role)
                .await
                .map_err(|e| read_failed(ROUTE, &e))?
                .into_iter()
                .map(|g| g.entity)
                .filter(|e| scope.as_ref().is_none_or(|s| !s.hides_person(&e.name)))
                .map(EntityLinkJson::from)
                .collect::<Vec<_>>(),
        );
    }
    let narrators = people.pop().unwrap_or_default();
    let authors = people.pop().unwrap_or_default();
    Ok(Json(WorkEntitiesJson {
        series,
        authors,
        narrators,
    }))
}

/// The storefront id each registered storefront's PluginKey answers to, so
/// a pooled listing's card links and prices as Discover's do.
pub(crate) async fn storefront_ids(state: &AppState) -> HashMap<String, String> {
    state
        .sources
        .read()
        .await
        .all()
        .into_iter()
        .map(|s| (s.plugin_key().to_string(), s.id().to_string()))
        .collect()
}

/// The name each registered storefront goes by, by PluginKey: what a credit
/// line calls a store, whose key may be a folder on the server.
async fn store_names(state: &AppState) -> HashMap<String, String> {
    state
        .sources
        .read()
        .await
        .all()
        .into_iter()
        .map(|s| (s.plugin_key().to_string(), s.display_name().to_string()))
        .collect()
}

/// Whether a scoped patron may see the work in `one`: a held work when the
/// scope admits its Library row, an unheld one when the scope admits its
/// store card. A work that is neither held nor carded is hidden, since
/// nothing says the scope admits it.
///
/// # Errors
///
/// Returns the 500 answer when the library or the pool cannot be read.
#[doc(hidden)]
pub async fn work_visible(
    state: &AppState,
    library: &LibraryStore,
    one: &[String; 1],
    scope: &WorkScope,
    route: &str,
) -> Result<bool, WorksError> {
    let held = library
        .held_works_among(one, None)
        .await
        .map_err(|e| read_failed(route, &e))?;
    if !held.is_empty() {
        let seen = library
            .held_works_among(one, Some(scope))
            .await
            .map_err(|e| read_failed(route, &e))?;
        return Ok(!seen.is_empty());
    }
    let cards = bookclerk_discover::work_cards(
        library,
        one,
        &storefront_ids(state).await,
        chrono::Utc::now(),
        None,
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, route, "store cards could not be read");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the library could not be read")),
        )
    })?;
    Ok(cards
        .get(&one[0])
        .is_some_and(|card| scope.admits_unheld(&card.unheld_item())))
}
