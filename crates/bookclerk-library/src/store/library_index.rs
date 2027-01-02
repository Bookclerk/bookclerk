//! The library's page index (`library_work_rows`): one row per held
//! top-level work.
//!
//! List views page this one table instead of joining works, expressions,
//! editions, listings and holdings for every request
//! (`docs/adr/library-data-model.md`, decision 8 and *Consequences*). A
//! row is derived data: [`LibraryStore::refresh_library_works`] reads a
//! work's model and writes its row (a work with no holding left keeps a
//! row with a holding count of 0, which pages skip, as the refresh fence),
//! or deletes it once the work is gone. The daemon's library-wide `host:library-index` consumer
//! calls it for the works an event touched, and a rebuild
//! ([`LibraryStore::rebuild_library_index_page`]) walks every work when the
//! index has no finished build of [`LIBRARY_INDEX_LAYOUT`].
//!
//! Two refreshes of one work can race on different nodes. Each stamps the
//! row with the time it started reading, and a write only replaces a row
//! stamped no later, so a slow refresh never overwrites a newer one.
//!
//! A podcast episode is a child work: its show is the work that gets a row,
//! and the show's row counts the episodes' editions and holdings.
//!
//! The same refresh writes the work's filter values (`library_work_facets`:
//! authors, narrators, series, genres, publishers, sources, library tags
//! and collections), fenced by the row's stamp, so a page can filter by them
//! without joining the model. A person's own tags and progress filter
//! through `user_work_tags`, `user_title_state`, `edition_progress` and
//! `listening_progress` instead.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use bookclerk_resolve::{ExpressionKind, HoldingAccess, MediaKind, WorkFormat, WorkKind};
use chrono::Utc;
use sea_orm::sea_query::{Expr, Func, Query};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::library_model::find_chunked_paged;
use super::work_search::WorkNames;
use super::write_batches::{CountedBatches, WriteBatches};
use super::LibraryStore;
use crate::entities::{
    account_links, contributors, credits, edition_acquisitions, edition_progress, editions,
    expressions, holdings, library_index_builds, library_work_facets, library_work_rows,
    listening_progress, patron_scope_keys, portal_identities, series, store_listings,
    user_title_state, user_work_tags, works,
};
use crate::error::{LibraryError, Result};
use crate::models::AcquireStatus;
use crate::store_support::batch;

/// Layout of `library_work_rows` this binary writes. A library with no
/// finished build of this layout is rebuilt; bump it when a change to how
/// rows are derived needs every row rewritten.
///
/// - 2: every work with an edition names a cover edition, whose cover may
///   come from a store listing or the work, so libraries indexed under 1
///   (no cover edition unless the edition row had a cover) are rebuilt.
/// - 3: rows count the held editions an acquire would still queue
///   (`acquirable_editions`).
/// - 4: genre facets split store categories with [`genre_labels`], which
///   keeps a category holding a comma whole, so facets written under 3
///   ("Mystery" and "Thriller & Suspense" from one category) are rebuilt.
/// - 5: genre facets hold genre vocabulary concepts (keyed by concept id,
///   with their ancestors) instead of each store's spelling.
/// - 6: narrator facets name the narrators of the held recordings, not
///   those of every recording a store lists for the work.
/// - 7: rows name the work's formats and which of them the library has, with
///   how far each is acquired (`formats`, `held_formats`), in place of its
///   media kinds.
pub const LIBRARY_INDEX_LAYOUT: i64 = 7;

/// RFC 3339 now, with microseconds so stamps order as text.
pub(super) fn stamp(at: chrono::DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// Most works one rebuild page refreshes.
const REBUILD_PAGE: u64 = 100;

/// Most shows whose episodes one rebuild read looks up, few enough that
/// the ids and the page's cursor fit any database plugin's binds.
const EPISODE_LOOKUP_SHOWS: usize = 32;

/// Leading articles a title's sort key drops.
const ARTICLES: [&str; 3] = ["the ", "a ", "an "];

/// The sort key of a title: lower case, with one leading English article
/// dropped, so "The Hobbit" sorts under h.
///
/// # Arguments
///
/// * `title` - The display title.
#[must_use]
pub fn sort_title(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    for article in ARTICLES {
        if let Some(rest) = lower.strip_prefix(article) {
            let rest = rest.trim_start();
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    lower
}

/// How a page of library works is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkSort {
    /// By title sort key, A to Z.
    #[default]
    Title,
    /// By the first author's sort name, then title.
    Author,
    /// Newest holding first ("recently added").
    Added,
    /// By first series name and position, then title; works in no series
    /// last.
    Series,
    /// Newest purchase first; works no store reported a purchase time for
    /// last.
    Purchased,
    /// Longest runtime first; works with no known runtime last.
    Length,
}

/// Most retained revisions a conditional Library read can reconcile.
#[doc(hidden)]
pub const BROWSE_REVISION_WINDOW: i64 = 128;

/// Most distinct changed works a conditional Library read can patch.
const BROWSE_CHANGE_LIMIT: usize = 200;

/// Bounded history shared by all refreshes on this store. Their database
/// transactions may commit in a different order from their replies.
#[derive(Default)]
#[doc(hidden)]
pub struct BrowseHistory {
    /// Greatest committed revision observed, including batches without known IDs.
    highest: i64,
    /// Complete changes for retained revisions. Missing entries require replacement.
    pub changes: BTreeMap<i64, Vec<String>>,
}

impl BrowseHistory {
    /// Records a committed batch, retaining at most the last window of revisions.
    pub fn record(&mut self, revision: i64, changes: Option<Vec<String>>) {
        if revision > self.highest {
            self.highest = revision;
            let expired = self.highest.saturating_sub(BROWSE_REVISION_WINDOW);
            self.changes.retain(|key, _| *key > expired);
        }
        if revision <= self.highest.saturating_sub(BROWSE_REVISION_WINDOW) {
            return;
        }
        if let Some(ids) = changes {
            self.changes.insert(revision, ids);
        }
    }
}

/// The statements that advance the Library browse revision in the same
/// batch as a write to one person's state of a work, then read it back for
/// [`LibraryStore::record_browse_change`]. With a `probe`, the revision moves
/// only when the probe answers a row.
pub(crate) fn browse_bump(
    probe: Option<bookclerk_plugin_abi::TypedDbStatement>,
) -> [bookclerk_plugin_abi::TypedDbStatement; 2] {
    let topic = crate::store_support::LiveTopic::Library;
    [
        match probe {
            Some(probe) => crate::store_support::bump_if_any(topic, probe),
            None => crate::store_support::bump(topic),
        },
        crate::store_support::read_topic_counter(topic),
    ]
}

/// How to answer a conditional Library read for the caller's current query and scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseRevisionDecision {
    /// Read the current authorized page.
    Replace,
    /// The caller already has the current revision under the same scope.
    Unchanged,
    /// Candidate IDs from a complete history interval. Return a delta only if
    /// every ID is visible under the request's current filters and pinned scope.
    Changed(Vec<String>),
}

/// Reconciles the HTTP `since` token against the server's trusted context,
/// current counter and retained changes. Each issued token ends with the
/// canonical decimal encoding of a nonnegative revision. A missed or oversized
/// interval requires a full page, even when some individual IDs are known.
#[must_use]
pub fn reconcile_browse_revision(
    since: &str,
    context: &str,
    current: i64,
    history: &BTreeMap<i64, Vec<String>>,
) -> BrowseRevisionDecision {
    use BrowseRevisionDecision::{Changed, Replace, Unchanged};
    let Some(digits) = since
        .strip_prefix(context)
        .and_then(|rest| rest.strip_prefix('.'))
    else {
        return Replace;
    };
    if digits.len() > 19
        || !digits.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return Replace;
    }
    let Ok(previous) = digits.parse::<i64>() else {
        return Replace;
    };
    if previous > current || previous < current.saturating_sub(BROWSE_REVISION_WINDOW) {
        return Replace;
    }
    if previous == current {
        return Unchanged;
    }
    let mut ids = BTreeSet::new();
    for revision in (previous + 1)..=current {
        let Some(changes) = history.get(&revision) else {
            return Replace;
        };
        ids.extend(changes);
        if ids.len() > BROWSE_CHANGE_LIMIT {
            return Replace;
        }
    }
    if ids.is_empty() {
        Replace
    } else {
        Changed(ids.into_iter().cloned().collect())
    }
}

/// A filter value list of the page index (`library_work_facets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFacet {
    /// Authors (hosts, for a podcast).
    Author,
    /// Narrators.
    Narrator,
    /// Series names.
    Series,
    /// Genres: concepts of the genre vocabulary (`bookclerk-genres`), from
    /// all four of its facets (genre, audience, form, theme), keyed by
    /// concept id and shown by label. A work has its matched concepts and
    /// every ancestor of them, so a parent finds its descendants.
    Genre,
    /// Publishers.
    Publisher,
    /// Storefront plugins the work is held through.
    Source,
    /// Library tags (`work_tags`): set by an Administrator or read from a
    /// sidecar, the same for everyone.
    Tag,
    /// Collections (`core.collections`) one of the work's files is in.
    Collection,
    /// Whether a store marks one of the work's listings explicit (adult)
    /// content: the single value `explicit`, which a patron scope that
    /// hides explicit books excludes. Not offered as a Library filter.
    Explicit,
    /// Each genre label a source gave the work, as written (one per ladder
    /// piece or flat tag, split by [`genre_labels`]), so a patron scope's
    /// genre rule naming a label that no vocabulary concept matches still
    /// shows or hides the works carrying it. Not offered as a Library
    /// filter; the menu lists [`WorkFacet::Genre`] concepts.
    GenreLabel,
}

impl WorkFacet {
    /// Every facet, in the order a work's values are written.
    pub const ALL: [Self; 10] = [
        Self::Author,
        Self::Narrator,
        Self::Series,
        Self::Genre,
        Self::Publisher,
        Self::Source,
        Self::Tag,
        Self::Collection,
        Self::Explicit,
        Self::GenreLabel,
    ];

    /// The stored `facet` value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::Narrator => "narrator",
            Self::Series => "series",
            Self::Genre => "genre",
            Self::Publisher => "publisher",
            Self::Source => "source",
            Self::Tag => "tag",
            Self::Collection => "collection",
            Self::Explicit => "explicit",
            Self::GenreLabel => "genre_label",
        }
    }
}

/// The key a facet value or tag is stored and matched under: trimmed and
/// lower-cased, so "Fantasy" and "fantasy " are one value.
///
/// # Arguments
///
/// * `value` - A value as shown or as a client sent it.
#[must_use]
pub fn facet_key(value: &str) -> String {
    value.trim().to_lowercase()
}

/// The keys a filter or scope value matches under a facet; a work matches
/// the value when it carries any of them.
///
/// A genre value is read as a vocabulary concept, by id or by label
/// ("Epic Fantasy" and `epic-fantasy` both key `epic-fantasy`), since the
/// index keys genres by concept id. A value that is neither is matched as a
/// store label would be (aliases and codes included), so a scope rule saved
/// with a store's word keeps its meaning: "Kids" keys `children`, a
/// composite label such as "Science Fiction & Fantasy" keys every concept
/// it names, and a word stores use only under a parent ("Epic", under
/// "Fantasy") keys every concept it names there (see
/// `Vocabulary::value_concepts`). A value matching no concept, and every other facet's value,
/// has the one key [`facet_key`].
///
/// # Arguments
///
/// * `facet` - The facet the value is for.
/// * `value` - The value as a client or a scope rule wrote it.
///
/// # Returns
///
/// At least one key, in the vocabulary's order for a composite label.
#[must_use]
pub fn facet_filter_keys(facet: WorkFacet, value: &str) -> Vec<String> {
    if facet == WorkFacet::Genre {
        let keys = genre_concept_keys(value);
        if !keys.is_empty() {
            return keys;
        }
    }
    vec![facet_key(value)]
}

/// The concept ids a genre value names (see [`facet_filter_keys`]); empty
/// when it names none.
fn genre_concept_keys(value: &str) -> Vec<String> {
    bookclerk_genres::Vocabulary::bundled()
        .value_concepts(value)
        .into_iter()
        .map(|concept| concept.id.as_str().to_string())
        .collect()
}

/// The [`WorkFacet::GenreLabel`] keys a genre value written as a store
/// label matches: the whole value, plus the pieces the index would split
/// it into ([`genre_labels`]). A ladder ("Fiction > Sea Stories") adds
/// only its last, most specific piece; a value with `;`, `|` or `>` keeps
/// the commas inside its labels, and one with none of them adds each
/// comma-separated label beside the whole.
///
/// # Arguments
///
/// * `value` - The value as a client or a scope rule wrote it.
///
/// # Returns
///
/// The keys, deduplicated, the whole value's first.
#[must_use]
pub fn genre_label_keys(value: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push = |label: &str| {
        let key = facet_key(label);
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    };
    push(value);
    if value.contains([';', '|', '>']) {
        for path in value.split([';', '|']) {
            if let Some(last) = path.split('>').map(str::trim).rfind(|p| !p.is_empty()) {
                push(last);
            }
        }
    } else {
        genre_labels(value).for_each(&mut push);
    }
    keys
}

/// A record's genre facet values from its stored genre texts: the
/// vocabulary concepts its labels resolve to and all their ancestors, as
/// `(concept id, label)`. Labels no concept matches are left out of the
/// index (a store's raw labels stay on the record).
///
/// # Arguments
///
/// * `texts` - The record's stored genre texts (a work's and its
///   listings' `categories`), read as label paths with
///   [`bookclerk_plugin_abi::genre_labels::genre_labels_from_text`].
#[must_use]
pub fn genre_facet_values<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<(String, String)> {
    let labels: Vec<bookclerk_plugin_abi::GenreLabel> = texts
        .into_iter()
        .flat_map(bookclerk_plugin_abi::genre_labels::genre_labels_from_text)
        .collect();
    let paths: Vec<Vec<bookclerk_genres::LabelPiece<'_>>> = labels
        .iter()
        .map(|label| {
            label
                .path
                .iter()
                .map(|piece| bookclerk_genres::LabelPiece {
                    name: &piece.name,
                    source_id: piece.source_id.as_deref(),
                })
                .collect()
        })
        .collect();
    let vocabulary = bookclerk_genres::Vocabulary::bundled();
    let found = vocabulary.record_concepts(&paths);
    vocabulary
        .with_ancestors(&found)
        .into_iter()
        .map(|c| (c.id.as_str().to_string(), c.label.clone()))
        .collect()
}

/// One filter on a page of library works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkFilter {
    /// Works with this value under a facet (matched by [`facet_key`]). An
    /// empty series value matches works in no series.
    Facet {
        /// The facet.
        facet: WorkFacet,
        /// The value.
        value: String,
    },
    /// Works the user tagged with this tag (matched by [`facet_key`]). With
    /// no user (an operator token), nothing matches.
    Tag {
        /// The user (`users.id`) whose tags count.
        user_id: Option<i64>,
        /// The tag.
        tag: String,
    },
    /// Works the user finished, or did not: they marked it finished here, or
    /// a listening sync last reported it finished and they have not marked
    /// it unfinished since. With no user, no work is finished.
    Finished {
        /// The user (`users.id`) whose state counts.
        user_id: Option<i64>,
        /// `true` for finished works, `false` for the rest.
        finished: bool,
    },
    /// Works the user is part way through: an unfinished position in the
    /// web player, a connected player or a listening sync, unless they
    /// marked the work finished after it. With no user, nothing matches.
    Listening {
        /// The user (`users.id`) whose listening counts.
        user_id: Option<i64>,
    },
    /// Works the user neither started nor finished anywhere Bookclerk knows
    /// of. With no user, every work matches.
    NotStarted {
        /// The user (`users.id`) whose listening counts.
        user_id: Option<i64>,
    },
    /// Works with any of these values under one facet, each matched as
    /// [`WorkFilter::Facet`] matches it; no values match nothing.
    AnyFacet {
        /// The facet.
        facet: WorkFacet,
        /// The values.
        values: Vec<String>,
    },
    /// Works whose furthest acquire state is one of these.
    AnyStatus(Vec<AcquireStatus>),
    /// Works the library has in any of these formats.
    AnyFormat(Vec<WorkFormat>),
    /// Works any of these filters lets through; none matches nothing.
    Any(Vec<WorkFilter>),
    /// Works every one of these filters lets through.
    All(Vec<WorkFilter>),
}

impl WorkFilter {
    /// Whether the filter reads one person's own state (tags, progress),
    /// which changes without a new revision of the page index.
    #[must_use]
    pub fn is_personal(&self) -> bool {
        match self {
            Self::Tag { .. }
            | Self::Finished { .. }
            | Self::Listening { .. }
            | Self::NotStarted { .. } => true,
            Self::Facet { .. }
            | Self::AnyFacet { .. }
            | Self::AnyStatus(_)
            | Self::AnyFormat(_) => false,
            Self::Any(filters) | Self::All(filters) => filters.iter().any(Self::is_personal),
        }
    }
}

/// Where the next page of a [`WorkSort`] order starts: the sort values of
/// the last row returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkCursor {
    /// The order the cursor belongs to; a cursor is refused under another.
    pub sort: WorkSort,
    /// The last row's primary sort value (sort title, sort author, added-at
    /// stamp, series key, purchase stamp or runtime in minutes).
    pub key: String,
    /// The last row's sort title; set for [`WorkSort::Author`] and
    /// [`WorkSort::Series`], whose ties break on title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The last row's work id, the final tie-break.
    pub work_id: String,
}

impl WorkCursor {
    /// The opaque token a client sends back: URL-safe base64 of the JSON.
    #[must_use]
    pub fn encode(&self) -> String {
        use base64::Engine as _;
        // Serializing a struct of strings cannot fail.
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    }

    /// Parses a token from [`Self::encode`].
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the token is not one this
    /// library issued.
    pub fn decode(token: &str) -> Result<Self> {
        use base64::Engine as _;
        let invalid = || LibraryError::Invalid("invalid page cursor".into());
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token.as_bytes())
            .map_err(|_| invalid())?;
        serde_json::from_slice(&bytes).map_err(|_| invalid())
    }
}

/// A scoped patron’s effective ownership at the time of a conditional read.
/// Constructed by [`LibraryStore::pin_browse_accounts`] from the same store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseOwnerAccounts {
    /// The patron whose holdings can bypass their scope rules.
    owner: i64,
    /// Unique account keys in stable order, independent of the sign-in identity.
    keys: Vec<(String, String)>,
}

/// Filters and position of one page of library works.
#[derive(Debug, Clone, Default)]
pub struct WorkPageQuery {
    /// Order of the page.
    pub sort: WorkSort,
    /// Only works the library has in this format.
    pub format: Option<WorkFormat>,
    /// Only works whose furthest acquire state is this one: with
    /// [`Self::format`], that of its editions alone.
    pub status: Option<AcquireStatus>,
    /// Only works held by this store account id (any plugin).
    pub account: Option<String>,
    /// Only works that pass this filter.
    pub filter: Option<WorkFilter>,
    /// Only works inside this patron scope; `None` for a caller who sees
    /// the whole library.
    pub scope: Option<WorkScope>,
    /// Exact owner account keys from [`LibraryStore::pin_browse_accounts`] when
    /// a conditional view needs a stable snapshot of the ownership exception.
    pub owner_accounts: Option<BrowseOwnerAccounts>,
    /// Continue after this cursor.
    pub after: Option<WorkCursor>,
    /// Most rows to return; at least 1.
    pub limit: u64,
}

impl WorkPageQuery {
    /// A stored row as this query's list shows it: with [`Self::format`], as
    /// that format's; see [`LibraryWorkRow::in_format`].
    fn row(&self, model: library_work_rows::Model) -> Option<LibraryWorkRow> {
        let row = LibraryWorkRow::from_model(model)?;
        Some(match self.format {
            Some(format) => row.in_format(format),
            None => row,
        })
    }
}

/// What a catalog item the library does not hold says about itself, read
/// by [`WorkScope::admits_unheld`]. People are comma- or
/// semicolon-separated, genres as the page index splits them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnheldItem<'a> {
    /// The item's authors, as one comma-separated string.
    pub authors: Option<&'a str>,
    /// The item's narrators, as one comma-separated string.
    pub narrators: Option<&'a str>,
    /// The series name, without its position.
    pub series: Option<&'a str>,
    /// Genre labels, separated by `,`, `;` or `|`.
    pub genres: Option<&'a str>,
    /// Whether a store marks the item explicit (adult) content; `None`
    /// when no store said.
    pub is_explicit: Option<bool>,
}

impl UnheldItem<'_> {
    /// The item's `(facet, key)` pairs, keyed as the page index keys a
    /// held work's values.
    fn facet_keys(&self) -> Vec<(WorkFacet, String)> {
        let people = |text: Option<&str>| -> Vec<String> {
            text.unwrap_or_default()
                .split([',', ';'])
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(facet_key)
                .collect()
        };
        let mut keys: Vec<(WorkFacet, String)> = Vec::new();
        keys.extend(
            people(self.authors)
                .into_iter()
                .map(|k| (WorkFacet::Author, k)),
        );
        keys.extend(
            people(self.narrators)
                .into_iter()
                .map(|k| (WorkFacet::Narrator, k)),
        );
        if let Some(series) = self.series.map(str::trim).filter(|s| !s.is_empty()) {
            keys.push((WorkFacet::Series, facet_key(series)));
        }
        keys.extend(
            genre_facet_values(self.genres)
                .into_iter()
                .map(|(key, _)| (WorkFacet::Genre, key)),
        );
        keys.extend(
            genre_labels(self.genres.unwrap_or_default())
                .map(|g| (WorkFacet::GenreLabel, facet_key(g))),
        );
        if self.is_explicit == Some(true) {
            keys.push((
                WorkFacet::Explicit,
                crate::config_documents::EXPLICIT_FACET_KEY.to_string(),
            ));
        }
        keys
    }
}

/// The part of the library a patron may see, as the page index applies it.
///
/// A work passes when one of the patron's own store accounts holds it, or
/// when it matches no exclude value and, if there are include values,
/// matches at least one of them. Values are [`facet_key`]s of the page
/// index's facets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkScope {
    /// `(facet, key)` pairs a work must match one of; empty lets every
    /// work through.
    pub include: Vec<(WorkFacet, String)>,
    /// `(facet, key)` pairs that hide a work, whatever `include` says.
    pub exclude: Vec<(WorkFacet, String)>,
    /// The patron (`users.id`) whose linked store accounts' books always
    /// pass; `None` for a caller with no accounts of their own.
    pub owner: Option<i64>,
}

impl WorkScope {
    /// True when the scope hides nothing.
    #[must_use]
    pub fn sees_everything(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// True when the scope hides a series by name: an exclude value names
    /// it. Its page is then not found for the patron, whatever else the
    /// scope admits.
    ///
    /// # Arguments
    ///
    /// * `name` - The series' name.
    #[must_use]
    pub fn hides_series(&self, name: &str) -> bool {
        self.excludes_name(&[WorkFacet::Series], name)
    }

    /// True when the scope hides a person by name: an exclude value names
    /// them as an author or as a narrator. A person has one page for both,
    /// which is then not found for the patron and linked from nowhere.
    ///
    /// Only the name is hidden this way: a book they read stays when they
    /// are excluded as an author alone.
    ///
    /// # Arguments
    ///
    /// * `name` - The person's name.
    #[must_use]
    pub fn hides_person(&self, name: &str) -> bool {
        self.excludes_name(&[WorkFacet::Author, WorkFacet::Narrator], name)
    }

    /// [`Self::hides_series`] or [`Self::hides_person`], by what is followed.
    ///
    /// # Arguments
    ///
    /// * `kind` - Whether `name` is a series' or a person's.
    /// * `name` - The name.
    #[must_use]
    pub fn hides_followed(&self, kind: super::FollowKind, name: &str) -> bool {
        match kind {
            super::FollowKind::Series => self.hides_series(name),
            super::FollowKind::Person => self.hides_person(name),
        }
    }

    /// Whether an exclude value of one of `facets` is `name`.
    fn excludes_name(&self, facets: &[WorkFacet], name: &str) -> bool {
        let key = facet_key(name);
        self.exclude
            .iter()
            .any(|(f, k)| facets.contains(f) && *k == key)
    }

    /// True when a catalog item the library does not hold may be shown to
    /// the patron: Discover shelves and storefront search results.
    ///
    /// The item's own metadata stands in for the page index's facets, with
    /// the same rule: no exclude value matches and, when there are include
    /// values, one of them does. An item carries no library tag or
    /// collection, so a scope that includes only by those admits no
    /// catalog item, and excludes by them never hide one.
    ///
    /// # Arguments
    ///
    /// * `item` - What the store listing says about the item.
    #[must_use]
    pub fn admits_unheld(&self, item: &UnheldItem<'_>) -> bool {
        let keys = item.facet_keys();
        let matches = |pairs: &[(WorkFacet, String)]| {
            pairs
                .iter()
                .any(|(facet, key)| keys.iter().any(|(f, k)| f == facet && k == key))
        };
        !matches(&self.exclude) && (self.include.is_empty() || matches(&self.include))
    }

    /// The scope's values as `(effect, facet, key)` rows, sorted and
    /// without duplicates, as `patron_scope_keys` stores them.
    fn key_rows(&self) -> BTreeSet<(&'static str, &'static str, &str)> {
        let include = self
            .include
            .iter()
            .map(|(facet, key)| (SCOPE_INCLUDE, facet.as_str(), key.as_str()));
        let exclude = self
            .exclude
            .iter()
            .map(|(facet, key)| (SCOPE_EXCLUDE, facet.as_str(), key.as_str()));
        include.chain(exclude).collect()
    }

    /// Content id of the scope's include and exclude values: lowercase hex
    /// SHA-256 over its `(effect, facet, key)` rows, sorted and without
    /// duplicates, each field length-prefixed, so two
    /// scopes share an id exactly when they hold the same values.
    #[must_use]
    pub fn key_set_id(&self) -> String {
        use sha2::{Digest as _, Sha256};
        let mut hash = Sha256::new();
        for (effect, facet, key) in self.key_rows() {
            for field in [effect, facet, key] {
                let len = u64::try_from(field.len()).unwrap_or(u64::MAX);
                hash.update(len.to_be_bytes());
                hash.update(field.as_bytes());
            }
        }
        hex::encode(hash.finalize())
    }
}

/// `patron_scope_keys.effect` of an include value.
const SCOPE_INCLUDE: &str = "include";

/// `patron_scope_keys.effect` of an exclude value.
const SCOPE_EXCLUDE: &str = "exclude";

/// One format the library has a work in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFormat {
    /// The format.
    pub format: WorkFormat,
    /// The furthest acquire state an edition in it reached.
    pub acquire_status: AcquireStatus,
    /// How many of the held editions in it an acquire would still queue.
    pub acquirable_editions: u64,
}

/// One row of the page index, as list views show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryWorkRow {
    /// The work.
    pub work_id: String,
    /// Book or podcast.
    pub kind: WorkKind,
    /// Display title.
    pub title: String,
    /// Authors (or hosts) joined for display.
    pub authors: Option<String>,
    /// First series name.
    pub series: Option<String>,
    /// Position in [`Self::series`].
    pub series_position: Option<String>,
    /// The edition whose cover the list shows.
    pub cover_edition_id: Option<String>,
    /// Formats of all the work's editions, in the order of the tabs.
    pub formats: Vec<WorkFormat>,
    /// Those of [`Self::formats`] the library has.
    pub held_formats: Vec<HeldFormat>,
    /// The furthest acquire state any edition reached; in one format alone
    /// after [`Self::in_format`].
    pub acquire_status: AcquireStatus,
    /// How many editions the work has.
    pub edition_count: u64,
    /// How many holdings the work's listings have.
    pub holding_count: u64,
    /// RFC 3339 time of the newest holding.
    pub added_at: String,
    /// Runtime in minutes of the longest held edition, when known.
    pub length_minutes: Option<u64>,
    /// RFC 3339 time of the newest purchase a store reported.
    pub purchased_at: Option<String>,
    /// How many held editions an acquire would still queue (neither
    /// acquired, queued nor downloading); the list offers Acquire while it
    /// is above 0.
    pub acquirable_editions: u64,
}

/// One page of library works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkPage {
    /// The rows, in the requested order.
    pub works: Vec<LibraryWorkRow>,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<WorkCursor>,
}

/// Whose values a facet value list reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetValuesOf {
    /// A facet of the page index.
    Facet(WorkFacet),
    /// One user's tags (`users.id`).
    Tags(i64),
    /// The furthest acquire states of the works ([`AcquireStatus`]).
    Status,
    /// The formats the library has the works in ([`WorkFormat`]); a work
    /// it has in two counts under both.
    Format,
}

/// One value of a facet value list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetValue {
    /// The value's [`facet_key`], the list's order and cursor.
    pub key: String,
    /// The value as shown (one of its spellings).
    pub value: String,
    /// How many held works have it.
    pub works: u64,
}

/// One page of a facet value list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetValuesPage {
    /// The values, by key.
    pub values: Vec<FacetValue>,
    /// The last key returned, where the next page starts; `None` on the
    /// last page.
    pub next: Option<String>,
}

/// Parses a stored comma-joined set of formats, skipping unknown values.
fn parse_formats(stored: &str) -> Vec<WorkFormat> {
    stored
        .split(',')
        .filter_map(|format| WorkFormat::parse(format.trim()))
        .collect()
}

/// Parses the stored formats the library has, skipping what it can't read.
fn parse_held_formats(stored: &str) -> Vec<HeldFormat> {
    stored
        .split(',')
        .filter_map(|held| {
            let mut parts = held.split(':');
            Some(HeldFormat {
                format: WorkFormat::parse(parts.next()?)?,
                acquire_status: AcquireStatus::parse(parts.next()?)?,
                acquirable_editions: parts.next()?.parse().ok()?,
            })
        })
        .collect()
}

/// The formats the library has as the page index stores them:
/// `format:acquire_status:acquirable_editions`, in the order of the tabs.
fn join_held_formats(held: impl IntoIterator<Item = HeldFormat>) -> String {
    held.into_iter()
        .map(|held| {
            format!(
                "{}:{}:{}",
                held.format.as_str(),
                held.acquire_status.as_str(),
                held.acquirable_editions
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A set of formats as the page index stores it, in the order of the tabs.
fn join_formats(formats: &BTreeSet<WorkFormat>) -> String {
    formats
        .iter()
        .map(|format| format.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// A stored count as `u64`; a negative value (never written) reads as 0.
fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

impl LibraryWorkRow {
    /// Reads a stored row; `None` when a stored enum is not one this binary
    /// knows (the row is skipped rather than shown wrong).
    #[doc(hidden)]
    pub fn from_model(model: library_work_rows::Model) -> Option<Self> {
        Some(Self {
            kind: WorkKind::parse(&model.kind)?,
            acquire_status: AcquireStatus::parse(&model.acquire_status)?,
            formats: parse_formats(&model.formats),
            held_formats: parse_held_formats(&model.held_formats),
            edition_count: count(model.edition_count),
            holding_count: count(model.holding_count),
            work_id: model.work_id,
            title: model.title,
            authors: model.authors,
            series: model.series,
            series_position: model.series_position,
            cover_edition_id: model.cover_edition_id,
            added_at: model.added_at,
            length_minutes: (model.length_minutes > 0).then(|| count(model.length_minutes)),
            purchased_at: (!model.purchased_at.is_empty()).then_some(model.purchased_at),
            acquirable_editions: count(model.acquirable_editions),
        })
    }

    /// The row as one format's list shows it: how far that format is
    /// acquired and what of it can be, whatever became of the others. Only a
    /// format that is listened to keeps the length.
    ///
    /// # Arguments
    ///
    /// * `format` - The format; the row stays as it is when the library has
    ///   the work in no edition of it.
    #[must_use]
    pub fn in_format(mut self, format: WorkFormat) -> Self {
        let Some(held) = self.held_formats.iter().find(|held| held.format == format) else {
            return self;
        };
        self.acquire_status = held.acquire_status;
        self.acquirable_editions = held.acquirable_editions;
        if !format.is_audio() {
            self.length_minutes = None;
        }
        self
    }
}

/// How far along the acquire pipeline a status is, for picking a work's
/// furthest state: acquired beats downloading beats queued beats a failure
/// beats never tried.
pub(super) fn acquire_rank(status: AcquireStatus) -> u8 {
    match status {
        AcquireStatus::NotAcquired => 0,
        AcquireStatus::Error => 1,
        AcquireStatus::Queued => 2,
        AcquireStatus::Downloading => 3,
        AcquireStatus::Acquired => 4,
    }
}

/// Everything a work's row is derived from, read by
/// [`LibraryStore::work_row_inputs`].
#[derive(Debug, Clone, Default)]
#[doc(hidden)]
pub struct WorkRowInputs {
    /// The work (a top-level work).
    pub work: Option<works::Model>,
    /// Its editions, including its episodes' editions for a show.
    pub editions: Vec<editions::Model>,
    /// How each expression of those editions realises the work, by
    /// expression id; an edition whose expression is not here has no format.
    pub expression_kinds: HashMap<String, ExpressionKind>,
    /// Listing id to edition id, for the editions above.
    pub listing_editions: HashMap<String, String>,
    /// The listings of those editions, in id order.
    pub listings: Vec<store_listings::Model>,
    /// Holdings of those listings.
    pub holdings: Vec<holdings::Model>,
    /// Display names of the work's authors (or hosts), in billing order.
    pub authors: Vec<String>,
    /// Sort name of the first author.
    pub first_author_sort: Option<String>,
    /// First series name and the work's position in it.
    pub series: Option<(String, Option<String>)>,
    /// Acquire rows of the editions.
    pub acquisitions: Vec<edition_acquisitions::Model>,
    /// The work's library tags as written (`work_tags.value`), every
    /// source, in key order.
    pub tags: Vec<String>,
    /// The collections one of the work's edition files is in, in the
    /// collections' order.
    pub collections: Vec<String>,
}

/// Derives a work's page index row; `None` when the work is gone (the row
/// is then deleted).
///
/// A work with no holding left keeps a row with a `holding_count` of 0,
/// which list views skip. The row is the refresh fence: its `refreshed_at`
/// stops a refresh that read the work while it was still held from writing
/// it back.
///
/// # Arguments
///
/// * `inputs` - What [`LibraryStore::work_row_inputs`] read.
/// * `refreshed_at` - When the read started (the row's `refreshed_at`).
#[doc(hidden)]
pub fn build_work_row(
    inputs: &WorkRowInputs,
    refreshed_at: &str,
) -> Option<library_work_rows::Model> {
    let work = inputs.work.as_ref()?;
    let held: Vec<&holdings::Model> = inputs
        .holdings
        .iter()
        .filter(|h| inputs.listing_editions.contains_key(&h.listing_id))
        .collect();
    let added_at = held
        .iter()
        .map(|h| h.created_at.as_str())
        .max()
        .unwrap_or(work.created_at.as_str());
    let held_editions: HashSet<&str> = held
        .iter()
        .filter_map(|h| inputs.listing_editions.get(&h.listing_id))
        .map(String::as_str)
        .collect();
    let statuses: HashMap<&str, AcquireStatus> = inputs
        .acquisitions
        .iter()
        .filter_map(|a| Some((a.edition_id.as_str(), AcquireStatus::parse(&a.status)?)))
        .collect();
    // Editions a holder can download now: a holding whose access the store
    // ended (a membership title that left the catalog) keeps the work in
    // the library but offers nothing to acquire.
    let open_editions: HashSet<&str> = held
        .iter()
        .filter(|h| h.access != HoldingAccess::Ended.as_str())
        .filter_map(|h| inputs.listing_editions.get(&h.listing_id))
        .map(String::as_str)
        .collect();
    let status_of = |edition: &str| {
        statuses
            .get(edition)
            .copied()
            .unwrap_or(AcquireStatus::NotAcquired)
    };
    // Of those, the ones an acquire by edition would still queue: never
    // tried, failed or reset, as opposed to acquired or on the way.
    let is_acquirable = |edition: &str| {
        open_editions.contains(edition)
            && matches!(
                status_of(edition),
                AcquireStatus::NotAcquired | AcquireStatus::Error
            )
    };
    let mut formats = BTreeSet::new();
    let mut held_formats: BTreeMap<WorkFormat, HeldFormat> = BTreeMap::new();
    for edition in &inputs.editions {
        let Some(format) = edition_format(work, edition, &inputs.expression_kinds) else {
            continue;
        };
        formats.insert(format);
        let id = edition.id.as_str();
        let status = status_of(id);
        if held_editions.contains(id) || status == AcquireStatus::Acquired {
            let of_format = held_formats.entry(format).or_insert(HeldFormat {
                format,
                acquire_status: status,
                acquirable_editions: 0,
            });
            if acquire_rank(status) > acquire_rank(of_format.acquire_status) {
                of_format.acquire_status = status;
            }
            of_format.acquirable_editions += u64::from(is_acquirable(id));
        }
    }
    let acquire_status = statuses
        .values()
        .copied()
        .max_by_key(|s| acquire_rank(*s))
        .unwrap_or(AcquireStatus::NotAcquired);
    let cover_edition_id = cover_edition(
        &inputs.editions,
        counted_listings(work, &inputs.listings),
        &held_editions,
        &statuses,
    );
    let authors = (!inputs.authors.is_empty()).then(|| inputs.authors.join(", "));
    let sort_author = inputs
        .first_author_sort
        .clone()
        .unwrap_or_default()
        .to_lowercase();
    let (series, series_position) = match &inputs.series {
        Some((name, position)) => (Some(name.clone()), position.clone()),
        None => (None, None),
    };
    let held_listings: HashSet<&str> = held.iter().map(|h| h.listing_id.as_str()).collect();
    // The longest held edition's runtime; a listing's when no held edition
    // has one. A runtime of 0 or less is unknown, not a runtime.
    let length_minutes = inputs
        .editions
        .iter()
        .filter(|e| held_editions.contains(e.id.as_str()))
        .filter_map(|e| e.duration_minutes)
        .filter(|minutes| *minutes > 0)
        .max()
        .or_else(|| {
            inputs
                .listings
                .iter()
                .filter(|l| held_listings.contains(l.id.as_str()))
                .filter_map(|l| l.length_minutes)
                .filter(|minutes| *minutes > 0)
                .max()
        })
        .unwrap_or(0);
    let purchased_at = held
        .iter()
        .filter_map(|h| h.purchased_at.as_deref())
        .max()
        .unwrap_or_default();
    let acquirable_editions = open_editions.iter().filter(|id| is_acquirable(id)).count();
    Some(library_work_rows::Model {
        work_id: work.id.clone(),
        kind: work.kind.clone(),
        title: work.title.clone(),
        sort_title: sort_title(&work.title),
        authors,
        sort_author,
        series,
        series_position,
        cover_edition_id,
        formats: join_formats(&formats),
        held_formats: join_held_formats(held_formats.into_values()),
        acquire_status: acquire_status.as_str().to_string(),
        edition_count: i64::try_from(inputs.editions.len()).unwrap_or(i64::MAX),
        holding_count: i64::try_from(held.len()).unwrap_or(i64::MAX),
        added_at: added_at.to_string(),
        sort_series: series_sort_key(inputs.series.as_ref()),
        length_minutes,
        purchased_at: purchased_at.to_string(),
        refreshed_at: refreshed_at.to_string(),
        facets_ready: 0,
        acquirable_editions: i64::try_from(acquirable_editions).unwrap_or(i64::MAX),
    })
}

/// The format of one of a work's editions; `None` when a stored kind is not
/// one this binary knows, or the edition's expression was not read.
fn edition_format(
    work: &works::Model,
    edition: &editions::Model,
    expression_kinds: &HashMap<String, ExpressionKind>,
) -> Option<WorkFormat> {
    Some(WorkFormat::of(
        WorkKind::parse(&work.kind)?,
        *expression_kinds.get(&edition.expression_id)?,
        MediaKind::parse(&edition.media_kind)?,
    ))
}

/// Chooses the edition whose cover the work row displays. A single pass
/// over the listings identifies which editions have store art, including
/// when the work has thousands of coverless podcast episodes. Prefer held
/// editions, then ones with art, acquired editions and audio; id breaks ties.
#[doc(hidden)]
pub fn cover_edition<'a>(
    editions: &[editions::Model],
    listings: impl IntoIterator<Item = &'a store_listings::Model>,
    held_editions: &HashSet<&str>,
    statuses: &HashMap<&str, AcquireStatus>,
) -> Option<String> {
    let listing_covers: HashSet<&str> = listings
        .into_iter()
        .filter(|listing| {
            super::work_detail::edition_cover([listing.cover_url.as_deref()]).is_some()
        })
        .map(|listing| listing.edition_id.as_str())
        .collect();
    let has_cover = |e: &editions::Model| {
        super::work_detail::edition_cover([e.cover_url.as_deref()]).is_some()
            || listing_covers.contains(e.id.as_str())
    };
    editions
        .iter()
        .min_by_key(|e| {
            (
                !held_editions.contains(e.id.as_str()),
                !has_cover(e),
                statuses.get(e.id.as_str()) != Some(&AcquireStatus::Acquired),
                e.media_kind != MediaKind::Audio.as_str(),
                e.id.clone(),
            )
        })
        .map(|e| e.id.clone())
}

/// One work's write in a refresh: its id, its row (`None` when the work is
/// gone, so its row is deleted) and its filter values.
pub(crate) type WorkRowWrite = (
    String,
    Option<library_work_rows::Model>,
    Vec<(WorkFacet, String, String)>,
);

/// A row refresh transaction, including its conditional Library counter.
/// Each counted row names the work that belongs in history if its fence succeeds.
#[doc(hidden)]
pub struct WorkRefreshBatch<'a> {
    /// All row writes, counter maintenance and final revision read.
    pub statements: Vec<bookclerk_plugin_abi::TypedDbStatement>,
    /// Position of the conditional counter update in `statements`.
    pub bump_at: usize,
    /// Positions and IDs of the row mutations whose affected counts matter.
    pub rows: Vec<(usize, &'a str)>,
}

/// Locks the row before continuing its facet writes in a later transaction.
/// A PostgreSQL writer must retain the fence through the counter update.
///
/// # Arguments
///
/// * `work_id` - The work continued from the preceding transaction.
/// * `refreshed_at` - The stamp of the refresh that owns the pending facets.
#[doc(hidden)]
pub fn lock_facet_continuation(
    work_id: &str,
    refreshed_at: &str,
) -> bookclerk_plugin_abi::TypedDbStatement {
    batch::exec(
        "UPDATE library_work_rows SET refreshed_at = refreshed_at \
         WHERE work_id = ? AND refreshed_at = ?",
        vec![batch::text(work_id), batch::text(refreshed_at)],
    )
}

/// Builds the commit trailer for exactly the distinct works in this batch.
/// Updated rows carry this refresh's stamp across facet-only batches. Rows
/// due for deletion keep it until the counter has observed them.
///
/// # Arguments
///
/// * `writes` - The works whose data statements are in the transaction.
/// * `refreshed_at` - The stamp shared by these writes.
///
/// # Returns
///
/// The conditional bump, any marked-row deletion, and the committed counter read.
fn work_row_trailer(
    writes: &[&WorkRowWrite],
    refreshed_at: &str,
) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    let topic = crate::store_support::LiveTopic::Library;
    let predicate = |ids: &[&str]| {
        let sql = format!(
            "refreshed_at = ? AND work_id IN ({})",
            vec!["?"; ids.len()].join(", ")
        );
        let mut params = vec![batch::text(refreshed_at)];
        params.extend(ids.iter().map(|id| batch::text(id)));
        (sql, params)
    };
    let ids: Vec<_> = writes.iter().map(|(id, _, _)| id.as_str()).collect();
    let (sql, params) = predicate(&ids);
    let mut trailer = vec![crate::store_support::bump_if_any(
        topic,
        batch::query(
            &format!("SELECT 1 FROM library_work_rows WHERE {sql}"),
            params,
            1,
        ),
    )];
    let removed: Vec<_> = writes
        .iter()
        .filter(|(_, row, _)| row.is_none())
        .map(|(id, _, _)| id.as_str())
        .collect();
    if !removed.is_empty() {
        let (sql, params) = predicate(&removed);
        trailer.push(batch::exec(
            &format!("DELETE FROM library_work_rows WHERE {sql}"),
            params,
        ));
    }
    trailer.push(crate::store_support::read_topic_counter(topic));
    trailer
}

/// Separates the series name from the position in a series sort key; below
/// every printable character, so "Dune" sorts before "Dune Chronicles".
const SERIES_KEY_SEPARATOR: char = '\u{1}';

/// The series sort key of a work: `0`, the lower-cased series name, a
/// separator and the position key; `1` for a work in no series, so those
/// sort last.
///
/// The position key is the first number in the position, its whole part
/// zero-padded to ten digits so "2" sorts before "10", or `~` (after every
/// digit) when the position has no number.
///
/// # Arguments
///
/// * `series` - The work's first series name and its position there.
pub(crate) fn series_sort_key(series: Option<&(String, Option<String>)>) -> String {
    let Some((name, position)) = series else {
        return "1".to_string();
    };
    let position = position.as_deref().and_then(first_number).map_or_else(
        || "~".to_string(),
        |(whole, fraction)| match fraction {
            Some(fraction) => format!("{whole:0>10}.{fraction}"),
            None => format!("{whole:0>10}"),
        },
    );
    format!(
        "0{}{SERIES_KEY_SEPARATOR}{position}",
        name.trim().to_lowercase()
    )
}

/// The first number in `text` (as in "Book 3" or "#3.5"): its whole part
/// without leading zeros and its fractional digits, if any.
fn first_number(text: &str) -> Option<(String, Option<String>)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let whole_len = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let whole = rest[..whole_len].trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let fraction = rest[whole_len..].strip_prefix('.').and_then(|tail| {
        let len = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        (len > 0).then(|| tail[..len].to_string())
    });
    Some((whole.to_string(), fraction))
}

/// Longest facet value (in bytes) the index stores; a longer one is left
/// out rather than fail the row's write against the database's cell limit.
const MAX_FACET_VALUE_BYTES: usize = 256;

/// Splits a store's genre / category text into its labels, trimmed, empty
/// pieces dropped: the one splitter every reader of `categories` shares.
///
/// Stores list several labels with `;` (Audible, Chirp, Libro.fm,
/// Audnexus), and a store category may itself hold a comma ("Mystery,
/// Thriller & Suspense"), so text that holds a `;`, `|` or `>` is split on
/// those alone and its commas stay inside labels. Only text with none of
/// them is split on commas. `&` and `/` never split: "Science Fiction &
/// Fantasy" is one label.
///
/// # Arguments
///
/// * `text` - A `categories` value as a store or metadata source wrote it.
///
/// # Returns
///
/// The labels in written order; repeats are left for the caller to fold
/// (by [`facet_key`] or its own key).
pub fn genre_labels(text: &str) -> impl Iterator<Item = &str> {
    let listed = text.contains([';', '|', '>']);
    text.split(move |c: char| {
        if listed {
            matches!(c, ';' | '|' | '>')
        } else {
            c == ','
        }
    })
    .map(str::trim)
    .filter(|label| !label.is_empty())
}

/// The listings of `listings` that say what `work` is about. A reading limit
/// reads that and everyone sees its cover, so outside word adds nothing to a
/// work the library vouches for.
pub(super) fn counted_listings<'a>(
    work: &works::Model,
    listings: &'a [store_listings::Model],
) -> impl Iterator<Item = &'a store_listings::Model> + Clone {
    let settled = work.vouched != 0;
    listings
        .iter()
        .filter(move |listing| !settled || listing.vouched != 0)
}

/// Derives a work's filter values: `(facet, key, value)`, one per key and
/// facet, the first spelling of a key kept. An unheld work has none. Only
/// listings the library vouches for count on a work it vouches for.
///
/// # Arguments
///
/// * `inputs` - What [`LibraryStore::work_row_inputs`] read.
/// * `names` - The work's authors, narrators, series and publishers
///   ([`LibraryStore::work_names`]).
pub(crate) fn build_work_facets(
    inputs: &WorkRowInputs,
    names: &WorkNames,
) -> Vec<(WorkFacet, String, String)> {
    let held_listings: HashSet<&str> = inputs
        .holdings
        .iter()
        .filter(|h| inputs.listing_editions.contains_key(&h.listing_id))
        .map(|h| h.listing_id.as_str())
        .collect();
    let Some(work) = inputs.work.as_ref() else {
        return Vec::new();
    };
    if held_listings.is_empty() {
        return Vec::new();
    }
    let mut values: Vec<(WorkFacet, &str)> = Vec::new();
    values.extend(
        names
            .authors
            .iter()
            .map(|n| (WorkFacet::Author, n.as_str())),
    );
    values.extend(
        names
            .narrators
            .iter()
            .map(|n| (WorkFacet::Narrator, n.as_str())),
    );
    values.extend(names.series.iter().map(|n| (WorkFacet::Series, n.as_str())));
    values.extend(
        names
            .publishers
            .iter()
            .map(|n| (WorkFacet::Publisher, n.as_str())),
    );
    for listing in counted_listings(work, &inputs.listings) {
        if held_listings.contains(listing.id.as_str()) {
            values.push((WorkFacet::Source, listing.plugin_key.as_str()));
        }
        if listing.is_explicit == Some(1) {
            values.push((
                WorkFacet::Explicit,
                crate::config_documents::EXPLICIT_FACET_KEY,
            ));
        }
    }
    values.extend(inputs.tags.iter().map(|t| (WorkFacet::Tag, t.as_str())));
    values.extend(
        inputs
            .collections
            .iter()
            .map(|c| (WorkFacet::Collection, c.as_str())),
    );
    let mut seen: HashSet<(WorkFacet, String)> = HashSet::new();
    let mut out = Vec::new();
    let genre_texts = std::iter::once(work.categories.as_deref())
        .chain(counted_listings(work, &inputs.listings).map(|l| l.categories.as_deref()))
        .flatten();
    for (key, label) in genre_facet_values(genre_texts.clone()) {
        if seen.insert((WorkFacet::Genre, key.clone())) {
            out.push((WorkFacet::Genre, key, label));
        }
    }
    values.extend(
        genre_texts
            .flat_map(genre_labels)
            .map(|g| (WorkFacet::GenreLabel, g)),
    );
    for (facet, value) in values {
        let value = value.trim();
        let key = facet_key(value);
        if key.is_empty() || value.len() > MAX_FACET_VALUE_BYTES {
            continue;
        }
        if seen.insert((facet, key.clone())) {
            out.push((facet, key, value.to_string()));
        }
    }
    out
}

impl LibraryStore {
    /// Most rows one read may return: the database plugin's advertised
    /// `maxResultRows`, or no cap when it advertises none. At least 1.
    pub(super) fn result_row_cap(&self) -> u64 {
        match self.db_capabilities().max_result_rows {
            0 => u64::MAX,
            rows => u64::from(rows),
        }
    }

    /// The top-level works of `work_ids`: a podcast episode's show stands
    /// in for the episode, and ids with no work are kept (their rows are
    /// deleted by the refresh).
    pub(super) async fn top_level_works(&self, work_ids: &[String]) -> Result<Vec<String>> {
        let found =
            super::library_model::find_chunked::<works::Entity, _>(self, work_ids, |part| {
                works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
            })
            .await?;
        let parents: HashMap<String, Option<String>> = found
            .into_iter()
            .map(|w| (w.id, w.parent_work_id))
            .collect();
        let mut out: Vec<String> = work_ids
            .iter()
            .map(|id| match parents.get(id) {
                Some(Some(parent)) => parent.clone(),
                _ => id.clone(),
            })
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Reads everything `work_id`'s row is derived from (empty when the
    /// work is gone).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn work_row_inputs(&self, work_id: &str) -> Result<WorkRowInputs> {
        Ok(self
            .work_models(&[work_id.to_string()])
            .await?
            .remove(work_id)
            .map(|model| model.inputs)
            .unwrap_or_default())
    }

    /// The display names of a work's authors (hosts for a podcast) in
    /// billing order, and the first one's sort name. The work's own credits
    /// come first; without any, the first edition (by id) that has some.
    pub(super) async fn work_authors(
        &self,
        work: &works::Model,
        editions: &[editions::Model],
    ) -> Result<(Vec<String>, Option<String>)> {
        let role = if work.kind == WorkKind::Podcast.as_str() {
            "host"
        } else {
            "author"
        };
        let mut targets: Vec<(&str, &str)> = vec![("work", work.id.as_str())];
        targets.extend(editions.iter().map(|e| ("edition", e.id.as_str())));
        for (kind, id) in targets {
            // Paged, so a target with more credits than the database
            // returns per statement still reads them all.
            let credits = super::library_model::find_chunked_paged::<credits::Entity, _>(
                self,
                &[id.to_string()],
                &[credits::Column::Position, credits::Column::ContributorId],
                |part| {
                    credits::Entity::find()
                        .filter(credits::Column::TargetKind.eq(kind))
                        .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
                        .filter(credits::Column::Role.eq(role))
                },
            )
            .await?;
            if credits.is_empty() {
                continue;
            }
            let ids: Vec<String> = credits.iter().map(|c| c.contributor_id.clone()).collect();
            let people: HashMap<String, contributors::Model> =
                super::library_model::find_chunked_paged::<contributors::Entity, _>(
                    self,
                    &ids,
                    &[contributors::Column::Id],
                    |part| {
                        contributors::Entity::find()
                            .filter(contributors::Column::Id.is_in(part.iter().cloned()))
                    },
                )
                .await?
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect();
            let ordered: Vec<&contributors::Model> =
                ids.iter().filter_map(|id| people.get(id)).collect();
            let first = ordered.first().map(|c| c.sort_name.clone());
            return Ok((ordered.into_iter().map(|c| c.name.clone()).collect(), first));
        }
        Ok((Vec::new(), None))
    }

    /// The first series (by id) of the recordings the library holds of a
    /// work, with its position.
    pub(super) async fn work_series(
        &self,
        work_id: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let Some(entry) = self
            .series_entries_of(&[work_id.to_string()])
            .await?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let name = series::Entity::find_by_id(entry.series_id.clone())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|s| s.name);
        Ok(name.map(|name| (name, entry.position)))
    }

    /// Refreshes the page index rows of `work_ids` (an episode refreshes its
    /// show): writes each work's row (an unheld work's with a holding count
    /// of 0, which pages skip) and deletes the row of a work that is gone.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works whose editions, listings or holdings changed.
    ///
    /// # Returns
    ///
    /// How many rows were written or deleted (a write skipped because a
    /// later refresh already wrote the row is not counted).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] or a batch error when a read or write
    /// fails.
    pub async fn refresh_library_works(&self, work_ids: &[String]) -> Result<u64> {
        let tops = self.top_level_works(work_ids).await?;
        if tops.is_empty() {
            return Ok(0);
        }
        // What a taste reads of the same works, an episode by its own id.
        let mut tasted = tops.clone();
        tasted.extend(work_ids.iter().cloned());
        self.refresh_taste_work_rows(&tasted).await?;
        // Stamped before anything is read, so a refresh that read the works
        // later always wins.
        let refreshed_at = stamp(Utc::now());
        let mut models = self.work_models(&tops).await?;
        let mut writes = Vec::with_capacity(tops.len());
        for work_id in tops {
            let model = models.remove(&work_id).unwrap_or_default();
            let row = build_work_row(&model.inputs, &refreshed_at);
            let facets = match &row {
                Some(row) if row.holding_count > 0 => {
                    build_work_facets(&model.inputs, &model.names)
                }
                _ => Vec::new(),
            };
            writes.push((work_id, row, facets));
        }
        self.write_work_rows(&writes, &refreshed_at).await
    }

    /// Reads the durable revision of the library topic for a conditional browse request.
    ///
    /// # Errors
    ///
    /// Returns the database read error.
    pub async fn browse_revision(&self) -> Result<i64> {
        self.topic_counter(crate::store_support::LiveTopic::Library)
            .await
    }

    /// Captures the ownership exception for conditional browsing in one indexed
    /// read. Page selection and the revision token use these same account keys,
    /// even when granting and revoking a link overlaps the page read.
    ///
    /// Returns false when the bounded read cannot prove it saw every link.
    /// The caller then serves a fresh page with the live ownership join.
    ///
    /// # Errors
    ///
    /// Returns the database error if the ownership query fails.
    pub async fn pin_browse_accounts(&self, query: &mut WorkPageQuery) -> Result<bool> {
        use account_links::Column as Link;

        query.owner_accounts = None;
        let Some(owner) = query.scope.as_ref().and_then(|scope| scope.owner) else {
            return Ok(true);
        };
        let identities = Query::select()
            .column(portal_identities::Column::Id)
            .from(portal_identities::Entity)
            .and_where(portal_identities::Column::UserId.eq(owner))
            .to_owned();
        // Each account pins two bound values. Leave room for filters, the
        // continuation key and the limit; request one extra link to detect overflow.
        let max_accounts = self.max_binds.saturating_sub(24).div_euclid(2).min(32);
        let probe = self.result_row_cap().min(u64::from(max_accounts) + 1);
        let links = match account_links::Entity::find()
            .filter(Link::IdentityId.in_subquery(identities))
            .order_by_asc(Link::IdentityId)
            .order_by_asc(Link::PluginKey)
            .order_by_asc(Link::AccountId)
            .limit(probe)
            .all(self.db())
            .await
        {
            Ok(rows) => rows,
            Err(err) => {
                let err = LibraryError::from_db_err(err);
                if err.limit().is_some() {
                    return Ok(false);
                }
                return Err(err);
            }
        };
        if links.len() as u64 >= probe {
            return Ok(false);
        }
        let mut accounts: Vec<_> = links
            .into_iter()
            .map(|link| (link.plugin_key, link.account_id))
            .collect();
        accounts.sort_unstable();
        query.owner_accounts = Some(BrowseOwnerAccounts {
            owner,
            keys: accounts,
        });
        Ok(true)
    }

    /// Records a batch that changed one person's state of `work_id` (a
    /// finish, rating or tag that Library filters read) in the browse
    /// history, when the batch's [`browse_bump`] advanced the revision.
    ///
    /// # Arguments
    ///
    /// * `reply` - The committed batch's reply.
    /// * `bump_index` - Where the first statement of [`browse_bump`] sits
    ///   in the batch.
    /// * `work_id` - The work whose state changed.
    pub(crate) fn record_browse_change(
        &self,
        reply: &bookclerk_plugin_abi::ExecuteReply,
        bump_index: usize,
        work_id: &str,
    ) {
        if crate::store_support::batch::rows_affected(reply, bump_index) == 0 {
            return;
        }
        let Some(bookclerk_plugin_abi::DbValue::Int64(revision)) =
            crate::store_support::batch::rows(reply, bump_index + 1)
                .first()
                .and_then(|row| row.values.first())
        else {
            return;
        };
        self.browse_changes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(*revision, Some(vec![work_id.to_owned()]));
    }

    /// Reconciles a conditional read with the changes observed by this process.
    /// The caller must still check each changed work against the request's scope.
    #[must_use]
    pub fn browse_revision_decision(
        &self,
        since: &str,
        context: &str,
        current: i64,
    ) -> BrowseRevisionDecision {
        let history = self
            .browse_changes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reconcile_browse_revision(since, context, current, &history.changes)
    }

    /// Writes (or, for a work that is gone, deletes) each work's row and its
    /// filter values, unless a refresh that started later already wrote it.
    ///
    /// Each row, with the removal of its old values, goes in one atomic
    /// group; the rows and values of all the works share as few batches as
    /// the database's limits allow. Every value write checks that the row
    /// still carries this refresh's stamp, so once a later refresh has
    /// written a row, this one's values for it are dropped.
    ///
    /// # Arguments
    ///
    /// * `writes` - Each work's id, its row (`None` when the work is gone)
    ///   and its filter values.
    /// * `refreshed_at` - This refresh's stamp.
    ///
    /// # Returns
    ///
    /// How many rows were written or deleted.
    ///
    /// # Errors
    ///
    /// Returns an error if a write cannot fit the adapter's limits, a batch
    /// fails, or its reply lacks the committed counter.
    #[doc(hidden)]
    pub async fn write_work_rows(
        &self,
        writes: &[WorkRowWrite],
        refreshed_at: &str,
    ) -> Result<u64> {
        let mut remaining = writes;
        let mut batches = Vec::new();
        while !remaining.is_empty() {
            let mut width = self.wide_lookup_chunk().min(remaining.len());
            // The trailer must fit both the adapter's bind limit and its byte
            // budget, including the data that must share this transaction.
            loop {
                match self.plan_work_refresh(&remaining[..width], refreshed_at) {
                    Ok(planned) => {
                        batches.extend(planned);
                        break;
                    }
                    Err(_) if width > 1 => width /= 2,
                    Err(err) => return Err(err),
                }
            }
            remaining = &remaining[width..];
        }
        let complete = batches.len() == 1 && writes.len() <= BROWSE_CHANGE_LIMIT;
        let mut changed = 0;
        for batch in batches {
            let operation_id = format!("library-index-{}", Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, batch.statements))
                .await?;
            if batch::rows_affected(&reply, batch.bump_at) == 0 {
                continue;
            }
            let mut ids = complete.then(Vec::new);
            for (position, work_id) in batch.rows {
                if batch::rows_affected(&reply, position) > 0 {
                    changed += 1;
                    if let Some(ids) = &mut ids {
                        ids.push(work_id.to_owned());
                    }
                }
            }
            let revision = crate::store_support::committed_topic_counter(&reply)?;
            self.browse_changes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record(revision, ids);
        }
        Ok(changed)
    }

    /// Packs contiguous works into adapter-sized transactions, reserving room
    /// for their indexed counter probes and for the lock on a split work.
    ///
    /// # Arguments
    ///
    /// * `writes` - The slice of work rows and facets to fit into batches.
    /// * `refreshed_at` - The stamp guarding every write in this refresh.
    ///
    /// # Returns
    ///
    /// The transactions in commit order, with their row and counter result slots.
    ///
    /// # Errors
    ///
    /// Returns an error if a trailer or an indivisible row exceeds the
    /// adapter's bind, statement, or request limit.
    #[doc(hidden)]
    pub fn plan_work_refresh<'a>(
        &self,
        writes: &'a [WorkRowWrite],
        refreshed_at: &str,
    ) -> Result<Vec<WorkRefreshBatch<'a>>> {
        const FENCE: &str =
            "EXISTS (SELECT 1 FROM library_work_rows WHERE work_id = ? AND refreshed_at = ?)";
        let mut batches = WriteBatches::new(self.db_capabilities(), "library index");
        let all: Vec<_> = writes.iter().collect();
        for statement in work_row_trailer(&all, refreshed_at) {
            self.db_capabilities()
                .admit_statement(&statement.sql, &statement.parameters)
                .map_err(LibraryError::from_abi_err)?;
            batches.reserve_statement(&statement)?;
        }
        if let Some(longest) = writes.iter().max_by_key(|(id, _, _)| id.len()) {
            batches.reserve_statement(&lock_facet_continuation(&longest.0, refreshed_at))?;
        }
        let mut plan = CountedBatches::new(batches);
        // One reference per data statement, including a split work's facets.
        let mut owners = Vec::new();
        for write @ (work_id, row, facets) in writes {
            let mut push_group = |group: Vec<_>, count| {
                owners.extend(std::iter::repeat_n(write, group.len()));
                plan.push_group(group, count)
            };
            let Some(row) = row else {
                // Lock and stamp the doomed row first. The trailer observes an
                // accepted delete before removing it in this same transaction.
                push_group(
                    vec![batch::exec(
                        "UPDATE library_work_rows SET refreshed_at = ? WHERE work_id = ? AND refreshed_at <= ?",
                        vec![batch::text(refreshed_at), batch::text(work_id), batch::text(refreshed_at)],
                    )],
                    0,
                )?;
                continue;
            };
            let values = || {
                vec![
                    batch::text(&row.kind),
                    batch::text(&row.title),
                    batch::text(&row.sort_title),
                    batch::text_opt(row.authors.as_deref()),
                    batch::text(&row.sort_author),
                    batch::text_opt(row.series.as_deref()),
                    batch::text_opt(row.series_position.as_deref()),
                    batch::text_opt(row.cover_edition_id.as_deref()),
                    batch::text(&row.formats),
                    batch::text(&row.held_formats),
                    batch::text(&row.acquire_status),
                    batch::int(row.edition_count),
                    batch::int(row.holding_count),
                    batch::text(&row.added_at),
                    batch::text(&row.sort_series),
                    batch::int(row.length_minutes),
                    batch::text(&row.purchased_at),
                    batch::int(row.acquirable_editions),
                    batch::text(&row.refreshed_at),
                ]
            };
            let mut insert = vec![batch::text(&row.work_id)];
            insert.extend(values());
            insert.push(batch::text(&row.work_id));
            let mut update = values();
            update.push(batch::text(&row.work_id));
            update.push(batch::text(refreshed_at));
            // The row's `UPDATE` (the group's second statement) counts it.
            push_group(
                vec![
                    batch::exec(
                        "INSERT OR IGNORE INTO library_work_rows (\
                            work_id, kind, title, sort_title, authors, sort_author, series, \
                            series_position, cover_edition_id, formats, held_formats, acquire_status, \
                            edition_count, holding_count, added_at, sort_series, length_minutes, \
                            purchased_at, acquirable_editions, refreshed_at, facets_ready\
                         ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0 \
                         WHERE EXISTS (SELECT 1 FROM works WHERE id = ?)",
                        insert,
                    ),
                    batch::exec(
                        "UPDATE library_work_rows SET kind = ?, title = ?, sort_title = ?, \
                            authors = ?, sort_author = ?, series = ?, series_position = ?, \
                            cover_edition_id = ?, formats = ?, held_formats = ?, acquire_status = ?, \
                            edition_count = ?, holding_count = ?, added_at = ?, sort_series = ?, \
                            length_minutes = ?, purchased_at = ?, acquirable_editions = ?, \
                            refreshed_at = ?, facets_ready = 0 \
                         WHERE work_id = ? AND refreshed_at <= ?",
                        update,
                    ),
                    batch::exec(
                        &format!("DELETE FROM library_work_facets WHERE work_id = ? AND {FENCE}"),
                        vec![
                            batch::text(work_id),
                            batch::text(work_id),
                            batch::text(refreshed_at),
                        ],
                    ),
                ],
                1,
            )?;
            for (facet, key, value) in facets {
                owners.push(write);
                plan.push(batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO library_work_facets (work_id, facet, key, value) \
                         SELECT ?, ?, ?, ? WHERE {FENCE}"
                    ),
                    vec![
                        batch::text(work_id),
                        batch::text(facet.as_str()),
                        batch::text(key),
                        batch::text(value),
                        batch::text(work_id),
                        batch::text(refreshed_at),
                    ],
                ))?;
            }
            // Batches run in order, so this lands after every facet above;
            // until it does, scoped patrons don't see the work.
            owners.push(write);
            plan.push(batch::exec(
                "UPDATE library_work_rows SET facets_ready = 1 \
                 WHERE work_id = ? AND refreshed_at = ?",
                vec![batch::text(work_id), batch::text(refreshed_at)],
            ))?;
        }
        let mut planned = Vec::new();
        let mut owners = owners.as_slice();
        let mut previous: Option<&WorkRowWrite> = None;
        for (mut statements, counted) in plan.finish() {
            let (these, rest) = owners.split_at(statements.len());
            owners = rest;
            let mut distinct = these.to_vec();
            distinct.dedup_by(|a, b| a.0 == b.0);
            let continuation = previous.is_some_and(|last| last.0 == these[0].0);
            if continuation {
                statements.insert(0, lock_facet_continuation(&these[0].0, refreshed_at));
            }
            previous = these.last().copied();
            let bump_at = statements.len();
            statements.extend(work_row_trailer(&distinct, refreshed_at));
            planned.push(WorkRefreshBatch {
                statements,
                bump_at,
                rows: counted
                    .into_iter()
                    .map(|index| (index + usize::from(continuation), these[index].0.as_str()))
                    .collect(),
            });
        }
        Ok(planned)
    }

    /// Refreshes one page of the rebuild: the works with an id after
    /// `after`, in id order, as [`LibraryStore::refresh_library_works`]
    /// does.
    ///
    /// # Arguments
    ///
    /// * `after` - The last work id of the previous page; `None` to start.
    ///
    /// # Returns
    ///
    /// The last work id of this page, or `None` when the walk is done.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] or a batch error when a read or write
    /// fails.
    pub async fn rebuild_library_index_page(&self, after: Option<&str>) -> Result<Option<String>> {
        let ids = self.top_level_work_ids_page(after, REBUILD_PAGE).await?;
        let Some(last) = ids.last().cloned() else {
            // Rows of works past the last id (none can exist: rows cascade
            // with their work) need no sweep.
            return Ok(None);
        };
        self.refresh_library_works(&ids).await?;
        // A show's episodes are works a taste reads too, and no page of
        // top-level works names them.
        for shows in ids.chunks(EPISODE_LOOKUP_SHOWS) {
            let episodes = super::keyset::read_keyset_column(
                self,
                works::Entity::find()
                    .filter(works::Column::ParentWorkId.is_in(shows.iter().cloned())),
                works::Column::Id,
            )
            .await?;
            for page in episodes.chunks(usize::try_from(REBUILD_PAGE).unwrap_or(usize::MAX)) {
                self.refresh_taste_work_rows(page).await?;
            }
        }
        Ok(Some(last))
    }

    /// One page of top-level work ids (podcast shows, not their episodes)
    /// in id order, for a walk over every work.
    ///
    /// # Arguments
    ///
    /// * `after` - The last id of the previous page; `None` to start.
    /// * `limit` - Most ids to return, further capped at the database's
    ///   result-row limit.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn top_level_work_ids_page(
        &self,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Vec<String>> {
        let mut query = works::Entity::find()
            .filter(works::Column::ParentWorkId.is_null())
            .order_by_asc(works::Column::Id)
            .limit(limit.max(1).min(self.result_row_cap()));
        if let Some(after) = after {
            query = query.filter(works::Column::Id.gt(after));
        }
        Ok(query
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|w| w.id)
            .collect())
    }

    /// True when the page index has a finished build of
    /// [`LIBRARY_INDEX_LAYOUT`] and the taste rows one of
    /// [`super::taste_rows::TASTE_ROWS_LAYOUT`].
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn library_index_built(&self) -> Result<bool> {
        let indexed = library_index_builds::Entity::find_by_id(LIBRARY_INDEX_LAYOUT)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some();
        // The same walk fills the taste rows, so a library without a
        // finished build of theirs is walked again too.
        Ok(indexed && self.taste_rows_built().await?)
    }

    /// Drops the finished build of [`LIBRARY_INDEX_LAYOUT`], so the next
    /// heartbeat queues a rebuild of every row: for a change, such as the
    /// library's collections, that the rows' derivation reads but no
    /// work's events carry.
    ///
    /// # Errors
    ///
    /// Returns a batch error when the write fails.
    pub async fn drop_library_index_build(&self) -> Result<()> {
        let operation_id = format!("library-index-drop-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            vec![batch::exec(
                "DELETE FROM library_index_builds WHERE layout = ?",
                vec![batch::int(LIBRARY_INDEX_LAYOUT)],
            )],
        ))
        .await?;
        Ok(())
    }

    /// Records a finished build of [`LIBRARY_INDEX_LAYOUT`] and of the
    /// taste rows ([`super::taste_rows::TASTE_ROWS_LAYOUT`]), which the
    /// same walk fills.
    ///
    /// # Errors
    ///
    /// Returns a batch error when the write fails.
    pub async fn finish_library_index_build(&self) -> Result<()> {
        let operation_id = format!("library-index-build-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            std::iter::once(batch::exec(
                "INSERT OR IGNORE INTO library_index_builds (layout, finished_at) VALUES (?, ?)",
                vec![
                    batch::int(LIBRARY_INDEX_LAYOUT),
                    batch::text(&stamp(Utc::now())),
                ],
            ))
            .chain(Self::taste_rows_built_statements())
            .collect(),
        ))
        .await?;
        Ok(())
    }

    /// The works an edition belongs to (one, unless it was just moved).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn work_of_edition(&self, edition_id: &str) -> Result<Option<String>> {
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        Ok(expressions::Entity::find_by_id(edition.expression_id)
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|x| x.work_id))
    }

    /// The works many listings belong to: [`Self::work_of_listing`] in three
    /// lookups for the whole set.
    ///
    /// # Returns
    ///
    /// Work ids by listing id; a listing the library no longer has is
    /// missing.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn works_by_listing(
        &self,
        listing_ids: &[String],
    ) -> Result<BTreeMap<String, String>> {
        let ids: Vec<String> = listing_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let listings =
            super::library_model::find_chunked::<store_listings::Entity, _>(self, &ids, |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(part.iter().cloned()))
            })
            .await?;
        let editions = listings.iter().map(|l| l.edition_id.clone()).collect();
        let works = self.works_of_editions(editions).await?;
        Ok(listings
            .into_iter()
            .filter_map(|l| works.get(&l.edition_id).map(|w| (l.id, w.clone())))
            .collect())
    }

    /// The top-level works of `edition_ids` that are held (their page index
    /// row counts a holding), in id order: the works whose rows a change to
    /// those editions' covers or text can show on the library page.
    ///
    /// One narrow lookup per chunk, so a large catalog answer
    /// that mostly holds unheld works costs no per-edition reads.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn held_works_of_editions(&self, edition_ids: &[String]) -> Result<Vec<String>> {
        use super::library_model::{find_chunked_columns, HeldWorkKey};
        use library_work_rows::Column as L;
        use sea_orm::sea_query::ExprTrait as _;

        let mut held: Vec<_> = find_chunked_columns::<library_work_rows::Entity, HeldWorkKey, _>(
            self,
            edition_ids,
            L::WorkId,
            |row| &row.work_id,
            |part| {
                // Match top_level_works: use the show for an episode, and
                // keep the expression's id if its work has since disappeared.
                let tops = Query::select()
                    .expr(Func::coalesce([
                        Expr::col((works::Entity, works::Column::ParentWorkId)),
                        Expr::col((expressions::Entity, expressions::Column::WorkId)),
                    ]))
                    .from(editions::Entity)
                    .inner_join(
                        expressions::Entity,
                        Expr::col((expressions::Entity, expressions::Column::Id))
                            .equals((editions::Entity, editions::Column::ExpressionId)),
                    )
                    .left_join(
                        works::Entity,
                        Expr::col((works::Entity, works::Column::Id))
                            .equals((expressions::Entity, expressions::Column::WorkId)),
                    )
                    .and_where(
                        Expr::col((editions::Entity, editions::Column::Id))
                            .is_in(part.iter().cloned()),
                    )
                    .to_owned();
                library_work_rows::Entity::find()
                    .select_only()
                    .column(L::WorkId)
                    .filter(L::HoldingCount.gt(0))
                    .filter(L::WorkId.in_subquery(tops))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
        held.sort_unstable();
        held.dedup();
        Ok(held)
    }

    /// The work a listing's edition belongs to.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn work_of_listing(&self, listing_id: &str) -> Result<Option<String>> {
        let Some(listing) = store_listings::Entity::find_by_id(listing_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        self.work_of_edition(&listing.edition_id).await
    }

    /// Writes the `patron_scope_keys` rows of `scope`'s value set when they
    /// are not all there yet, so the Library filter can join them.
    ///
    /// Rows are keyed by the set's content id and never change, so the
    /// write is idempotent: one `INSERT OR IGNORE` per value, grouped into
    /// as few batches as the database plugin's limits allow. A read finds
    /// the rows already there after the first use of a scope.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the count fails, or the write
    /// error.
    pub(crate) async fn ensure_scope_keys(&self, scope: Option<&WorkScope>) -> Result<()> {
        use sea_orm::PaginatorTrait as _;
        let Some(scope) = scope.filter(|scope| !scope.sees_everything()) else {
            return Ok(());
        };
        let key_set = scope.key_set_id();
        let rows = scope.key_rows();
        let stored = patron_scope_keys::Entity::find()
            .filter(patron_scope_keys::Column::ScopeHash.eq(key_set.as_str()))
            .count(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if usize::try_from(stored).is_ok_and(|stored| stored >= rows.len()) {
            return Ok(());
        }
        let mut batches = WriteBatches::new(self.db_capabilities(), "patron scope key");
        let mut full = Vec::new();
        for (effect, facet, key) in rows {
            let statement = batch::exec(
                "INSERT OR IGNORE INTO patron_scope_keys (scope_hash, effect, facet, key) \
                 VALUES (?, ?, ?, ?)",
                vec![
                    batch::text(&key_set),
                    batch::text(effect),
                    batch::text(facet),
                    batch::text(key),
                ],
            );
            if let Some(done) = batches.push(statement)? {
                full.push(done);
            }
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("patron-scope-keys-{}", Uuid::new_v4().simple());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// The works among `ids` that `scope` hides.
    ///
    /// A work no account holds (a wish, a book since removed) has no row
    /// to be shown by, so it counts as hidden; a caller that lets a
    /// patron's own wishes through does so itself.
    ///
    /// # Arguments
    ///
    /// * `scope` - The patron's page index filter.
    /// * `ids` - Top-level work ids; duplicates are fine.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn works_hidden_by(
        &self,
        scope: &WorkScope,
        ids: Vec<String>,
    ) -> Result<std::collections::HashSet<String>> {
        let query = WorkPageQuery {
            scope: Some(scope.clone()),
            ..WorkPageQuery::default()
        };
        let shown: std::collections::HashSet<String> = self
            .library_works_by_ids(&ids, &query)
            .await?
            .into_iter()
            .map(|row| row.work_id)
            .collect();
        Ok(ids.into_iter().filter(|id| !shown.contains(id)).collect())
    }

    /// The rows of `ids` that pass `query`'s filters, in the order of
    /// `ids` (a search's relevance order); `query`'s order, cursor and
    /// limit are not used. Unheld works and ids with no row are left out.
    ///
    /// # Arguments
    ///
    /// * `ids` - Top-level work ids.
    /// * `query` - The filters to apply.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn library_works_by_ids(
        &self,
        ids: &[String],
        query: &WorkPageQuery,
    ) -> Result<Vec<LibraryWorkRow>> {
        use library_work_rows::Column as C;
        self.ensure_scope_keys(query.scope.as_ref()).await?;
        let mut found: HashMap<String, LibraryWorkRow> =
            find_chunked_paged::<library_work_rows::Entity, _>(self, ids, &[C::WorkId], |part| {
                filtered_rows(query).filter(C::WorkId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter_map(|model| query.row(model))
            .map(|row| (row.work_id.clone(), row))
            .collect();
        Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
    }

    /// Whether a work is inside a patron scope: its top-level work (the
    /// show, for an episode) is a held work of the page index that passes
    /// `scope`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn work_in_scope(&self, work_id: &str, scope: &WorkScope) -> Result<bool> {
        use library_work_rows::Column as C;
        self.ensure_scope_keys(Some(scope)).await?;
        let top = works::Entity::find_by_id(work_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map_or_else(
                || work_id.to_string(),
                |work| work.parent_work_id.unwrap_or(work.id),
            );
        let query = WorkPageQuery {
            scope: Some(scope.clone()),
            ..WorkPageQuery::default()
        };
        Ok(filtered_rows(&query)
            .filter(C::WorkId.eq(top))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_some())
    }

    /// Whether an edition is inside a patron scope: no scope admits every
    /// edition, and a scope admits one whose work passes
    /// [`Self::work_in_scope`]. An edition that belongs to no work is
    /// outside every scope, so a scoped patron never learns of it.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition (`editions.id`).
    /// * `scope` - The patron's filter, `None` when nothing is hidden.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails; callers fail closed.
    pub async fn edition_in_scope(
        &self,
        edition_id: &str,
        scope: Option<&WorkScope>,
    ) -> Result<bool> {
        let Some(scope) = scope else {
            return Ok(true);
        };
        match self.work_of_edition(edition_id).await? {
            Some(work_id) => self.work_in_scope(&work_id, scope).await,
            None => Ok(false),
        }
    }

    /// One page of the values a facet has across the held works, by key.
    ///
    /// # Arguments
    ///
    /// * `of` - The facet, or the user whose tags to list.
    /// * `after` - The `next` key of the previous page; `None` to start.
    /// * `limit` - Most values to return; at least 1, further capped at the
    ///   database's result-row limit.
    /// * `scope` - Count only the works inside this patron scope; `None`
    ///   for a caller who sees the whole library.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn library_facet_values(
        &self,
        of: FacetValuesOf,
        after: Option<&str>,
        limit: u64,
        scope: Option<&WorkScope>,
    ) -> Result<FacetValuesPage> {
        /// One group of the read, decoded by column name.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Group {
            /// The value's key.
            key: String,
            /// One spelling of the value.
            value: String,
            /// Works in the group.
            works: i64,
        }
        self.ensure_scope_keys(scope).await?;
        let cap = self.result_row_cap();
        let limit = limit.max(1).min(cap);
        let probe = limit.saturating_add(1).min(cap);
        let held = || {
            let mut held = Condition::all().add(library_work_rows::Column::HoldingCount.gt(0));
            if let Some(scope) = scope {
                held = held.add(scope_condition(scope, None));
            }
            Query::select()
                .column(library_work_rows::Column::WorkId)
                .from(library_work_rows::Entity)
                .cond_where(held)
                .to_owned()
        };
        let column = match of {
            FacetValuesOf::Status => Some(library_work_rows::Column::AcquireStatus),
            FacetValuesOf::Format => Some(library_work_rows::Column::HeldFormats),
            FacetValuesOf::Facet(_) | FacetValuesOf::Tags(_) => None,
        };
        if let Some(column) = column {
            let counts = self.row_value_counts(column, scope).await?;
            let mut values: Vec<FacetValue> = counts
                .into_iter()
                .filter(|(key, _)| after.is_none_or(|after| key.as_str() > after))
                .map(|(key, works)| FacetValue {
                    value: key.clone(),
                    key,
                    works,
                })
                .collect();
            let wanted = usize::try_from(limit).unwrap_or(usize::MAX);
            let more = values.len() > wanted;
            values.truncate(wanted);
            let next = more.then(|| values.last().map(|v| v.key.clone())).flatten();
            return Ok(FacetValuesPage { values, next });
        }
        let mut groups = match of {
            FacetValuesOf::Status | FacetValuesOf::Format => {
                // Answered from the rows above.
                return Ok(FacetValuesPage {
                    values: Vec::new(),
                    next: None,
                });
            }
            FacetValuesOf::Facet(facet) => {
                use library_work_facets::Column as F;
                let mut select = library_work_facets::Entity::find()
                    .select_only()
                    .column(F::Key)
                    .column_as(F::Value.min(), "value")
                    .column_as(F::WorkId.count(), "works")
                    .filter(F::Facet.eq(facet.as_str()));
                if scope.is_some_and(|scope| !scope.sees_everything()) {
                    select = select.filter(F::WorkId.in_subquery(held()));
                }
                if let Some(after) = after {
                    select = select.filter(F::Key.gt(after));
                }
                select
                    .group_by(F::Key)
                    .order_by_asc(F::Key)
                    .limit(probe)
                    .into_model::<Group>()
                    .all(self.db())
                    .await
            }
            FacetValuesOf::Tags(user_id) => {
                use user_work_tags::Column as T;
                let mut select = user_work_tags::Entity::find()
                    .select_only()
                    .column_as(T::TagKey, "key")
                    .column_as(T::Tag.min(), "value")
                    .column_as(T::WorkId.count(), "works")
                    .filter(T::UserId.eq(user_id))
                    .filter(T::WorkId.in_subquery(held()));
                if let Some(after) = after {
                    select = select.filter(T::TagKey.gt(after));
                }
                select
                    .group_by(T::TagKey)
                    .order_by_asc(T::TagKey)
                    .limit(probe)
                    .into_model::<Group>()
                    .all(self.db())
                    .await
            }
        }
        .map_err(LibraryError::Orm)?;
        let fetched = u64::try_from(groups.len()).unwrap_or(u64::MAX);
        let more = fetched > limit || (probe == limit && fetched == limit);
        groups.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        let next = if more {
            groups.last().map(|g| g.key.clone())
        } else {
            None
        };
        Ok(FacetValuesPage {
            values: groups
                .into_iter()
                .map(|g| FacetValue {
                    key: g.key,
                    value: g.value,
                    works: count(g.works),
                })
                .collect(),
            next,
        })
    }

    /// How many held works in `scope` have each value of one of the page
    /// index's own columns; a comma-joined set counts under each member.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    async fn row_value_counts(
        &self,
        column: library_work_rows::Column,
        scope: Option<&WorkScope>,
    ) -> Result<BTreeMap<String, u64>> {
        /// One distinct stored value.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Group {
            /// The stored value.
            value: String,
            /// Works with it.
            works: i64,
        }
        let query = WorkPageQuery {
            scope: scope.cloned(),
            ..WorkPageQuery::default()
        };
        let page = self.result_row_cap().min(100);
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut after: Option<String> = None;
        loop {
            let mut select = filtered_rows(&query)
                .select_only()
                .column_as(column, "value")
                .column_as(library_work_rows::Column::WorkId.count(), "works");
            if let Some(after) = &after {
                select = select.filter(column.gt(after.as_str()));
            }
            let groups = select
                .group_by(column)
                .order_by_asc(column)
                .limit(page)
                .into_model::<Group>()
                .all(self.db())
                .await
                .map_err(LibraryError::Orm)?;
            let full = u64::try_from(groups.len()).unwrap_or(u64::MAX) >= page;
            after = groups.last().map(|group| group.value.clone());
            for group in groups {
                for member in group.value.split(',').filter(|member| !member.is_empty()) {
                    // A held format carries its acquire state after a colon.
                    let value = member.split_once(':').map_or(member, |(value, _)| value);
                    let entry = counts.entry(value.to_string()).or_default();
                    *entry = entry.saturating_add(count(group.works));
                }
            }
            if !full || after.is_none() {
                return Ok(counts);
            }
        }
    }

    /// One page of the library's works from the page index.
    ///
    /// # Arguments
    ///
    /// * `query` - Order, filters, cursor and page size.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the cursor belongs to another
    /// order, or [`LibraryError::Orm`] when the read fails.
    pub async fn library_works_page(&self, query: &WorkPageQuery) -> Result<WorkPage> {
        use library_work_rows::Column as C;
        self.ensure_scope_keys(query.scope.as_ref()).await?;
        let cap = self.result_row_cap();
        let limit = query.limit.max(1).min(cap);
        // One row past the page tells whether another follows; an adapter
        // that answers fewer rows than that gets a cursor after every full
        // page (the last one may come back empty).
        let probe = limit.saturating_add(1).min(cap);
        let mut select = filtered_rows(query);
        if let Some(after) = &query.after {
            if after.sort != query.sort {
                return Err(LibraryError::Invalid(
                    "page cursor belongs to another sort order".into(),
                ));
            }
            select = select.filter(match query.sort {
                WorkSort::Title => Condition::any().add(C::SortTitle.gt(&after.key)).add(
                    Condition::all()
                        .add(C::SortTitle.eq(&after.key))
                        .add(C::WorkId.gt(&after.work_id)),
                ),
                WorkSort::Author => {
                    let title = after.title.clone().unwrap_or_default();
                    Condition::any()
                        .add(C::SortAuthor.gt(&after.key))
                        .add(
                            Condition::all()
                                .add(C::SortAuthor.eq(&after.key))
                                .add(C::SortTitle.gt(&title)),
                        )
                        .add(
                            Condition::all()
                                .add(C::SortAuthor.eq(&after.key))
                                .add(C::SortTitle.eq(&title))
                                .add(C::WorkId.gt(&after.work_id)),
                        )
                }
                WorkSort::Added => Condition::any().add(C::AddedAt.lt(&after.key)).add(
                    Condition::all()
                        .add(C::AddedAt.eq(&after.key))
                        .add(C::WorkId.lt(&after.work_id)),
                ),
                WorkSort::Series => {
                    let title = after.title.clone().unwrap_or_default();
                    Condition::any()
                        .add(C::SortSeries.gt(&after.key))
                        .add(
                            Condition::all()
                                .add(C::SortSeries.eq(&after.key))
                                .add(C::SortTitle.gt(&title)),
                        )
                        .add(
                            Condition::all()
                                .add(C::SortSeries.eq(&after.key))
                                .add(C::SortTitle.eq(&title))
                                .add(C::WorkId.gt(&after.work_id)),
                        )
                }
                WorkSort::Purchased => Condition::any().add(C::PurchasedAt.lt(&after.key)).add(
                    Condition::all()
                        .add(C::PurchasedAt.eq(&after.key))
                        .add(C::WorkId.lt(&after.work_id)),
                ),
                WorkSort::Length => {
                    let minutes: i64 = after
                        .key
                        .parse()
                        .map_err(|_| LibraryError::Invalid("invalid page cursor".into()))?;
                    Condition::any().add(C::LengthMinutes.lt(minutes)).add(
                        Condition::all()
                            .add(C::LengthMinutes.eq(minutes))
                            .add(C::WorkId.lt(&after.work_id)),
                    )
                }
            });
        }
        select = match query.sort {
            WorkSort::Title => select.order_by_asc(C::SortTitle).order_by_asc(C::WorkId),
            WorkSort::Author => select
                .order_by_asc(C::SortAuthor)
                .order_by_asc(C::SortTitle)
                .order_by_asc(C::WorkId),
            WorkSort::Added => select.order_by_desc(C::AddedAt).order_by_desc(C::WorkId),
            WorkSort::Series => select
                .order_by_asc(C::SortSeries)
                .order_by_asc(C::SortTitle)
                .order_by_asc(C::WorkId),
            WorkSort::Purchased => select
                .order_by_desc(C::PurchasedAt)
                .order_by_desc(C::WorkId),
            WorkSort::Length => select
                .order_by_desc(C::LengthMinutes)
                .order_by_desc(C::WorkId),
        };
        let mut models = select
            .limit(probe)
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let fetched = u64::try_from(models.len()).unwrap_or(u64::MAX);
        let more = fetched > limit || (probe == limit && fetched == limit);
        models.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        let next = if more {
            models.last().map(|last| WorkCursor {
                sort: query.sort,
                key: match query.sort {
                    WorkSort::Title => last.sort_title.clone(),
                    WorkSort::Author => last.sort_author.clone(),
                    WorkSort::Added => last.added_at.clone(),
                    WorkSort::Series => last.sort_series.clone(),
                    WorkSort::Purchased => last.purchased_at.clone(),
                    WorkSort::Length => last.length_minutes.to_string(),
                },
                title: matches!(query.sort, WorkSort::Author | WorkSort::Series)
                    .then(|| last.sort_title.clone()),
                work_id: last.work_id.clone(),
            })
        } else {
            None
        };
        Ok(WorkPage {
            works: models
                .into_iter()
                .filter_map(|model| query.row(model))
                .collect(),
            next,
        })
    }
}

impl LibraryStore {
    /// How many works a query matches, whatever its order, cursor or limit.
    ///
    /// # Arguments
    ///
    /// * `query` - The filters.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn library_works_count(&self, query: &WorkPageQuery) -> Result<u64> {
        use sea_orm::PaginatorTrait as _;
        self.ensure_scope_keys(query.scope.as_ref()).await?;
        filtered_rows(query)
            .count(self.db())
            .await
            .map_err(LibraryError::Orm)
    }

    /// One page of the library's works by position: `limit` rows from
    /// `offset` in `query`'s order (reversed when `reversed`), and how
    /// many rows the query matches in all. `query.after` and
    /// `query.limit` are not read.
    ///
    /// For callers that page by number, such as player apps; the library's
    /// own pages use [`Self::library_works_page`], whose cursors hold
    /// still while rows are added.
    ///
    /// # Arguments
    ///
    /// * `query` - Order and filters.
    /// * `offset` - Rows to skip.
    /// * `limit` - Most rows to return.
    /// * `reversed` - True to read the order backwards.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn library_works_at(
        &self,
        query: &WorkPageQuery,
        offset: u64,
        limit: u64,
        reversed: bool,
    ) -> Result<(Vec<LibraryWorkRow>, u64)> {
        use sea_orm::PaginatorTrait as _;
        self.ensure_scope_keys(query.scope.as_ref()).await?;
        let total = filtered_rows(query)
            .count(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        if limit == 0 || offset >= total {
            return Ok((Vec::new(), total));
        }
        let mut select = filtered_rows(query);
        for (column, order) in sort_columns(query.sort, reversed) {
            select = select.order_by(column, order);
        }
        let page = u64::try_from(crate::store_support::paging::result_page(self)).unwrap_or(1);
        let models = crate::store_support::paging::read_shrinking(page, Some(limit), |at, n| {
            let select = select.clone();
            async move {
                select
                    .offset(offset.saturating_add(at))
                    .limit(n)
                    .all(self.db())
                    .await
                    .map_err(LibraryError::Orm)
            }
        })
        .await?;
        Ok((
            models
                .into_iter()
                .filter_map(|model| query.row(model))
                .collect(),
            total,
        ))
    }

    /// The id of every work `query` matches, in `query`'s order.
    /// `query.after` and `query.limit` are not read.
    ///
    /// For an order or a filter the page index has no column for, such as
    /// how well a work fits the caller's taste: the caller orders the ids
    /// itself and reads one page's rows with
    /// [`Self::library_works_by_ids`].
    ///
    /// # Arguments
    ///
    /// * `query` - Order and filters.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when a read fails.
    pub async fn library_work_ids(&self, query: &WorkPageQuery) -> Result<Vec<String>> {
        use library_work_rows::Column as C;
        /// The one column read of a row.
        #[derive(sea_orm::FromQueryResult)]
        struct Id {
            /// See `library_work_rows.work_id`.
            work_id: String,
        }
        self.ensure_scope_keys(query.scope.as_ref()).await?;
        let mut select = filtered_rows(query).select_only().column(C::WorkId);
        for (column, order) in sort_columns(query.sort, false) {
            select = select.order_by(column, order);
        }
        let page = u64::try_from(crate::store_support::paging::result_page(self)).unwrap_or(1);
        let rows = crate::store_support::paging::read_shrinking(page, None, |at, n| {
            let select = select.clone();
            async move {
                select
                    .offset(at)
                    .limit(n)
                    .into_model::<Id>()
                    .all(self.db())
                    .await
                    .map_err(LibraryError::Orm)
            }
        })
        .await?;
        // A row that moved between two pages could be read twice.
        let mut seen = HashSet::with_capacity(rows.len());
        Ok(rows
            .into_iter()
            .map(|row| row.work_id)
            .filter(|id| seen.insert(id.clone()))
            .collect())
    }
}

/// The columns `sort` orders the page index by, with the work id last so
/// the order is total; every one turned round when `reversed`.
fn sort_columns(
    sort: WorkSort,
    reversed: bool,
) -> Vec<(library_work_rows::Column, sea_orm::Order)> {
    use library_work_rows::Column as C;
    use sea_orm::Order;
    let (asc, desc) = if reversed {
        (Order::Desc, Order::Asc)
    } else {
        (Order::Asc, Order::Desc)
    };
    let (columns, order): (&[C], Order) = match sort {
        WorkSort::Title => (&[C::SortTitle, C::WorkId], asc),
        WorkSort::Author => (&[C::SortAuthor, C::SortTitle, C::WorkId], asc),
        WorkSort::Added => (&[C::AddedAt, C::WorkId], desc),
        WorkSort::Series => (&[C::SortSeries, C::SortTitle, C::WorkId], asc),
        WorkSort::Purchased => (&[C::PurchasedAt, C::WorkId], desc),
        WorkSort::Length => (&[C::LengthMinutes, C::WorkId], desc),
    };
    columns
        .iter()
        .map(|column| (*column, order.clone()))
        .collect()
}

/// The rows a page of `query` reads from: held works that pass its format,
/// status and account filters (not its order or cursor).
#[doc(hidden)]
pub fn filtered_rows(query: &WorkPageQuery) -> sea_orm::Select<library_work_rows::Entity> {
    use library_work_rows::Column as C;
    let mut select = library_work_rows::Entity::find().filter(C::HoldingCount.gt(0));
    if let Some(format) = query.format {
        select = select.filter(format_condition(format));
    }
    if let Some(status) = query.status {
        select = select.filter(status_condition(&[status], query.format));
    }
    if let Some(account) = &query.account {
        select = select.filter(C::WorkId.in_subquery(account_works_subquery(account)));
    }
    if let Some(filter) = &query.filter {
        select = select.filter(filter_condition(filter, query.format));
    }
    if let Some(scope) = &query.scope {
        select = select.filter(scope_condition(scope, query.owner_accounts.as_ref()));
    }
    select
}

/// Rows whose `held_formats` has a member starting with `start`, which ends
/// in the colon after a format or its acquire state.
fn held_format_condition(start: &str) -> Condition {
    use library_work_rows::Column as C;
    Condition::any()
        .add(C::HeldFormats.like(format!("{start}%")))
        .add(C::HeldFormats.like(format!("%,{start}%")))
}

/// Rows of the works the library has in `format`.
fn format_condition(format: WorkFormat) -> Condition {
    held_format_condition(&format!("{}:", format.as_str()))
}

/// Rows whose furthest acquire state is one of `statuses`: of the work, or
/// with `format` of its editions in that format alone.
fn status_condition(statuses: &[AcquireStatus], format: Option<WorkFormat>) -> Condition {
    use library_work_rows::Column as C;
    match format {
        None => Condition::all()
            .add(C::AcquireStatus.is_in(statuses.iter().map(|status| status.as_str()))),
        Some(format) => any_of(statuses.iter().map(|status| {
            held_format_condition(&format!("{}:{}:", format.as_str(), status.as_str()))
        })),
    }
}

/// The held works (`library_work_rows.work_id`) inside `scope`, as a
/// subquery: what the Library's browse lists count. With `format`, only
/// those the library has in it. The scope's key rows must already be
/// written ([`LibraryStore::ensure_scope_keys`]).
#[doc(hidden)]
pub fn held_works_in_scope(
    scope: Option<&WorkScope>,
    format: Option<WorkFormat>,
) -> sea_orm::sea_query::SelectStatement {
    use library_work_rows::Column as C;
    let mut held = Condition::all().add(C::HoldingCount.gt(0));
    if let Some(scope) = scope {
        held = held.add(scope_condition(scope, None));
    }
    if let Some(format) = format {
        held = held.add(format_condition(format));
    }
    Query::select()
        .column(C::WorkId)
        .from(library_work_rows::Entity)
        .cond_where(held)
        .to_owned()
}

/// The condition a [`WorkScope`] puts on `library_work_rows`; empty (no
/// restriction) when the scope hides nothing.
fn scope_condition(scope: &WorkScope, accounts: Option<&BrowseOwnerAccounts>) -> Condition {
    use library_work_rows::Column as C;
    if scope.sees_everything() {
        return Condition::all();
    }
    let key_set = scope.key_set_id();
    // A row whose facets are still being replaced could slip past an
    // exclude rule, so a scope admits only rows with all their facets.
    let mut permitted = Condition::all().add(C::FacetsReady.eq(1));
    if !scope.include.is_empty() {
        permitted =
            permitted.add(C::WorkId.in_subquery(scope_works_subquery(&key_set, SCOPE_INCLUDE)));
    }
    if !scope.exclude.is_empty() {
        permitted =
            permitted.add(C::WorkId.not_in_subquery(scope_works_subquery(&key_set, SCOPE_EXCLUDE)));
    }
    let Some(owner) = scope.owner else {
        return permitted;
    };
    let owned = match accounts
        .filter(|snapshot| snapshot.owner == owner)
        .map(|snapshot| snapshot.keys.as_slice())
    {
        None => owner_works_subquery(owner),
        Some([]) => return permitted,
        Some(accounts) => {
            let mut held = Condition::any();
            for (plugin, account) in accounts {
                held = held.add(
                    Condition::all()
                        .add(vouched_holding())
                        .add(holdings::Column::PluginKey.eq(plugin))
                        .add(holdings::Column::AccountId.eq(account)),
                );
            }
            held_works_subquery(held)
        }
    };
    Condition::any()
        .add(permitted)
        .add(C::WorkId.in_subquery(owned))
}

/// The works with any of a stored scope's values of one effect: the facet
/// rows joined to `patron_scope_keys`, two binds whatever the rule count.
///
/// # Arguments
///
/// * `key_set` - [`WorkScope::key_set_id`] of a scope whose rows
///   [`LibraryStore::ensure_scope_keys`] wrote.
/// * `effect` - [`SCOPE_INCLUDE`] or [`SCOPE_EXCLUDE`].
fn scope_works_subquery(key_set: &str, effect: &str) -> sea_orm::sea_query::SelectStatement {
    use library_work_facets::Column as F;
    use patron_scope_keys::Column as K;
    use sea_orm::sea_query::ExprTrait as _;
    Query::select()
        .column((library_work_facets::Entity, F::WorkId))
        .from(library_work_facets::Entity)
        .inner_join(
            patron_scope_keys::Entity,
            Condition::all()
                .add(
                    Expr::col((patron_scope_keys::Entity, K::Facet))
                        .equals((library_work_facets::Entity, F::Facet)),
                )
                .add(
                    Expr::col((patron_scope_keys::Entity, K::Key))
                        .equals((library_work_facets::Entity, F::Key)),
                ),
        )
        .and_where(Expr::col((patron_scope_keys::Entity, K::ScopeHash)).eq(Expr::val(key_set)))
        .and_where(Expr::col((patron_scope_keys::Entity, K::Effect)).eq(Expr::val(effect)))
        .to_owned()
}

/// The condition a [`WorkFilter`] puts on `library_work_rows`; in the list of
/// one `format`, an acquire state is that format's.
fn filter_condition(filter: &WorkFilter, format: Option<WorkFormat>) -> Condition {
    use library_work_rows::Column as C;
    match filter {
        WorkFilter::Facet { facet, value } => facet_condition(*facet, std::slice::from_ref(value)),
        WorkFilter::AnyFacet { facet, values } => facet_condition(*facet, values),
        WorkFilter::Tag { user_id, tag } => match user_id {
            Some(user_id) => Condition::all().add(
                C::WorkId.in_subquery(
                    Query::select()
                        .column(user_work_tags::Column::WorkId)
                        .from(user_work_tags::Entity)
                        .and_where(user_work_tags::Column::UserId.eq(*user_id))
                        .and_where(user_work_tags::Column::TagKey.eq(facet_key(tag)))
                        .to_owned(),
                ),
            ),
            // No user, no tags: the work id is never null, so nothing matches.
            None => Condition::all().add(C::WorkId.is_null()),
        },
        WorkFilter::Finished { user_id, finished } => {
            let Some(user_id) = user_id else {
                return if *finished {
                    Condition::all().add(C::WorkId.is_null())
                } else {
                    Condition::all()
                };
            };
            let marked = finished_works_subquery(*user_id);
            let reported = reported_finished_works_subquery(*user_id);
            if *finished {
                Condition::any()
                    .add(C::WorkId.in_subquery(marked))
                    .add(C::WorkId.in_subquery(reported))
            } else {
                Condition::all()
                    .add(C::WorkId.not_in_subquery(marked))
                    .add(C::WorkId.not_in_subquery(reported))
            }
        }
        WorkFilter::Listening { user_id } => {
            let Some(user_id) = *user_id else {
                return Condition::all().add(C::WorkId.is_null());
            };
            Condition::any()
                .add(C::WorkId.in_subquery(played_works_subquery(user_id, true)))
                .add(C::WorkId.in_subquery(reported_works_subquery(user_id, true)))
        }
        WorkFilter::NotStarted { user_id } => {
            let Some(user_id) = *user_id else {
                return Condition::all();
            };
            Condition::all()
                .add(C::WorkId.not_in_subquery(played_works_subquery(user_id, false)))
                .add(C::WorkId.not_in_subquery(reported_works_subquery(user_id, false)))
                .add(C::WorkId.not_in_subquery(finished_works_subquery(user_id)))
        }
        WorkFilter::AnyStatus(statuses) => status_condition(statuses, format),
        WorkFilter::AnyFormat(formats) => {
            any_of(formats.iter().map(|format| format_condition(*format)))
        }
        WorkFilter::Any(filters) => any_of(filters.iter().map(|one| filter_condition(one, format))),
        WorkFilter::All(filters) => filters.iter().fold(Condition::all(), |all, one| {
            all.add(filter_condition(one, format))
        }),
    }
}

/// Rows any of `conditions` lets through; with none, no row (an empty
/// `OR` would let every row through).
fn any_of(conditions: impl Iterator<Item = Condition>) -> Condition {
    let mut conditions = conditions.peekable();
    if conditions.peek().is_none() {
        // The work id is never null, so nothing matches.
        return Condition::all().add(library_work_rows::Column::WorkId.is_null());
    }
    conditions.fold(Condition::any(), Condition::add)
}

/// Rows with any of `values` under `facet`, in one subquery whatever their
/// number (plus one for "in no series").
fn facet_condition(facet: WorkFacet, values: &[String]) -> Condition {
    use library_work_facets::Column as F;
    use library_work_rows::Column as C;
    let mut keys: Vec<String> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut in_none = false;
    for value in values {
        if facet == WorkFacet::Genre
            && bookclerk_genres::Vocabulary::bundled()
                .find(value)
                .is_none()
        {
            // A store's word, not a concept id or name: the concepts it
            // names, or the label as the stores wrote it, so a label no
            // record resolves on its own ("Epic" with no "Fantasy"
            // beside it) still finds its works. A concept (the menu's
            // values) matches only its own subtree, below.
            keys.extend(genre_concept_keys(value));
            labels.extend(genre_label_keys(value));
            continue;
        }
        let named = facet_filter_keys(facet, value);
        if facet == WorkFacet::Series && named.iter().all(String::is_empty) {
            // In no series: no series value at all.
            in_none = true;
        } else {
            keys.extend(named);
        }
    }
    for list in [&mut keys, &mut labels] {
        list.sort_unstable();
        list.dedup();
    }
    let under = |facet: WorkFacet, keys: Vec<String>| {
        Condition::all()
            .add(F::Facet.eq(facet.as_str()))
            .add(F::Key.is_in(keys))
    };
    let works = |cond: Condition| {
        Query::select()
            .column(F::WorkId)
            .from(library_work_facets::Entity)
            .cond_where(cond)
            .to_owned()
    };
    let mut named = Vec::new();
    if !keys.is_empty() {
        named.push(under(facet, keys));
    }
    if !labels.is_empty() {
        named.push(under(WorkFacet::GenreLabel, labels));
    }
    let mut found = Vec::new();
    if !named.is_empty() {
        found.push(Condition::all().add(C::WorkId.in_subquery(works(any_of(named.into_iter())))));
    }
    if in_none {
        found.push(Condition::all().add(
            C::WorkId.not_in_subquery(works(Condition::all().add(F::Facet.eq(facet.as_str())))),
        ));
    }
    any_of(found.into_iter())
}

/// The works a user marked finished.
fn finished_works_subquery(user_id: i64) -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(user_title_state::Column::WorkId)
        .from(user_title_state::Entity)
        .and_where(user_title_state::Column::UserId.eq(user_id))
        .and_where(user_title_state::Column::IsFinished.ne(0))
        .to_owned()
}

/// The works a listening sync reported a user finished in, through any of
/// their portal identities, except those they marked unfinished here since.
/// [`LibraryStore::work_listening`] decides a row's flag the same way.
///
/// A finished episode does not finish its show, so the show is not named.
fn reported_finished_works_subquery(user_id: i64) -> sea_orm::sea_query::SelectStatement {
    use listening_progress::Column as L;
    use sea_orm::sea_query::ExprTrait as _;
    let reported = |column: L| Expr::col((listening_progress::Entity, column));
    let heard_at = Func::coalesce([reported(L::LastListenedAt), reported(L::UpdatedAt)]);
    let unmarked = unmarked_since(user_id, reported(L::WorkId), heard_at.into());
    Query::select()
        .expr(reported(L::WorkId))
        .from(listening_progress::Entity)
        .inner_join(
            portal_identities::Entity,
            Expr::col((portal_identities::Entity, portal_identities::Column::Id))
                .equals((listening_progress::Entity, L::IdentityId)),
        )
        .and_where(
            Expr::col((portal_identities::Entity, portal_identities::Column::UserId))
                .eq(Expr::val(user_id)),
        )
        .and_where(reported(L::IsFinished).ne(Expr::val(0_i64)))
        .and_where(unmarked.not())
        .to_owned()
}

/// True while a user marked a work unfinished here at or after `heard_at`,
/// when a listening sync reported it finished: the mark is their last word.
///
/// # Arguments
///
/// * `user_id` - The listener (`users.id`).
/// * `work` - The reported work's id.
/// * `heard_at` - When the report is from, as stored.
fn unmarked_since(
    user_id: i64,
    work: sea_orm::sea_query::Expr,
    heard_at: sea_orm::sea_query::SimpleExpr,
) -> sea_orm::sea_query::SimpleExpr {
    use sea_orm::sea_query::ExprTrait as _;
    use user_title_state::Column as S;
    let state = |column: S| Expr::col((user_title_state::Entity, column));
    // Stored times are RFC 3339 in UTC, whose text order is their order.
    Expr::exists(
        Query::select()
            .expr(Expr::val(1_i64))
            .from(user_title_state::Entity)
            .and_where(state(S::UserId).eq(Expr::val(user_id)))
            .and_where(state(S::WorkId).eq(work))
            .and_where(state(S::IsFinished).eq(Expr::val(0_i64)))
            .and_where(state(S::FinishedChangedAt).gte(heard_at))
            .to_owned(),
    )
}

/// True while a user finished the work of the row of `works` at or after
/// `heard_at`, the time of their unfinished position in it: that position
/// is from before they finished. Marking the top-level work here counts, and
/// so does a listening sync's report of the work itself.
/// [`LibraryStore::work_listening`] decides a row's position the same way.
///
/// # Arguments
///
/// * `user_id` - The listener (`users.id`).
/// * `heard_at` - When the position is from, as stored.
/// * `undated` - Whether a finish with no stored time counts too.
fn finished_since(
    user_id: i64,
    heard_at: sea_orm::sea_query::SimpleExpr,
    undated: bool,
) -> sea_orm::sea_query::SimpleExpr {
    use sea_orm::sea_query::ExprTrait as _;
    use user_title_state::Column as S;
    let state = |column: S| Expr::col((user_title_state::Entity, column));
    // Stored times are RFC 3339 in UTC, whose text order is their order.
    let mut since = Condition::any().add(state(S::FinishedChangedAt).gte(heard_at.clone()));
    if undated {
        since = since.add(state(S::FinishedChangedAt).is_null());
    }
    let marked = Expr::exists(
        Query::select()
            .expr(Expr::val(1_i64))
            .from(user_title_state::Entity)
            .and_where(state(S::UserId).eq(Expr::val(user_id)))
            .and_where(state(S::IsFinished).ne(Expr::val(0_i64)))
            .and_where(state(S::WorkId).eq(Expr::cust(TOP_LEVEL_WORK)))
            .cond_where(since)
            .to_owned(),
    );
    marked.or(reported_finish_since(user_id, heard_at))
}

/// True while a listening sync reported the work of the row of `works`
/// finished at or after `heard_at`, through any of a user's portal
/// identities, and they did not mark it unfinished since.
///
/// # Arguments
///
/// * `user_id` - The listener (`users.id`).
/// * `heard_at` - When their unfinished position is from, as stored.
fn reported_finish_since(
    user_id: i64,
    heard_at: sea_orm::sea_query::SimpleExpr,
) -> sea_orm::sea_query::SimpleExpr {
    use listening_progress::Column as L;
    use sea_orm::sea_query::{Alias, ExprTrait as _};
    // Named apart from the tables of the query around, which can be reading
    // another report.
    let finish = Alias::new("finish");
    let finisher = Alias::new("finisher");
    let reported = |column: L| Expr::col((finish.clone(), column));
    let finished_at = Func::coalesce([reported(L::LastListenedAt), reported(L::UpdatedAt)]);
    let unmarked = unmarked_since(user_id, reported(L::WorkId), finished_at.clone().into());
    Expr::exists(
        Query::select()
            .expr(Expr::val(1_i64))
            .from_as(listening_progress::Entity, finish.clone())
            .join_as(
                sea_orm::JoinType::InnerJoin,
                portal_identities::Entity,
                finisher.clone(),
                Expr::col((finisher.clone(), portal_identities::Column::Id))
                    .equals((finish.clone(), L::IdentityId)),
            )
            .and_where(
                Expr::col((finisher.clone(), portal_identities::Column::UserId))
                    .eq(Expr::val(user_id)),
            )
            .and_where(reported(L::WorkId).equals((works::Entity, works::Column::Id)))
            .and_where(reported(L::IsFinished).ne(Expr::val(0_i64)))
            .and_where(Expr::expr(finished_at).gte(heard_at))
            .and_where(unmarked.not())
            .to_owned(),
    )
}

/// The top-level works (the show, for an episode) a user has a position
/// in, in an edition they played here.
///
/// # Arguments
///
/// * `user_id` - The listener (`users.id`).
/// * `unfinished` - Count only editions they have not reached the end of,
///   played since they last finished the work.
pub(super) fn played_works_subquery(
    user_id: i64,
    unfinished: bool,
) -> sea_orm::sea_query::SelectStatement {
    use sea_orm::sea_query::ExprTrait as _;
    let mut select = Query::select();
    select
        .expr(Expr::cust(TOP_LEVEL_WORK))
        .from(edition_progress::Entity)
        .inner_join(
            editions::Entity,
            Expr::col((editions::Entity, editions::Column::Id)).equals((
                edition_progress::Entity,
                edition_progress::Column::EditionId,
            )),
        )
        .inner_join(
            expressions::Entity,
            Expr::col((expressions::Entity, expressions::Column::Id))
                .equals((editions::Entity, editions::Column::ExpressionId)),
        )
        .inner_join(
            works::Entity,
            Expr::col((works::Entity, works::Column::Id))
                .equals((expressions::Entity, expressions::Column::WorkId)),
        )
        .and_where(
            Expr::col((edition_progress::Entity, edition_progress::Column::UserId))
                .eq(Expr::val(user_id)),
        );
    if unfinished {
        select.and_where(
            Expr::col((
                edition_progress::Entity,
                edition_progress::Column::IsFinished,
            ))
            .eq(Expr::val(0_i64)),
        );
        let played = |column| Expr::col((edition_progress::Entity, column));
        let heard_at = Func::coalesce([
            played(edition_progress::Column::PositionChangedAt),
            played(edition_progress::Column::UpdatedAt),
        ]);
        select.and_where(finished_since(user_id, heard_at.into(), false).not());
    }
    select
}

/// The top-level works a listening sync reported a user in, through any of
/// their portal identities.
///
/// # Arguments
///
/// * `user_id` - The listener (`users.id`).
/// * `unfinished` - Count only works they are part way through there, since
///   they last finished them if they did; else finished ones count too. An
///   item only opened (no position) never does.
pub(super) fn reported_works_subquery(
    user_id: i64,
    unfinished: bool,
) -> sea_orm::sea_query::SelectStatement {
    use listening_progress::Column as L;
    use sea_orm::sea_query::ExprTrait as _;
    let reported = |column: L| Expr::col((listening_progress::Entity, column));
    let mut select = Query::select();
    let mut heard = Condition::any()
        .add(reported(L::Progress).gt(Expr::val(0.0)))
        .add(reported(L::CurrentTimeSeconds).gt(Expr::val(0.0)));
    if unfinished {
        heard = Condition::all()
            .add(heard)
            .add(reported(L::IsFinished).eq(Expr::val(0_i64)));
        let heard_at = Func::coalesce([reported(L::LastListenedAt), reported(L::UpdatedAt)]);
        select.and_where(finished_since(user_id, heard_at.into(), true).not());
    } else {
        heard = heard.add(reported(L::IsFinished).ne(Expr::val(0_i64)));
    }
    select
        .expr(Expr::cust(TOP_LEVEL_WORK))
        .from(listening_progress::Entity)
        .inner_join(
            portal_identities::Entity,
            Expr::col((portal_identities::Entity, portal_identities::Column::Id))
                .equals((listening_progress::Entity, L::IdentityId)),
        )
        .inner_join(
            works::Entity,
            Expr::col((works::Entity, works::Column::Id))
                .equals((listening_progress::Entity, L::WorkId)),
        )
        .and_where(
            Expr::col((portal_identities::Entity, portal_identities::Column::UserId))
                .eq(Expr::val(user_id)),
        )
        .cond_where(heard);
    select
}

/// The show of an episode's row of `works`, else the work itself.
const TOP_LEVEL_WORK: &str =
    "CASE WHEN works.parent_work_id IS NULL THEN works.id ELSE works.parent_work_id END";

/// The top-level works an account id holds a listing of: the works of the
/// held editions, and the shows of held episodes.
fn account_works_subquery(account: &str) -> sea_orm::sea_query::SelectStatement {
    use sea_orm::sea_query::ExprTrait as _;
    held_works_subquery(
        Condition::all()
            .add(Expr::col((holdings::Entity, holdings::Column::AccountId)).eq(Expr::val(account))),
    )
}

/// A holding last listed by a scan the library trusts, on a listing and a
/// work it also vouches for: neither what the patron holds nor which book
/// that is may rest on the word of a branch of the patron whose reading
/// limit it would lift (the `vouched` columns).
fn vouched_holding() -> Condition {
    Condition::all()
        .add(holdings::Column::Vouched.eq(1))
        .add(store_listings::Column::Vouched.eq(1))
        .add(works::Column::Vouched.eq(1))
}

/// The top-level works a store account linked to `user_id` is known to hold
/// a listing of ([`vouched_holding`]), through any of the user's portal
/// identities: one bind whatever the number of accounts.
fn owner_works_subquery(user_id: i64) -> sea_orm::sea_query::SelectStatement {
    use sea_orm::sea_query::ExprTrait as _;
    let mut select = held_works_subquery(
        Condition::all()
            .add(
                Expr::col((portal_identities::Entity, portal_identities::Column::UserId))
                    .eq(Expr::val(user_id)),
            )
            .add(vouched_holding()),
    );
    select
        .inner_join(
            account_links::Entity,
            Condition::all()
                .add(
                    Expr::col((account_links::Entity, account_links::Column::PluginKey))
                        .equals((holdings::Entity, holdings::Column::PluginKey)),
                )
                .add(
                    Expr::col((account_links::Entity, account_links::Column::AccountId))
                        .equals((holdings::Entity, holdings::Column::AccountId)),
                ),
        )
        .inner_join(
            portal_identities::Entity,
            Expr::col((portal_identities::Entity, portal_identities::Column::Id))
                .equals((account_links::Entity, account_links::Column::IdentityId)),
        );
    select
}

/// The top-level works of the holdings that pass `holding`: the works of
/// the held editions, and the shows of held episodes.
fn held_works_subquery(holding: Condition) -> sea_orm::sea_query::SelectStatement {
    use sea_orm::sea_query::ExprTrait as _;
    Query::select()
        .expr(Expr::cust(TOP_LEVEL_WORK))
        .from(holdings::Entity)
        .inner_join(
            store_listings::Entity,
            Expr::col((store_listings::Entity, store_listings::Column::Id))
                .equals((holdings::Entity, holdings::Column::ListingId)),
        )
        .inner_join(
            editions::Entity,
            Expr::col((editions::Entity, editions::Column::Id))
                .equals((store_listings::Entity, store_listings::Column::EditionId)),
        )
        .inner_join(
            expressions::Entity,
            Expr::col((expressions::Entity, expressions::Column::Id))
                .equals((editions::Entity, editions::Column::ExpressionId)),
        )
        .inner_join(
            works::Entity,
            Expr::col((works::Entity, works::Column::Id))
                .equals((expressions::Entity, expressions::Column::WorkId)),
        )
        .cond_where(holding)
        .to_owned()
}
