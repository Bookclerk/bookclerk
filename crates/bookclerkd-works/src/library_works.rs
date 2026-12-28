//! The library's works: `GET /api/library/works` pages the page index
//! (`library_work_rows`), `GET /api/library/works/{id}` reads one work
//! with its editions, store listings, holdings and the caller's own state,
//! `PUT /api/library/works/{id}/state` changes the caller's own finished
//! flag, ratings and tags, `GET /api/library/works/facets/{facet}` lists
//! the values a page can be filtered by, and `GET /api/library/editions/{id}/cover` serves the cover
//! an acquire wrote beside an edition's file.
//!
//! Pages use a keyset cursor, so a page costs the same at any depth and a
//! row added or removed between two requests never shifts the next page.
//! The index is filled by the `host:library-index` consumer and the
//! `library_index_rebuild` job ([`crate::library_index`]).
//!
//! With `q`, the node's works search index
//! ([`bookclerk_search::WorkSearchIndex`]) matches works best first, and the
//! page index supplies their rows and applies the filters; the cursor is
//! then a position in the matches, valid only for the same query and
//! filters. Relevance is computed again for each page, so unlike the
//! keyset pages a search page can repeat or skip a work when the index
//! changes between two requests.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::{
    parse_works_filters, Abridgement, AcquireStatus, EditionDetail, EditionIdentifier,
    EditionListing, Entitlement, ExpressionKind, FacetValuesOf, HoldingAccess, HoldingHolder,
    IdentifierScheme, LibraryWorkRow, ListeningStage, ListingHolding, MatchFloor, MatchPercent,
    MediaKind, TastePageCursor, TastePageCursorError, UserTitleState, WorkCursor, WorkDetail,
    WorkFacet, WorkFilter, WorkFormat, WorkKind, WorkListening, WorkPageQuery, WorkRowNames,
    WorkScope, WorkSort,
};
use bookclerk_search::{SearchError, SearchText, WorkSearchIndex};
use bookclerkd_core::plugin_names::{store_id_of, store_ids, StoreIds};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::taste_match::{best_first, measured, passes, shown};
use crate::taste_radar::{taste_in_scope, KeptProfile};

/// Default page size of `GET /api/library/works`.
#[doc(hidden)]
pub const DEFAULT_LIMIT: u64 = 40;

/// Largest page size of `GET /api/library/works`.
#[doc(hidden)]
pub const MAX_LIMIT: u64 = 200;

/// An error answer of these routes: status and JSON message.
#[doc(hidden)]
pub type WorksError = (StatusCode, Json<ErrorMessage>);

/// How a page of works is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum WorkSortParam {
    /// By title, A to Z, ignoring a leading "The", "A" or "An".
    #[default]
    Title,
    /// By the first author's sort name, then title.
    Author,
    /// Most recently added first.
    Added,
    /// By first series and position in it, then title; works in no series
    /// last.
    Series,
    /// Most recently purchased first; works no store reported a purchase
    /// time for last.
    Purchased,
    /// Longest runtime first; works with no known runtime last.
    Length,
    /// Best match with the caller's taste first, as their shelves rank it;
    /// works whose match is not known last, by title. All by title for a
    /// caller with no taste yet.
    ForYou,
}

impl From<WorkSortParam> for WorkSort {
    /// The page index's order. It holds no one's taste, so
    /// [`WorkSortParam::ForYou`] reads it by title, the order works of one
    /// match keep.
    fn from(value: WorkSortParam) -> Self {
        match value {
            WorkSortParam::Title | WorkSortParam::ForYou => Self::Title,
            WorkSortParam::Author => Self::Author,
            WorkSortParam::Added => Self::Added,
            WorkSortParam::Series => Self::Series,
            WorkSortParam::Purchased => Self::Purchased,
            WorkSortParam::Length => Self::Length,
        }
    }
}

/// What `facet` and `value` filter works by, or whose values
/// `GET /api/library/works/facets/{facet}` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum WorkFacetParam {
    /// An author (a host, for a podcast).
    Author,
    /// A narrator.
    Narrator,
    /// A series; an empty `value` matches works in no series.
    Series,
    /// A genre (store category).
    Genre,
    /// A publisher.
    Publisher,
    /// The storefront plugin a holding comes through.
    Source,
    /// One of the caller's own tags.
    Tag,
    /// A library tag: one an Administrator set on the work, or one read
    /// from a sidecar file, the same for everyone.
    LibraryTag,
    /// A collection: a named part of the library, by storage key prefix.
    Collection,
    /// The caller's progress: `value` is `listening`, `not_started`,
    /// `finished` or `not_finished`. Not a value list.
    Progress,
    /// The furthest acquire state of the work's editions, such as
    /// `acquired`.
    Status,
    /// A format the library has the work in, such as `audiobook`.
    Format,
}

impl WorkFacetParam {
    /// The page index facet this names, when it is one.
    fn indexed(self) -> Option<WorkFacet> {
        match self {
            Self::Author => Some(WorkFacet::Author),
            Self::Narrator => Some(WorkFacet::Narrator),
            Self::Series => Some(WorkFacet::Series),
            Self::Genre => Some(WorkFacet::Genre),
            Self::Publisher => Some(WorkFacet::Publisher),
            Self::Source => Some(WorkFacet::Source),
            Self::LibraryTag => Some(WorkFacet::Tag),
            Self::Collection => Some(WorkFacet::Collection),
            Self::Tag | Self::Progress | Self::Status | Self::Format => None,
        }
    }
}

/// The filter of a `facet` and `value` pair.
///
/// # Arguments
///
/// * `facet` - What to filter by; no filter without one.
/// * `value` - The value; missing reads as empty.
/// * `user_id` - The caller (`users.id`), for tags and progress.
///
/// # Errors
///
/// Returns a 400 answer for a value `progress`, `status` or `format`
/// does not have, or an empty value for any facet but series.
fn work_filter(
    facet: Option<WorkFacetParam>,
    value: Option<&str>,
    user_id: Option<i64>,
) -> Result<Option<WorkFilter>, WorksError> {
    let Some(facet) = facet else {
        return Ok(None);
    };
    let value = value.unwrap_or_default().trim();
    if value.is_empty() && facet != WorkFacetParam::Series {
        return Err(bad_request("`facet` needs a `value`"));
    }
    if let Some(indexed) = facet.indexed() {
        return Ok(Some(WorkFilter::Facet {
            facet: indexed,
            value: value.to_string(),
        }));
    }
    Ok(Some(match facet {
        WorkFacetParam::Progress => ListeningStage::parse(value)
            .ok_or_else(|| {
                bad_request(
                    "a progress `value` is `listening`, `not_started`, `finished` or `not_finished`",
                )
            })?
            .filter(user_id),
        WorkFacetParam::Status => WorkFilter::AnyStatus(vec![AcquireStatus::parse(value)
            .ok_or_else(|| {
                bad_request(
                    "a status `value` is `not_acquired`, `queued`, `downloading`, `acquired` or `error`",
                )
            })?]),
        WorkFacetParam::Format => WorkFilter::AnyFormat(vec![WorkFormat::parse(value)
            .ok_or_else(|| {
                bad_request(
                    "a format `value` is `audiobook`, `podcast`, `ebook`, `comic` or `print`",
                )
            })?]),
        WorkFacetParam::Tag => WorkFilter::Tag {
            user_id,
            tag: value.to_string(),
        },
        // Answered by `indexed` above.
        WorkFacetParam::Author
        | WorkFacetParam::Narrator
        | WorkFacetParam::Series
        | WorkFacetParam::Genre
        | WorkFacetParam::Publisher
        | WorkFacetParam::Source
        | WorkFacetParam::LibraryTag
        | WorkFacetParam::Collection => return Ok(None),
    }))
}

/// Book or podcast (`works.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkKindJson {
    /// A book, in any expression and on any carrier.
    Book,
    /// A podcast show.
    Podcast,
}

impl From<WorkKind> for WorkKindJson {
    fn from(value: WorkKind) -> Self {
        match value {
            WorkKind::Book => Self::Book,
            WorkKind::Podcast => Self::Podcast,
        }
    }
}

/// Carrier of an edition (`editions.media_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MediaKindJson {
    /// Downloadable audio.
    Audio,
    /// A downloadable document (EPUB, PDF, CBZ, …).
    Ebook,
    /// A printed edition.
    Print,
}

impl From<MediaKind> for MediaKindJson {
    fn from(value: MediaKind) -> Self {
        match value {
            MediaKind::Audio => Self::Audio,
            MediaKind::Ebook => Self::Ebook,
            MediaKind::Print => Self::Print,
        }
    }
}

/// What a work is read or listened to as: a tab of the Library, and a
/// choice on a book's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkFormatJson {
    /// A book to listen to: a reading, a dramatisation or a lecture.
    Audiobook,
    /// A podcast.
    Podcast,
    /// The text of a book, as a file.
    Ebook,
    /// Sequential art, on paper or as a file.
    Comic,
    /// The text of a book, on paper.
    Print,
}

impl From<WorkFormat> for WorkFormatJson {
    fn from(value: WorkFormat) -> Self {
        match value {
            WorkFormat::Audiobook => Self::Audiobook,
            WorkFormat::Podcast => Self::Podcast,
            WorkFormat::Ebook => Self::Ebook,
            WorkFormat::Comic => Self::Comic,
            WorkFormat::Print => Self::Print,
        }
    }
}

impl From<WorkFormatJson> for WorkFormat {
    fn from(value: WorkFormatJson) -> Self {
        match value {
            WorkFormatJson::Audiobook => Self::Audiobook,
            WorkFormatJson::Podcast => Self::Podcast,
            WorkFormatJson::Ebook => Self::Ebook,
            WorkFormatJson::Comic => Self::Comic,
            WorkFormatJson::Print => Self::Print,
        }
    }
}

/// How an expression realises its work (`expressions.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExpressionKindJson {
    /// The written text.
    Text,
    /// A reading by one or more narrators.
    Narration,
    /// A full-cast dramatisation.
    Dramatisation,
    /// Comics, graphic novels, manga.
    Graphic,
    /// Audio that is itself the first realisation (podcast episodes, …).
    OriginalAudio,
}

impl From<ExpressionKind> for ExpressionKindJson {
    fn from(value: ExpressionKind) -> Self {
        match value {
            ExpressionKind::Text => Self::Text,
            ExpressionKind::Narration => Self::Narration,
            ExpressionKind::Dramatisation => Self::Dramatisation,
            ExpressionKind::Graphic => Self::Graphic,
            ExpressionKind::OriginalAudio => Self::OriginalAudio,
        }
    }
}

/// Whether an expression is abridged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AbridgementJson {
    /// The store did not say.
    Unknown,
    /// The full text.
    Unabridged,
    /// A shortened text.
    Abridged,
}

impl From<Abridgement> for AbridgementJson {
    fn from(value: Abridgement) -> Self {
        match value {
            Abridgement::Unknown => Self::Unknown,
            Abridgement::Unabridged => Self::Unabridged,
            Abridgement::Abridged => Self::Abridged,
        }
    }
}

/// On what terms a holder has a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EntitlementJson {
    /// Bought outright.
    Purchase,
    /// Included with a store membership while it lasts.
    Plus,
    /// Borrowed for a time.
    Loan,
    /// Given away by the store.
    Free,
    /// The holder's own copy, uploaded rather than bought.
    Own,
}

impl From<Entitlement> for EntitlementJson {
    fn from(value: Entitlement) -> Self {
        match value {
            Entitlement::Purchase => Self::Purchase,
            Entitlement::Plus => Self::Plus,
            Entitlement::Loan => Self::Loan,
            Entitlement::Free => Self::Free,
            Entitlement::Own => Self::Own,
        }
    }
}

/// Whether a holder can download or play a title now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HoldingAccessJson {
    /// The holder can download and play it.
    Available,
    /// The store keeps it in the holder's library but no longer lets them
    /// download or play it.
    Ended,
}

impl From<HoldingAccess> for HoldingAccessJson {
    fn from(value: HoldingAccess) -> Self {
        match value {
            HoldingAccess::Available => Self::Available,
            HoldingAccess::Ended => Self::Ended,
        }
    }
}

/// Query string of `GET /api/library/works`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct WorksQuery {
    /// Search text. It finds works by their titles, authors, narrators,
    /// series and store ids, forgiving case, accents, punctuation and small
    /// typing mistakes, and, when `GET /api/library/works/meaning` says so,
    /// by what they are about. `author:`, `narrator:`, `series:`, `title:`,
    /// `asin:` and `isbn:` look in one place, quotes keep words together,
    /// `-word` leaves out and `OR` takes either side; no text is refused.
    /// Works then come best match of the text first and `sort` is not used.
    pub(crate) q: Option<String>,
    /// Order of the page (default `title`).
    #[param(inline)]
    sort: Option<WorkSortParam>,
    /// Only works the library has in this format: one tab of the Library.
    #[param(inline)]
    format: Option<WorkFormatJson>,
    /// Only works whose furthest acquire state is this one; with `format`,
    /// that of their editions in it.
    #[param(inline)]
    status: Option<AcquireStatus>,
    /// Only works held by this store account id.
    account: Option<String>,
    /// Only works with `value` under this facet. Values match ignoring
    /// case; `tag` and `progress` read the caller's own state.
    #[param(inline)]
    facet: Option<WorkFacetParam>,
    /// The value `facet` must have, as `GET /api/library/works/facets/{facet}`
    /// lists it (or a stage of `progress`).
    value: Option<String>,
    /// Several filters at once: a JSON object from facet to values, as
    /// `facet` and `value` take them. A work passes when it has any of the
    /// values of every facet named; an empty list does not filter. At most
    /// 40 values in all, beside the other filters; a `genre` listing
    /// several labels (`Fiction, Fantasy`) counts once for each. `match`
    /// takes `60` or `80`: only works whose `taste_match` is at least that,
    /// none for a caller with no taste yet.
    #[param(example = r#"{"genre":["fantasy","horror"],"status":["acquired"]}"#)]
    filters: Option<String>,
    /// `next_cursor` of the previous page, under the same `sort` (or the
    /// same `q`).
    pub(crate) cursor: Option<String>,
    /// Opaque revision of a previous browse. An empty value requests an initial revision.
    /// With a cursor, the response contains the continuation page and its current revision when available.
    pub(crate) since: Option<String>,
    /// Page size, clamped to 1–200 (default 40).
    pub(crate) limit: Option<u64>,
}

/// One work in a page of `GET /api/library/works`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorkSummaryJson {
    /// Work id.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    pub(crate) id: String,
    /// Book or podcast.
    kind: WorkKindJson,
    /// Display title.
    #[schema(example = "The Left Hand of Darkness")]
    pub(crate) title: String,
    /// Authors (hosts for a podcast), joined for display.
    #[schema(example = "Ursula K. Le Guin")]
    authors: Option<String>,
    /// First series the work belongs to.
    #[schema(example = "Hainish Cycle")]
    series: Option<String>,
    /// Position in `series`, as the store gave it.
    #[schema(example = "4")]
    series_position: Option<String>,
    /// The edition whose cover the list shows.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    cover_edition_id: Option<String>,
    /// Same-origin path of that cover, when it has one.
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    cover_path: Option<String>,
    /// The formats the work exists in, as far as the library knows, in the
    /// order of the Library's tabs.
    formats: Vec<WorkFormatJson>,
    /// Those of `formats` the library has: someone holds an edition in it,
    /// or one was acquired.
    held_formats: Vec<WorkFormatJson>,
    /// The furthest acquire state any edition reached. A list asked for one
    /// `format` answers this, `acquirable_editions` and `length_minutes` for
    /// the editions in it alone.
    acquire_status: AcquireStatus,
    /// How many editions the work has.
    #[schema(example = 2)]
    edition_count: u64,
    /// How many holdings the work's listings have.
    #[schema(example = 3)]
    holding_count: u64,
    /// RFC 3339 time of the newest holding.
    #[schema(example = "2026-11-14T09:30:00.000000Z")]
    added_at: String,
    /// Runtime in minutes of the longest held edition, when known.
    #[schema(example = 1_212)]
    length_minutes: Option<u64>,
    /// RFC 3339 time of the newest purchase a store reported.
    #[schema(example = "2024-03-02T18:04:11Z")]
    purchased_at: Option<String>,
    /// How many held editions an acquire would still queue: neither
    /// acquired, queued nor downloading. The library offers Acquire while
    /// it is above 0, even when `acquire_status` is `acquired` (an acquired
    /// audio edition beside a held ebook, or a second narration).
    #[schema(example = 1)]
    acquirable_editions: u64,
    /// Narrators of the recordings the library holds, by name.
    #[schema(example = json!(["George Guidall"]))]
    narrators: Vec<String>,
    /// The stores the work is held through: the id of the deployed
    /// storefront (what store names and icons are looked up by), or the
    /// plugin key of one that is not deployed on this node.
    #[schema(example = json!(["audible"]))]
    stores: Vec<String>,
    /// How far the caller is in the work; absent when they have not
    /// started it, and for a caller with no listening of their own.
    #[serde(skip_serializing_if = "Option::is_none")]
    listening: Option<WorkListeningJson>,
    /// How well the work goes with the caller's taste, 0 to 100, as their
    /// shelves rank it; absent when that is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) taste_match: Option<MatchPercent>,
}

/// How far the caller is in a listed work.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct WorkListeningJson {
    /// Whether they finished the work: marked so here, or finished in a
    /// connected player and not marked unfinished since.
    #[schema(example = false)]
    is_finished: bool,
    /// Whether they have played any of it, here or in a connected player.
    /// True without a `position_ms` when that player only told the share
    /// of the work they are through.
    #[schema(example = true)]
    is_started: bool,
    /// Milliseconds from the start of the edition they last played to
    /// where they are; absent once they reached its end.
    #[schema(example = 5_400_000)]
    #[serde(skip_serializing_if = "Option::is_none")]
    position_ms: Option<u64>,
    /// That edition's runtime in milliseconds, once a player reported it.
    #[schema(example = 40_920_000)]
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
}

impl From<WorkListening> for WorkListeningJson {
    fn from(value: WorkListening) -> Self {
        Self {
            is_finished: value.is_finished,
            is_started: value.is_started,
            position_ms: value.position.map(|at| at.get()),
            duration_ms: value.duration.map(|length| length.get()),
        }
    }
}

/// A page of `GET /api/library/works`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorksPage {
    /// Revision of the authorized query at the start of this read, when requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "813d4a8f160e93d64e396da7da876bfb932b287224adae8c3aeebe6211ad0d55.12")]
    pub(crate) revision: Option<String>,
    /// Visible work ids changed since the client's revision. An empty list
    /// means the client can keep its rows; absence requires using this fresh page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(["0b8f2c1e-1a2b-4c3d-8e9f-0a1b2c3d4e5f"]))]
    pub(crate) changed_ids: Option<Vec<String>>,
    /// The works, in the requested order.
    pub(crate) works: Vec<WorkSummaryJson>,
    /// Pass as `cursor` for the next page; absent on the last page.
    #[schema(example = "eyJzb3J0IjoidGl0bGUiLCJrZXkiOiJsZWZ0IGhhbmQiLCJ3b3JrX2lkIjoiMGI4ZiJ9")]
    pub(crate) next_cursor: Option<String>,
    /// How many works pass the filters in all. Sent with the first page of
    /// a browse and with a list of changes; a search (`q`) and a
    /// continuation have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 312)]
    pub(crate) total: Option<u64>,
}

/// Who holds a listing.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum HolderJson {
    /// A store account.
    Account {
        /// The account's storefront plugin.
        #[schema(example = "audible")]
        plugin_key: String,
        /// The account id at that plugin.
        #[schema(example = "acct-7f3a")]
        account_id: String,
    },
    /// A branch library's node.
    Node {
        /// The node id.
        #[schema(example = "9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e")]
        node_id: String,
    },
    /// A patron who uploaded the book.
    Patron {
        /// The person's user id.
        #[schema(example = 3)]
        user_id: i64,
    },
}

/// One holding of a listing.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct HoldingJson {
    /// Holding id.
    #[schema(example = "4d5e6f70-8192-4a3b-9c4d-5e6f708192a3")]
    id: String,
    /// Who holds the listing.
    holder: HolderJson,
    /// On what terms.
    entitlement: EntitlementJson,
    /// Whether the holder can download or play the title now: `ended` when
    /// the store keeps it in the holder's library but no longer lets them
    /// (a membership title that left the catalog), which acquire skips.
    access: HoldingAccessJson,
    /// RFC 3339 purchase time, when the store reported one.
    #[schema(example = "2024-03-02T18:04:11Z")]
    purchased_at: Option<String>,
    /// RFC 3339 time the holding was first recorded.
    #[schema(example = "2026-11-14T09:30:00.000000Z")]
    added_at: String,
}

/// One store listing of an edition.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ListingJson {
    /// Listing id.
    #[schema(example = "3c4d5e6f-7081-4923-8a4b-5c6d7e8f9012")]
    id: String,
    /// The storefront plugin that lists it.
    #[schema(example = "audible")]
    plugin_key: String,
    /// The id of the deployed storefront whose plugin is `plugin_key`
    /// (what store names and icons are looked up by), when one is deployed
    /// on this node; a plugin installed from a path has a key that is not
    /// its id.
    #[schema(example = "audible")]
    store: Option<String>,
    /// Store marketplace; empty when the store has one.
    #[schema(example = "us")]
    marketplace: String,
    /// The store's product id.
    #[schema(example = "B002V0QK4C")]
    product_id: String,
    /// The product page, when known.
    #[schema(example = "https://www.audible.com/pd/B002V0QK4C")]
    url: Option<String>,
    /// The listing's holdings.
    holdings: Vec<HoldingJson>,
}

/// One edition of a work.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EditionJson {
    /// Edition id.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    id: String,
    /// The work it realises: this work, or one of a show's episodes.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The expression it carries.
    #[schema(example = "5a6b7c8d-9e0f-4a1b-8c2d-3e4f5a6b7c8d")]
    expression_id: String,
    /// How the expression realises the work.
    expression_kind: ExpressionKindJson,
    /// The expression's language tag, when known.
    #[schema(example = "en")]
    language: Option<String>,
    /// Whether the expression is abridged.
    abridgement: AbridgementJson,
    /// Carrier of the edition.
    media_kind: MediaKindJson,
    /// What the edition is read or listened to as.
    format: WorkFormatJson,
    /// The edition's title.
    #[schema(example = "The Left Hand of Darkness")]
    title: String,
    /// The edition's subtitle.
    #[schema(example = "A Hainish Novel")]
    subtitle: Option<String>,
    /// Publication date as the store gave it.
    #[schema(example = "2009-11-25")]
    published_at: Option<String>,
    /// Running time in minutes, for audio.
    #[schema(example = 682)]
    duration_minutes: Option<i64>,
    /// Who reads it, in billing order; empty when no source says, and for
    /// an edition nobody reads aloud.
    #[schema(example = json!(["George Guidall"]))]
    narrators: Vec<String>,
    /// Who published it, when known.
    #[schema(example = "Recorded Books")]
    publisher: Option<String>,
    /// Same-origin path of the edition's cover, when it has one.
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    cover_path: Option<String>,
    /// The edition's acquire state.
    acquire_status: AcquireStatus,
    /// The edition's store listings.
    listings: Vec<ListingJson>,
    /// The edition's identifiers. A listing's product id has no scheme of
    /// its own (an Audible ASIN can be all digits), so a client names an
    /// edition's ASIN and ISBN from these.
    identifiers: Vec<EditionIdentifierJson>,
    /// The languages the edition's stored audio reads in, `language`'s
    /// first: one file can carry readings in several (a second language
    /// is another expression of the work). Empty until a stored file has
    /// been probed.
    languages: Vec<EditionLanguageJson>,
}

/// One language an edition's stored audio reads in.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EditionLanguageJson {
    /// Normalized language code.
    #[schema(example = "de")]
    language: String,
    /// The expression the streams in this language read, once linked.
    #[schema(example = "8e9f0a1b-2c3d-4e5f-8a6b-7c8d9e0f1a2b")]
    expression_id: Option<String>,
}

/// Scheme of an edition identifier (`edition_identifiers.scheme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IdentifierSchemeJson {
    /// ISBN, as an ISBN-13.
    Isbn,
    /// Amazon ASIN in one marketplace.
    Asin,
    /// OpenLibrary edition id (`OL…M`).
    OpenlibraryEdition,
    /// OpenLibrary work id (`OL…W`).
    OpenlibraryWork,
    /// Hardcover book id (decimal); names the work.
    HardcoverBook,
    /// Hardcover edition id (decimal).
    HardcoverEdition,
    /// Global catalog id of the edition (`E…`).
    CatalogEdition,
    /// Global catalog id of the work (`W…`).
    CatalogWork,
    /// Another source's id of the edition, as `label:value` (`librivox:47`).
    SourceEdition,
    /// Another source's id of the work, as `label:value`.
    SourceWork,
}

impl From<IdentifierScheme> for IdentifierSchemeJson {
    fn from(value: IdentifierScheme) -> Self {
        match value {
            IdentifierScheme::Isbn => Self::Isbn,
            IdentifierScheme::Asin => Self::Asin,
            IdentifierScheme::OpenLibraryEdition => Self::OpenlibraryEdition,
            IdentifierScheme::OpenLibraryWork => Self::OpenlibraryWork,
            IdentifierScheme::HardcoverBook => Self::HardcoverBook,
            IdentifierScheme::HardcoverEdition => Self::HardcoverEdition,
            IdentifierScheme::CatalogEdition => Self::CatalogEdition,
            IdentifierScheme::CatalogWork => Self::CatalogWork,
            IdentifierScheme::SourceEdition => Self::SourceEdition,
            IdentifierScheme::SourceWork => Self::SourceWork,
        }
    }
}

/// One identifier of an edition.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EditionIdentifierJson {
    /// The identifier's scheme.
    scheme: IdentifierSchemeJson,
    /// The normalised value: an ISBN-13, an upper-case ASIN, an OpenLibrary id.
    #[schema(example = "1004032994")]
    value: String,
    /// The marketplace an ASIN belongs to.
    #[schema(example = "us")]
    marketplace: Option<String>,
}

impl From<EditionIdentifier> for EditionIdentifierJson {
    fn from(value: EditionIdentifier) -> Self {
        Self {
            scheme: value.scheme.into(),
            value: value.value,
            marketplace: value.marketplace,
        }
    }
}

/// The caller's own state for a work.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorkStateJson {
    /// Whether the caller finished the work.
    #[schema(example = true)]
    is_finished: bool,
    /// Overall rating, 0 to 5.
    #[schema(example = 4.5)]
    rating_overall: Option<f64>,
    /// Narration rating, 0 to 5.
    #[schema(example = 4.0)]
    rating_performance: Option<f64>,
    /// Story rating, 0 to 5.
    #[schema(example = 5.0)]
    rating_story: Option<f64>,
    /// The caller's tags, as one serialized string.
    #[schema(example = "classics")]
    tags: Option<String>,
    /// The shelf the caller has the work on, when any.
    reading_status: Option<ReadingStatusJson>,
    /// The day the caller started the work, `YYYY-MM-DD`.
    #[schema(example = "2026-01-02")]
    started_on: Option<String>,
    /// The day the caller finished the work, `YYYY-MM-DD`.
    #[schema(example = "2026-02-03")]
    finished_on: Option<String>,
    /// The caller's review, when they wrote one.
    review: Option<WorkReviewJson>,
}

/// Where a patron is with a work, the shelves a reading tracker keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum ReadingStatusJson {
    /// They mean to read it.
    WantToRead,
    /// They are reading (or listening to) it.
    Reading,
    /// They read it.
    Read,
    /// They stopped without finishing.
    DidNotFinish,
}

impl From<ReadingStatusJson> for bookclerk_library::ReadingShelf {
    fn from(value: ReadingStatusJson) -> Self {
        match value {
            ReadingStatusJson::WantToRead => Self::WantToRead,
            ReadingStatusJson::Reading => Self::Reading,
            ReadingStatusJson::Read => Self::Read,
            ReadingStatusJson::DidNotFinish => Self::DidNotFinish,
        }
    }
}

impl From<bookclerk_library::ReadingShelf> for ReadingStatusJson {
    fn from(value: bookclerk_library::ReadingShelf) -> Self {
        use bookclerk_library::ReadingShelf;
        match value {
            ReadingShelf::WantToRead => Self::WantToRead,
            ReadingShelf::Reading => Self::Reading,
            ReadingShelf::Read => Self::Read,
            ReadingShelf::DidNotFinish => Self::DidNotFinish,
        }
    }
}

/// One patron's review of a work.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct WorkReviewJson {
    /// Its headline, at most 256 bytes.
    #[serde(default)]
    #[schema(example = "A quiet masterpiece")]
    title: Option<String>,
    /// Its text, plain, 1 to 8192 bytes.
    #[schema(example = "The narration carries every chapter.")]
    text: String,
    /// Whether a store account linked to the caller that holds the work
    /// also gets the review (the "Also post on the store" tick); off
    /// unless sent.
    #[serde(default)]
    #[schema(example = false)]
    post_to_store: bool,
}

/// `GET /api/library/works/{id}` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorkDetailJson {
    /// Work id.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    id: String,
    /// Book or podcast.
    kind: WorkKindJson,
    /// Display title.
    #[schema(example = "The Left Hand of Darkness")]
    title: String,
    /// Blurb or synopsis (may contain HTML).
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    description: Option<String>,
    /// Authors (hosts for a podcast), in billing order.
    #[schema(example = json!(["Ursula K. Le Guin"]))]
    authors: Vec<String>,
    /// First series the work belongs to.
    #[schema(example = "Hainish Cycle")]
    series: Option<String>,
    /// Position in `series`.
    #[schema(example = "4")]
    series_position: Option<String>,
    /// Editions; a show's episodes' editions included.
    editions: Vec<EditionJson>,
    /// The caller's own state; absent for the operator or when the caller
    /// recorded nothing.
    state: Option<WorkStateJson>,
    /// Whether the caller can keep their own state for the work
    /// (`PUT /api/library/works/{id}/state`): false when the session has no
    /// library user, such as the operator token.
    #[schema(example = true)]
    can_edit_state: bool,
    /// The genre vocabulary concepts the work's labels resolve to, most
    /// specific only.
    genres: Vec<bookclerk_discover::GenreConcept>,
    /// The genre labels each source gave, as stored ("What the stores
    /// say"): the work's own metadata first, then each store listing.
    store_genres: Vec<StoreGenresJson>,
    /// How well the work goes with the caller's taste, 0 to 100, as their
    /// shelves rank it; absent when that is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    taste_match: Option<MatchPercent>,
}

/// The genre labels one source gave a work.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct StoreGenresJson {
    /// The storefront plugin of the listing; absent for the work's own
    /// metadata.
    #[schema(example = "audible")]
    plugin_key: Option<String>,
    /// The id of the deployed storefront whose plugin is `plugin_key`,
    /// when one is deployed on this node.
    #[schema(example = "audible")]
    store: Option<String>,
    /// Each label path, its pieces joined with `" > "`.
    #[schema(example = json!(["Science Fiction & Fantasy > Fantasy > Epic"]))]
    labels: Vec<String>,
}

/// The signed-in caller's user (`users.id`); `None` for the operator or a
/// session with no user.
///
/// An operator impersonating someone is that person. A caller the library
/// cannot identify is refused rather than read as the operator, like
/// [`caller_scope`] does.
///
/// # Errors
///
/// A 401 when the session ended since it was admitted, and a 500 when the
/// caller could not be read.
#[doc(hidden)]
pub async fn caller_user_id(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<i64>, WorksError> {
    let library = state.library_snapshot().await;
    match crate::auth::caller_subject(state, &library, headers).await {
        crate::auth::CallerSubject::Operator => Ok(None),
        crate::auth::CallerSubject::Person(user_id) => Ok(user_id),
        crate::auth::CallerSubject::SignedOut => Err((
            StatusCode::UNAUTHORIZED,
            Json(ErrorMessage::new("sign in again")),
        )),
        crate::auth::CallerSubject::Unavailable => {
            tracing::error!("the caller's user could not be identified");
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            ))
        }
    }
}

/// The patron scope filter of the caller: `None` for the operator, an
/// Owner or Administrator, or a patron whose scope hides nothing.
///
/// Only a caller positively identified as the operator, or as a user whose
/// stored role is never scoped, sees the whole library. A session linked to
/// no user (or to a user that no longer exists) gets the library default.
///
/// The caller, their user and their scope are read from `library`, the
/// handle the route then reads its rows from, so a database reload between
/// the two cannot pair one store's scope with another's rows.
///
/// # Errors
///
/// A 500 when the caller, the user or their scope cannot be read, and a
/// 401 when the session ended since it was admitted: the library fails
/// closed rather than show a patron books outside their scope.
#[doc(hidden)]
pub async fn caller_scope(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
    route: &str,
) -> Result<Option<WorkScope>, WorksError> {
    let (_, scope) = caller_view(state, library, headers, route).await?;
    Ok(scope)
}

/// Who the caller is (`users.id`, `None` for the operator or a session
/// with no user) and the patron scope filter of [`caller_scope`], from one
/// lookup of the session.
///
/// # Errors
///
/// As [`caller_scope`].
pub(crate) async fn caller_view(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
    route: &str,
) -> Result<(Option<i64>, Option<WorkScope>), WorksError> {
    let user_id = match crate::auth::caller_subject(state, library, headers).await {
        crate::auth::CallerSubject::Operator => return Ok((None, None)),
        crate::auth::CallerSubject::Person(user_id) => user_id,
        crate::auth::CallerSubject::SignedOut => {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(ErrorMessage::new("sign in again")),
            ))
        }
        crate::auth::CallerSubject::Unavailable => {
            tracing::error!(route, "the caller could not be identified");
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            ));
        }
    };
    let user = match user_id {
        Some(user_id) => library
            .get_user(user_id)
            .await
            .map_err(|err| read_failed(route, &err))?,
        None => None,
    };
    let scope = match user {
        Some(user) => bookclerk_control_plane::work_scope_for_user(library, &user).await,
        None => bookclerk_control_plane::default_work_scope(library).await,
    }
    .map_err(|err| read_failed(route, &err))?;
    Ok((user_id, scope))
}

/// Refuses a work outside the caller's scope with the same 404 an unknown
/// work gets, so a patron cannot tell a hidden book from a missing one.
///
/// # Errors
///
/// A 404 when the work is outside `scope`, a 500 when it cannot be read.
#[doc(hidden)]
pub async fn require_in_scope(
    library: &bookclerk_library::LibraryStore,
    scope: Option<&WorkScope>,
    work_id: &str,
    kind: bookclerk_library::EntityKind,
    id: &str,
    route: &str,
) -> Result<(), WorksError> {
    let Some(scope) = scope else {
        return Ok(());
    };
    if library
        .work_in_scope(work_id, scope)
        .await
        .map_err(|err| read_failed(route, &err))?
    {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(
                bookclerk_library::LibraryError::not_found(kind, id),
            )),
        ))
    }
}

/// Logs a failed read and returns the 500 answer.
#[doc(hidden)]
pub fn read_failed(route: &str, err: &bookclerk_library::LibraryError) -> WorksError {
    tracing::error!(error = %err, route, "library works read failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorMessage::new("the library could not be read")),
    )
}

impl WorkSummaryJson {
    /// The work's id.
    #[doc(hidden)]
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Same-origin path of the work's cover, when it has one.
    pub(crate) fn cover_path(&self) -> Option<&str> {
        self.cover_path.as_deref()
    }
}

/// The wire form of one index row.
fn summary(
    row: LibraryWorkRow,
    cover_path: Option<String>,
    names: WorkRowNames,
    listening: Option<WorkListening>,
    store_ids: &StoreIds,
    taste_match: Option<MatchPercent>,
) -> WorkSummaryJson {
    let mut stores: Vec<String> = names
        .sources
        .into_iter()
        .map(|key| store_id_of(store_ids, &key))
        .collect();
    stores.sort_unstable();
    stores.dedup();
    WorkSummaryJson {
        id: row.work_id,
        kind: row.kind.into(),
        title: row.title,
        authors: row.authors,
        series: row.series,
        series_position: row.series_position,
        cover_edition_id: row.cover_edition_id,
        cover_path,
        formats: row.formats.into_iter().map(Into::into).collect(),
        held_formats: row
            .held_formats
            .into_iter()
            .map(|held| held.format.into())
            .collect(),
        acquire_status: row.acquire_status,
        edition_count: row.edition_count,
        holding_count: row.holding_count,
        added_at: row.added_at,
        length_minutes: row.length_minutes,
        purchased_at: row.purchased_at,
        acquirable_editions: row.acquirable_editions,
        narrators: names.narrators,
        stores,
        listening: listening.map(Into::into),
        taste_match,
    }
}

/// The wire form of one holding.
fn holding_json(holding: ListingHolding) -> HoldingJson {
    HoldingJson {
        id: holding.id,
        holder: match holding.holder {
            HoldingHolder::Account {
                plugin_key,
                account_id,
            } => HolderJson::Account {
                plugin_key,
                account_id,
            },
            HoldingHolder::Node { node_id } => HolderJson::Node { node_id },
            HoldingHolder::Patron { user_id } => HolderJson::Patron { user_id },
        },
        entitlement: holding.entitlement.into(),
        access: holding.access.into(),
        purchased_at: holding.purchased_at,
        added_at: holding.added_at,
    }
}

/// The wire form of one listing.
fn listing_json(listing: EditionListing, stores: &StoreIds) -> ListingJson {
    ListingJson {
        id: listing.id,
        store: stores.get(&listing.plugin_key).cloned(),
        plugin_key: listing.plugin_key,
        marketplace: listing.marketplace,
        product_id: listing.product_id,
        url: listing.url,
        holdings: listing.holdings.into_iter().map(holding_json).collect(),
    }
}

/// The wire form of one edition, with its cover path signed by `covers`.
fn edition_json(
    edition: EditionDetail,
    covers: &crate::covers::CoverService,
    stores: &StoreIds,
) -> EditionJson {
    EditionJson {
        cover_path: edition
            .cover_url
            .as_deref()
            .and_then(|url| covers.path_for(url)),
        id: edition.id,
        work_id: edition.work_id,
        expression_id: edition.expression_id,
        expression_kind: edition.expression_kind.into(),
        language: edition.language,
        abridgement: edition.abridgement.into(),
        media_kind: edition.media_kind.into(),
        format: edition.format.into(),
        title: edition.title,
        subtitle: edition.subtitle,
        published_at: edition.published_at,
        duration_minutes: edition.duration_minutes,
        narrators: edition.narrators,
        publisher: edition.publisher,
        acquire_status: edition.acquire_status,
        listings: edition
            .listings
            .into_iter()
            .map(|l| listing_json(l, stores))
            .collect(),
        identifiers: edition.identifiers.into_iter().map(Into::into).collect(),
        languages: edition
            .languages
            .into_iter()
            .map(|l| EditionLanguageJson {
                language: l.language,
                expression_id: l.expression_id,
            })
            .collect(),
    }
}

/// The wire form of a work's detail and the caller's state.
fn detail_json(
    detail: WorkDetail,
    state: Option<UserTitleState>,
    review: Option<bookclerk_library::UserReview>,
    can_edit_state: bool,
    covers: &crate::covers::CoverService,
    stores: &StoreIds,
    taste_match: Option<MatchPercent>,
) -> WorkDetailJson {
    WorkDetailJson {
        taste_match,
        id: detail.id,
        kind: detail.kind.into(),
        title: detail.title,
        description: detail.description,
        authors: detail.authors,
        series: detail.series,
        series_position: detail.series_position,
        editions: detail
            .editions
            .into_iter()
            .map(|e| edition_json(e, covers, stores))
            .collect(),
        state: state_json(state, review),
        can_edit_state,
        genres: bookclerk_discover::genre_concepts_json(detail.genres),
        store_genres: detail
            .store_genres
            .into_iter()
            .map(|g| StoreGenresJson {
                store: g.plugin_key.as_ref().and_then(|k| stores.get(k).cloned()),
                plugin_key: g.plugin_key,
                labels: g.labels,
            })
            .collect(),
    }
}

/// Matches of a search one request examines at most; a page whose
/// filters reject them all comes back short, with a cursor past them.
const SEARCH_SCAN_BUDGET: usize = 1_000;

/// Match ids read from the page index per query while filling a search
/// page.
const SEARCH_CHUNK: usize = 200;

/// Where the next page of a search starts: how many of the query's
/// matches earlier pages consumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SearchCursor {
    /// The query the cursor was issued for; refused under another.
    q: String,
    /// The filters it was issued under ([`search_filter_key`]); refused
    /// under others.
    filters: String,
    /// Matches consumed so far.
    at: usize,
}

/// A stable key of the filters a search page applies (not its limit), so
/// a cursor is refused under other filters.
fn search_filter_key(filters: &WorkPageQuery) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}",
        filters.format, filters.status, filters.account, filters.filter, filters.scope
    )
}

impl SearchCursor {
    /// The opaque token: URL-safe base64 of the JSON.
    fn encode(&self) -> String {
        use base64::Engine as _;
        // Serializing a string and a number cannot fail.
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    }

    /// Parses a token from [`Self::encode`]; `None` when it is not one.
    fn decode(token: &str) -> Option<Self> {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token.as_bytes())
            .ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// A 400 answer with `message`.
fn bad_request(message: impl Into<String>) -> WorksError {
    (
        StatusCode::BAD_REQUEST,
        Json(ErrorMessage::new(message.into())),
    )
}

/// Fills one search page from `window` (match ids, best first): looks up
/// `chunk` ids at a time with `lookup`, which returns the rows that pass
/// the filters in the same order, until `limit` rows are found or the
/// window runs out.
///
/// # Returns
///
/// The page's rows and how many of the window's matches it used: just
/// past the last match it took when the page filled, or the whole window
/// when it did not (the next page then starts past the window).
///
/// # Errors
///
/// Propagates the first `lookup` failure.
async fn fill_search_page<T, E, F, Fut>(
    window: &[String],
    limit: usize,
    chunk: usize,
    id_of: fn(&T) -> &str,
    mut lookup: F,
) -> Result<(Vec<T>, usize), E>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<T>, E>>,
{
    let mut rows = Vec::new();
    let mut used = 0;
    if limit == 0 {
        return Ok((rows, used));
    }
    for part in window.chunks(chunk.max(1)) {
        let found = lookup(part.to_vec()).await?;
        let wanted = limit - rows.len();
        if found.len() >= wanted {
            // The page fills inside this chunk: stop just past the last
            // match it takes.
            let last = id_of(&found[wanted - 1]).to_string();
            used += part
                .iter()
                .position(|id| *id == last)
                .map_or(part.len(), |i| i + 1);
            rows.extend(found.into_iter().take(wanted));
            return Ok((rows, used));
        }
        rows.extend(found);
        used += part.len();
    }
    Ok((rows, used))
}

/// What a page of search results was ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The query's words alone.
    Words,
    /// Its words and its meaning.
    Blend,
}

/// Every work `q` finds by its words and its meaning, best first.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library searched.
/// * `q` - The query as typed.
/// * `dir` - Directory of the works index.
/// * `later_page` - Whether an earlier page was ordered this way, so the
///   answer is worth waiting for.
///
/// # Returns
///
/// `None` when the query asks for names only or its meaning cannot be read
/// now: the words order the page then.
///
/// # Errors
///
/// Returns the index's error.
async fn blended_ids(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    q: &str,
    dir: std::path::PathBuf,
    later_page: bool,
) -> bookclerk_search::Result<Option<Vec<String>>> {
    use crate::library_meaning::{about, ready_model, BRIEFLY, PATIENTLY};
    let text = SearchText::parse(q);
    let Some(meaning) = text.meaning.clone() else {
        return Ok(None);
    };
    let Some(model) = ready_model(state, library).await else {
        return Ok(None);
    };
    let words = WorkSearchIndex::cached_ranking(dir, text).await?;
    let patience = if words.every_word && !later_page {
        BRIEFLY
    } else {
        PATIENTLY
    };
    Ok(about(state, library, model, &meaning, patience)
        .await
        .map(|found| bookclerk_search::blend(&words, &found)))
}

/// One page of `q`'s matches that pass `filters`, best first.
///
/// A window of at most [`SEARCH_SCAN_BUDGET`] matches is read from the
/// cursor's position and walked in chunks; the page index drops the ones
/// the filters exclude. A page holds at most `limit` rows, and the next
/// cursor points just past the last match it used, or past the window
/// when the filters rejected too many to fill the page.
///
/// Works come in one order blended from the query's words and its meaning
/// ([`bookclerk_search::blend`]), or by the words alone when this node
/// cannot read meanings now. A cursor says which of the two its page was,
/// so the pages of one search never mix them.
///
/// # Errors
///
/// A 400 for a cursor of another query or other filters, a 503 before the
/// node's works index is first built or when a later page needs the meaning
/// and the model does not answer, a 500 when the index or the library cannot
/// be read.
#[doc(hidden)]
pub async fn search_page(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    q: &str,
    cursor: Option<&str>,
    filters: &WorkPageQuery,
) -> Result<(Vec<LibraryWorkRow>, Option<String>), WorksError> {
    search_page_matching(state, library, q, cursor, filters, None).await
}

/// [`search_page`] of the works that also match `least`'s taste at least
/// as well as its floor; the order stays the search's.
///
/// # Errors
///
/// As [`search_page`]; a cursor belongs to one floor as to one filter.
async fn search_page_matching(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    q: &str,
    cursor: Option<&str>,
    filters: &WorkPageQuery,
    least: Option<(&KeptProfile, MatchFloor)>,
) -> Result<(Vec<LibraryWorkRow>, Option<String>), WorksError> {
    let floor = least.map_or("", |(_, floor)| floor.as_str());
    let words_key = format!("words|{floor}|{}", search_filter_key(filters));
    let blend_key = format!("blend|{floor}|{}", search_filter_key(filters));
    let (start, went_by) = match cursor {
        Some(token) => match SearchCursor::decode(token) {
            Some(cursor) if cursor.q == q && cursor.filters == words_key => {
                (cursor.at, Some(Order::Words))
            }
            Some(cursor) if cursor.q == q && cursor.filters == blend_key => {
                (cursor.at, Some(Order::Blend))
            }
            Some(_) => {
                return Err(bad_request(
                    "page cursor belongs to another query or other filters",
                ))
            }
            None => return Err(bad_request("invalid page cursor")),
        },
        None => (0, None),
    };
    let found = search_from(state, library, q, went_by, start, filters, least).await?;
    let next = found.next.map(|at| {
        SearchCursor {
            q: q.to_string(),
            filters: match found.order {
                Order::Words => words_key,
                Order::Blend => blend_key,
            },
            at,
        }
        .encode()
    });
    Ok((found.rows, next))
}

/// One page of `q`'s matches by its words alone, by position.
///
/// The order never depends on this node's embedding model, so a caller that
/// only keeps a position can go on from it.
///
/// # Returns
///
/// The rows, and the position to go on from; `None` when no match is left.
///
/// # Errors
///
/// A 503 before the node's works index is first built, a 500 when the index
/// or the library cannot be read.
#[doc(hidden)]
pub async fn search_words_from(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    q: &str,
    start: usize,
    filters: &WorkPageQuery,
) -> Result<(Vec<LibraryWorkRow>, Option<usize>), WorksError> {
    let words = Some(Order::Words);
    let found = search_from(state, library, q, words, start, filters, None).await?;
    Ok((found.rows, found.next))
}

/// One page of search results, by position.
struct FoundPage {
    /// The works, best first.
    rows: Vec<LibraryWorkRow>,
    /// The position just past the last match used; `None` when no match is
    /// left.
    next: Option<usize>,
    /// What the page was ordered by.
    order: Order,
}

/// The page of `q`'s matches at `start`, as [`search_page`] describes it.
///
/// # Arguments
///
/// * `went_by` - What the earlier pages were ordered by; `None` for a first
///   page, which takes the best order this node can give.
///
/// # Errors
///
/// As [`search_page`], without the cursor's.
async fn search_from(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    q: &str,
    went_by: Option<Order>,
    start: usize,
    filters: &WorkPageQuery,
    least: Option<(&KeptProfile, MatchFloor)>,
) -> Result<FoundPage, WorksError> {
    let search_error = |err| match err {
        SearchError::NotReady => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ErrorMessage::new(
                "the search index is being built; try again shortly",
            )),
        ),
        other => {
            tracing::warn!(error = %other, "GET /api/library/works: search failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the search index could not be read")),
            )
        }
    };
    /// A fixed generation of candidates, read in batches only as filters require.
    enum Candidates {
        /// Stored document addresses from this generation of the keyword index.
        Words(bookclerk_search::WorkMatchWindow),
        /// The works in blended order.
        Blend(Vec<String>),
    }
    let dir = state.config.read().await.paths().search_index_dir.clone();
    let blended = match went_by {
        Some(Order::Words) => None,
        Some(Order::Blend) | None => blended_ids(state, library, q, dir.clone(), went_by.is_some())
            .await
            .map_err(search_error)?,
    };
    let (candidates, total, order) = match blended {
        Some(ids) => {
            let total = ids.len();
            (Candidates::Blend(ids), total, Order::Blend)
        }
        None if went_by == Some(Order::Blend) => {
            return Err(crate::library_meaning::unavailable(
                "the embedding model did not answer; try again shortly",
            ));
        }
        None => {
            let window = WorkSearchIndex::cached_window(dir, q.into(), start, SEARCH_SCAN_BUDGET)
                .await
                .map_err(search_error)?;
            let total = window.total;
            (Candidates::Words(window), total, Order::Words)
        }
    };
    let limit = usize::try_from(filters.limit).unwrap_or(usize::MAX).max(1);
    let budget = SEARCH_SCAN_BUDGET.min(total.saturating_sub(start));
    let mut consumed = 0;
    let mut size = limit.min(budget);
    let mut rows = Vec::new();
    while rows.len() < limit && consumed < budget {
        let take = size.min(budget - consumed);
        let ids = match &candidates {
            Candidates::Words(window) => window.ids(consumed, take).await.map_err(search_error)?,
            Candidates::Blend(ids) => ids
                .iter()
                .skip(start + consumed)
                .take(take)
                .cloned()
                .collect(),
        };
        if ids.is_empty() {
            break;
        }
        let (found, used) = fill_search_page(
            &ids,
            limit - rows.len(),
            ids.len(),
            |row: &LibraryWorkRow| row.work_id.as_str(),
            |mut chunk| async move {
                if let Some((taste, floor)) = least {
                    chunk.retain(|id| passes(taste.work_fit(id), floor));
                }
                library.library_works_by_ids(&chunk, filters).await
            },
        )
        .await
        .map_err(|err| read_failed("GET /api/library/works", &err))?;
        consumed += used;
        rows.extend(found);
        size = size.saturating_mul(2).min(limit.max(SEARCH_CHUNK));
    }
    let at = start.saturating_add(consumed);
    Ok(FoundPage {
        rows,
        next: (at < total).then_some(at),
        order,
    })
}

/// How a page is ordered and filtered by the caller's taste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TasteOrder {
    /// Best match first; otherwise the page index's order.
    for_you: bool,
    /// The least match a work must have.
    floor: Option<MatchFloor>,
}

/// Names the order, the least match and the filters of a page read from
/// the caller's taste, so its cursor is refused under others.
fn taste_page_key(order: TasteOrder, filters: &WorkPageQuery) -> String {
    use sha2::{Digest, Sha256};
    // Hashed: the filters name what the caller may not see.
    hex::encode(Sha256::digest(format!(
        "{order:?}|{:?}|{}",
        filters.sort,
        search_filter_key(filters)
    )))
}

/// A page of works ordered or filtered by the caller's taste, the cursor of
/// the next one, and how many works there are in all.
///
/// The page index knows nobody's taste. So the ids of every work the
/// other filters let through are read in the index's order, measured in
/// memory, filtered and put in order, and one page of them is read as
/// rows. With no taste known, nothing matches a floor and `for_you` keeps
/// the index's order.
///
/// # Errors
///
/// A 400 for a cursor of another order or other filters, a 500 when the
/// library cannot be read.
async fn taste_page(
    library: &bookclerk_library::LibraryStore,
    taste: Option<&Arc<KeptProfile>>,
    order: TasteOrder,
    cursor: Option<&str>,
    filters: &WorkPageQuery,
) -> Result<(Vec<LibraryWorkRow>, Option<String>, u64), WorksError> {
    /// The route these errors are logged under.
    const ROUTE: &str = "GET /api/library/works";
    let key = taste_page_key(order, filters);
    let from = cursor
        .map(|token| {
            TastePageCursor::decode(token, &key).map_err(|refused| match refused {
                TastePageCursorError::Invalid => bad_request("invalid page cursor"),
                TastePageCursorError::OtherPage => {
                    bad_request("page cursor belongs to another sort order or other filters")
                }
            })
        })
        .transpose()?;
    let ids = async {
        if order.floor.is_some() && taste.is_none() {
            return Ok(Vec::new());
        }
        library.library_work_ids(filters).await
    };
    let measuring = async {
        if let Some(taste) = taste {
            measured(taste).await;
        }
    };
    let (ids, ()) = tokio::join!(ids, measuring);
    let mut works: Vec<(Option<f32>, String)> = ids
        .map_err(|err| read_failed(ROUTE, &err))?
        .into_iter()
        .map(|id| (taste.and_then(|taste| taste.work_fit(&id)), id))
        .collect();
    if let Some(floor) = order.floor {
        works.retain(|(fit, _)| passes(*fit, floor));
    }
    if order.for_you {
        best_first(&mut works, |(fit, _)| *fit);
    }
    let start = from.map_or(0, |from| {
        works
            .iter()
            .position(|(_, id)| *id == from.after)
            .map_or_else(
                || usize::try_from(from.position).unwrap_or(usize::MAX),
                |last| last + 1,
            )
    });
    let limit = usize::try_from(filters.limit).unwrap_or(usize::MAX);
    let page: Vec<String> = works
        .iter()
        .skip(start)
        .take(limit)
        .map(|(_, id)| id.clone())
        .collect();
    let at = start.saturating_add(page.len());
    let next = page.last().filter(|_| at < works.len()).map(|last| {
        let cursor = TastePageCursor {
            after: last.clone(),
            position: u64::try_from(at).unwrap_or(u64::MAX),
        };
        cursor.encode(&key)
    });
    let rows = library
        .library_works_by_ids(&page, filters)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let total = u64::try_from(works.len()).unwrap_or(u64::MAX);
    Ok((rows, next, total))
}

/// Lists the library's works, one page at a time.
///
/// Each work appears once however many editions, stores and accounts hold
/// it; a podcast is listed as its show. Pass `next_cursor` back as
/// `cursor` (with the same `sort`) for the next page. With `q`, works that
/// match come best first; pass `next_cursor` back with the same `q`.
#[utoipa::path(
    get,
    path = "/api/library/works",
    params(WorksQuery),
    responses(
        (status = 200, description = "A page of works.", body = WorksPage),
        (status = 400, description = "A filter or the cursor is invalid.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "A search (`q`) arrived before the node's works search index was first built, or its next page needs the embedding model and the model did not answer; those answers carry no `Retry-After`.", body = ErrorMessage, headers(("Retry-After" = u64, description = "Seconds to wait before asking again; sent only when the sign-in could not be checked.")), example = json!({"error": "the search index is being built; try again shortly"})),
    ),
)]
pub(crate) async fn list_works(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<WorksQuery>,
) -> Result<Json<WorksPage>, WorksError> {
    let cursor = query.cursor.as_deref().filter(|c| !c.is_empty());
    let several = query
        .filters
        .as_deref()
        .filter(|text| !text.is_empty())
        .map(parse_works_filters)
        .transpose()
        .map_err(|err| bad_request(filters_refusal(err)))?
        .unwrap_or_default();
    let library = state.library_snapshot().await;
    let (user_id, scope) =
        caller_view(&state, &library, &headers, "GET /api/library/works").await?;
    let order = TasteOrder {
        for_you: query.sort == Some(WorkSortParam::ForYou),
        floor: several.match_floor(),
    };
    let by_taste = order.for_you || order.floor.is_some();
    let mut every = several.page_filters(user_id);
    every.extend(work_filter(query.facet, query.value.as_deref(), user_id)?);
    let filter = (!every.is_empty()).then_some(WorkFilter::All(every));
    let mut filters = WorkPageQuery {
        sort: query.sort.unwrap_or_default().into(),
        format: query.format.map(Into::into),
        status: query.status,
        account: query.account.filter(|a| !a.is_empty()),
        filter,
        scope,
        owner_accounts: None,
        after: None,
        limit: query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
    };
    let mut revision = None;
    // Search rankings and per-user progress/tags can change independently
    // of a page-index refresh. Always re-read those queries.
    let since = query.since.as_deref().filter(|_| {
        query.q.as_deref().unwrap_or("").trim().is_empty()
            && !by_taste
            && !filters.filter.as_ref().is_some_and(WorkFilter::is_personal)
    });
    let caller_scope = filters.scope.clone();
    let (taste, reusable) = tokio::join!(
        taste_in_scope(
            &state,
            &library,
            &headers,
            caller_scope.as_ref(),
            "GET /api/library/works",
        ),
        async {
            match since {
                Some(_) => library.pin_browse_accounts(&mut filters).await,
                None => Ok(false),
            }
        },
    );
    let reusable = reusable.map_err(|err| read_failed("GET /api/library/works", &err))?;
    if let Some(since) = since.filter(|_| reusable) {
        use bookclerk_library::BrowseRevisionDecision;
        use sha2::{Digest, Sha256};
        let current = read_browse_revision(&library).await?;
        #[cfg(any(test, feature = "test-support"))]
        crate::test_support::after_browse_revision_read().await;
        let context = hex::encode(Sha256::digest(format!(
            "{}|{:?}|{:?}|{:?}|{}|{:?}|{}",
            library.browse_epoch(),
            // The rows carry this person's place in each work and how well
            // it matches their taste.
            user_id,
            taste.as_ref().map(|taste| taste.fits_key()),
            filters.sort,
            search_filter_key(&filters),
            filters.owner_accounts,
            filters.limit
        )));
        let token = format!("{context}.{current}");
        let decision = if cursor.is_some() {
            BrowseRevisionDecision::Replace
        } else {
            library.browse_revision_decision(since, &context, current)
        };
        match decision {
            BrowseRevisionDecision::Unchanged => {
                return Ok(Json(WorksPage {
                    works: Vec::new(),
                    next_cursor: None,
                    revision: Some(token),
                    changed_ids: Some(Vec::new()),
                    total: None,
                }));
            }
            BrowseRevisionDecision::Changed(ids) => {
                // A deleted or newly hidden work requires a replacement page.
                // Never include its id in the reply.
                let visible = match library.library_works_by_ids(&ids, &filters).await {
                    Ok(rows) => rows,
                    Err(err) if filters.owner_accounts.is_some() && err.limit().is_some() => {
                        Vec::new()
                    }
                    Err(err) => return Err(read_failed("GET /api/library/works", &err)),
                };
                if visible.len() == ids.len() {
                    let ((works, covers), total) = tokio::try_join!(
                        summaries_with_covers(
                            &state,
                            &library,
                            user_id,
                            taste.as_deref(),
                            visible,
                            "GET /api/library/works",
                        ),
                        works_total(&library, &filters),
                    )?;
                    if read_browse_revision(&library).await? == current {
                        crate::covers::prefetch(&state, covers);
                        return Ok(Json(WorksPage {
                            works,
                            next_cursor: None,
                            revision: Some(token),
                            changed_ids: Some(ids),
                            total: Some(total),
                        }));
                    }
                    // Another commit may have changed works outside this
                    // delta. Return a whole bounded page below.
                }
            }
            BrowseRevisionDecision::Replace => {}
        }
        revision = Some((current, token));
    }
    let mut counted = false;
    let mut taste_total = None;
    let (rows, next_cursor) = match query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        // A search is ordered by what was searched for; the least match
        // still narrows it.
        Some(q) => match (order.floor, &taste) {
            (Some(floor), Some(taste)) => {
                measured(taste).await;
                let least = Some((&**taste, floor));
                search_page_matching(&state, &library, q, cursor, &filters, least).await?
            }
            (Some(_), None) => (Vec::new(), None),
            (None, _) => search_page(&state, &library, q, cursor, &filters).await?,
        },
        None if by_taste => {
            let (rows, next, total) =
                taste_page(&library, taste.as_ref(), order, cursor, &filters).await?;
            taste_total = cursor.is_none().then_some(total);
            (rows, next)
        }
        None => {
            if let Some(token) = cursor {
                filters.after =
                    Some(WorkCursor::decode(token).map_err(|err| bad_request(err.to_string()))?);
            }
            let page = match library.library_works_page(&filters).await {
                Err(err) if filters.owner_accounts.is_some() && err.limit().is_some() => {
                    // Long account keys or a cursor can exceed a provider's byte cap.
                    // Serve the bounded live query without labeling it as a snapshot.
                    filters.owner_accounts = None;
                    revision = None;
                    library.library_works_page(&filters).await
                }
                result => result,
            }
            .map_err(|err| match err {
                bookclerk_library::LibraryError::Invalid(message) => bad_request(message),
                other => read_failed("GET /api/library/works", &other),
            })?;
            counted = cursor.is_none();
            (page.works, page.next.map(|c| c.encode()))
        }
    };
    // The page that holds every match counts itself.
    let whole = (counted && next_cursor.is_none()).then_some(rows.len());
    let total = async {
        match whole {
            Some(rows) => Ok(u64::try_from(rows).ok()),
            None if counted => works_total(&library, &filters).await.map(Some),
            None => Ok(taste_total),
        }
    };
    let ((works, covers), total) = tokio::try_join!(
        summaries_with_covers(
            &state,
            &library,
            user_id,
            taste.as_deref(),
            rows,
            "GET /api/library/works"
        ),
        total,
    )?;
    // Warmed before the browser asks, as the Discover feed's are.
    crate::covers::prefetch(&state, covers);
    // The ordered rows, cursor and cover summaries can span several reads.
    // Only label a page if no index write committed across those reads.
    let revision = match revision {
        Some((before, token)) if read_browse_revision(&library).await? == before => Some(token),
        _ => None,
    };
    Ok(Json(WorksPage {
        works,
        next_cursor,
        revision,
        changed_ids: None,
        total,
    }))
}

/// How many works pass `filters`.
///
/// # Errors
///
/// A 500 when they cannot be counted.
async fn works_total(
    library: &bookclerk_library::LibraryStore,
    filters: &WorkPageQuery,
) -> Result<u64, WorksError> {
    library
        .library_works_count(filters)
        .await
        .map_err(|err| read_failed("GET /api/library/works", &err))
}

/// What a refused `filters` says to the caller.
fn filters_refusal(err: bookclerk_library::LibraryError) -> String {
    match err {
        bookclerk_library::LibraryError::Invalid(message) => message,
        other => other.to_string(),
    }
}

/// Reads the committed index revision before or after assembling a browse response.
async fn read_browse_revision(
    library: &bookclerk_library::LibraryStore,
) -> Result<i64, WorksError> {
    library
        .browse_revision()
        .await
        .map_err(|err| read_failed("GET /api/library/works", &err))
}

/// `rows` as the API lists works, each with the path of its cover, its
/// narrators and stores, how far `user_id` is in it and how well it matches
/// `taste`.
///
/// # Errors
///
/// A 500 when any of those cannot be read.
#[doc(hidden)]
pub async fn summaries(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: Option<i64>,
    taste: Option<&KeptProfile>,
    rows: Vec<LibraryWorkRow>,
    route: &str,
) -> Result<Vec<WorkSummaryJson>, WorksError> {
    let (works, _) = summaries_with_covers(state, library, user_id, taste, rows, route).await?;
    Ok(works)
}

/// As [`summaries`], with the covers' remote addresses in the works' order.
///
/// A page that shows its rows straight away hands the addresses to
/// [`crate::covers::prefetch`], once for the whole page: only a few of
/// those batches run at a time and any more are dropped.
///
/// # Errors
///
/// As [`summaries`].
pub(crate) async fn summaries_with_covers(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: Option<i64>,
    taste: Option<&KeptProfile>,
    rows: Vec<LibraryWorkRow>,
    route: &str,
) -> Result<(Vec<WorkSummaryJson>, Vec<String>), WorksError> {
    let cover_ids: Vec<String> = rows
        .iter()
        .filter_map(|w| w.cover_edition_id.clone())
        .collect();
    let work_ids: Vec<String> = rows.iter().map(|w| w.work_id.clone()).collect();
    let listening = async {
        match user_id {
            Some(user_id) => library.work_listening(user_id, &work_ids).await,
            None => Ok(std::collections::HashMap::new()),
        }
    };
    let (urls, mut names, mut listening) = tokio::try_join!(
        library.edition_cover_urls(&cover_ids),
        library.work_row_names(&work_ids),
        listening,
    )
    .map_err(|err| read_failed(route, &err))?;
    let store_ids = store_ids(&*state.sources.read().await);
    let covers = cover_ids
        .iter()
        .filter_map(|id| urls.get(id).cloned())
        .collect();
    let works = rows
        .into_iter()
        .map(|row| {
            let cover_path = row
                .cover_edition_id
                .as_ref()
                .and_then(|id| urls.get(id))
                .and_then(|url| state.covers.path_for(url));
            let names = names.remove(&row.work_id).unwrap_or_default();
            let listening = listening.remove(&row.work_id);
            let matched = shown(taste.and_then(|taste| taste.work_fit(&row.work_id)));
            summary(row, cover_path, names, listening, &store_ids, matched)
        })
        .collect();
    Ok((works, covers))
}

/// Reads one work with its editions, listings, holdings and the caller's
/// own state.
#[utoipa::path(
    get,
    path = "/api/library/works/{id}",
    params(("id" = String, Path, description = "Work id (a podcast's show).")),
    responses(
        (status = 200, description = "The work.", body = WorkDetailJson),
        (status = 404, description = "No such work.", body = ErrorMessage, example = json!({"error": "work 0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_work(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorkDetailJson>, WorksError> {
    let library = state.library_snapshot().await;
    let detail = library
        .library_work_detail(&id)
        .await
        .map_err(|err| read_failed("GET /api/library/works/{id}", &err))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorMessage::new(
                    bookclerk_library::LibraryError::not_found(
                        bookclerk_library::EntityKind::Work,
                        &id,
                    ),
                )),
            )
        })?;
    let scope = caller_scope(&state, &library, &headers, "GET /api/library/works/{id}").await?;
    require_in_scope(
        &library,
        scope.as_ref(),
        &detail.id,
        bookclerk_library::EntityKind::Work,
        &id,
        "GET /api/library/works/{id}",
    )
    .await?;
    let taste = taste_in_scope(
        &state,
        &library,
        &headers,
        scope.as_ref(),
        "GET /api/library/works/{id}",
    )
    .await;
    let user_id = caller_user_id(&state, &headers).await?;
    let (user_state, user_review) = match user_id {
        Some(user_id) => (
            library
                .user_title_state(user_id, &detail.id)
                .await
                .map_err(|err| read_failed("GET /api/library/works/{id}", &err))?,
            library
                .user_review(user_id, &detail.id)
                .await
                .map_err(|err| read_failed("GET /api/library/works/{id}", &err))?,
        ),
        None => (None, None),
    };
    let stores = store_ids(&*state.sources.read().await);
    Ok(Json(detail_json(
        detail,
        user_state,
        user_review,
        user_id.is_some(),
        &state.covers,
        &stores,
        shown(taste.and_then(|taste| taste.work_fit(&id))),
    )))
}

/// Longest `tags` string `PUT /api/library/works/{id}/state` accepts, in
/// bytes (the minimum database profile's cell size).
const MAX_TAGS_BYTES: usize = 1024;

/// Most distinct tags one work's state may carry, so the write (two state
/// statements, one delete and one insert per tag) stays one batch under
/// the minimum database profile's 40 statements.
const MAX_TAGS: usize = 32;

/// Longest single tag, in bytes.
const MAX_TAG_BYTES: usize = 64;

/// `PUT /api/library/works/{id}/state` body: the fields of the caller's
/// own state to change. A field left out keeps its stored value; `null`
/// clears a rating or the tags.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct WorkStateEdit {
    /// Whether the caller finished the work.
    #[serde(default)]
    #[schema(example = true)]
    is_finished: Option<bool>,
    /// Overall rating, 0.5 to 5 in half stars; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<f64>, nullable, example = 4.5)]
    rating_overall: Option<Option<f64>>,
    /// Narration rating, 0.5 to 5 in half stars; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<f64>, nullable, example = 4.0)]
    rating_performance: Option<Option<f64>>,
    /// Story rating, 0.5 to 5 in half stars; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<f64>, nullable, example = 5.0)]
    rating_story: Option<Option<f64>>,
    /// Tags separated by whitespace (at most 32, each at most 64 bytes,
    /// 1024 bytes in all); `null` or an empty string clears them.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>, nullable, example = "classics reread")]
    tags: Option<Option<String>>,
    /// The shelf to put the work on; `null` takes it off every shelf.
    /// Marking the work finished without a status puts it on `read`;
    /// `read` without `is_finished` marks it finished, and any other shelf,
    /// or `null`, without it marks it unfinished.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<ReadingStatusJson>, nullable)]
    reading_status: Option<Option<ReadingStatusJson>>,
    /// The day the caller started, `YYYY-MM-DD`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>, nullable, example = "2026-01-02")]
    started_on: Option<Option<String>>,
    /// The day the caller finished, `YYYY-MM-DD`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>, nullable, example = "2026-02-03")]
    finished_on: Option<Option<String>>,
    /// The caller's review; `null` removes it.
    #[serde(default)]
    #[schema(value_type = Option<WorkReviewJson>, nullable)]
    review: bookclerk_library::ReviewEdit,
}

/// Deserializes a field that was present, so `Option<Option<T>>` tells an
/// explicit `null` (`Some(None)`) from a missing field (`None`, by
/// `serde(default)`).
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Checks the tags field and maps it to the store's edit: whitespace runs
/// collapse to one space and an empty value clears the tags.
///
/// # Errors
///
/// A 400 answer when the tags are too long, too many, or contain a control
/// character.
fn tags_edit(
    value: Option<Option<String>>,
) -> Result<bookclerk_library::FieldEdit<String>, WorksError> {
    use bookclerk_library::FieldEdit;
    let Some(value) = value else {
        return Ok(FieldEdit::Keep);
    };
    let Some(raw) = value else {
        return Ok(FieldEdit::Clear);
    };
    if raw.len() > MAX_TAGS_BYTES {
        return Err(bad_request("tags must be at most 1024 bytes"));
    }
    let tags: Vec<&str> = raw.split_whitespace().collect();
    if tags.is_empty() {
        return Ok(FieldEdit::Clear);
    }
    if tags.iter().any(|tag| tag.chars().any(char::is_control)) {
        return Err(bad_request("tags must not contain control characters"));
    }
    if tags.iter().any(|tag| tag.len() > MAX_TAG_BYTES) {
        return Err(bad_request("each tag must be at most 64 bytes"));
    }
    let distinct: std::collections::BTreeSet<String> = tags
        .iter()
        .map(|tag| bookclerk_library::facet_key(tag))
        .collect();
    if distinct.len() > MAX_TAGS {
        return Err(bad_request("a work takes at most 32 tags"));
    }
    Ok(FieldEdit::Set(tags.join(" ")))
}

/// Changes the caller's own state for a work: finished, ratings, tags,
/// reading status and dates, and review.
///
/// The state belongs to the signed-in library user, so members who share
/// a storefront account each keep their own. Fields left out keep their
/// value.
#[utoipa::path(
    put,
    path = "/api/library/works/{id}/state",
    params(("id" = String, Path, description = "Work id (a podcast's show).")),
    request_body = WorkStateEdit,
    responses(
        (status = 200, description = "The caller's state after the change.", body = WorkStateJson),
        (status = 400, description = "A rating is not a half star from 0.5 to 5, a day is not a date, or the tags are too long or too many.", body = ErrorMessage, example = json!({"error": "rating_overall must be from 0.5 to 5 in half stars"})),
        (status = 403, description = "The session has no library user to keep the state for.", body = ErrorMessage, example = json!({"error": "this session has no library user"})),
        (status = 404, description = "No such work.", body = ErrorMessage, example = json!({"error": "work 0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b not found"})),
        (status = 500, description = "The state could not be written.", body = ErrorMessage, example = json!({"error": "the state could not be written"})),
    ),
)]
pub(crate) async fn put_work_state(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<WorkStateEdit>,
) -> Result<Json<WorkStateJson>, WorksError> {
    let review = review_edit(body.review)?;
    // The ratings and the reading fields go through the same checks the
    // `personal_request` fuzz target drives
    // (`bookclerk_library::parse_work_state_ratings` and
    // `bookclerk_library::parse_work_state_reading`).
    let bookclerk_library::CheckedRatings {
        overall: rating_overall,
        performance: rating_performance,
        story: rating_story,
    } = bookclerk_library::RatingsRequest {
        overall: body.rating_overall,
        performance: body.rating_performance,
        story: body.rating_story,
    }
    .validate()
    .map_err(|err| bad_request(err.to_string()))?;
    let tags = tags_edit(body.tags)?;
    let reading = bookclerk_library::ReadingRequest {
        is_finished: body.is_finished,
        reading_status: body.reading_status.map(|status| status.map(Into::into)),
        started_on: body.started_on,
        finished_on: body.finished_on,
    }
    .validate()
    .map_err(|err| bad_request(err.to_string()))?;
    let Some(user_id) = caller_user_id(&state, &headers).await? else {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorMessage::new("this session has no library user")),
        ));
    };
    let library = state.library_snapshot().await;
    // A page opened before the work was joined into another names the id it
    // had then.
    let id = library
        .current_work_id(&id)
        .await
        .map_err(|err| read_failed("PUT /api/library/works/{id}/state", &err))?
        .unwrap_or(id);
    // The finished flag and the shelf follow each other, so an edit of one
    // needs the other's stored value.
    let current = library
        .user_title_state(user_id, &id)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "work state read failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the state could not be written")),
            )
        })?
        .and_then(|s| s.reading_status);
    let reading = reading.settle(current);
    let edit = bookclerk_library::UserStateEdit {
        is_finished: reading.is_finished,
        rating_overall,
        rating_performance,
        rating_story,
        tags,
        reading_status: reading.reading_status,
        started_on: reading.started_on,
        finished_on: reading.finished_on,
    };
    // The state and the review commit together, so a failed write leaves
    // neither.
    let review_change = match &review {
        bookclerk_library::CheckedReviewEdit::Keep => None,
        bookclerk_library::CheckedReviewEdit::Remove => Some((None, None)),
        bookclerk_library::CheckedReviewEdit::Set(checked) => {
            Some((Some(&checked.review), Some(checked.post_to_store)))
        }
    };
    let stored = library
        .edit_title_state_and_review(user_id, &id, &edit, review_change)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "work state write failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the state could not be written")),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorMessage::new(
                    bookclerk_library::LibraryError::not_found(
                        bookclerk_library::EntityKind::Work,
                        &id,
                    ),
                )),
            )
        })?;
    let stored_review = library.user_review(user_id, &id).await.map_err(|err| {
        tracing::error!(error = %err, "review read failed");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the state could not be written")),
        )
    })?;
    if edit.is_finished.is_some() {
        // Lists of how far the person is follow the mark.
        crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    }
    let json = state_json(Some(stored), stored_review).ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the state could not be written")),
        )
    })?;
    Ok(Json(json))
}

/// The wire form of one user's state and review; `None` when they hold
/// neither.
fn state_json(
    state: Option<UserTitleState>,
    review: Option<bookclerk_library::UserReview>,
) -> Option<WorkStateJson> {
    if state.is_none() && review.is_none() {
        return None;
    }
    let review = review.map(|r| WorkReviewJson {
        title: r.review.title,
        text: r.review.text,
        post_to_store: r.post_to_store,
    });
    Some(match state {
        Some(s) => WorkStateJson {
            is_finished: s.is_finished,
            rating_overall: s.rating_overall,
            rating_performance: s.rating_performance,
            rating_story: s.rating_story,
            tags: s.tags,
            reading_status: s.reading_status.map(Into::into),
            started_on: s.started_on,
            finished_on: s.finished_on,
            review,
        },
        None => WorkStateJson {
            is_finished: false,
            rating_overall: None,
            rating_performance: None,
            rating_story: None,
            tags: None,
            reading_status: None,
            started_on: None,
            finished_on: None,
            review,
        },
    })
}

/// Checks a review edit as sent ([`bookclerk_library::ReviewEdit::validate`],
/// the check the `personal_request` fuzz target drives through
/// [`bookclerk_library::parse_work_state_review`]).
///
/// # Errors
///
/// A 400 for empty text, text over
/// [`bookclerk_library::MAX_USER_REVIEW_BYTES`] or a headline over
/// [`bookclerk_library::MAX_USER_REVIEW_TITLE_BYTES`].
fn review_edit(
    review: bookclerk_library::ReviewEdit,
) -> Result<bookclerk_library::CheckedReviewEdit, WorksError> {
    review
        .validate()
        .map_err(|err| bad_request(err.to_string()))
}

/// Default page size of `GET /api/library/works/facets/{facet}`.
const DEFAULT_FACET_LIMIT: u64 = 200;

/// Largest page size of `GET /api/library/works/facets/{facet}`.
const MAX_FACET_LIMIT: u64 = 500;

/// Query string of `GET /api/library/works/facets/{facet}`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct FacetValuesQuery {
    /// `next_cursor` of the previous page of the same facet.
    cursor: Option<String>,
    /// Page size, clamped to 1–500 (default 200).
    limit: Option<u64>,
}

/// One value of a facet.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct FacetValueJson {
    /// The value, as `value` of `GET /api/library/works` takes it. For
    /// `genre`, the vocabulary concept's name.
    #[schema(example = "Science Fiction")]
    value: String,
    /// For `source`: the store's plugin id, to show in place of `value`, which
    /// is the plugin's key and may hold a folder's path.
    #[schema(example = json!(null))]
    #[serde(skip_serializing_if = "Option::is_none")]
    store: Option<String>,
    /// How many held works have it.
    #[schema(example = 12)]
    works: u64,
    /// For `genre`: the vocabulary concept's id.
    #[schema(example = "science-fiction")]
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// For `genre`: the id of the concept one level up, absent for a root.
    /// A work has every ancestor of its concepts, so a parent's count
    /// includes its descendants'.
    #[schema(example = json!(null))]
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    /// For `genre`: the vocabulary facet the concept belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<bookclerk_discover::GenreFacet>,
}

/// The wire form of one facet value, with its genre concept when the
/// facet is `genre` and the key names one.
///
/// # Arguments
///
/// * `facet` - The facet listed.
/// * `value` - The value as the index lists it.
/// * `stores` - The deployed storefronts, which name a `source`.
fn facet_value_json(
    facet: WorkFacetParam,
    value: bookclerk_library::FacetValue,
    stores: &StoreIds,
) -> FacetValueJson {
    let concept = (facet == WorkFacetParam::Genre)
        .then(|| bookclerk_genres::ConceptId::parse(&value.key).ok())
        .flatten()
        .and_then(|id| bookclerk_genres::Vocabulary::bundled().concept(&id));
    FacetValueJson {
        store: (facet == WorkFacetParam::Source).then(|| store_id_of(stores, &value.value)),
        value: value.value,
        works: value.works,
        id: concept.map(|c| c.id.as_str().to_string()),
        parent: concept.and_then(|c| c.parent.as_ref().map(|p| p.as_str().to_string())),
        group: concept.map(|c| c.facet.into()),
    }
}

/// A page of `GET /api/library/works/facets/{facet}`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct FacetValuesJson {
    /// The values, in order of their lower-cased spelling.
    values: Vec<FacetValueJson>,
    /// Pass as `cursor` for the next page; absent on the last page.
    #[schema(example = "c2NpZW5jZSBmaWN0aW9u")]
    next_cursor: Option<String>,
}

/// Encodes a facet key as an opaque cursor.
fn facet_cursor(key: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.as_bytes())
}

/// Decodes [`facet_cursor`].
fn facet_cursor_key(token: &str) -> Option<String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.as_bytes())
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// Lists the values a facet has across the library's held works, with
/// how many works have each, for the library page's filter menus. `tag`
/// lists the caller's own tags (none for an operator token).
#[utoipa::path(
    get,
    path = "/api/library/works/facets/{facet}",
    params(
        ("facet" = inline(WorkFacetParam), Path, description = "The facet; `progress` has no value list."),
        FacetValuesQuery,
    ),
    responses(
        (status = 200, description = "A page of values.", body = FacetValuesJson),
        (status = 400, description = "`progress` was asked for, or the cursor is invalid.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_facet_values(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(facet): AxumPath<WorkFacetParam>,
    Query(query): Query<FacetValuesQuery>,
) -> Result<Json<FacetValuesJson>, WorksError> {
    const ROUTE: &str = "GET /api/library/works/facets/{facet}";
    let after = match query.cursor.as_deref().filter(|c| !c.is_empty()) {
        Some(token) => {
            Some(facet_cursor_key(token).ok_or_else(|| bad_request("invalid page cursor"))?)
        }
        None => None,
    };
    let limit = query
        .limit
        .unwrap_or(DEFAULT_FACET_LIMIT)
        .clamp(1, MAX_FACET_LIMIT);
    let of = match facet.indexed() {
        Some(indexed) => FacetValuesOf::Facet(indexed),
        None if facet == WorkFacetParam::Tag => match caller_user_id(&state, &headers).await? {
            Some(user_id) => FacetValuesOf::Tags(user_id),
            None => {
                return Ok(Json(FacetValuesJson {
                    values: Vec::new(),
                    next_cursor: None,
                }))
            }
        },
        None => match facet {
            WorkFacetParam::Status => FacetValuesOf::Status,
            WorkFacetParam::Format => FacetValuesOf::Format,
            // The rest are answered above.
            WorkFacetParam::Progress
            | WorkFacetParam::Tag
            | WorkFacetParam::Author
            | WorkFacetParam::Narrator
            | WorkFacetParam::Series
            | WorkFacetParam::Genre
            | WorkFacetParam::Publisher
            | WorkFacetParam::Source
            | WorkFacetParam::LibraryTag
            | WorkFacetParam::Collection => {
                return Err(bad_request(
                    "progress has no value list: its values are `listening`, `not_started`, \
                     `finished` and `not_finished`",
                ))
            }
        },
    };
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let page = library
        .library_facet_values(of, after.as_deref(), limit, scope.as_ref())
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let stores = store_ids(&*state.sources.read().await);
    Ok(Json(FacetValuesJson {
        values: page
            .values
            .into_iter()
            .map(|v| facet_value_json(facet, v, &stores))
            .collect(),
        next_cursor: page.next.as_deref().map(facet_cursor),
    }))
}

/// Serves the JPEG cover written beside an edition's acquired file on this
/// node's local destination.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/cover",
    params(("id" = String, Path, description = "Edition id (an `id` in a work's `editions`).")),
    responses(
        (status = 200, description = "The cover.", content_type = "image/jpeg"),
        (status = 404, description = "No such edition, or no cover of it on this node: it is not acquired, this node runs no local destination, or the acquire wrote no cover.", body = ErrorMessage, examples(("unknown" = (summary = "No such edition", value = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"}))), ("no_cover" = (summary = "No cover of it here", value = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d has no cover on this node"}))))),
        (status = 500, description = "The library or the cover could not be read.", body = ErrorMessage, examples(("library" = (summary = "The library could not be read", value = json!({"error": "the library could not be read"}))), ("cover" = (summary = "The cover is there but could not be read", value = json!({"error": "the cover could not be read"}))))),
    ),
)]
pub(crate) async fn get_edition_cover(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, WorksError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/cover";
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let Some(work_id) = library
        .work_of_edition(&id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(
                bookclerk_library::LibraryError::not_found(
                    bookclerk_library::EntityKind::Edition,
                    &id,
                ),
            )),
        ));
    };
    require_in_scope(
        &library,
        scope.as_ref(),
        &work_id,
        bookclerk_library::EntityKind::Edition,
        &id,
        ROUTE,
    )
    .await?;
    let no_cover = || {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(format!(
                "edition {id} has no cover on this node"
            ))),
        )
    };
    let bytes = match edition_cover_bytes(&state, &library, &id).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Err(no_cover()),
        Err(CoverReadError::Library(err)) => return Err(read_failed(ROUTE, &err)),
        Err(CoverReadError::Storage) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the cover could not be read")),
            ))
        }
    };
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/jpeg")],
        bytes,
    )
        .into_response())
}

/// Why [`edition_cover_bytes`] could not answer.
#[derive(Debug)]
#[doc(hidden)]
pub enum CoverReadError {
    /// The library could not be read.
    Library(bookclerk_library::LibraryError),
    /// A destination holds the cover but could not read it (logged).
    Storage,
}

/// The JPEG cover written beside an edition's acquired file on one of this
/// node's destinations, with no scope check (the caller's job).
///
/// # Returns
///
/// `None` when the edition is not acquired or no destination here holds
/// its cover.
///
/// # Errors
///
/// [`CoverReadError`] when the library or a destination holding the cover
/// cannot be read, or the cover is larger than
/// [`bookclerk_plugin_abi::MAX_IMAGE_BYTES`].
#[doc(hidden)]
pub async fn edition_cover_bytes(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    id: &str,
) -> Result<Option<axum::body::Bytes>, CoverReadError> {
    let Some(storage_key) = library
        .edition_acquisition(id)
        .await
        .map_err(CoverReadError::Library)?
        .and_then(|acquisition| acquisition.storage_key)
    else {
        return Ok(None);
    };
    // Read from a destination that recorded the cover first, then from the
    // rest: the destination the acquisition wrote first need not lead the
    // deployed list once more instances are added.
    let cover_key = bookclerk_acquire::sidecar_key(&storage_key, "jpg");
    let deployed = state.destinations.read().await.destinations();
    let mut recorded = Vec::new();
    let mut others = Vec::new();
    for destination in deployed {
        let holds = library
            .edition_file(destination.id.as_str(), &cover_key)
            .await
            .map_err(CoverReadError::Library)?
            .is_some();
        if holds {
            recorded.push(destination);
        } else {
            others.push(destination);
        }
    }
    // Not `get`: the acquire writes covers of any size, and that refuses
    // one over 256 KiB.
    let limit = u64::from(bookclerk_plugin_abi::MAX_IMAGE_BYTES);
    let mut found = None;
    for destination in recorded.into_iter().chain(others) {
        let backend = destination.backend.as_ref();
        match bookclerk_storage::read_object(backend, &cover_key, limit).await {
            Ok(bytes) => {
                found = Some(bytes);
                break;
            }
            Err(bookclerk_storage::StorageError::NotFound(_)) => {}
            // The cover may be there but unreadable: a failure, not a 404.
            Err(err) => {
                tracing::error!(
                    error = %err,
                    edition_id = %id,
                    destination = %destination.id,
                    "edition cover read failed"
                );
                return Err(CoverReadError::Storage);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "library_works_tests.rs"]
mod tests;
